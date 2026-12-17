use super::SAMPLES;
use crate::{
    edit::{Plan, Sound},
    render::{ffmpeg, input, run},
    revision::{digest, hash},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{
    Catalog,
    audio::{Reason, Report, Speech as Detection},
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Seek, SeekFrom},
    path::Path,
    process::Command,
};
use tempfile::NamedTempFile;

#[cfg(test)]
mod tests;

const MODEL: &str = "models/dpdfnet2_48khz_hr.onnx";
const SHA256: &str = "0b399f8a58dc4d70d8cd97541f5c39869406145193b957d00a03b66070944928";
const RUNNER: &str = include_str!("denoise.py");

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Auto,
    Off,
    Strength(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ready,
    Clean,
    MissingModel,
    InvalidModel,
    UnavailableRuntime,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub state: State,
    engine: String,
    events: Vec<u8>,
    voice: u8,
}

fn runner(cache: &Path) -> Command {
    let mut command =
        Command::new(env::var_os("CINEBASE_SPEECH_PYTHON").unwrap_or_else(|| "python3".into()));
    command
        .args(["-I", "-c", RUNNER])
        .arg(cache.join(MODEL))
        .arg(SHA256);
    command
}

fn state(cache: &Path) -> State {
    let path = cache.join(MODEL);
    if !path.exists() {
        State::MissingModel
    } else if hash(&path).as_deref().ok() != Some(SHA256) {
        State::InvalidModel
    } else if runner(cache).output().is_ok_and(|o| o.status.success()) {
        State::Ready
    } else {
        State::UnavailableRuntime
    }
}

fn automatic(event: &Sound, report: Option<&Report>) -> u8 {
    // The edit labels speech, even when the import heuristic is uncertain.
    let end = event.start_ms + i64::from((event.frames * SAMPLES).div_ceil(48));
    let mut clean = false;
    for window in report.into_iter().flat_map(|r| &r.windows) {
        if window.start_ms >= end || window.end_ms <= event.start_ms {
            continue;
        }
        let assessment = &window.assessment;
        if assessment
            .reasons
            .iter()
            .any(|r| matches!(r, Reason::Noise | Reason::Wind | Reason::Hum))
        {
            return 75;
        }
        clean |= assessment.speech == Detection::Likely && assessment.clarity == Some(1.);
    }
    if clean { 0 } else { 25 }
}

impl Profile {
    pub fn read(db: &Catalog, cache: &Path, plan: &Plan) -> Result<Option<Self>> {
        let Some(mode) = plan.sound.cleanup.filter(|m| *m != Mode::Off) else {
            return Ok(None);
        };
        if !plan.audio.iter().any(|a| a.speech) && plan.sound.voice.is_none() {
            return Ok(None);
        }
        let mut events = Vec::new();
        for event in &plan.audio {
            events.push(if !event.speech {
                0
            } else if let Mode::Strength(percent) = mode {
                percent
            } else {
                automatic(event, db.audio_quality(event.asset)?.as_ref())
            });
        }
        let voice = match (&plan.sound.voice, mode) {
            (None, _) => 0,
            (_, Mode::Strength(percent)) => percent,
            _ => 25,
        };
        let state = if voice == 0 && events.iter().all(|v| *v == 0) {
            State::Clean
        } else {
            state(cache)
        };
        let profile = Self {
            state,
            engine: digest(("dpdfnet2-hr-v1", SHA256, RUNNER))?,
            events,
            voice,
        };
        if !matches!(state, State::Clean | State::Ready) {
            eprintln!("Speech cleanup bypassed ({state:?}). Using original audio.");
        }
        Ok(Some(profile))
    }

    pub fn strength(&self, index: Option<usize>) -> u8 {
        if self.state == State::Ready {
            index.map_or(self.voice, |i| self.events[i])
        } else {
            0
        }
    }
}

/// Include source bytes even in Studio job IDs computed before choosing quotes.
pub fn identity(db: &Catalog, cache: &Path, assets: impl Iterator<Item = i64>) -> Result<String> {
    let mut sources = std::collections::BTreeMap::new();
    for asset in assets {
        if let std::collections::btree_map::Entry::Vacant(slot) = sources.entry(asset) {
            slot.insert((
                hash(&cache.join(format!("{asset}.mp4")))?,
                db.audio_quality(asset)?,
            ));
        }
    }
    digest((SHA256, RUNNER, state(cache), sources))
}

pub struct Speech<'a> {
    pub cache: &'a Path,
    pub profile: Option<&'a Profile>,
}

impl Speech<'_> {
    pub fn prepare(
        &self,
        event: Option<usize>,
        source: &Path,
        start_sample: u64,
        frames: u32,
    ) -> Result<Option<NamedTempFile>> {
        let strength = self.profile.map_or(0, |p| p.strength(event));
        if strength == 0 {
            return Ok(None);
        }
        let samples = frames * SAMPLES;
        let mut cmd = ffmpeg();
        input(&mut cmd, source, (start_sample / 48) as i64);
        let offset = (start_sample % 48) as u32;
        let filter = format!(
            "aresample=48000,atrim=start_sample={offset}:end_sample={},apad=whole_len={samples}",
            offset + samples
        );
        let mut dry = tempfile::tempfile()?;
        cmd.args([
            "-map", "0:a:0", "-af", &filter, "-ac", "1", "-f", "f32le", "pipe:1",
        ]);
        cmd.stdout(dry.try_clone()?);
        run(&mut cmd)?;
        ensure!(
            dry.metadata()?.len() == u64::from(samples) * 4,
            "incomplete speech input"
        );
        dry.seek(SeekFrom::Start(0))?;
        let wet = NamedTempFile::new()?;
        let result = runner(self.cache)
            .arg(strength.to_string())
            .stdin(dry)
            .stdout(wet.reopen()?)
            .output()
            .context("speech runtime unavailable, restore it or choose cleanup off")?;
        ensure!(
            result.status.success() && fs::metadata(wet.path())?.len() == u64::from(samples) * 4,
            "speech inference failed, restore the pinned model and runtime or choose cleanup off"
        );
        Ok(Some(wet))
    }
}
