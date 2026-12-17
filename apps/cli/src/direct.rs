use crate::{
    edit::{FPS, Look, Plan, Shot, Sound},
    study::{Report, STEP, Sample},
    vision::{Encoder, MODEL},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, Query, Ranking};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
};

#[derive(clap::Args)]
pub struct Direct {
    pub brief: PathBuf,
    pub report: PathBuf,
    pub output: PathBuf,
    #[arg(long)]
    model: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brief {
    version: u32,
    name: String,
    #[serde(default)]
    looks: BTreeMap<String, Look>,
    chapters: Vec<Chapter>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chapter {
    voice: Option<Voice>,
    shots: Vec<Beat>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Voice {
    asset: i64,
    start_ms: i64,
    frames: u32,
    #[serde(default)]
    gain_db: f32,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Beat {
    frames: u32,
    sync: bool,
    assets: Vec<i64>,
    query: String,
    collection: Option<String>,
    focus_x: Option<f32>,
    title: String,
    subtitle: String,
}

#[derive(Default)]
struct History {
    used: HashSet<i64>,
    hashes: Vec<u64>,
}

struct Choice {
    asset: i64,
    start: i64,
    score: f32,
    hash: Option<u64>,
    exposure: f32,
}

fn assess(samples: &[Sample], history: &History) -> Option<(f32, u64, f32)> {
    let n = samples.len() as f32;
    let mid = samples.get(samples.len() / 2)?;
    let clipped = samples.iter().map(|s| s.clipped).sum::<f32>() / n;
    let motion = samples.iter().skip(1).map(|s| s.motion).sum::<f32>() / (n - 1.).max(1.);
    let detail = samples.iter().map(|s| s.detail).sum::<f32>() / n;
    let light = samples.iter().map(|s| s.light).sum::<f32>() / n;
    if clipped > 0.35 || motion > 45. || detail < 0.25 || !(0.055..0.94).contains(&light) {
        return None;
    }
    let repeat = history
        .hashes
        .iter()
        .any(|h| (h ^ mid.hash).count_ones() <= 5);
    let quality =
        0.4 * (detail / 9.).min(1.) - 0.3 * motion / 45. - clipped - (light - 0.48).abs() * 0.3;
    Some((
        quality - if repeat { 1.0 } else { 0. },
        mid.hash,
        compensation(light),
    ))
}

fn compensation(light: f32) -> f32 {
    ((0.39 - light).max(0.) * 1.6 - (light - 0.60).max(0.) * 1.2).clamp(-0.2, 0.28)
}

fn window(samples: &[Sample], start: i64, ms: i64) -> &[Sample] {
    let a = (start / STEP) as usize;
    let b = ((start + ms + STEP - 1) / STEP) as usize;
    &samples[a.min(samples.len())..b.min(samples.len())]
}

pub(crate) fn insert_quality(samples: &[Sample], start: i64) -> Option<f32> {
    let span = window(samples, start, 3000);
    // A cut or a covered lens can disappear in a whole-shot average.
    if span.len() < 12
        || span
            .iter()
            .any(|s| s.detail < 0.9 || s.motion > 45. || s.clipped > 0.5)
    {
        return None;
    }
    assess(span, &History::default()).map(|(score, _, _)| score)
}

struct Director<'a> {
    db: &'a Catalog,
    report: Report,
    history: History,
    encoder: Encoder,
}

impl Director<'_> {
    fn pick(&mut self, beat: &Beat, ms: i64) -> Result<Choice> {
        let mut options = Vec::new();
        if beat.query.is_empty() {
            for &id in &beat.assets {
                options.push((id, None, 0.));
            }
        } else {
            let v = self.encoder.text(&beat.query)?;
            let hits = self.db.moments(&Query {
                text: &beat.query,
                collection: beat.collection.as_deref(),
                embedding: v.as_deref().map(|v| (MODEL, v)),
                ranking: Ranking::Exact,
                limit: 50,
                offset: 0,
            })?;
            for h in hits {
                if beat.assets.is_empty() || beat.assets.contains(&h.asset_id) {
                    options.push((h.asset_id, Some((h.start_ms, h.end_ms)), h.score));
                }
            }
        }
        let mut best = None::<Choice>;
        for (asset, span, score) in options {
            if self.history.used.contains(&asset) {
                continue;
            }
            let item = self.db.get(asset)?;
            if beat
                .collection
                .as_ref()
                .is_some_and(|c| *c != item.collection)
            {
                continue;
            }
            if item.kind == "photo" {
                if self.db.studio_image(asset)?.is_some()
                    && best.as_ref().is_none_or(|b| score + 0.15 > b.score)
                {
                    best = Some(Choice {
                        asset,
                        start: 0,
                        score: score + 0.15,
                        hash: None,
                        exposure: 0.,
                    });
                }
                continue;
            }
            let Some(cap) = self.report.get(&asset) else {
                continue;
            };
            ensure!(
                item.path == cap.path
                    && item.bytes == cap.bytes
                    && item.collection == cap.collection
                    && self.db.indexed_duration(asset)? == cap.duration,
                "stale study for {asset}"
            );
            for start in (0..=cap.duration - ms).step_by(STEP as usize) {
                if span.is_some_and(|(a, b)| start + ms / 2 >= b || start + ms / 2 < a) {
                    continue;
                }
                let Some((q, hash, exposure)) =
                    assess(window(&cap.samples, start, ms), &self.history)
                else {
                    continue;
                };
                let value = score + 0.25 * q;
                if best.as_ref().is_none_or(|b| value > b.score) {
                    best = Some(Choice {
                        asset,
                        start,
                        score: value,
                        hash: Some(hash),
                        exposure,
                    });
                }
            }
        }
        best.context("no distinct usable shot, widen the selection or shorten the beat")
    }

    fn assemble(&mut self, b: Brief) -> Result<Plan> {
        ensure!(b.version == 1, "unsupported brief");
        let mut plan = Plan {
            version: 1,
            name: b.name,
            shots: Vec::new(),
            audio: Vec::new(),
            sound: Default::default(),
        };
        self.history.used.extend(
            b.chapters
                .iter()
                .filter_map(|c| c.voice.as_ref().map(|v| v.asset)),
        );
        let mut at = 0;
        for (i, c) in b.chapters.into_iter().enumerate() {
            let base = at;
            ensure!(!c.shots.is_empty(), "empty chapter {}", i + 1);
            if let Some(v) = &c.voice {
                ensure!(
                    v.start_ms >= 0 && v.start_ms < self.db.indexed_duration(v.asset)?,
                    "invalid voice start"
                );
            }
            for (j, beat) in c.shots.into_iter().enumerate() {
                ensure!(
                    (1..=18000).contains(&beat.frames)
                        && at + beat.frames <= 18000
                        && plan.shots.len() < 200,
                    "invalid beat length or track size"
                );
                let ms = (i64::from(beat.frames) * 1000 + 15) / i64::from(FPS);
                let choice = if beat.sync {
                    ensure!(
                        beat.query.is_empty()
                            && beat.assets.is_empty()
                            && beat.collection.is_none(),
                        "sync requires only a voice"
                    );
                    let v = c.voice.as_ref().context("missing voice")?;
                    let start = v.start_ms + (i64::from(at - base) * 1000 + 15) / i64::from(FPS);
                    let exposure = self
                        .report
                        .get(&v.asset)
                        .and_then(|cap| window(&cap.samples, start, ms).first())
                        .map_or(0., |s| compensation(s.light));
                    Choice {
                        asset: v.asset,
                        start,
                        exposure,
                        hash: None,
                        score: 0.,
                    }
                } else {
                    self.pick(&beat, ms)
                        .with_context(|| format!("chapter {} shot {}", i + 1, j + 1))?
                };
                let asset = choice.asset;
                let item = self.db.get(asset)?;
                let still = item.kind == "photo";
                let look = if still {
                    Look::Native
                } else {
                    b.looks.get(&item.collection).cloned().unwrap_or_default()
                };
                let exposure = if matches!(look, Look::Lut { .. }) {
                    choice.exposure
                } else {
                    0.
                };
                self.history.used.insert(asset);
                if let Some(hash) = choice.hash {
                    self.history.hashes.push(hash);
                }
                plan.shots.push(Shot {
                    speed: vec![],
                    asset,
                    start_ms: choice.start,
                    frames: beat.frames,
                    focus_x: beat.focus_x.unwrap_or(0.5),
                    pan: vec![],
                    exposure,
                    focus_y: 0.5,
                    zoom_to: if still { 1.075 } else { 1. },
                    look,
                    finish: None,
                    title: beat.title,
                    subtitle: beat.subtitle,
                    fade_out: false,
                    fit: false,
                    reveal: None,
                    jpeg_digest: None,
                });
                at += beat.frames;
            }
            if let Some(v) = c.voice {
                ensure!(v.frames <= at - base, "voice exceeds chapter {}", i + 1);
                plan.audio.push(Sound {
                    asset: v.asset,
                    start_ms: v.start_ms,
                    at_frame: base,
                    frames: v.frames,
                    gain_db: v.gain_db,
                    speech: true,
                });
            }
        }
        if let Some(last) = plan.shots.last_mut() {
            last.fade_out = true;
        }
        plan.default_speech_cleanup();
        plan.validate(self.db)?;
        Ok(plan)
    }
}
pub fn direct(db: &Catalog, o: Direct) -> Result<Plan> {
    let b = serde_json::from_slice(&fs::read(o.brief)?)?;
    let mut director = Director {
        db,
        report: serde_json::from_slice(&fs::read(o.report)?)?,
        history: History::default(),
        encoder: Encoder::new(o.model.as_deref(), false)?,
    };
    let plan = director.assemble(b)?;
    serde_json::to_writer_pretty(fs::File::create_new(o.output)?, &plan)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::Capture;
    use cinebase_catalog::{Moment, inventory};

    fn sample(light: f32, hash: u64) -> Sample {
        Sample {
            light,
            hash,
            motion: 2.,
            detail: 4.,
            clipped: 0.,
        }
    }
    #[test]
    fn score_rejects_bad_windows_and_penalizes_duplicates() {
        let mut history = History::default();
        assert!(assess(&[], &history).is_none());
        assert!(assess(&[sample(0.01, 0)], &history).is_none());
        let mut moving = sample(0.4, 1);
        moving.motion = 80.;
        assert!(assess(&[sample(0.4, 1), moving], &history).is_none());
        let frame = [sample(0.4, 1)];
        let fresh = assess(&frame, &history).unwrap();
        history.hashes.push(1);
        assert!(assess(&frame, &history).unwrap().0 < fresh.0);
        assert_eq!(compensation(0.), 0.28);
        assert_eq!(compensation(1.), -0.2);
    }

    #[test]
    fn reserve_narration_validate_source_and_keep_stills_native() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Catalog::open(&dir.path().join("db")).unwrap();
        db.import(
            "trip",
            &inventory("10\0a.mp4\x0010\0b.jpg\x0010\0c.mp4\0".as_bytes()).unwrap(),
        )
        .unwrap();
        for id in 1..=3 {
            db.replace_moments(
                id,
                "model",
                &[Moment {
                    start_ms: 0,
                    end_ms: if id == 2 { 1 } else { 3000 },
                    preview: vec![0],
                    embedding: vec![1.],
                    transcript: String::new(),
                    labels: String::new(),
                }],
            )
            .unwrap();
        }
        let input = serde_json::json!({"version":1,"name":"Travel","looks":{"trip":"log_preview"},"chapters":[
        {"shots":[{"frames":30,"assets":[1,2]}]},
        {"voice":{"asset":1,"start_ms":150,"frames":60},"shots":[{"frames":30,"assets":[3]},{"frames":30,"sync":true}]}]});
        let mut director = Director {
            db: &db,
            report: Report::new(),
            history: History::default(),
            encoder: Encoder::new(None, false).unwrap(),
        };
        let capture = |path: &str| Capture {
            path: path.to_owned(),
            collection: "trip".to_owned(),
            bytes: 10,
            duration: 3000,
            samples: (0..12)
                .map(|i| sample(if i < 4 { 0. } else { 0.4 }, i))
                .collect(),
        };
        director.report.insert(1, capture("a.mp4"));
        director.report.insert(3, capture("c.mp4"));
        let plan = director
            .assemble(serde_json::from_value(input.clone()).unwrap())
            .unwrap();
        assert_eq!(plan.shots[0].look, Look::Native);
        assert_eq!(plan.shots[0].asset, 2);
        assert_eq!(plan.shots[1].start_ms, 1000);
        assert_eq!(plan.shots[2].start_ms, 1150);
        assert_eq!(plan.audio[0].at_frame, 30);
        assert_eq!(plan.validate(&db).unwrap(), 90);
        director.history = History::default();
        director.report.insert(3, capture("changed.mp4"));
        let error = director
            .assemble(serde_json::from_value(input).unwrap())
            .unwrap_err();
        assert!(format!("{error:#}").contains("stale study"));
    }
}
