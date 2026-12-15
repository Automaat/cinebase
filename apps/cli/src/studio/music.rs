use super::{App, Web, cut_file, direction, failed, ideas::Config};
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
    source: String,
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

pub(super) fn tracks(cache: &Path) -> Vec<String> {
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
    let ramps = plan
        .audio
        .iter()
        .filter(|s| s.speech)
        .map(|s| {
            let a = f64::from(s.at_frame) / f64::from(FPS);
            let b = f64::from(s.at_frame + s.frames) / f64::from(FPS);
            format!("clip(min((t+0.18-{a})/0.18,({b}+0.45-t)/0.45),0,1)")
        })
        .collect::<Vec<_>>();
    if ramps.is_empty() {
        return "1".into();
    }
    format!("1-0.72*min(1,{})", ramps.join("+"))
}

pub(super) fn bed(source: &Path, out: &Path, plan: &Plan, frames: u32) -> Result<()> {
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
    track: String,
}

pub(super) async fn score(State(app): State<App>, Json(data): Json<Request>) -> Web<Json<Value>> {
    let db_path = app.path.clone();
    let cache = direction::cache(&app)?.to_owned();
    let (id, plan, track, cfg, cues) = tokio::task::spawn_blocking(move || -> Web<_> {
        let file = cut_file(&cache, &data.source, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
        if data.source.starts_with("music-")
            || data.source.starts_with("graphics-")
            || !tracks(&cache).contains(&data.track)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let track = cache.join("music").join(&data.track);
        let stamp = track.metadata().map_err(failed)?;
        let plan: Plan =
            serde_json::from_slice(&fs::read(file).map_err(failed)?).map_err(failed)?;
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
        let hash = direction::digest(&(
            "music-v1",
            &data.source,
            &data.track,
            stamp.len(),
            stamp.modified().map_err(failed)?,
            &plan,
            &config,
            &cues,
        ))?;
        Ok((
            format!("music-{hash}"),
            plan,
            (data, track, stamp),
            cfg,
            cues,
        ))
    })
    .await
    .map_err(failed)??;
    let slug = id.clone();
    direction::schedule(app, id, move |cache| {
        let db = Catalog::read_view(&db_path)?;
        let (request, path, stamp) = track;
        let mut plan = plan;
        let total = plan.validate(&db)?;
        let grid = analyze(&path)?;
        let aligned = grid.as_ref().map_or(0, |g| align(&mut plan, g));
        ensure!(plan.validate(&db)? == total, "timing changed");
        let meta = Mix {
            source: request.source,
            track: request.track,
            bpm: grid.map(|g| g.bpm),
            aligned,
            ducked: plan.audio.iter().any(|a| a.speech),
        };
        let root = cache.join("edits");
        let stage = tempfile::tempdir_in(&root)?;
        let music = stage.path().join("bed.wav");
        bed(&path, &music, &plan, total)?;
        let current = path.symlink_metadata()?;
        ensure!(
            current.is_file()
                && current.len() == stamp.len()
                && current.modified()? == stamp.modified()?,
            "track changed during render"
        );
        let title = format!("♫ {}", plan.name);
        if title.len() <= 200 {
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
            music: Some(music),
            luts,
            finish: false,
            hd: false,
        }
        .render(&db)?;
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
