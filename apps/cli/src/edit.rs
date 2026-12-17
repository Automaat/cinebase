use crate::vision::{Encoder, MODEL};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, Pick, Query, Ranking};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub const FPS: u32 = 30;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub version: u32,
    pub name: String,
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub audio: Vec<Sound>,
    #[serde(default, skip_serializing_if = "crate::sound::Finish::is_empty")]
    pub sound: crate::sound::Finish,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Default, Clone)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Look {
    #[default]
    Native,
    LogPreview,
    Lut {
        name: String,
        sha256: String,
    },
}

impl Look {
    pub fn from_lut(path: &Path) -> Result<Self> {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("missing LUT name")?;
        ensure!(
            path.extension().is_some_and(|ext| ext == "cube") && valid_name(name),
            "use a safe name such as camera.cube"
        );
        let bytes = std::fs::read(path)?;
        ensure!(
            std::str::from_utf8(&bytes)?
                .lines()
                .any(|l| l.trim_start().starts_with("LUT_3D_SIZE")),
            "expected 3D LUT"
        );
        Ok(Self::Lut {
            name: name.to_string(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
        })
    }
}
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn center() -> f32 {
    0.5
}
fn unity() -> f32 {
    1.
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Reveal {
    pub viewfinder: bool,
    pub shutter: bool,
    pub exif: bool,
    pub full: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub asset: i64,
    pub start_ms: i64,
    pub frames: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speed: Vec<crate::timing::Span>,
    #[serde(default = "center")]
    pub focus_x: f32,
    /// Subsequent horizontal focus points spaced evenly through the shot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pan: Vec<f32>,
    #[serde(default)]
    pub exposure: f32,
    #[serde(default = "center")]
    pub focus_y: f32,
    #[serde(default = "unity")]
    pub zoom_to: f32,
    #[serde(default)]
    pub look: Look,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<crate::finishing::Finish>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub fade_out: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reveal: Option<Reveal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jpeg_digest: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub asset: i64,
    pub start_ms: i64,
    pub at_frame: u32,
    pub frames: u32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub speech: bool,
}

fn check_range(db: &Catalog, asset: i64, start: i64, frames: u32) -> Result<bool> {
    ensure!(
        start >= 0 && (1..=18000).contains(&frames),
        "invalid source range"
    );
    let item = db.get(asset)?;
    ensure!(asset == item.id, "expected a capture ID");
    if item.kind == "photo" {
        ensure!(
            start == 0 && db.studio_image(asset)?.is_some(),
            "expected an indexed still"
        );
        return Ok(true);
    }
    let duration = db.indexed_duration(asset)?;
    ensure!(
        start < duration && i64::from(frames) * 1000 <= (duration - start) * i64::from(FPS) + 500,
        "selection exceeds asset {asset}"
    );
    Ok(false)
}

impl Plan {
    pub fn default_speech_cleanup(&mut self) {
        if self.audio.iter().any(|a| a.speech) || self.sound.voice.is_some() {
            self.sound
                .cleanup
                .get_or_insert(crate::sound::cleanup::Mode::Auto);
        }
    }

    pub fn validate(&self, db: &Catalog) -> Result<u32> {
        Ok(self.schedule(db)?.frames)
    }

    pub fn schedule(&self, db: &Catalog) -> Result<crate::timing::Schedule> {
        ensure!(
            self.version == 1 && !self.name.trim().is_empty() && self.name.len() <= 200,
            "invalid plan version or title"
        );
        ensure!(
            (1..=200).contains(&self.shots.len()) && self.audio.len() <= 100,
            "invalid track size"
        );
        let mut total = 0;
        let mut playback = 0;
        for s in &self.shots {
            let photo = check_range(db, s.asset, s.start_ms, s.frames)?;
            if let Some(reveal) = &s.reveal {
                ensure!(
                    photo && s.fit && (!reveal.exif || reveal.full),
                    "invalid photo reveal"
                );
                if reveal.full {
                    ensure!(
                        s.jpeg_digest == db.export_digest(s.asset)?,
                        "stale Lightroom revision"
                    );
                }
            }
            ensure!(
                s.reveal.as_ref().is_some_and(|r| r.full) == s.jpeg_digest.is_some()
                    && s.jpeg_digest
                        .as_ref()
                        .is_none_or(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())),
                "expected full JPEG revision"
            );
            ensure!(
                (0.0..=1.0).contains(&s.focus_x) && (0.0..=1.0).contains(&s.focus_y),
                "invalid focus"
            );
            ensure!(
                s.pan.len() <= 32
                    && (s.pan.is_empty() || !photo)
                    && s.pan.iter().all(|x| (0.0..=1.0).contains(x)),
                "invalid pan"
            );
            ensure!(
                (-2.0..=2.0).contains(&s.exposure) && (!photo || s.exposure == 0.),
                "invalid video exposure"
            );
            ensure!(
                (1.0..=1.8).contains(&s.zoom_to) && (photo || s.zoom_to == 1.),
                "zoom requires a photo"
            );
            ensure!(
                !s.fit || (photo && s.zoom_to == 1.),
                "fit requires a static photo"
            );
            ensure!(
                !photo || s.look == Look::Native,
                "never apply a Log preview to a finished photo"
            );
            ensure!(
                s.title.len() <= 100 && s.subtitle.len() <= 120,
                "oversized title"
            );
            if let Some(finish) = &s.finish {
                ensure!(!photo, "finishing requires video");
                finish.validate(&s.look)?;
                if finish.gains.is_none()
                    && let crate::finishing::Target::Jpeg { id, revision } = &finish.settings.target
                {
                    ensure!(
                        db.get(*id)?.kind == "photo"
                            && &db.export_digest(*id)? == revision
                            && db.studio_image(*id)?.is_some(),
                        "stale matching photo"
                    );
                }
            }
            if let Look::Lut { name, sha256 } = &s.look {
                ensure!(
                    valid_name(name)
                        && sha256.len() == 64
                        && sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                    "invalid LUT identity"
                );
            }
            s.validate_speed(photo)?;
            total += s.frames;
            playback += s.play_frames();
        }
        ensure!(playback <= 18000, "maximum preview is ten minutes");
        self.sound.validate(total, playback)?;
        for a in &self.audio {
            ensure!(
                !check_range(db, a.asset, a.start_ms, a.frames)?
                    && a.frames <= total
                    && a.at_frame <= total - a.frames
                    && (-80.0..=24.0).contains(&a.gain_db),
                "invalid audio range"
            );
        }
        let schedule = crate::timing::Schedule::new(self);
        for layer in &schedule.layers {
            ensure!(
                layer.start < layer.end,
                "sound layer shorter than one output frame"
            );
        }
        let mut parts = 0;
        for (a, range) in self.audio.iter().zip(&schedule.audio) {
            ensure!(
                range.start < range.end,
                "audio shorter than one output frame"
            );
            parts += schedule.clock.parts(a.at_frame, a.frames).len();
            ensure!(parts <= 256, "too many audio speed changes");
        }
        Ok(schedule)
    }
}

#[derive(clap::Args)]
pub struct Draft {
    pub name: String,
    pub output: PathBuf,
    /// Use a named Studio selection, preserving its order and trim ranges
    #[arg(long, required_unless_present = "query", conflicts_with = "query")]
    board: Option<String>,
    /// One visual or spoken query per shot, in sequence
    #[arg(long,action=clap::ArgAction::Append)]
    query: Vec<String>,
    #[arg(long)]
    model: Option<PathBuf>,
    #[arg(long)]
    collection: Option<String>,
}

fn choose(
    db: &Catalog,
    queries: &[String],
    collection: Option<&str>,
    model: Option<&Path>,
) -> Result<Vec<Pick>> {
    let mut encoder = Encoder::new(model, false)?;
    let mut used = HashSet::new();
    let mut picks = vec![];
    for q in queries {
        let v = encoder.text(q)?;
        let hits = db.moments(&Query {
            text: q,
            collection,
            embedding: v.as_deref().map(|b| (MODEL, b)),
            ranking: Ranking::Exact,
            limit: 50,
            offset: 0,
        })?;
        let mut candidates = Vec::new();
        for h in hits {
            if used.contains(&h.asset_id) || (h.kind == "video" && h.end_ms - h.start_ms < 1000) {
                continue;
            }
            let quality = db
                .scenes(h.asset_id)?
                .iter()
                .find(|s| s.moment == h.moment_id)
                .map_or(0.5, |s| s.quality);
            candidates.push((h.score + 0.015 * quality, h));
        }
        let (_, best) = candidates
            .into_iter()
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .with_context(|| format!("no distinct shot for {q}"))?;
        used.insert(best.asset_id);
        picks.push(Pick {
            asset: best.asset_id,
            start_ms: best.start_ms,
            end_ms: best.end_ms,
            board: String::new(),
        });
    }
    Ok(picks)
}

pub fn draft(db: &Catalog, o: Draft) -> Result<Plan> {
    let picks = if let Some(board) = o.board {
        db.picks()?
            .into_iter()
            .filter(|p| p.board == board)
            .collect()
    } else {
        choose(db, &o.query, o.collection.as_deref(), o.model.as_deref())?
    };
    let mut plan = Plan {
        version: 1,
        name: o.name,
        shots: Vec::new(),
        audio: Vec::new(),
        sound: Default::default(),
    };
    let mut at = 0;
    for pick in picks {
        let asset = pick.asset;
        let photo = db.get(asset)?.kind == "photo";
        let frames = if photo {
            90
        } else {
            u32::try_from(((pick.end_ms - pick.start_ms) * i64::from(FPS) + 500) / 1000)?
        };
        plan.shots.push(Shot {
            speed: vec![],
            asset,
            start_ms: pick.start_ms,
            frames,
            focus_x: center(),
            pan: vec![],
            exposure: 0.,
            focus_y: center(),
            zoom_to: if photo { 1.08 } else { 1. },
            look: Look::Native,
            finish: None,
            title: String::new(),
            subtitle: String::new(),
            fade_out: false,
            fit: false,
            reveal: None,
            jpeg_digest: None,
        });
        let silent = !photo
            && db
                .variants(asset)?
                .into_iter()
                .find(|v| v.selected)
                .and_then(|v| v.metadata)
                .is_some_and(|meta| meta.duration_ms.is_some() && meta.audio.is_empty());
        if !photo && !silent {
            plan.audio.push(Sound {
                asset,
                start_ms: pick.start_ms,
                at_frame: at,
                frames,
                gain_db: 0.,
                speech: false,
            });
        }
        at += frames;
    }
    plan.validate(db)?;
    serde_json::to_writer_pretty(std::fs::File::create_new(o.output)?, &plan)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cinebase_catalog::{Moment, inventory};

    #[test]
    fn mixed_plan_preserves_edits_and_rejects_bad_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Catalog::open(&dir.path().join("db")).unwrap();
        db.import(
            "trip",
            &inventory("10\0a.jpg\x0010\0b.mp4\0".as_bytes()).unwrap(),
        )
        .unwrap();
        for asset in [1, 2] {
            db.replace_moments(
                asset,
                "test",
                &[Moment {
                    start_ms: 0,
                    end_ms: if asset == 1 { 1 } else { 2000 },
                    preview: vec![0],
                    embedding: vec![1.],
                    transcript: String::new(),
                    labels: String::new(),
                }],
            )
            .unwrap();
        }
        let mut plan: Plan = serde_json::from_str(
            r#"{"version":1,"name":"Mixed",
            "shots":[{"asset":1,"start_ms":0,"frames":60,"zoom_to":1.12},
                     {"asset":2,"start_ms":500,"frames":45,"pan":[0.3,0.6],"look":"log_preview"}],
            "audio":[{"asset":2,"start_ms":0,"at_frame":10,"frames":50}]}"#,
        )
        .unwrap();
        let total = plan.validate(&db).unwrap();
        assert_eq!(total, 105);
        let t = crate::timeline::timeline(&plan, "vertical", total);
        let tracks = &t["tracks"]["children"];
        assert_eq!(
            tracks[0]["children"][1]["metadata"]["cinebase"]["start_ms"],
            500
        );
        assert_eq!(
            tracks[1]["children"][0]["source_range"]["duration"]["value"],
            105.0
        );
        plan.audio[0].at_frame = 56;
        assert!(plan.validate(&db).is_err());
        plan.audio.clear();
        plan.shots[0].look = Look::LogPreview;
        assert!(plan.validate(&db).is_err());
        plan.shots[0].look = Look::Native;
        plan.shots[1].frames += 1;
        assert!(plan.validate(&db).is_err());
        plan.shots[1].frames -= 1;
        plan.shots[1].pan.push(1.1);
        assert!(plan.validate(&db).is_err());
    }
}
