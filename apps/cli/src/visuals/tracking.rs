use crate::{
    edit::{FPS, Plan},
    framing::smooth,
};
use cinebase_catalog::StudioItem;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Serialize, Deserialize)]
pub struct Track {
    source: String,
    positions: Vec<Option<f32>>,
}

pub type Tracks = BTreeMap<i64, Track>;

fn read(cache: &Path, item: &StudioItem) -> Option<Track> {
    let file = cache.join(format!("tracks/{}.json", item.id));
    if !file.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let track: Track = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    (track.source == super::signature(cache, item).ok()?).then_some(track)
}

pub fn load(cache: &Path, items: &[StudioItem]) -> Tracks {
    items
        .iter()
        .filter(|i| i.kind == "video")
        .filter_map(|i| Some((i.id, read(cache, i)?)))
        .collect()
}

impl Track {
    pub(crate) fn curve(&self, start: i64, frames: u32) -> Vec<f32> {
        // The middle of each 500 ms interval represents its whole sample.
        let first = (start / 500) as usize;
        let last = ((start + (i64::from(frames) * 1000 - 1) / i64::from(FPS)) / 500) as usize;
        let n = (last - first).min(32);
        if n == 0 {
            return vec![];
        }
        let row = (0..=n)
            .map(|i| {
                self.positions
                    .get(first + i * (last - first) / n)
                    .copied()
                    .flatten()
            })
            .collect::<Vec<_>>();
        let mut curve = smooth(&row).unwrap_or_default();
        for i in 1..curve.len() {
            let prev = curve[i - 1];
            let diff = curve[i] - prev;
            curve[i] = if diff.abs() < 0.015 {
                prev
            } else {
                prev + diff.clamp(-0.06, 0.06)
            };
        }
        curve
    }
}

pub fn apply(plan: &mut Plan, tracks: &Tracks, manual: Option<i64>) -> usize {
    let mut count = 0;
    for s in &mut plan.shots {
        if Some(s.asset) == manual || !s.pan.is_empty() || s.fit {
            continue;
        }
        if let Some(t) = tracks.get(&s.asset)
            && let Some((&x, rest)) = t.curve(s.start_ms, s.frames).split_first()
        {
            s.focus_x = x;
            s.pan = rest.to_vec();
            count += 1;
        }
    }
    count
}

#[cfg(feature = "vision")]
mod detector {
    use super::*;
    use anyhow::{Context, Result, ensure};
    use ort::{session::Session, value::Tensor};
    use std::{
        io::Read,
        process::{Command, Stdio},
    };

    const WIDTH: usize = 320;
    const HEIGHT: usize = 192;
    const SIZE: usize = WIDTH * HEIGHT * 3;

    fn focus(session: &mut Session, bgr: &[u8]) -> Result<Option<f32>> {
        let planes = (0..3)
            .flat_map(|i| bgr.iter().skip(i).step_by(3).map(|v| f32::from(*v)))
            .collect::<Vec<_>>();
        let input = Tensor::from_array(([1, 3, HEIGHT, WIDTH], planes))?;
        let results = session.run(ort::inputs![input])?;
        let mut best = None::<(f32, f32)>;
        for stride in [8, 16, 32] {
            let get = |key: &str| -> Result<&[f32]> {
                Ok(results
                    .get(format!("{key}_{stride}"))
                    .context("unexpected YuNet output")?
                    .try_extract_tensor::<f32>()?
                    .1)
            };
            let cls = get("cls")?;
            let obj = get("obj")?;
            let boxes = get("bbox")?;
            let cols = WIDTH / stride;
            ensure!(
                cls.len() == cols * (HEIGHT / stride)
                    && obj.len() == cls.len()
                    && boxes.len() == 4 * cls.len(),
                "unexpected YuNet shape"
            );
            for (i, b) in boxes.as_chunks::<4>().0.iter().enumerate() {
                let confidence = (cls[i].clamp(0., 1.) * obj[i].clamp(0., 1.)).sqrt();
                let width = b[2].exp() * stride as f32;
                let x = ((i % cols) as f32 + b[0]) * stride as f32 / WIDTH as f32;
                let score = width * confidence;
                if confidence >= 0.72
                    && (14.0..=320.0).contains(&width)
                    && (0.0..=1.0).contains(&x)
                    && best.is_none_or(|(q, _)| q < score)
                {
                    best = Some((score, x));
                }
            }
        }
        Ok(best.map(|(_, x)| x))
    }

    fn detect(session: &mut Session, path: &Path) -> Result<Vec<Option<f32>>> {
        let mut child = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-threads",
                "2",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(path)
            .args([
                "-vf",
                "fps=2:round=up,scale=320:192",
                "-pix_fmt",
                "bgr24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut stdout = child.stdout.take().unwrap();
        let mut buf = vec![0; SIZE];
        let mut positions = vec![];
        let result = (|| -> Result<()> {
            while stdout.read(&mut buf[..1])? > 0 {
                stdout.read_exact(&mut buf[1..])?;
                positions.push(focus(session, &buf)?);
            }
            Ok(())
        })();
        drop(stdout);
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(status.success() && !positions.is_empty(), "tracking failed");
        Ok(positions)
    }

    pub fn index(
        db: &cinebase_catalog::Catalog,
        o: crate::visuals::Options,
    ) -> Result<serde_json::Value> {
        let mut net = Session::builder(crate::vision::environment()?)?
            .with_intra_threads(2)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .commit_from_file(o.cache.join("agent/yunet.onnx"))?;
        let root = o.cache.join("tracks");
        fs::create_dir_all(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "invalid tracks folder");
        let mut indexed = 0;
        let mut detected = 0;
        for i in db.studio_items()? {
            if o.limit.is_some_and(|n| indexed >= n) {
                break;
            }
            if i.kind != "video"
                || o.collection.as_ref().is_some_and(|c| *c != i.collection)
                || !o.assets.is_empty() && !o.assets.contains(&i.id)
                || read(&o.cache, &i).is_some()
            {
                continue;
            }
            let Ok(source) = crate::visuals::signature(&o.cache, &i) else {
                continue;
            };
            let positions = detect(&mut net, &o.cache.join(format!("{}.mp4", i.id)))?;
            ensure!(
                source == crate::visuals::signature(&o.cache, &i)?,
                "proxy changed"
            );
            detected += usize::from(positions.iter().flatten().count() >= 2);
            let f = tempfile::NamedTempFile::new_in(&root)?;
            serde_json::to_writer(&f, &Track { source, positions })?;
            f.persist(root.join(format!("{}.json", i.id)))?;
            indexed += 1;
        }
        Ok(serde_json::json!({"indexed":indexed,"with_faces":detected}))
    }
}

#[cfg(feature = "vision")]
pub use detector::index;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_faces_do_not_move_crop() {
        let t = Track {
            source: String::new(),
            positions: vec![None, Some(0.7), None, None, Some(0.2), Some(0.2)],
        };
        assert!(t.curve(0, 60).is_empty());
        assert!(t.curve(2000, 12).is_empty());
        assert_eq!(t.curve(2000, 30), vec![0.2, 0.2]);
        assert!(t.curve(5000, 90).is_empty());
    }
    #[test]
    fn motion_is_bounded_even_across_a_cut() {
        let mut positions = vec![Some(0.2); 64];
        positions.extend(vec![Some(0.9); 64]);
        let t = Track {
            source: String::new(),
            positions,
        };
        let curve = t.curve(0, 64 * FPS);
        assert_eq!(curve.len(), 33);
        assert!(curve.windows(2).all(|p| (p[1] - p[0]).abs() < 0.061));
        assert!(curve.last() > curve.first());
    }
}
