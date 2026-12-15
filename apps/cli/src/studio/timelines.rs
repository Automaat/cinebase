use super::{
    App, Web,
    direction::{
        digest,
        planner::{Brief, Scope},
    },
    failed,
    ideas::shot,
};
use crate::edit::{FPS, Look, Plan, Sound};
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

#[cfg(test)]
mod tests;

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
    fn validate(&self, project: &TimelineScope) -> Result<Option<Plan>> {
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
                let mut plan = Plan {
                    version: 1,
                    name: if name.trim().is_empty() {
                        "JPEG".into()
                    } else {
                        name.clone()
                    },
                    shots: vec![],
                    audio: vec![],
                };
                let mut at = 0;
                for c in clips {
                    ensure!(
                        media(&c.asset, "video")
                            && project.sources[&c.asset].collection == *videos
                            && c.text.len() <= 2048
                            && c.focus <= 100
                            && c.frames <= 12 * FPS,
                        "invalid clip"
                    );
                    let mut s = shot(c.asset, c.start_ms, c.frames, Look::Native);
                    s.focus_x = f32::from(c.focus) / 100.;
                    plan.shots.push(s);
                    if c.speech {
                        plan.audio.push(Sound {
                            asset: c.asset,
                            start_ms: c.start_ms,
                            at_frame: at,
                            frames: c.frames,
                            gain_db: 0.,
                            speech: true,
                        });
                    }
                    at += c.frames;
                }
                let mut still = shot(*hero, 0, 4 * FPS, Look::Native);
                still.fit = true;
                still.fade_out = true;
                plan.shots.push(still);
                return Ok(Some(plan));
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
    source: String,
    revisions: BTreeMap<i64, Option<String>>,
    editor: Option<Editor>,
    plan: Option<Plan>,
    locks: BTreeSet<Lock>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Edit { editor: Editor, plan: Option<Plan> },
    Plan(Plan),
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

fn inspect(db: &Catalog, id: i64, version: Option<i64>) -> Web<Value> {
    let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
    let document = load(db, id, version)?;
    let source = digest(&scope.sources)?;
    let history = db.timeline_history(id).map_err(failed)?;
    Ok(json!({"version":scope.version,"source":source,
        "stale":document.version!=0 && document.source!=source,
        "draft":document,"history":history}))
}

fn apply(db: &Catalog, id: i64, patch: Patch) -> Web<Value> {
    let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
    let source = digest(&scope.sources)?;
    if patch.version != scope.version || patch.source != source {
        return Err(StatusCode::CONFLICT);
    }
    let mut doc = load(db, id, None)?;
    let old = json!(doc);
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    let unlock = matches!(patch.change, Change::Locks(_));
    if doc.version != 0
        && doc.source != source
        && !matches!(patch.change, Change::Reset | Change::Locks(_))
    {
        return Err(StatusCode::CONFLICT);
    }
    match patch.change {
        Change::Edit { editor, plan } => {
            let generated = editor.validate(&scope).map_err(|_| invalid)?;
            if plan.is_some() && matches!(editor, Editor::Album { .. } | Editor::Photo { .. }) {
                return Err(invalid);
            }
            doc.editor = Some(editor);
            doc.plan = generated.or(plan);
        }
        Change::Plan(plan) => doc.plan = Some(plan),
        Change::Locks(locks) => doc.locks = locks,
        Change::Restore(version) => {
            let prior = load(db, id, Some(version))?;
            if prior.source != source {
                return Err(StatusCode::CONFLICT);
            }
            doc.plan = prior.plan;
            doc.editor = prior.editor;
        }
        Change::Reset => {
            doc.editor = None;
            doc.plan = None;
        }
    }
    if !unlock {
        let new = json!(doc);
        for lock in &doc.locks {
            let changed = match lock {
                Lock::Editor => old["editor"] != new["editor"],
                Lock::Shots => old["plan"]["shots"] != new["plan"]["shots"],
                Lock::Audio => old["plan"]["audio"] != new["plan"]["audio"],
            };
            if changed {
                return Err(StatusCode::CONFLICT);
            }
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
        }
        let mut ids = BTreeSet::new();
        if let Some(plan) = &doc.plan {
            ids.extend(plan.shots.iter().map(|s| s.asset));
            ids.extend(plan.audio.iter().map(|a| a.asset));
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
    db.append_timeline(&scope, &serde_json::to_string(&doc).map_err(failed)?)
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
        let db = app.db.lock().map_err(failed)?;
        apply(&db, id, data).map(Json)
    })
    .await
    .map_err(failed)?
}
