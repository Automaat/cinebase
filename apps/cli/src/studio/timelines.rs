use super::{
    App, Web,
    direction::{
        digest,
        planner::{Brief, Scope},
    },
    failed,
    graphics::Design,
    photos,
    routes::Route,
};
use crate::edit::Plan;
use anyhow::{Result, ensure};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use cinebase_catalog::{Catalog, TimelineScope};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path as FsPath;

pub(crate) mod contract;
pub(super) mod kit;
pub(super) mod review;
#[cfg(test)]
mod tests;
pub(super) mod variants;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slide {
    asset: i64,
    fill: bool,
    focus: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    asset: i64,
    start_ms: i64,
    frames: u32,
    focus: u8,
    speech: bool,
    text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Editor {
    Album {
        slides: Vec<Slide>,
        caption: String,
    },
    Photo {
        hero: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reveal: Option<crate::edit::Reveal>,
        name: String,
        collection: String,
        offset: i32,
        correction: i32,
        clips: Vec<Clip>,
    },
    Reel {
        brief: Brief,
    },
    Vlog {
        scope: Scope,
        title: String,
        seconds: u32,
        track: Option<String>,
        omit: Vec<i64>,
        titles: BTreeMap<String, String>,
    },
}

impl Editor {
    fn validate(
        &self,
        db: &Catalog,
        project: &TimelineScope,
        cache: Option<&FsPath>,
    ) -> Result<Option<Plan>> {
        let media = |id: &i64, kind: &str| project.sources.get(id).is_some_and(|s| s.kind == kind);
        let collection = |name: &str, kind: &str| {
            project
                .sources
                .values()
                .any(|s| s.collection == name && s.kind == kind)
        };
        let valid_scope = |scope: &Scope| {
            scope.valid()
                && scope.project == Some(project.project)
                && collection(&scope.collection, "video")
                && (scope.photos.is_empty() || collection(&scope.photos, "photo"))
        };
        match self {
            Self::Album { slides, caption } => {
                let mut ids = BTreeSet::new();
                ensure!(
                    project.kind == "album"
                        && (1..=10).contains(&slides.len())
                        && caption.chars().count() <= 2200
                        && slides.iter().all(|s| s.focus <= 100
                            && ids.insert(s.asset)
                            && media(&s.asset, "photo")),
                    "invalid carousel"
                );
            }
            Self::Photo {
                hero,
                reveal,
                name,
                collection: videos,
                offset,
                correction,
                clips,
            } => {
                ensure!(
                    project.kind == "photo"
                        && media(hero, "photo")
                        && collection(videos, "video")
                        && (-840..=840).contains(offset)
                        && (-1440..=1440).contains(correction)
                        && name.chars().count() <= 86
                        && clips.len() <= 6,
                    "invalid photo story"
                );
                ensure!(
                    clips
                        .iter()
                        .all(|c| media(&c.asset, "video") && c.text.len() <= 2048),
                    "invalid clip"
                );
                if !clips.is_empty() {
                    let clips = clips
                        .iter()
                        .map(|c| photos::Clip {
                            asset: c.asset,
                            start_ms: c.start_ms,
                            frames: c.frames,
                            speech: c.speech,
                            focus: c.focus.into(),
                        })
                        .collect();
                    let plan = photos::draft_plan(
                        db,
                        project.project,
                        cache,
                        (*hero, reveal.clone()),
                        if name.trim().is_empty() { "JPEG" } else { name },
                        videos,
                        clips,
                    )?;
                    return Ok(Some(plan));
                }
            }
            Self::Reel { brief: b } => {
                ensure!(
                    project.kind == "reel"
                        && valid_scope(&b.scope)
                        && media(&b.asset, "video")
                        && project.sources[&b.asset].collection == b.scope.collection
                        && b.focus <= 100
                        && (0..project.sources[&b.asset].duration).contains(&b.hook)
                        && b.cutaways.len() <= 200
                        && b.cutaways.iter().all(|id| media(id, "video"))
                        && b.omit.len() <= 512
                        && b.omit
                            .iter()
                            .all(|t| (0..project.sources[&b.asset].duration).contains(t)
                                && *t != b.hook),
                    "invalid reel"
                );
            }
            Self::Vlog {
                scope,
                title,
                seconds,
                track,
                omit,
                titles,
            } => {
                ensure!(
                    project.kind == "vlog"
                        && valid_scope(scope)
                        && title.chars().count() <= 80
                        && matches!(seconds, 120 | 180 | 300 | 420 | 540)
                        && track.as_ref().is_none_or(|t| !t.is_empty()
                            && t.len() <= 255
                            && !t.contains(['/', '\\'])
                            && !t.chars().any(char::is_control))
                        && omit.len() <= 512
                        && omit
                            .iter()
                            .all(|id| media(id, "video") || media(id, "photo"))
                        && titles.len() <= 64
                        && titles.iter().all(|(day, t)| day.parse::<i64>().is_ok()
                            && !t.trim().is_empty()
                            && t.len() <= 100
                            && !t.chars().any(char::is_control)),
                    "invalid chapters"
                );
            }
        }
        Ok(None)
    }
}

#[derive(Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Lock {
    Editor,
    Shots,
    Audio,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Document {
    version: i64,
    undo: Option<i64>,
    source: String,
    revisions: BTreeMap<i64, Option<String>>,
    editor: Option<Editor>,
    plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opening: Option<Design>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remotion: Option<crate::remotion::Selection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<Route>,
    locks: BTreeSet<Lock>,
}

pub(super) fn initial_story(db: &Catalog, scope: &TimelineScope, plan: Plan) -> Result<String> {
    let mut doc = Document {
        version: scope.version,
        source: digest(&scope.sources).map_err(|_| anyhow::anyhow!("source digest"))?,
        revisions: scope
            .sources
            .iter()
            .map(|(&id, s)| (id, s.revision.clone()))
            .collect(),
        ..Default::default()
    };
    if scope.kind == "album" {
        let editor = Editor::Album {
            caption: String::new(),
            slides: plan
                .shots
                .iter()
                .map(|s| Slide {
                    asset: s.asset,
                    fill: false,
                    focus: 50,
                })
                .collect(),
        };
        editor.validate(db, scope, None)?;
        doc.editor = Some(editor);
    } else {
        plan.validate(db)?;
        if scope.kind == "photo" {
            let (hero, clips) = plan.shots.split_last().unwrap();
            doc.editor = Some(Editor::Photo {
                hero: hero.asset,
                reveal: hero.reveal.clone(),
                name: plan.name.clone(),
                collection: scope.sources[&clips[0].asset].collection.clone(),
                offset: db.trip_events(scope.trip)?.offset,
                correction: 0,
                clips: clips
                    .iter()
                    .map(|s| Clip {
                        asset: s.asset,
                        start_ms: s.start_ms,
                        frames: s.frames,
                        focus: 50,
                        speech: false,
                        text: String::new(),
                    })
                    .collect(),
            });
        }
        doc.plan = Some(plan);
    }
    Ok(serde_json::to_string(&doc)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Edit { editor: Editor, plan: Option<Plan> },
    Plan(Plan),
    Opening(Option<Design>),
    Remotion(Option<crate::remotion::Selection>),
    Route(Option<Route>),
    Locks(BTreeSet<Lock>),
    Restore(i64),
    Reset,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    version: i64,
    source: String,
    change: Change,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preview {
    version: i64,
    source: String,
}

fn selected_plan(db: &Catalog, id: i64, data: &Preview) -> Web<(Plan, Option<Route>, u32)> {
    let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
    let doc = load(db, id, None)?;
    if scope.version != data.version
        || doc.source != data.source
        || digest(&scope.sources)? != data.source
    {
        return Err(StatusCode::CONFLICT);
    }
    let plan = doc.plan.ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
    let frames = plan
        .validate(db)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let route = doc.route.filter(|r| r.animation.is_some());
    if let Some(layer) = &route {
        layer.validate().map_err(|_| StatusCode::CONFLICT)?;
    }
    Ok((plan, route, frames))
}

#[derive(Serialize, PartialEq)]
struct PreviewInputs {
    director: Option<Vec<u8>>,
    inputs: crate::revision::Inputs,
    captions: String,
}

impl PreviewInputs {
    fn read(db: &Catalog, cache: &FsPath, plan: &Plan) -> Result<Self> {
        let director = match std::fs::read(cache.join("director.json")) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            director,
            inputs: crate::revision::Inputs::preview(db, cache, plan)?,
            captions: crate::revision::digest(crate::captions::timeline(db, plan)?)?,
        })
    }

    fn slug(&self, id: i64, data: &Preview, plan: &Plan) -> Web<String> {
        let hash = digest(&(id, data.version, &data.source, plan, self))?;
        Ok(format!("timeline-{}", &hash[..24]))
    }
}

pub(super) async fn preview(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(data): Json<Preview>,
) -> Web<Json<Value>> {
    use super::{direction, ideas::Config};
    use crate::{captions, render::Render};
    use std::fs;

    let path = app.path.clone();
    let cache = direction::cache(&app)?.to_owned();
    let (plan, route, frames, inputs, slug, locked, remotion) =
        tokio::task::spawn_blocking(move || -> Web<_> {
            let db = Catalog::read_view(&path).map_err(failed)?;
            let (plan, route, frames) = selected_plan(&db, id, &data)?;
            let inputs = PreviewInputs::read(&db, &cache, &plan).map_err(failed)?;
            let mut slug = inputs.slug(id, &data, &plan)?;
            if let Some(layer) = &route {
                slug = format!("timeline-{}", &digest(&("route-v1", slug, layer))?[..24]);
            }
            let doc = load(&db, id, None)?;
            if let Some(choice) = &doc.remotion {
                if !variants::available() {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                slug = format!(
                    "timeline-{}",
                    &digest(&("remotion-v1", slug, choice))?[..24]
                );
            }
            let locked = doc.locks.len() == 3;
            if locked {
                slug = format!(
                    "timeline-{}",
                    &digest(&(kit::VERSION, slug, &doc.opening))?[..24]
                );
            }
            Ok((
                plan,
                route,
                frames,
                inputs,
                slug,
                locked.then_some(data),
                doc.remotion,
            ))
        })
        .await
        .map_err(failed)??;
    let path = app.path.clone();
    let worker = app.clone();
    let family = slug.clone();
    let job = direction::schedule(app.clone(), family.clone(), move |cache| {
        let db = Catalog::read_view(&path)?;
        let root = cache.join("edits");
        fs::create_dir_all(&root)?;
        let stage = tempfile::tempdir_in(&root)?;
        let output = stage.path().join("preview");
        let file = stage.path().join("plan.json");
        fs::write(&file, serde_json::to_vec(&plan)?)?;
        if plan.shots.iter().any(|shot| shot.jpeg_digest.is_some()) {
            photos::stage_stills(&worker, &db.studio_items()?, &plan, stage.path()).map_err(
                |status| anyhow::anyhow!("could not prepare Lightroom export: {status}"),
            )?;
        }
        let cfg: Option<Config> = inputs
            .director
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()?;
        let face = cfg.as_ref().map_or(0, |c| c.caption_face);
        let font = cfg.as_ref().map(|c| c.caption_font.clone());
        let luts = plan.shots.iter().find_map(|s| match &s.look {
            crate::edit::Look::Lut { name, .. } => cfg
                .as_ref()?
                .luts
                .values()
                .find(|p| p.file_stem().is_some_and(|x| x == name.as_str()))
                .and_then(|p| p.parent())
                .map(FsPath::to_owned),
            _ => None,
        });
        Render {
            plan: file,
            cache: cache.to_owned(),
            output: output.clone(),
            masters: None,
            font: font.clone(),
            face,
            music: None,
            luts,
            finish: false,
            hd: false,
        }
        .render_bundle(
            &db,
            stage.path(),
            remotion.map(crate::remotion::Input::Studio),
        )?;
        if let Some(layer) = route {
            layer.composite(&output, frames)?;
        }
        if let Some(revision) = &locked {
            kit::seal(&db, id, revision, &output, cache, &worker.fonts)?;
        }
        if font.is_some() && !captions::timeline(&db, &plan)?.is_empty() {
            captions::Captions {
                folder: output.clone(),
                font,
                face,
                cues: None,
            }
            .run(&db)?;
        }
        ensure!(
            PreviewInputs::read(&db, cache, &plan)? == inputs,
            "preview inputs changed"
        );
        let dest = root.join(slug);
        ensure!(!dest.try_exists()?, "preview already exists");
        fs::rename(output, dest)?;
        Ok(())
    })?;
    super::projects::record(&app, Some(id), &family)?;
    Ok(job)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    version: Option<i64>,
}

fn load(db: &Catalog, id: i64, version: Option<i64>) -> Web<Document> {
    match db.timeline_document(id, version).map_err(failed)? {
        Some(s) => serde_json::from_str(&s).map_err(failed),
        None if version.is_none() => Ok(Document::default()),
        None => Err(StatusCode::NOT_FOUND),
    }
}

pub(super) fn animation(db: &Catalog, project: Option<i64>) -> Web<Option<Route>> {
    let Some(id) = project else { return Ok(None) };
    let doc = load(db, id, None)?;
    let Some(route) = doc.route.filter(|r| r.animation.is_some()) else {
        return Ok(None);
    };
    let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
    if doc.source != digest(&scope.sources)? {
        return Ok(None);
    }
    route.validate().map_err(|_| StatusCode::CONFLICT)?;
    Ok(Some(route))
}

fn inspect(db: &Catalog, id: i64, version: Option<i64>) -> Web<Value> {
    let document = load(db, id, version)?;
    let history = db.timeline_history(id).map_err(failed)?;
    let annotated = db.annotated_versions(id).map_err(failed)?;
    let Ok(scope) = db.timeline_scope(id) else {
        if version.is_none() {
            return Err(StatusCode::CONFLICT);
        }
        return Ok(
            json!({"version":db.project_version(id).map_err(failed)?, "source":null, "stale":true, "history":history, "draft":document}),
        );
    };
    let source = digest(&scope.sources)?;
    Ok(json!({"version":scope.version,"source":source,
        "namespace":db.studio_namespace().map_err(failed)?,
        "stale":document.version!=0 && document.source!=source,
        "draft":document,"history":history,"annotated":annotated}))
}

fn prepare(
    db: &Catalog,
    id: i64,
    patch: Patch,
    cache: Option<&FsPath>,
) -> Web<(TimelineScope, Document)> {
    let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
    let source = digest(&scope.sources)?;
    if patch.version != scope.version || patch.source != source {
        return Err(StatusCode::CONFLICT);
    }
    let mut doc = load(db, id, None)?;
    let old = json!(doc);
    let original_timing = doc
        .plan
        .as_ref()
        .map(crate::timing::Timing::new)
        .unwrap_or_default();
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    let unlock = matches!(patch.change, Change::Locks(_));
    if doc.version != 0
        && doc.source != source
        && !matches!(patch.change, Change::Reset | Change::Locks(_))
    {
        return Err(StatusCode::CONFLICT);
    }
    let mut undo =
        (doc.plan.is_some() || doc.editor.is_some() || doc.route.is_some()).then_some(doc.version);
    match patch.change {
        Change::Edit { editor, plan } => {
            let generated = editor.validate(db, &scope, cache).map_err(|_| invalid)?;
            if plan.is_some() && matches!(editor, Editor::Album { .. } | Editor::Photo { .. }) {
                return Err(invalid);
            }
            doc.editor = Some(editor);
            doc.plan = generated.or(plan);
        }
        Change::Plan(plan) => doc.plan = Some(plan),
        Change::Opening(opening) => {
            if doc.plan.is_none() {
                return Err(invalid);
            }
            doc.opening = opening;
        }
        Change::Remotion(choice) => doc.remotion = choice,
        Change::Route(route) => doc.route = route,
        Change::Locks(locks) => {
            if let Some(plan) = &mut doc.plan
                && locks.contains(&Lock::Audio)
                && !doc.locks.contains(&Lock::Audio)
                && !matches!(
                    plan.sound.cleanup,
                    None | Some(crate::sound::cleanup::Mode::Off)
                )
            {
                let cache = cache.ok_or(invalid)?;
                let profile =
                    crate::sound::cleanup::Profile::read(db, cache, plan).map_err(failed)?;
                plan.sound.cleanup_lock = Some(
                    crate::revision::Inputs::speech_lock(cache, plan, profile.as_ref())
                        .map_err(failed)?,
                );
            }
            doc.locks = locks;
        }
        Change::Restore(version) => {
            let prior = load(db, id, Some(version))?;
            if prior.source != source {
                return Err(StatusCode::CONFLICT);
            }
            if doc.undo == Some(version) {
                undo = prior.undo;
            }
            doc.plan = prior.plan;
            doc.opening = prior.opening;
            doc.remotion = prior.remotion;
            doc.editor = prior.editor;
            doc.route = prior.route;
        }
        Change::Reset => {
            undo = None;
            doc.editor = None;
            doc.plan = None;
            doc.opening = None;
            doc.remotion = None;
            doc.route = None;
        }
    }
    // Restore and undo copy historical plans, but keep the current locks.
    if !doc.locks.contains(&Lock::Audio)
        && let Some(plan) = &mut doc.plan
    {
        plan.sound.cleanup_lock = None;
    }
    if !unlock {
        let new = json!(doc);
        let route_changed = old["route"] != new["route"];
        if old["editor"] != new["editor"]
            || old["plan"] != new["plan"]
            || old["opening"] != new["opening"]
            || old["remotion"] != new["remotion"]
            || route_changed
            || doc.source != source
        {
            doc.undo = undo;
        }
        for lock in &doc.locks {
            let changed = match lock {
                Lock::Editor => old["editor"] != new["editor"] || route_changed,
                Lock::Shots => {
                    old["plan"]["shots"] != new["plan"]["shots"]
                        || old["opening"] != new["opening"]
                        || old["remotion"] != new["remotion"]
                        || route_changed
                }
                Lock::Audio => {
                    old["plan"]["audio"] != new["plan"]["audio"]
                        || old["plan"]["sound"] != new["plan"]["sound"]
                }
            };
            if changed {
                return Err(StatusCode::CONFLICT);
            }
        }
        if let Some(route) = &doc.route
            && (scope.kind == "album" || route.validate().is_err())
        {
            return Err(invalid);
        }
        if let Some(choice) = &doc.remotion {
            let plan = doc.plan.as_ref().ok_or(invalid)?;
            if doc.opening.is_some() || doc.route.as_ref().is_some_and(|r| r.animation.is_some()) {
                return Err(invalid);
            }
            choice
                .design
                .validate(plan.validate(db).map_err(|_| invalid)?)
                .map_err(|_| invalid)?;
        }
        if let Some(plan) = &doc.plan {
            if scope.kind == "album"
                || !plan
                    .shots
                    .iter()
                    .map(|s| s.asset)
                    .chain(plan.audio.iter().map(|a| a.asset))
                    .all(|id| {
                        scope
                            .sources
                            .get(&id)
                            .is_some_and(|s| matches!(s.kind.as_str(), "photo" | "video"))
                    })
            {
                return Err(invalid);
            }
            plan.validate(db).map_err(|_| invalid)?;
            if doc.locks.contains(&Lock::Audio)
                && (!plan.audio.is_empty()
                    || !plan.sound.layers.is_empty()
                    || plan.sound.voice.is_some())
                && crate::timing::Timing::new(plan) != original_timing
            {
                return Err(StatusCode::CONFLICT);
            }
            if let Some(voice) = &plan.sound.voice {
                voice.stamp(cache.ok_or(invalid)?).map_err(|_| invalid)?;
            }
        }
        let mut ids = BTreeSet::new();
        if let Some(plan) = &doc.plan {
            ids.extend(plan.shots.iter().map(|s| s.asset));
            ids.extend(plan.audio.iter().map(|a| a.asset));
            for shot in &plan.shots {
                if let Some(finish) = &shot.finish
                    && let crate::finishing::Target::Jpeg { id, revision } = &finish.settings.target
                {
                    if !scope
                        .sources
                        .get(id)
                        .is_some_and(|s| s.kind == "photo" && &s.revision == revision)
                    {
                        return Err(invalid);
                    }
                    ids.insert(*id);
                }
            }
        }
        match &doc.editor {
            Some(Editor::Album { slides, .. }) => ids.extend(slides.iter().map(|s| s.asset)),
            Some(Editor::Reel { brief }) => {
                ids.insert(brief.asset);
                ids.extend(&brief.cutaways);
            }
            Some(Editor::Vlog { omit, .. }) => ids.extend(omit),
            Some(Editor::Photo { hero, clips, .. }) => {
                ids.insert(*hero);
                ids.extend(clips.iter().map(|c| c.asset));
            }
            None => (),
        }
        doc.revisions = ids
            .into_iter()
            .map(|id| (id, scope.sources[&id].revision.clone()))
            .collect();
        doc.source = source;
    } else if doc.version == 0 {
        doc.source = source;
    }
    doc.version = scope.version + 1;
    Ok((scope, doc))
}

fn append(db: &Catalog, scope: &TimelineScope, doc: &Document) -> Web<Value> {
    db.append_timeline(scope, &serde_json::to_string(doc).map_err(failed)?)
        .map_err(|_| StatusCode::CONFLICT)?;
    Ok(json!(doc))
}

pub(super) async fn read(
    State(app): State<App>,
    Path(id): Path<i64>,
    Query(q): Query<Selection>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        inspect(&db, id, q.version).map(Json)
    })
    .await
    .map_err(failed)?
}

pub(super) async fn patch(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(data): Json<Patch>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        review::validate_opening(&app, &data)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let locks_only = matches!(data.change, Change::Locks(_));
        let (scope, doc) = prepare(&db, id, data, app.options.cache.as_deref())?;
        if !locks_only {
            variants::verify(&app, &db, &doc)?;
        }
        drop(db);
        let db = app.db.lock().map_err(failed)?;
        append(&db, &scope, &doc).map(Json)
    })
    .await
    .map_err(failed)?
}
