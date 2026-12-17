use super::{Change, Patch, load, prepare};
use crate::studio::{App, Web, direction::cache, failed, graphics};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use cinebase_catalog::Catalog;
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

mod copies;
#[cfg(test)]
mod tests;

pub(in crate::studio) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/preferences.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../web/preferences.js"),
                )
            }),
        )
        .route(
            "/timeline-review.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../web/timeline-review.js"),
                )
            }),
        )
        .route(
            "/api/projects/{id}/timeline/preview",
            post(preview).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route(
            "/api/projects/{id}/timeline/{version}/notes",
            get(notes).post(append).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/projects/{id}/timeline/{version}/review", post(render))
        .route("/review/{key}", get(movie))
}

pub(super) fn validate_opening(app: &App, patch: &Patch) -> Web<()> {
    if let Change::Opening(Some(design)) = &patch.change {
        design
            .timeline_scene(cache(app)?, &app.fonts, true)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    }
    Ok(())
}

async fn preview(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(patch): Json<Patch>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        if !matches!(patch.change, Change::Plan(_) | Change::Opening(_)) {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        validate_opening(&app, &patch)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let (_, doc) = prepare(&db, id, patch, app.options.cache.as_deref())?;
        super::variants::verify(&app, &db, &doc)?;
        Ok(Json(json!(doc)))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    frame: u32,
    text: String,
}

fn annotations(db: &Catalog, id: i64, version: i64, note: Option<Note>) -> Web<Json<Value>> {
    let plan = load(db, id, Some(version))?
        .plan
        .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
    if let Some(note) = note {
        let text = note.text.trim();
        if note.frame >= plan.shots.iter().map(|s| s.play_frames()).sum::<u32>()
            || text.is_empty()
            || text.chars().count() > 500
            || text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        db.add_timeline_note(id, version, note.frame, text)
            .map_err(failed)?;
    }
    Ok(Json(json!(db.timeline_notes(id, version).map_err(failed)?)))
}

async fn notes(State(app): State<App>, Path((id, version)): Path<(i64, i64)>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        annotations(&db, id, version, None)
    })
    .await
    .map_err(failed)?
}

async fn append(
    State(app): State<App>,
    Path((id, version)): Path<(i64, i64)>,
    Json(note): Json<Note>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = app.db.lock().map_err(failed)?;
        annotations(&db, id, version, Some(note))
    })
    .await
    .map_err(failed)?
}

async fn render(State(app): State<App>, Path((id, version)): Path<(i64, i64)>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let _guard = app
            .reviewing
            .try_lock()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let doc = load(&db, id, Some(version))?;
        let scope = db.timeline_scope(id).map_err(|_| StatusCode::CONFLICT)?;
        if doc.source != super::digest(&scope.sources)? {
            return Err(StatusCode::CONFLICT);
        }
        let mut plan = doc.plan.ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        let cache = cache(&app)?;
        crate::finishing::resolve(&db, &mut plan, cache, Some(&cache.join("luts")))
            .map_err(failed)?;
        let portrait = scope.kind != "vlog";
        let scene = doc
            .opening
            .map(|design| design.timeline_scene(cache, &app.fonts, portrait))
            .transpose()
            .map_err(failed)?;
        let stills = tempfile::tempdir().map_err(failed)?;
        if plan.shots.iter().any(|shot| shot.jpeg_digest.is_some()) {
            crate::studio::photos::stage_stills(
                &app,
                &db.studio_items().map_err(failed)?,
                &plan,
                stills.path(),
            )?;
        }
        let key = copies::make(
            &db,
            cache,
            &plan,
            scene.as_ref(),
            doc.route.as_ref(),
            portrait,
            stills.path(),
        )
        .map_err(failed)?;
        Ok(Json(json!({"url":format!("/review/{key}")})))
    })
    .await
    .map_err(failed)?
}

async fn movie(State(app): State<App>, Path(key): Path<String>, req: Request) -> Web<Response> {
    let dir = cache(&app)?.join("review");
    let path = dir.join(format!("{key}.mp4"));
    if key.len() != 64
        || !key.bytes().all(|c| c.is_ascii_hexdigit())
        || !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(failed)?
        .into_response())
}
