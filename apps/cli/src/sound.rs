use crate::edit::FPS;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::SystemTime};

pub const SAMPLES: u32 = 48000 / FPS;
pub mod cleanup;
pub mod quality;
pub mod voice;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Finish {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<cleanup::Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_lock: Option<String>,
    wind: bool,
    denoise: bool,
    isolate: bool,
    pub target_lufs: Option<i8>,
    pub layers: Vec<Layer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<voice::Voice>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub file: String,
    #[serde(default)]
    pub ambient: bool,
    pub at_frame: u32,
    pub frames: u32,
    pub gain_db: f32,
}

fn wav(name: &str) -> bool {
    name.len() <= 120
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
        && name
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.trim().is_empty() && ext.eq_ignore_ascii_case("wav"))
}

pub fn library(cache: &Path) -> Vec<String> {
    let dir = cache.join("sounds");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut files = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (wav(&name) && entry.file_type().ok()?.is_file()).then_some(name)
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

impl Finish {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self, total: u32, playback: u32) -> Result<()> {
        if let Some(cleanup::Mode::Strength(percent)) = self.cleanup {
            ensure!(
                (1..=100).contains(&percent),
                "speech cleanup strength must be 1–100"
            );
        }
        if let Some(voice) = &self.voice {
            // Narration is recorded against the rendered cut, after retiming.
            voice.validate(playback)?;
        }
        ensure!(
            self.target_lufs.is_none_or(|v| (-24..=-12).contains(&v)),
            "invalid loudness target"
        );
        ensure!(self.layers.len() <= 16, "too many sound layers");
        for layer in &self.layers {
            ensure!(
                wav(&layer.file)
                    && (1..=total).contains(&layer.frames)
                    && layer.at_frame <= total - layer.frames
                    && (-80.0..=6.0).contains(&layer.gain_db),
                "invalid sound layer"
            );
        }
        Ok(())
    }

    pub fn stamps(&self, cache: &Path) -> Result<Vec<(u64, SystemTime)>> {
        let dir = cache.join("sounds");
        let mut stamps = self
            .layers
            .iter()
            .map(|layer| {
                ensure!(
                    wav(&layer.file) && dir.symlink_metadata()?.is_dir(),
                    "invalid sound library"
                );
                let meta = dir.join(&layer.file).symlink_metadata()?;
                ensure!(meta.is_file(), "not a regular sound file");
                Ok((meta.len(), meta.modified()?))
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(voice) = &self.voice {
            stamps.push(voice.stamp(cache)?);
        }
        Ok(stamps)
    }

    pub fn filters(&self, speech: bool) -> String {
        let mut chain = String::new();
        if self.wind {
            chain.push_str("highpass=f=150:p=2,");
        }
        if self.denoise {
            // Flush and remove afftdn's 25 ms analysis delay at 48 kHz.
            chain.push_str("aresample=48000,apad=pad_len=1200,afftdn=nr=16:nf=-32,atrim=start_sample=1200,asetpts=N/SR/TB,");
        }
        if speech {
            if self.isolate {
                chain.push_str("highpass=f=140,lowpass=f=4200,agate=threshold=0.018:range=0.08:attack=3:release=150,");
            }
            chain.push_str("highpass=f=90,loudnorm=I=-16:LRA=8:TP=-2,");
        }
        chain
    }
}
