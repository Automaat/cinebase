use super::{App, Card, Design, Source, Web, failed, regular, validate};
use crate::captions::subtitles;
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use image::ImageFormat;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Seek},
    path::{Path as FsPath, PathBuf},
    time::Duration,
};

const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Language {
    Pl,
    En,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Tracks {
    pub(in crate::studio) pl: Vec<Card>,
    pub(in crate::studio) en: Vec<Card>,
}

pub(in crate::studio) fn saved(app: &App, slug: &str) -> Web<(Tracks, String, u32)> {
    let source = Source::read(app, slug)?;
    let (tracks, revision) = Tracks::load(&source, &track_path(&source))?;
    Ok((tracks, revision, source.frames))
}

impl Tracks {
    fn load(source: &Source, path: &FsPath) -> Web<(Self, String)> {
        let tracks: Self = match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                serde_json::from_slice(&fs::read(path).map_err(failed)?).map_err(failed)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self {
                pl: source.cards.clone(),
                en: vec![],
            },
            _ => return Err(StatusCode::CONFLICT),
        };
        for cards in [&tracks.pl, &tracks.en] {
            validate(cards, source.frames).map_err(|_| INVALID)?;
        }
        let mut hash = Sha256::new();
        hash.update(fs::read(path.with_file_name("edit.json")).map_err(failed)?);
        hash.update(serde_json::to_vec(&tracks).map_err(failed)?);
        Ok((tracks, format!("{:x}", hash.finalize())))
    }

    fn save(source: &Source, language: Language, cards: Vec<Card>, revision: &str) -> Web<String> {
        let path = &track_path(source);
        let plan = fs::File::open(path.with_file_name("edit.json")).map_err(failed)?;
        let _lock = crate::studio::FileLock::acquire(plan).map_err(|_| StatusCode::CONFLICT)?;
        let (mut tracks, current) = Self::load(source, path)?;
        if current != revision {
            return Err(StatusCode::CONFLICT);
        }
        match language {
            Language::Pl => tracks.pl = cards,
            Language::En => tracks.en = cards,
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(INVALID)?).map_err(failed)?;
        serde_json::to_writer(&mut tmp, &tracks).map_err(failed)?;
        tmp.persist(path).map_err(failed)?;
        Ok(Self::load(source, path)?.1)
    }
}

fn track_path(source: &Source) -> PathBuf {
    source.video.with_file_name("tracks.json")
}

fn provider(path: Option<&FsPath>) -> Option<&FsPath> {
    path.filter(|p| {
        cfg!(any(target_os = "linux", target_os = "macos")) && p.is_absolute() && regular(p)
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_provider(path: &FsPath, input: fs::File, timeout: Duration) -> Web<Vec<u8>> {
    use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
    use std::{
        io::{ErrorKind, Read},
        os::unix::process::CommandExt,
        process::{Child, Command, Stdio},
        time::Instant,
    };

    struct Group(Child);
    impl Drop for Group {
        fn drop(&mut self) {
            // Reap only after signalling the group so the leader PID stays reserved.
            let _ = kill_process_group(Pid::from_child(&self.0), Signal::KILL);
            let _ = self.0.wait();
        }
    }

    const LIMIT: usize = 1024 * 1024;
    let mut group = Group(
        Command::new(path)
            .process_group(0)
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    );
    let pid = Pid::from_child(&group.0);
    let stdout = group.0.stdout.take().ok_or(StatusCode::BAD_GATEWAY)?;
    rustix::io::ioctl_fionbio(&stdout, true).map_err(failed)?;
    let mut reader = stdout.take((LIMIT + 1) as u64);
    let mut output = Vec::new();
    let start = Instant::now();
    let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    while start.elapsed() < timeout {
        let status = waitid(WaitId::Pid(pid), flags).map_err(failed)?;
        if let Err(e) = reader.read_to_end(&mut output)
            && e.kind() != ErrorKind::WouldBlock
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        if output.len() > LIMIT {
            return Err(StatusCode::BAD_GATEWAY);
        }
        if let Some(status) = status {
            return if status.exit_status() == Some(0) {
                Ok(output)
            } else {
                Err(StatusCode::BAD_GATEWAY)
            };
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(StatusCode::BAD_GATEWAY)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn run_provider(_: &FsPath, _: fs::File, _: Duration) -> Web<Vec<u8>> {
    Err(StatusCode::SERVICE_UNAVAILABLE)
}

fn translate(path: Option<&FsPath>, from: Language, cards: &mut [Card], frames: u32) -> Web<()> {
    let path = provider(path).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let to = match from {
        Language::Pl => Language::En,
        Language::En => Language::Pl,
    };
    let texts: Vec<_> = cards.iter().map(|c| &c.text).collect();
    let mut input = tempfile::tempfile().map_err(failed)?;
    serde_json::to_writer(&mut input, &json!({"from":from,"to":to,"texts":texts}))
        .map_err(failed)?;
    input.rewind().map_err(failed)?;
    let output = run_provider(path, input, Duration::from_secs(60))?;
    let translated: Vec<String> =
        serde_json::from_slice(&output).map_err(|_| StatusCode::BAD_GATEWAY)?;
    if translated.len() != cards.len() {
        return Err(StatusCode::BAD_GATEWAY);
    }
    for (card, text) in cards.iter_mut().zip(translated) {
        card.text = text;
    }
    validate(cards, frames).map_err(|_| StatusCode::BAD_GATEWAY)
}

pub(crate) async fn read(State(app): State<App>, Path(slug): Path<String>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let (tracks, revision, frames) = saved(&app, &slug)?;
        Ok(Json(json!({
            "tracks": tracks, "revision":revision, "frames": frames,
            "translator": provider(app.options.caption_translator.as_deref()).is_some(),
            "fonts": app.fonts,
        })))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Save { revision: String },
    Translate,
    Srt,
    Render(Design),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    language: Language,
    cards: Vec<Card>,
    action: Action,
    preset: Option<Design>,
}

pub(crate) async fn edit(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(request): Json<Request>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let mut source = Source::read(&app, &slug)?;
        let Request {
            language,
            mut cards,
            action,
            preset,
        } = request;
        validate(&cards, source.frames).map_err(|_| INVALID)?;
        if cards.is_empty() && !matches!(action, Action::Save { .. }) {
            return Err(INVALID);
        }
        let check_preset = |cards: &[Card]| -> Web<()> {
            if let Some(design) = &preset {
                design
                    .check_portrait(&app.fonts, cards)
                    .map_err(|_| INVALID)?;
            }
            Ok(())
        };
        let result = match action {
            Action::Save { revision } => {
                check_preset(&cards)?;
                json!({"revision":Tracks::save(&source, language, cards, &revision)?})
            }
            Action::Srt => json!({"srt":subtitles(&cards)}),
            Action::Translate => {
                let _lock = app.styling.try_lock().map_err(|_| StatusCode::CONFLICT)?;
                translate(
                    app.options.caption_translator.as_deref(),
                    language,
                    &mut cards,
                    source.frames,
                )?;
                check_preset(&cards)?;
                json!({"cards":cards})
            }
            Action::Render(design) => {
                let _lock = app.styling.try_lock().map_err(|_| StatusCode::CONFLICT)?;
                source.check(&app, &design)?;
                design
                    .check_portrait(&app.fonts, &cards)
                    .map_err(|_| INVALID)?;
                source.cards = cards;
                json!({"id":source.publish(&app, &design).map_err(failed)?})
            }
        };
        Ok(Json(result))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
pub(crate) struct Cover {
    design: Design,
    landscape: bool,
}

pub(crate) async fn cover(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(cover): Json<Cover>,
) -> Web<Response> {
    tokio::task::spawn_blocking(move || {
        Source::read(&app, &slug)?;
        let image = cover
            .design
            .cover(&app.fonts, cover.landscape)
            .map_err(|_| INVALID)?;
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).map_err(failed)?;
        Ok(([(header::CONTENT_TYPE, "image/png")], png.into_inner()).into_response())
    })
    .await
    .map_err(failed)?
}
