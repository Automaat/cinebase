use super::{App, Web, cut_file, direction, failed, ideas::Config, routes::Route};
use crate::{
    captions::Captions,
    edit::{FPS, Plan},
    render::{Render, ffmpeg, run},
};
use anyhow::{Result, ensure};
use axum::{Json, extract::State, http::StatusCode};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Serialize, Deserialize)]
pub(super) struct Mix {
    pub(super) source: String,
    track: String,
    bpm: Option<f64>,
    aligned: usize,
    ducked: bool,
}

pub(super) fn info(dir: &Path) -> Option<Mix> {
    let file = dir.join("music.json");
    if !file.symlink_metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

pub(crate) fn tracks(cache: &Path) -> Vec<String> {
    let dir = cache.join("music");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut names = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (stem, ext) = name.rsplit_once('.')?;
            (!stem.trim().is_empty()
                && name.len() <= 120
                && !name.chars().any(char::is_control)
                && matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "wav" | "mp3" | "flac" | "m4a"
                )
                && entry.file_type().ok()?.is_file())
            .then_some(name)
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

pub(super) async fn list(State(app): State<App>) -> Web<Json<Vec<String>>> {
    Ok(Json(tracks(direction::cache(&app)?)))
}

pub(super) struct Grid {
    bpm: f64,
    phase: f64,
}

// Fold positive energy changes across candidate periods. A steady pulse
// concentrates onset energy at one phase even when the first beat is late.
fn tempo(onsets: &[f64]) -> Option<Grid> {
    let energy = onsets.iter().sum::<f64>();
    if onsets.len() < 500
        || energy < 0.01
        || onsets
            .chunks(100)
            .filter(|s| s.iter().sum::<f64>() > energy * 0.004)
            .count()
            < 4
    {
        return None;
    }
    let mut best = None;
    let mut score = 0.0;
    for tenth in 700..=1800 {
        let bpm = tenth as f64 / 10.;
        let mut bins = [0.; 40];
        for (i, &v) in onsets.iter().enumerate().filter(|(_, v)| **v > 0.) {
            let bucket = (i as f64 * bpm / 150.).round() as usize % 40;
            bins[bucket] += v;
        }
        for i in 0..40 {
            let peak = bins[i] + 0.7 * (bins[(i + 39) % 40] + bins[(i + 1) % 40]);
            let support = peak + 0.32 * bins[(i + 20) % 40];
            if peak / energy > 0.16 && support > score {
                score = support;
                best = Some(Grid {
                    bpm,
                    phase: i as f64 / 40.,
                });
            }
        }
    }
    best
}

pub(super) fn analyze(path: &Path) -> Result<Option<Grid>> {
    let out = ffmpeg()
        .args(["-protocol_whitelist", "file", "-i"])
        .arg(path)
        .args([
            "-vn", "-t", "90", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1",
        ])
        .output()?;
    ensure!(
        out.status.success() && out.stdout.len() >= 16000,
        "bad music track"
    );
    let mut previous = 0.;
    let onsets = out
        .stdout
        .as_chunks::<160>()
        .0
        .iter()
        .map(|block| {
            let energy = (block
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| (f64::from(i16::from_le_bytes(*b)) / 32768.).powi(2))
                .sum::<f64>()
                / 80.)
                .sqrt();
            let delta = (energy - previous).max(0.);
            previous = energy;
            delta
        })
        .collect::<Vec<_>>();
    Ok(tempo(&onsets))
}

pub(super) fn align(plan: &mut Plan, g: &Grid) -> usize {
    if plan.shots.iter().any(|s| !s.speed.is_empty()) {
        return 0;
    }
    let period = 60. * f64::from(FPS) / g.bpm;
    let mut aligned = 0;
    let mut at = 0;
    for i in 1..plan.shots.len() {
        let (before, after) = plan.shots.split_at_mut(i);
        let a = &mut before[i - 1];
        let b = &mut after[0];
        at += a.frames;
        // Only shorten a cutaway back to the preceding beat. Pull the
        // synchronised picture earlier without touching its out point.
        let Some(voice) = plan.audio.iter().find(|s| {
            s.speech && s.asset == b.asset && s.at_frame < at && at < s.at_frame + s.frames
        }) else {
            continue;
        };
        let sync = voice.start_ms + ms(at - voice.at_frame);
        if a.asset == voice.asset
            || b.start_ms.abs_diff(sync) > 1
            || !a.title.is_empty()
            || !b.title.is_empty()
            || !a.subtitle.is_empty()
            || !b.subtitle.is_empty()
        {
            continue;
        }
        let beat = ((f64::from(at) / period - g.phase).floor() + g.phase) * period;
        let delta = at.saturating_sub(beat.round() as u32);
        if delta == 0 || delta > 12 || delta + FPS > a.frames || delta > at - voice.at_frame {
            continue;
        }
        let start = voice.start_ms + ms(at - delta - voice.at_frame);
        if (b.start_ms - start) * i64::from(FPS) < i64::from(delta) * 1000 - 20 {
            continue;
        }
        a.frames -= delta;
        b.frames += delta;
        b.start_ms = start;
        at -= delta;
        aligned += 1;
    }
    aligned
}
fn ms(frames: u32) -> i64 {
    (i64::from(frames) * 1000 + i64::from(FPS) / 2) / i64::from(FPS)
}

fn envelope(plan: &Plan) -> String {
    let timing = crate::timing::Timing::new(plan);
    let ramps = plan
        .audio
        .iter()
        .filter(|s| s.speech)
        .map(|s| {
            (
                timing.frame(s.at_frame),
                timing.frame(s.at_frame + s.frames),
            )
        })
        .chain(
            plan.sound
                .voice
                .iter()
                .map(|v| (v.at_frame, v.at_frame + v.frames)),
        )
        .map(|(start, end)| {
            let a = f64::from(start) / f64::from(FPS);
            let b = f64::from(end) / f64::from(FPS);
            format!("clip(min((t+0.18-{a})/0.18,({b}+0.45-t)/0.45),0,1)")
        })
        .collect::<Vec<_>>();
    if ramps.is_empty() {
        return "1".into();
    }
    format!("1-0.72*min(1,{})", ramps.join("+"))
}

pub(crate) fn bed(source: &Path, out: &Path, plan: &Plan, frames: u32) -> Result<()> {
    crate::render::require_audio(source, false)?;
    let seconds = f64::from(frames) / f64::from(FPS);
    let mut cmd = ffmpeg();
    let filter = format!(
        "atrim=duration={seconds},asetpts=PTS-STARTPTS,\
        loudnorm=I=-23:TP=-3:LRA=9,aresample=48000,asetnsamples=n=480,\
        volume='{}':eval=frame,afade=t=in:d=0.08",
        envelope(plan)
    );
    cmd.args(["-protocol_whitelist", "file", "-stream_loop", "-1", "-i"])
        .arg(source)
        .args([
            "-vn",
            "-af",
            &filter,
            "-ar",
            "48000",
            "-ac",
            "2",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(out);
    run(&mut cmd)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    source: String,
    #[serde(default)]
    track: String,
    sound: Option<crate::sound::Finish>,
    handles: Option<super::sound::Handles>,
}

fn route_layer(plan: &Path) -> Result<Option<Route>> {
    let path = plan.with_file_name("route.json");
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.len() <= 128 * 1024,
                "invalid route file"
            );
            Route::from_bundle(&fs::read(path)?).map(Some)
        }
    }
}

pub(super) async fn score(State(app): State<App>, Json(data): Json<Request>) -> Web<Json<Value>> {
    let db_path = app.path.clone();
    let render_db = db_path.clone();
    let cache = direction::cache(&app)?.to_owned();
    let (id, plan, track, cfg, cues, stamps, align_picture, route) =
        tokio::task::spawn_blocking(move || -> Web<_> {
            let file = cut_file(&cache, &data.source, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
            if crate::remotion::present(file.parent().ok_or(StatusCode::NOT_FOUND)?)
                .map_err(failed)?
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            let align_picture = data.sound.is_none() && data.handles.is_none();
            let prior = info(file.parent().ok_or(StatusCode::NOT_FOUND)?);
            if (data.source.starts_with("music-") && (prior.is_none() || data.sound.is_none()))
                || data.source.starts_with("graphics-")
                || (align_picture && data.track.is_empty())
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            let mut name = data.track;
            if name.is_empty()
                && let Some(mix) = &prior
            {
                name.clone_from(&mix.track);
            }
            let original = prior.map_or_else(|| data.source.clone(), |mix| mix.source);
            if name.is_empty()
                && let Some(file) = cut_file(&cache, &data.source, "vlog.json")
            {
                let vlog: Value =
                    serde_json::from_slice(&fs::read(file).map_err(failed)?).map_err(failed)?;
                name = vlog["track"].as_str().unwrap_or_default().to_owned();
            }
            let track = if name.is_empty() {
                None
            } else {
                if !tracks(&cache).contains(&name) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let path = cache.join("music").join(&name);
                let stamp = path.symlink_metadata().map_err(failed)?;
                Some((path, stamp.len(), stamp.modified().map_err(failed)?))
            };
            let route = route_layer(&file).map_err(|_| StatusCode::CONFLICT)?;
            let mut plan: Plan =
                serde_json::from_slice(&fs::read(file).map_err(failed)?).map_err(failed)?;
            let db = Catalog::read_view(&db_path).map_err(failed)?;
            plan.validate(&db).map_err(failed)?;
            let total = plan.shots.iter().map(|s| s.frames).sum();
            if let Some(handles) = data.handles {
                handles
                    .extend(&mut plan, total)
                    .map_err(|_| StatusCode::BAD_REQUEST)?;
            }
            if let Some(sound) = data.sound {
                let added_voice = plan.sound.voice.is_none() && sound.voice.is_some();
                plan.sound = sound;
                plan.sound.cleanup_lock = None;
                if added_voice {
                    plan.default_speech_cleanup();
                }
            }
            if plan
                .sound
                .voice
                .as_ref()
                .is_some_and(|v| v.source != original)
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            plan.validate(&db).map_err(|_| StatusCode::BAD_REQUEST)?;
            let stamps = plan
                .sound
                .stamps(&cache)
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            let config = fs::read(cache.join("director.json")).map_err(failed)?;
            let cfg: Config = serde_json::from_slice(&config).map_err(failed)?;
            let cues = if let Some(srt) = cut_file(&cache, &data.source, "speech.srt") {
                let path = srt.with_file_name("cues.json");
                if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    return Err(StatusCode::CONFLICT);
                }
                Some(fs::read(path).map_err(failed)?)
            } else {
                None
            };
            let mut hash = if align_picture
                && plan.sound.is_empty()
                && let Some((_, len, time)) = &track
            {
                direction::digest(&(
                    "music-v1",
                    &data.source,
                    &name,
                    len,
                    time,
                    &plan,
                    &config,
                    &cues,
                ))?
            } else {
                direction::digest(&(
                    "music-v2",
                    &data.source,
                    &name,
                    track.as_ref().map(|(_, len, time)| (len, time)),
                    &stamps,
                    align_picture,
                    &plan,
                    &config,
                    &cues,
                ))?
            };
            if !matches!(
                plan.sound.cleanup,
                None | Some(crate::sound::cleanup::Mode::Off)
            ) {
                let speech = crate::sound::cleanup::identity(
                    &db,
                    &cache,
                    plan.audio.iter().filter(|a| a.speech).map(|a| a.asset),
                )
                .map_err(failed)?;
                hash = direction::digest(&(hash, speech))?;
            }
            if let Some(layer) = &route {
                hash = direction::digest(&("route-v1", hash, layer))?;
            }
            Ok((
                format!("music-{hash}"),
                plan,
                (original, name, track),
                cfg,
                cues,
                stamps,
                align_picture,
                route,
            ))
        })
        .await
        .map_err(failed)??;
    let slug = id.clone();
    let worker = app.clone();
    direction::schedule(app, id, move |cache| {
        let db = Catalog::read_view(&render_db)?;
        let (source, name, track) = track;
        let mut plan = plan;
        let total = plan.validate(&db)?;
        let grid = track
            .as_ref()
            .filter(|_| align_picture)
            .map(|(path, ..)| analyze(path))
            .transpose()?
            .flatten();
        let aligned = grid.as_ref().map_or(0, |g| align(&mut plan, g));
        ensure!(plan.validate(&db)? == total, "timing changed");
        let meta = Mix {
            source,
            track: name,
            bpm: grid.map(|g| g.bpm),
            aligned,
            ducked: track.is_some()
                && (plan.sound.voice.is_some() || plan.audio.iter().any(|a| a.speech)),
        };
        let root = cache.join("edits");
        let stage = tempfile::tempdir_in(&root)?;
        if plan.shots.iter().any(|shot| shot.jpeg_digest.is_some()) {
            super::photos::stage_stills(&worker, &db.studio_items()?, &plan, stage.path())
                .map_err(|status| {
                    anyhow::anyhow!("could not prepare Lightroom export: {status}")
                })?;
        }
        let music = if let Some((path, len, modified)) = track {
            let music = stage.path().join("bed.wav");
            bed(&path, &music, &plan, total)?;
            let current = path.symlink_metadata()?;
            ensure!(
                current.is_file() && current.len() == len && current.modified()? == modified,
                "track changed during render"
            );
            Some(music)
        } else {
            None
        };
        let title = format!("♫ {}", plan.name);
        if title.len() <= 200 && !plan.name.starts_with("♫ ") {
            plan.name = title
        }
        let file = stage.path().join("plan.json");
        fs::write(&file, serde_json::to_vec(&plan)?)?;
        let output = stage.path().join("mix");
        let luts = plan.shots.iter().find_map(|s| match &s.look {
            crate::edit::Look::Lut { name, .. } => cfg
                .luts
                .values()
                .find(|p| p.file_stem().is_some_and(|x| x == name.as_str()))
                .and_then(|p| p.parent())
                .map(Path::to_owned),
            _ => None,
        });
        Render {
            plan: file,
            cache: cache.to_owned(),
            output: output.clone(),
            masters: None,
            font: Some(cfg.caption_font.clone()),
            face: cfg.caption_face,
            music,
            luts,
            finish: false,
            hd: false,
        }
        .render_with_stills(&db, stage.path())?;
        if let Some(layer) = route {
            layer.composite(&output, total)?;
        }
        ensure!(plan.sound.stamps(cache)? == stamps, "sound library changed");
        if let Some(bytes) = cues {
            let file = stage.path().join("cues.json");
            fs::write(&file, bytes)?;
            Captions {
                folder: output.clone(),
                font: Some(cfg.caption_font),
                face: cfg.caption_face,
                cues: Some(file),
            }
            .run(&db)?;
        }
        fs::write(output.join("music.json"), serde_json::to_vec(&meta)?)?;
        ensure!(!root.join(&slug).try_exists()?, "existing edit");
        fs::rename(output, root.join(slug))?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan() -> Plan {
        serde_json::from_value(serde_json::json!({"version":1,"name":"Sunset","shots":[
            {"asset":1,"start_ms":400,"frames":96},{"asset":2,"start_ms":3700,"frames":84}
        ],"audio":[{"asset":2,"start_ms":500,"at_frame":0,"frames":180,"speech":true}]}))
        .unwrap()
    }
    #[test]
    fn detect_phase_and_tempo_but_ignore_silence_and_single_hit() {
        let mut onset = vec![0.; 2000];
        assert!(tempo(&onset).is_none());
        onset[10] = 1.;
        assert!(tempo(&onset).is_none());
        for v in onset.iter_mut().skip(10).step_by(50) {
            *v = 1.;
        }
        let grid = tempo(&onset).unwrap();
        assert_eq!(grid.bpm, 120.);
        assert!((grid.phase - 0.2).abs() < 0.03);
    }
    #[test]
    fn keep_voice_in_sync_and_leave_audio_untouched() {
        let mut p = plan();
        let audio = serde_json::to_string(&p.audio).unwrap();
        assert_eq!(
            align(
                &mut p,
                &Grid {
                    bpm: 120.,
                    phase: 0.
                }
            ),
            1
        );
        assert_eq!(p.shots[0].frames, 90);
        assert_eq!(p.shots[1].frames, 90);
        assert_eq!(p.shots[1].start_ms, 3500);
        assert_eq!(serde_json::to_string(&p.audio).unwrap(), audio);
        assert!(envelope(&p).contains("clip"));
        p.audio[0].speech = false;
        assert_eq!(envelope(&p), "1");
    }
    #[test]
    fn duck_over_retimed_speech_and_output_aligned_narration() {
        let mut p = plan();
        p.shots[0].speed = vec![crate::timing::Span {
            source: 96,
            output: 48,
        }];
        p.audio[0].at_frame = 30;
        p.audio[0].frames = 90;
        p.sound.voice = Some(crate::sound::voice::Voice {
            source: "demo".into(),
            take: format!("0-{}", "a".repeat(64)),
            start_frame: 0,
            at_frame: 90,
            frames: 30,
            gain_db: 0.,
        });
        assert_eq!(
            align(
                &mut p,
                &Grid {
                    bpm: 120.,
                    phase: 0.
                }
            ),
            0
        );
        assert_eq!(
            envelope(&p),
            "1-0.72*min(1,clip(min((t+0.18-0.5)/0.18,(2.4+0.45-t)/0.45),0,1)+clip(min((t+0.18-3)/0.18,(4+0.45-t)/0.45),0,1))"
        );
    }

    #[test]
    fn duck_over_extended_speech_and_keep_legacy_requests() {
        let legacy: Request =
            serde_json::from_value(serde_json::json!({"source":"demo","track":"bed.wav"})).unwrap();
        assert!(legacy.sound.is_none() && legacy.handles.is_none());
        let request: Request = serde_json::from_value(serde_json::json!({
            "source":"demo","track":"bed.wav","sound":{"isolate":true},
            "handles":{"event":0,"lead":15,"tail":30}
        }))
        .unwrap();
        let mut plan = plan();
        plan.audio[0].at_frame = 30;
        plan.audio[0].frames = 60;
        request.handles.unwrap().extend(&mut plan, 180).unwrap();
        assert_eq!(
            envelope(&plan),
            "1-0.72*min(1,clip(min((t+0.18-0.5)/0.18,(4+0.45-t)/0.45),0,1))"
        );
    }

    #[test]
    fn skip_unsafe_edits() {
        for n in 0..4 {
            let mut p = plan();
            match n {
                0 => p.shots[0].title = "Chapter".to_string(),
                1 => p.audio[0].speech = false,
                2 => p.shots[1].start_ms += 300,
                _ => p.shots[0].asset = 2,
            }
            assert_eq!(
                align(
                    &mut p,
                    &Grid {
                        bpm: 120.,
                        phase: 0.
                    }
                ),
                0
            );
        }
    }
    #[test]
    fn list_only_regular_music_files() {
        let tmp = tempfile::tempdir().unwrap();
        let music = tmp.path().join("music");
        fs::create_dir(&music).unwrap();
        fs::write(music.join("Glacier.WAV"), []).unwrap();
        fs::write(music.join("secret.txt"), []).unwrap();
        fs::create_dir(music.join("fake.mp3")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(music.join("secret.txt"), music.join("link.wav")).unwrap();
        assert_eq!(tracks(tmp.path()), ["Glacier.WAV"]);
    }
}
