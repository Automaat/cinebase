use super::{App, Web, failed, ideas::shot};
use crate::{
    edit::{FPS, Look, Plan},
    finishing::{self, Saved, Settings, Target},
    visuals::signature,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cinebase_catalog::{Catalog, StudioItem};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path as Dir, sync::Mutex};

static PROCESSING: Mutex<()> = Mutex::new(());

fn source(db: &Catalog, id: i64) -> Result<StudioItem> {
    db.studio_items()?
        .into_iter()
        .find(|i| i.id == id && i.kind == "video")
        .context("unknown video")
}

fn available(cache: &Dir) -> Vec<Look> {
    let dir = cache.join("luts");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut files = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
        .map(|f| f.path())
        .collect::<Vec<_>>();
    files.sort();
    files
        .iter()
        .filter_map(|p| Look::from_lut(p).ok())
        .collect()
}

pub(super) async fn options(State(app): State<App>, Path(id): Path<i64>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let cache=super::direction::cache(&app)?;
        let db=Catalog::read_view(&app.path).map_err(failed)?;
        let item=source(&db,id).map_err(|_|StatusCode::NOT_FOUND)?;
        let stamp=signature(cache,&item).map_err(|_|StatusCode::CONFLICT)?;
        let saved=finishing::load(cache).map_err(failed)?.remove(&id);
        let meta=db.variants(id).map_err(failed)?.into_iter().find(|v|v.selected).and_then(|v|v.metadata).unwrap_or_default();
        Ok(Json(json!({"source":stamp,"gamma":meta.gamma,"gamut":meta.gamut,
            "stale":saved.as_ref().is_some_and(|s|s.source!=stamp),
            "settings":saved.filter(|s|s.source==stamp).map(|s|s.settings),"luts":available(cache)})))
    }).await.map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    source: String,
    settings: Option<Settings>,
    start_ms: i64,
    adjacent: Option<i64>,
    save: bool,
}

fn preview(db: &Catalog, cache: &Dir, id: i64, req: Request) -> Result<Value> {
    let _guard = PROCESSING
        .try_lock()
        .map_err(|_| anyhow::anyhow!("preview busy"))?;
    let item = source(db, id)?;
    ensure!(req.source == signature(cache, &item)?, "proxy changed");
    let mut saved = finishing::load(cache)?;
    let Some(settings) = req.settings else {
        ensure!(req.save, "no override");
        saved.remove(&id);
        persist(cache, &saved)?;
        return Ok(json!({"reset":true}));
    };
    settings.validate()?;
    ensure!(
        (0..item.duration).contains(&req.start_ms),
        "invalid preview offset"
    );
    let frames = ((item.duration - req.start_ms) * i64::from(FPS) / 1000).min(60) as u32;
    ensure!(frames > 0, "empty preview");
    let mut shots = vec![shot(id, req.start_ms, frames, Look::Native)];
    let mut lut_root = None;
    if settings.target == Target::Adjacent
        && let Some(other) = req.adjacent
    {
        ensure!(other != id, "choose a different neighbor");
        let adjacent = source(db, other)?;
        let config = cache.join("director.json");
        let mut look = Look::Native;
        if !saved.contains_key(&other) && config.is_file() {
            let config: super::ideas::Config = serde_json::from_slice(&fs::read(config)?)?;
            if let Some(path) = config.luts.get(&adjacent.collection) {
                lut_root = path.parent().map(Dir::to_owned);
                look = Look::from_lut(path)?;
            }
        }
        shots.push(shot(
            other,
            0,
            ((adjacent.duration * i64::from(FPS) / 1000).min(60)) as u32,
            look,
        ));
    }
    saved.insert(
        id,
        Saved {
            source: req.source,
            settings,
        },
    );
    let mut plan = Plan {
        sound: Default::default(),
        version: 1,
        name: "Preview".into(),
        shots,
        audio: vec![],
    };
    finishing::attach(db, cache, &mut plan, &saved)?;
    plan.validate(db)?;
    finishing::resolve(db, &mut plan, cache, lut_root.as_deref())?;
    if plan
        .shots
        .get(1)
        .and_then(|s| s.finish.as_ref())
        .is_some_and(|f| f.warnings.iter().any(|w| w == "stale_source"))
    {
        plan.shots[0]
            .finish
            .as_mut()
            .unwrap()
            .warnings
            .push("stale_neighbor".into());
    }
    let s = &plan.shots[0];
    let images = finishing::compare(s, cache, None)?.map(|img| STANDARD.encode(img.as_raw()));
    if req.save {
        ensure!(
            signature(cache, &item)? == saved[&id].source,
            "proxy changed"
        );
        persist(cache, &saved)?;
    }
    Ok(json!({"images":images,"finish":s.finish}))
}

fn persist(cache: &Dir, saved: &finishing::Overrides) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(cache)?;
    serde_json::to_writer(&tmp, saved)?;
    tmp.as_file().sync_all()?;
    tmp.persist(cache.join("finishing.json"))?;
    Ok(())
}

pub(super) async fn apply(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(req): Json<Request>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let cache = super::direction::cache(&app)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        preview(&db, cache, id, req)
            .map(Json)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
    })
    .await
    .map_err(failed)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        edit::Shot,
        render::{Render, video_filter},
    };
    use std::process::Command;

    fn settings() -> Settings {
        Settings {
            profile: "unknown".into(),
            gamut: "unknown".into(),
            ..Default::default()
        }
    }

    #[test]
    fn require_matching_camera_and_one_transform() {
        let mut input = settings();
        input.look = Look::Lut {
            name: "sony_cine_test".into(),
            sha256: "a".repeat(64),
        };
        for (profile, gamut, ok) in [
            ("unknown", "unknown", false),
            ("rec709", "rec709", false),
            ("slog3", "sgamut3", false),
            ("slog3", "sgamut3cine", true),
            ("dlog", "dgamut", false),
            ("dlog_m", "unknown", false),
        ] {
            input.profile = profile.into();
            input.gamut = gamut.into();
            assert_eq!(input.validate().is_ok(), ok);
        }
        input.look = Look::Lut {
            name: "dji_dlogm_test".into(),
            sha256: "a".repeat(64),
        };
        let f = finishing::Finish {
            settings: input,
            curve: vec![],
            gains: None,
            warnings: vec![],
        };
        assert!(f.validate(&Look::Native).is_ok());
        assert!(f.validate(&Look::LogPreview).is_err());
        assert!(f.validate(&f.settings.look).is_err());
    }

    #[test]
    fn optional_processing_preserves_manual_framing() {
        let mut s: Shot =
            serde_json::from_value(json!({"asset":1,"start_ms":0,"frames":30,"focus_x":0.4}))
                .unwrap();
        let original = video_filter(&s, 180, 320, false);
        assert!(serde_json::to_value(&s).unwrap().get("finish").is_none());
        s.finish = Some(finishing::Finish {
            settings: settings(),
            curve: vec![],
            gains: Some([1.; 3]),
            warnings: vec![],
        });
        assert_eq!(original, video_filter(&s, 180, 320, false));
        let landscape = video_filter(&s, 320, 180, false);
        let f = s.finish.as_mut().unwrap();
        f.settings.portrait = true;
        f.curve = vec![0.2, 0.3];
        assert_eq!(landscape, video_filter(&s, 320, 180, false));
        assert_ne!(original, video_filter(&s, 180, 320, false));
    }

    #[test]
    #[ignore = "requires FFmpeg with libx264 and deshake"]
    fn synthetic_finishing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = dir.path();
        let mut db = Catalog::open(&cache.join("test.db"))?;
        db.import(
            "trip",
            &cinebase_catalog::inventory(b"10\0a.mp4\x0010\0b.mp4\x0010\0c.jpg\0".as_slice())?,
        )?;
        let mut bytes = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut bytes).encode_image(
            &image::RgbImage::from_pixel(32, 32, image::Rgb([156, 137, 123])),
        )?;
        for id in 1..=3 {
            db.replace_moments(
                id,
                "test",
                &[cinebase_catalog::Moment {
                    start_ms: 0,
                    end_ms: 1000,
                    preview: bytes.clone(),
                    embedding: vec![1.],
                    transcript: String::new(),
                    labels: String::new(),
                }],
            )?;
        }
        for (id, pattern) in [
            (
                1,
                "color=c=0x565c69:s=360x200:r=30:d=1,drawgrid=w=32:h=32:t=1:c=white,crop=320:180:x='20+4*sin(n)':y=10",
            ),
            (2, "color=c=0x888888:s=320x180:r=30:d=1"),
        ] {
            assert!(
                Command::new("ffmpeg")
                    .current_dir(cache)
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        pattern,
                        "-c:v",
                        "libx264",
                        &format!("{id}.mp4")
                    ])
                    .status()?
                    .success()
            );
        }
        let stamp = signature(cache, &source(&db, 1)?)?;
        let request = |target, save| Request {
            source: stamp.clone(),
            settings: Some(Settings {
                target,
                stabilize: true,
                portrait: true,
                ..settings()
            }),
            start_ms: 0,
            adjacent: Some(2),
            save,
        };
        let jpg = |id| Target::Jpeg { id, revision: None };
        assert!(preview(&db, cache, 1, request(jpg(2), true)).is_err());
        let p = preview(&db, cache, 1, request(Target::Adjacent, false))?;
        assert_ne!(p["images"][0], p["images"][1]);
        assert!(!cache.join("finishing.json").exists());
        let p = preview(&db, cache, 1, request(jpg(3), true))?;
        assert!(p["finish"]["gains"][0].as_f64() > p["finish"]["gains"][2].as_f64());
        let warnings = p["finish"]["warnings"].as_array().unwrap();
        assert!(warnings.contains(&json!("no_track")));
        assert_eq!(p["finish"]["settings"]["stabilize"], true);
        let plan = cache.join("plan.json");
        fs::write(
            &plan,
            serde_json::to_vec(
                &json!({"version":1,"name":"test","shots":[{"asset":1,"frames":30,"start_ms":0,"look":"log_preview"}]}),
            )?,
        )?;
        let output = cache.join("out");
        Render {
            plan,
            cache: cache.into(),
            output: output.clone(),
            masters: None,
            font: None,
            face: 0,
            music: None,
            luts: None,
            hd: false,
            finish: true,
        }
        .render(&db)?;
        let edit: Value = serde_json::from_slice(&fs::read(output.join("edit.json"))?)?;
        assert_eq!(edit["shots"][0]["look"], "native");
        let rendered: crate::finishing::Finish =
            serde_json::from_value(edit["shots"][0]["finish"].clone())?;
        assert_eq!(serde_json::to_value(rendered)?, p["finish"]);
        for name in ["vertical", "landscape"] {
            crate::render::check_frames(&output.join(format!("{name}.mp4")), 30)?;
        }
        let luts = cache.join("luts");
        fs::create_dir(&luts)?;
        let cube = luts.join("sony_cine_test.cube");
        fs::write(
            &cube,
            "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n",
        )?;
        let mut lut_request = request(Target::Off, false);
        lut_request.settings = Some(Settings {
            profile: "slog3".into(),
            gamut: "sgamut3cine".into(),
            look: Look::from_lut(&cube)?,
            ..settings()
        });
        let p = preview(&db, cache, 1, lut_request)?;
        assert_ne!(p["images"][0], p["images"][1]);
        let mut reset = request(Target::Off, true);
        reset.settings = None;
        preview(&db, cache, 1, reset)?;
        assert!(finishing::load(cache)?.is_empty());
        for (id, gray) in [(1, "646464"), (2, "787878")] {
            assert!(
                Command::new("ffmpeg")
                    .current_dir(cache)
                    .args([
                        "-y",
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        &format!("color=c=0x{gray}:s=320x180:r=30:d=1"),
                        "-c:v",
                        "libx264",
                        &format!("{id}.mp4")
                    ])
                    .status()?
                    .success()
            );
        }
        let mut saved = finishing::Overrides::new();
        for id in [1, 2] {
            saved.insert(
                id,
                Saved {
                    source: signature(cache, &source(&db, id)?)?,
                    settings: Settings {
                        target: Target::Adjacent,
                        ..settings()
                    },
                },
            );
        }
        let mut plan = Plan {
            sound: Default::default(),
            version: 1,
            name: "chain".into(),
            audio: vec![],
            shots: [1, 2, 1].map(|id| shot(id, 0, 30, Look::Native)).to_vec(),
        };
        finishing::attach(&db, cache, &mut plan, &saved)?;
        finishing::resolve(&db, &mut plan, cache, None)?;
        for s in &plan.shots {
            let [_, after] = finishing::compare(s, cache, None)?;
            assert!(
                after
                    .get_pixel(90, 160)
                    .0
                    .into_iter()
                    .all(|v| v.abs_diff(110) <= 3)
            );
        }
        saved.get_mut(&2).unwrap().source = "old proxy".into();
        persist(cache, &saved)?;
        let mut req = request(Target::Adjacent, false);
        req.source = saved[&1].source.clone();
        let p = preview(&db, cache, 1, req)?;
        assert!(
            p["finish"]["warnings"]
                .as_array()
                .unwrap()
                .contains(&json!("stale_neighbor"))
        );
        plan.shots[1].look = Look::LogPreview;
        finishing::attach(&db, cache, &mut plan, &saved)?;
        let fallback = plan.shots[1].finish.as_ref().unwrap();
        assert_eq!(fallback.warnings, ["stale_source"]);
        assert_eq!(fallback.settings.target, Target::Off);
        assert_eq!(plan.shots[1].look, Look::Native);
        Ok(())
    }
}
