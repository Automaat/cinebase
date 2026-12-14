use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
pub struct Study {
    pub cache: PathBuf,
    pub output: PathBuf,
    #[arg(long)]
    collection: Option<String>,
}

const WIDTH: usize = 80;
const HEIGHT: usize = 48;
const PIXELS: usize = WIDTH * HEIGHT;
pub const STEP: i64 = 250;

#[derive(Serialize, Deserialize, Debug)]
pub struct Sample {
    pub light: f32,
    pub clipped: f32,
    pub detail: f32,
    pub motion: f32,
    pub hash: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Capture {
    pub path: String,
    pub collection: String,
    pub bytes: i64,
    pub duration: i64,
    pub samples: Vec<Sample>,
}

pub type Report = BTreeMap<i64, Capture>;

fn measure(frame: &[u8], previous: &[u8]) -> Sample {
    let mut total = 0;
    let mut extremes = 0;
    let mut edges = 0;
    let mut delta = 0;
    for (i, &v) in frame.iter().enumerate() {
        total += v as u32;
        extremes += u32::from(!(6..=249).contains(&v));
        if i % WIDTH != 0 {
            edges += v.abs_diff(frame[i - 1]) as u32;
        }
        if i >= WIDTH {
            edges += v.abs_diff(frame[i - WIDTH]) as u32;
        }
        delta += v.abs_diff(previous[i]) as u32;
    }
    let mut hash = 0;
    for y in 0..8 {
        for x in 0..8 {
            let i = (y * 6 + 3) * WIDTH + x * 9 + 4;
            hash = hash << 1 | u64::from(frame[i] > frame[i + 8]);
        }
    }
    let n = PIXELS as f32;
    Sample {
        light: total as f32 / (255. * n),
        clipped: extremes as f32 / n,
        detail: edges as f32 / (2. * n),
        motion: delta as f32 / n,
        hash,
    }
}

pub(crate) fn analyze(path: &Path) -> Result<Vec<Sample>> {
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-threads",
            "3",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:V:0",
            "-vf",
            "fps=4:round=up,scale=80:48:flags=area,format=gray",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;
    ensure!(
        output.status.success() && !output.stdout.is_empty() && output.stdout.len() % PIXELS == 0,
        "cannot sample {}",
        path.display()
    );
    let mut previous = &output.stdout[..PIXELS];
    Ok(output
        .stdout
        .as_chunks::<PIXELS>()
        .0
        .iter()
        .map(|f| {
            let sample = measure(f, previous);
            previous = f;
            sample
        })
        .collect())
}

pub fn study(db: &Catalog, o: Study) -> Result<serde_json::Value> {
    ensure!(!o.output.try_exists()?, "report already exists");
    let mut report = Report::new();
    let mut missing = Vec::new();
    let mut frames = 0;
    for item in db.studio_items()? {
        if item.kind != "video" || o.collection.as_ref().is_some_and(|c| *c != item.collection) {
            continue;
        }
        let input = o.cache.join(format!("{}.mp4", item.id));
        if !input.is_file() {
            missing.push(item.id);
            continue;
        }
        let samples = analyze(&input).with_context(|| format!("capture {}", item.id))?;
        frames += samples.len();
        report.insert(
            item.id,
            Capture {
                path: item.path,
                collection: item.collection,
                bytes: db.get(item.id)?.bytes,
                duration: item.duration,
                samples,
            },
        );
    }
    serde_json::to_writer(fs::File::create_new(o.output)?, &report)?;
    Ok(serde_json::json!({"videos":report.len(),"samples":frames,"missing":missing}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detect_clipping_motion_and_texture() {
        let black = vec![0; PIXELS];
        let flat = measure(&black, &black);
        assert_eq!(flat.clipped, 1.);
        assert_eq!(flat.motion, 0.);
        let bars: Vec<_> = (0..PIXELS)
            .map(|i| if i % 2 == 0 { 60 } else { 180 })
            .collect();
        let change = measure(&bars, &black);
        assert!(change.motion > 100. && change.detail > 50. && change.clipped == 0.);
    }
}
