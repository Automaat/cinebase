use crate::{
    edit::{FPS, Plan},
    render::ffmpeg,
    revision::{Revision, digest, hash, optional},
    timing::Schedule,
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::audio::{Reason, Report, Speech};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Serialize, Deserialize)]
pub struct Warning {
    pub start: u32,
    pub end: u32,
    pub reason: Reason,
}

#[derive(Serialize, Deserialize)]
pub struct Quality {
    pub integrated_lufs: Option<f32>,
    pub true_peak_dbtp: Option<f32>,
    target_lufs: i8,
    pub intentional_silence: bool,
    pub off_target: bool,
    pub peak_risk: bool,
    pub warnings: Vec<Warning>,
}

fn number(line: &str, key: &str) -> Option<f32> {
    line.split_once(key)?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn meter(log: &str) -> Result<(Option<f32>, Option<f32>)> {
    let summary = log
        .rsplit_once("Summary:")
        .context("missing EBU summary")?
        .1;
    let read = |key| {
        summary
            .lines()
            .find_map(|s| number(s, key))
            .context("missing EBU measurement")
    };
    let level = read("I:")?;
    let peak = read("Peak:")?;
    Ok((
        (level > -70.).then_some(level),
        peak.is_finite().then_some(peak),
    ))
}

fn effect_frames(path: &Path) -> Result<u32> {
    let output = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            "wav",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
            "-i",
        ])
        .arg(path)
        .output()?;
    ensure!(output.status.success(), "effect probe failed");
    let seconds = std::str::from_utf8(&output.stdout)?.trim().parse::<f64>()?;
    Ok((seconds * f64::from(FPS)).ceil() as u32)
}

pub fn inspect(movie: &Path, plan: &Plan, music: bool, cache: &Path) -> Result<Quality> {
    let schedule = Schedule::new(plan);
    let voice = plan.sound.voice.as_ref();
    let mut expected = Vec::new();
    if music {
        expected.push((0, schedule.frames, false));
    }
    for (event, range) in plan.audio.iter().zip(&schedule.audio) {
        expected.push((range.start, range.end, event.speech));
    }
    if let Some(v) = voice {
        expected.push((v.at_frame, v.at_frame + v.frames, true));
    }
    for (layer, range) in plan.sound.layers.iter().zip(&schedule.layers) {
        let length = range.end - range.start;
        let frames = if layer.ambient {
            length
        } else {
            length.min(effect_frames(&cache.join("sounds").join(&layer.file))?)
        };
        expected.push((range.start, range.start + frames, false));
    }
    for (shot, range) in plan.shots.iter().zip(&schedule.cuts) {
        if shot.reveal.as_ref().is_some_and(|r| r.shutter) {
            expected.push((range.start, range.end.min(range.start + 3), false));
        }
    }
    let report = Report::movie(movie)?;
    let mut quality = Quality {
        integrated_lufs: None,
        true_peak_dbtp: None,
        target_lufs: plan.sound.target_lufs.unwrap_or(-16),
        intentional_silence: expected.is_empty(),
        off_target: false,
        peak_risk: false,
        warnings: Vec::new(),
    };
    if report.summary.assessment.reasons.contains(&Reason::NoAudio) {
        if !expected.is_empty() {
            quality.warnings.push(Warning {
                start: 0,
                end: schedule.frames,
                reason: Reason::NoAudio,
            });
        }
        return Ok(quality);
    }
    let output = ffmpeg()
        .args([
            "-nostats",
            "-v",
            "info",
            "-protocol_whitelist",
            "file",
            "-f",
            "mov",
            "-i",
        ])
        .arg(movie)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "silencedetect=n=-55dB:d=0.4,ebur128=peak=true:framelog=verbose",
            "-f",
            "null",
            "-",
        ])
        .output()?;
    ensure!(output.status.success(), "mix measurement failed");
    let log = String::from_utf8_lossy(&output.stderr);
    (quality.integrated_lufs, quality.true_peak_dbtp) = meter(&log)?;
    quality.off_target = quality
        .integrated_lufs
        .is_some_and(|i| (i - f32::from(quality.target_lufs)).abs() > 3.);
    quality.peak_risk = quality.true_peak_dbtp.is_some_and(|p| p > -1.);
    quality.intentional_silence &= quality.true_peak_dbtp.is_none_or(|p| p <= -55.);
    let mut silence = None;
    for line in log.lines().filter(|l| l.contains("silencedetect")) {
        let frame = |s: f32| (s * FPS as f32).round() as u32;
        if let Some(from) = number(line, "silence_start:") {
            silence = Some(frame(from));
        }
        if let Some(to) = number(line, "silence_end:")
            && let Some(from) = silence.take()
        {
            for &(a, b, _) in &expected {
                let (start, end) = (a.max(from), b.min(frame(to)));
                if end.saturating_sub(start) >= (b - a).min(12) {
                    quality.warnings.push(Warning {
                        start,
                        end,
                        reason: Reason::Silence,
                    });
                }
            }
        }
    }
    if quality.true_peak_dbtp.is_none_or(|p| p <= -55.)
        && !expected.is_empty()
        && quality.warnings.is_empty()
    {
        quality.warnings.push(Warning {
            start: 0,
            end: schedule.frames,
            reason: Reason::Silence,
        });
    }
    for w in report.windows {
        let frame = |ms: i64| ((ms * i64::from(FPS) + 500) / 1000) as u32;
        let start = frame(w.start_ms);
        let end = schedule.frames.min(frame(w.end_ms));
        if start >= end {
            continue;
        }
        let assessment = w.assessment;
        if assessment.reasons.contains(&Reason::Clipping) {
            quality.warnings.push(Warning {
                start,
                end,
                reason: Reason::Clipping,
            });
        }
        for &(a, b, dialogue) in &expected {
            if !dialogue || a >= end || b <= start {
                continue;
            }
            let mut add = |reason| {
                quality.warnings.push(Warning {
                    start: start.max(a),
                    end: end.min(b),
                    reason,
                })
            };
            for &reason in &assessment.reasons {
                if matches!(reason, Reason::Wind | Reason::Noise | Reason::Hum) {
                    add(reason);
                }
            }
            // A sliver of dialogue cannot explain the whole analysis window.
            let overlap = end.min(b) - start.max(a);
            if overlap * 2 >= end - start
                && (assessment.speech != Speech::Likely || assessment.uncertain)
            {
                add(Reason::Ambiguous);
            }
        }
    }
    quality
        .warnings
        .sort_by_key(|w| (w.start, w.end, w.reason as u8));
    quality
        .warnings
        .dedup_by_key(|w| (w.start, w.end, w.reason));
    Ok(quality)
}

#[derive(Serialize, Deserialize)]
struct Saved {
    revision: String,
    audio: String,
    pair: Option<[String; 2]>,
    quality: Quality,
}

// Opening and route overlays remux the movie without changing its audio packets.
fn audio_hash(movie: &Path) -> Result<String> {
    ensure!(
        movie.symlink_metadata()?.is_file(),
        "expected regular movie"
    );
    let out = ffmpeg()
        .args(["-protocol_whitelist", "file", "-f", "mov", "-i"])
        .arg(movie)
        .args([
            "-map", "0:a:0", "-c", "copy", "-f", "hash", "-hash", "sha256", "-",
        ])
        .output()?;
    ensure!(out.status.success(), "missing mix");
    Ok(String::from_utf8(out.stdout)?)
}

fn pair(dir: &Path) -> Result<[String; 2]> {
    Ok([hash(&dir.join("bypass.wav"))?, hash(&dir.join("mix.wav"))?])
}

/// Two consecutive stereo buffers with identical sample boundaries. Only attenuate.
pub fn excerpt(dir: &Path, start: u32, frames: u32) -> Result<Vec<u8>> {
    let samples = frames * super::SAMPLES;
    let mut pcm = Vec::new();
    let mut levels = Vec::new();
    for name in ["bypass.wav", "mix.wav"] {
        let path = dir.join(name);
        ensure!(path.symlink_metadata()?.is_file(), "invalid comparison");
        let output = ffmpeg()
            .args([
                "-nostats",
                "-v",
                "info",
                "-protocol_whitelist",
                "file",
                "-f",
                "wav",
                "-ss",
                &format!("{:.9}", f64::from(start) / f64::from(FPS)),
                "-i",
            ])
            .arg(path)
            .args([
                "-af",
                &format!("atrim=end_sample={samples},ebur128=peak=true:framelog=verbose"),
                "-ar",
                "48000",
                "-ac",
                "2",
                "-f",
                "s16le",
                "-",
            ])
            .output()?;
        ensure!(
            output.status.success() && output.stdout.len() == samples as usize * 4,
            "incomplete comparison"
        );
        levels.push(meter(&String::from_utf8_lossy(&output.stderr))?.0);
        pcm.extend(output.stdout);
    }
    let (a, b) = pcm.split_at_mut(samples as usize * 4);
    let rms = |data: &[u8]| {
        let power = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| f64::from(i16::from_le_bytes(*x)).powi(2))
            .sum::<f64>();
        (10. * power.log10()) as f32
    };
    let delta = match levels[..] {
        [Some(x), Some(y)] => x - y,
        _ => rms(a) - rms(b),
    };
    if delta.is_finite() {
        let gain = 10_f32.powf(-delta.abs() / 20.);
        let louder = if delta > 0. { a } else { b };
        for sample in louder.as_chunks_mut::<2>().0 {
            *sample =
                ((f32::from(i16::from_le_bytes(*sample)) * gain).round() as i16).to_le_bytes();
        }
    }
    Ok(pcm)
}

pub fn save(
    dir: &Path,
    plan: &Plan,
    revision: &Revision,
    comparison: bool,
    cache: &Path,
) -> Result<Quality> {
    let movie = dir.join("vertical.mp4");
    let saved = Saved {
        revision: digest((plan, revision))?,
        audio: audio_hash(&movie)?,
        pair: comparison.then(|| pair(dir)).transpose()?,
        quality: inspect(&movie, plan, revision.inputs.music.is_some(), cache)?,
    };
    fs::write(
        dir.join("mix-quality.json"),
        serde_json::to_vec_pretty(&saved)?,
    )?;
    Ok(saved.quality)
}

pub fn read(dir: &Path, plan: &Plan, revision: &Revision) -> Result<Option<(Quality, bool)>> {
    let Some(saved) = optional::<Saved>(&dir.join("mix-quality.json"))? else {
        return Ok(None);
    };
    ensure!(
        saved.revision == digest((plan, revision))?
            && saved.audio == audio_hash(&dir.join("vertical.mp4"))?,
        "stale report"
    );
    let comparison = saved
        .pair
        .is_some_and(|files| pair(dir).ok() == Some(files));
    Ok(Some((saved.quality, comparison)))
}
