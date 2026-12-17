use super::{
    App, Web, failed,
    ideas::{Config, shot},
};
use crate::{
    captions::Captions,
    edit::{FPS, Look, Plan, Reveal, Sound},
    propose::phrases,
    render::Render,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, Query, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use cinebase_catalog::{Catalog, StudioItem, is_jpeg, timestamp, timestamp_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path as FsPath, PathBuf},
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

mod album;
mod matching;
#[cfg(test)]
mod story_tests;

#[derive(Deserialize)]
pub(super) struct Search {
    project: Option<i64>,
    trip: Option<i64>,
    collection: String,
    #[serde(default)]
    offset: i32,
    #[serde(default)]
    correction: i32,
}

fn is_photo(item: &StudioItem) -> bool {
    item.kind == "photo" && is_jpeg(&item.path)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Photo {
    id: i64,
    revision: Option<String>,
}

impl Photo {
    fn verify<'a>(&self, items: &'a [StudioItem]) -> Web<&'a StudioItem> {
        let item = items
            .iter()
            .find(|i| i.id == self.id && is_photo(i))
            .ok_or(StatusCode::BAD_REQUEST)?;
        if item.revision != self.revision {
            return Err(StatusCode::CONFLICT);
        }
        Ok(item)
    }
}

fn captured(item: &StudioItem, offset: i32) -> Option<i64> {
    timestamp(item.captured.as_deref()?, offset)
}

fn recommend(
    db: &Catalog,
    app: &App,
    photo: &StudioItem,
    items: &[StudioItem],
    params: &Search,
) -> Result<Value> {
    let mut result = matching::suggest(db, app, photo, items, params)?;
    let related = db.similar_media(photo.moment, 50, 0, Some(&photo.collection), Some("photo"))?;
    let similarity = related
        .iter()
        .map(|h| (h.asset_id, h.score))
        .collect::<HashMap<_, _>>();
    let mut stills = items
        .iter()
        .filter(|i| is_photo(i) && i.id != photo.id && i.collection == photo.collection)
        .collect::<Vec<_>>();
    stills.sort_by_cached_key(|i| {
        let distance = captured(i, params.offset)
            .zip(captured(photo, params.offset))
            .map_or(u64::MAX, |(a, b)| a.abs_diff(b));
        (
            std::cmp::Reverse(i.rating.unwrap_or(0)),
            distance / 86400,
            std::cmp::Reverse((similarity.get(&i.id).copied().unwrap_or_default() * 1000.) as i32),
            distance,
            i.id,
        )
    });
    let mut suggested = vec![photo];
    for item in stills {
        // Keep automatic suggestions within one outing when both clocks are known.
        if captured(item, params.offset)
            .zip(captured(photo, params.offset))
            .is_some_and(|(a, b)| a.abs_diff(b) > 6 * 3600)
        {
            continue;
        }
        if suggested.iter().any(|other| {
            other.revision.is_some() && other.revision == item.revision
                || captured(item, params.offset)
                    .zip(captured(other, params.offset))
                    .is_some_and(|(a, b)| a.abs_diff(b) < 15)
        }) {
            continue;
        }
        suggested.push(item);
        if suggested.len() == 6 {
            break;
        }
    }
    let ids = suggested.iter().map(|s| s.id).collect::<Vec<_>>();
    let albums = album::existing(app, Some(photo.id))?;
    result["suggested"] = json!(ids);
    result["albums"] = json!(albums);
    result["revision"] = json!(photo.revision);
    let original = original(app, photo);
    result["full"] = json!(original.is_some());
    result["exif"] = json!(
        original
            .as_deref()
            .and_then(cinebase_catalog::exposure_label)
    );
    result["font"] = json!(
        config(app.options.cache.as_deref())
            .ok()
            .flatten()
            .is_some()
    );
    Ok(result)
}

fn original(app: &App, item: &StudioItem) -> Option<Vec<u8>> {
    let revision = item.revision.as_ref()?;
    let root = if item.collection == app.options.collection {
        app.options.exports.as_ref()?.canonicalize().ok()?
    } else {
        let trip = item
            .collection
            .strip_prefix("lightroom-mcp-")?
            .parse::<i64>()
            .ok()?;
        app.options
            .cache
            .as_ref()?
            .canonicalize()
            .ok()?
            .join(format!("lightroom-mcp-{trip}"))
    };
    let name = FsPath::new(&item.path);
    if !is_photo(item)
        || !name
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let path = root.join(name);
    if path.canonicalize().ok()? != path
        || !path.is_file()
        || path.metadata().ok()?.len() > 128 * 1024 * 1024
    {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    (bytes.starts_with(&[255, 216]) && format!("{:x}", Sha256::digest(&bytes)) == *revision)
        .then_some(bytes)
}

pub(super) async fn matches(
    State(app): State<App>,
    Path(id): Path<i64>,
    Query(p): Query<Search>,
) -> Web<Json<Value>> {
    if !(-840..=840).contains(&p.offset)
        || !(-1440..=1440).contains(&p.correction)
        || p.collection.len() > 256
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let items = db.project_items(p.project).map_err(failed)?;
        let photo = items
            .iter()
            .find(|i| i.id == id && is_photo(i))
            .ok_or(StatusCode::NOT_FOUND)?;
        recommend(&db, &app, photo, &items, &p)
            .map(Json)
            .map_err(failed)
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Clip {
    pub(super) asset: i64,
    pub(super) start_ms: i64,
    pub(super) frames: u32,
    pub(super) speech: bool,
    pub(super) focus: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Story {
    photo: Photo,
    name: String,
    collection: String,
    clips: Vec<Clip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reveal: Option<Reveal>,
}

fn story_plan(db: &Catalog, items: &[StudioItem], s: &Story, look: Look) -> Result<Plan> {
    ensure!(
        (1..=6).contains(&s.clips.len()) && s.name.len() <= 160,
        "invalid brief"
    );
    let mut plan = Plan {
        version: 1,
        name: s.name.clone(),
        shots: vec![],
        audio: vec![],
        sound: Default::default(),
    };
    let mut at = 0;
    for c in &s.clips {
        let item = items
            .iter()
            .find(|i| i.id == c.asset && i.kind == "video" && i.collection == s.collection)
            .context("unknown video")?;
        ensure!(
            c.start_ms >= 0 && c.start_ms < item.duration && (1..=12 * FPS).contains(&c.frames),
            "invalid clip"
        );
        if c.speech {
            ensure!(
                phrases(c.asset, &db.speech(c.asset)?, &[])
                    .iter()
                    .any(|l| l.start_ms == c.start_ms && l.frames == c.frames),
                "stale quote"
            );
            plan.audio.push(Sound {
                asset: c.asset,
                start_ms: c.start_ms,
                frames: c.frames,
                at_frame: at,
                gain_db: 0.,
                speech: true,
            });
        }
        ensure!(c.focus <= 100, "invalid crop");
        let mut segment = shot(c.asset, c.start_ms, c.frames, look.clone());
        segment.focus_x = c.focus as f32 / 100.;
        plan.shots.push(segment);
        at += c.frames;
    }
    ensure!(at <= 55 * FPS, "story too long");
    let mut finale = shot(s.photo.id, 0, 4 * FPS, Look::Native);
    finale.fit = true;
    finale.fade_out = true;
    finale.reveal = s.reveal.clone();
    if s.reveal.as_ref().is_some_and(|r| r.full) {
        finale.jpeg_digest = s.photo.revision.clone();
    }
    plan.shots.push(finale);
    plan.default_speech_cleanup();
    plan.validate(db)?;
    Ok(plan)
}

fn config(cache: Option<&FsPath>) -> Result<Option<Config>> {
    let Some(path) = cache
        .map(|dir| dir.join("director.json"))
        .filter(|p| p.is_file())
    else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
}

fn story_look(cfg: Option<&Config>, collection: &str) -> Result<Look> {
    Ok(cfg
        .and_then(|c| c.luts.get(collection))
        .map(|p| Look::from_lut(p))
        .transpose()?
        .unwrap_or_default())
}

pub(super) fn draft_plan(
    db: &Catalog,
    project: i64,
    cache: Option<&FsPath>,
    hero: (i64, Option<Reveal>),
    name: &str,
    collection: &str,
    clips: Vec<Clip>,
) -> Result<Plan> {
    let items = db.project_items(Some(project))?;
    let story = Story {
        photo: Photo {
            id: hero.0,
            revision: db.export_digest(hero.0)?,
        },
        name: name.trim().to_owned(),
        collection: collection.to_owned(),
        clips,
        reveal: hero.1,
    };
    let look = story_look(config(cache)?.as_ref(), collection)?;
    story_plan(db, &items, &story, look)
}

pub(super) fn stage_stills(
    app: &App,
    items: &[StudioItem],
    plan: &Plan,
    stage: &FsPath,
) -> Web<()> {
    for shot in plan.shots.iter().filter(|s| s.jpeg_digest.is_some()) {
        let photo = Photo {
            id: shot.asset,
            revision: shot.jpeg_digest.clone(),
        };
        let bytes = original(app, photo.verify(items)?).ok_or(StatusCode::CONFLICT)?;
        if shot.reveal.as_ref().is_some_and(|r| r.exif)
            && cinebase_catalog::exposure_label(&bytes).is_none()
        {
            return Err(StatusCode::CONFLICT);
        }
        fs::write(stage.join(format!("{}.jpg", shot.asset)), bytes).map_err(failed)?;
    }
    Ok(())
}

fn render(
    app: &App,
    db: &Catalog,
    s: &Story,
    items: &[StudioItem],
    project: Option<i64>,
) -> Web<Json<Value>> {
    let route = super::timelines::animation(db, project)?;
    let cache = app
        .options
        .cache
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let cfg = config(Some(cache)).map_err(failed)?;
    let lut = cfg.as_ref().and_then(|c| c.luts.get(&s.collection));
    let look = story_look(cfg.as_ref(), &s.collection).map_err(failed)?;
    let plan = story_plan(db, items, s, look).map_err(|_| StatusCode::BAD_REQUEST)?;
    for clip in &s.clips {
        app.cache(clip.asset, "mp4").ok_or(StatusCode::CONFLICT)?;
    }
    let root = cache.join("edits");
    fs::create_dir_all(&root).map_err(failed)?;
    if !directory(&root) {
        return Err(StatusCode::FORBIDDEN);
    }
    let stage = tempfile::tempdir_in(&root).map_err(failed)?;
    let exif = s.reveal.as_ref().is_some_and(|r| r.exif);
    if exif && cfg.is_none() {
        return Err(StatusCode::CONFLICT);
    }
    stage_stills(app, items, &plan, stage.path())?;
    let slug = format!(
        "photo-{}-{}",
        s.photo.id,
        stage
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches('.')
    );
    let path = stage.path().join("plan.json");
    let output = stage.path().join("bundle");
    fs::write(&path, serde_json::to_vec(&plan).map_err(failed)?).map_err(failed)?;
    Render {
        plan: path,
        cache: cache.clone(),
        output: output.clone(),
        masters: None,
        font: cfg
            .as_ref()
            .filter(|_| exif)
            .map(|c| c.caption_font.clone()),
        face: cfg.as_ref().map_or(0, |c| c.caption_face),
        music: None,
        luts: lut.and_then(|p| p.parent().map(|p| p.to_owned())),
        finish: true,
        hd: true,
    }
    .render_with_stills(db, stage.path())
    .map_err(failed)?;
    if let Some(route) = route {
        route
            .composite(&output, plan.validate(db).map_err(failed)?)
            .map_err(failed)?;
    }
    if !plan.audio.is_empty()
        && let Some(config) = cfg
    {
        Captions {
            folder: output.clone(),
            font: Some(config.caption_font),
            face: config.caption_face,
            cues: None,
        }
        .run(db)
        .map_err(failed)?;
    }
    fs::write(
        output.join("story.json"),
        serde_json::to_vec_pretty(s).map_err(failed)?,
    )
    .map_err(failed)?;
    fs::rename(output, root.join(&slug)).map_err(failed)?;
    Ok(Json(json!({"slug":slug})))
}

#[derive(Deserialize)]
pub(super) struct ProjectRef {
    project: Option<i64>,
}
pub(super) async fn story(
    State(app): State<App>,
    Query(project): Query<ProjectRef>,
    Json(data): Json<Story>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let _guard = app
            .photography
            .try_lock()
            .map_err(|_| StatusCode::CONFLICT)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        db.check_project_kind(project.project, "photo")
            .map_err(|_| StatusCode::CONFLICT)?;
        let items = db.project_items(project.project).map_err(failed)?;
        data.photo.verify(&items)?;
        let result = render(&app, &db, &data, &items, project.project)?;
        super::projects::record(
            &app,
            project.project,
            result.0["slug"]
                .as_str()
                .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?,
        )?;
        Ok(result)
    })
    .await
    .map_err(failed)?
}

fn directory(path: &FsPath) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

pub(super) use album::{carousel, download, existing as albums};

#[cfg(test)]
mod tests {
    use super::*;
    use cinebase_catalog::{Cue, Moment, inventory};

    #[test]
    fn complete_speech_then_uncropped_still() {
        let mut db = Catalog::open(":memory:".as_ref()).unwrap();
        db.import(
            "trip",
            &inventory(concat!("100\0a.mp4\0", "100\0b.jpg\0").as_bytes()).unwrap(),
        )
        .unwrap();
        for (id, end_ms) in [(1, 8000), (2, 1)] {
            db.replace_moments(
                id,
                "model",
                &[Moment {
                    start_ms: 0,
                    end_ms,
                    transcript: String::new(),
                    labels: String::new(),
                    preview: vec![0],
                    embedding: vec![1.],
                }],
            )
            .unwrap();
        }
        db.set_speech(
            1,
            &[Cue {
                start_ms: 1000,
                end_ms: 5000,
                text: "Czas na moją kolejną wyprawę.".into(),
            }],
        )
        .unwrap();
        let items = db.studio_items().unwrap();
        let mut story = Story {
            reveal: None,
            name: "Droga".into(),
            photo: Photo {
                id: 2,
                revision: None,
            },
            collection: "trip".into(),
            clips: vec![Clip {
                asset: 1,
                start_ms: 1000,
                frames: 120,
                speech: true,
                focus: 32,
            }],
        };
        assert!(story.photo.verify(&items).is_ok());
        let plan = story_plan(&db, &items, &story, Look::LogPreview).unwrap();
        assert_eq!(plan.validate(&db).unwrap(), 240);
        assert!(plan.shots[1].fit);
        assert_eq!(plan.shots[1].look, Look::Native);
        assert_eq!(plan.shots[0].focus_x, 0.32);
        assert_eq!(plan.audio[0].frames, 120);
        story.clips[0].start_ms += 1;
        assert!(story_plan(&db, &items, &story, Look::Native).is_err());
        story.clips[0].speech = false;
        assert!(
            story_plan(&db, &items, &story, Look::Native)
                .unwrap()
                .audio
                .is_empty()
        );
        story.clips[0].focus = 101;
        assert!(story_plan(&db, &items, &story, Look::Native).is_err());
        story.photo.revision = Some("old".into());
        assert_eq!(story.photo.verify(&items).err(), Some(StatusCode::CONFLICT));
        story.photo.id = 1;
        assert_eq!(
            story.photo.verify(&items).err(),
            Some(StatusCode::BAD_REQUEST)
        );
    }
}
