use super::{App, Preview, Web, failed, photos, selected_plan};
use crate::{
    captions,
    remotion::{Design, module},
    revision,
    studio::direction::cache,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{StatusCode, header},
    routing::{get, post},
};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::Path as FsPath, process::Command};

pub(in crate::studio) fn routes() -> Router<App> {
    Router::new().route("/openings.js", get(script)).route(
        "/api/v1/projects/{id}/openings",
        post(preview).layer(DefaultBodyLimit::max(8192)),
    )
}

async fn script() -> Web<impl axum::response::IntoResponse> {
    let path = module().join("node_modules/.openings.js");
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CONTENT_TYPE, "text/javascript")], bytes))
}

pub(super) fn available() -> bool {
    let dir = module();
    fs::read_to_string(dir.join("node_modules/.browser-path"))
        .is_ok_and(|browser| FsPath::new(&browser).is_file())
        && dir.join("render.ts").is_file()
        && Command::new("node")
            .env_remove("NODE_OPTIONS")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    revision: Preview,
    design: Design,
}

#[derive(Serialize)]
struct Projection {
    frames: u32,
    props: Value,
    fingerprint: String,
}

pub(super) fn verify(app: &App, db: &Catalog, doc: &super::Document) -> Web<()> {
    let Some(choice) = &doc.remotion else {
        return Ok(());
    };
    let plan = doc.plan.as_ref().ok_or(StatusCode::CONFLICT)?;
    let projection = resolve(app, db, plan, &choice.design).map_err(|status| {
        if status == StatusCode::UNPROCESSABLE_ENTITY {
            StatusCode::CONFLICT
        } else {
            status
        }
    })?;
    if projection.fingerprint != choice.fingerprint {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

fn project(
    app: &App,
    db: &Catalog,
    id: i64,
    revision: &Preview,
    design: &Design,
) -> Web<Projection> {
    let (plan, route, _) = selected_plan(db, id, revision)?;
    if route.is_some() || super::load(db, id, None)?.opening.is_some() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    resolve(app, db, &plan, design)
}

fn resolve(app: &App, db: &Catalog, plan: &super::Plan, design: &Design) -> Web<Projection> {
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    let frames = plan.validate(db).map_err(|_| invalid)?;
    design.validate(frames).map_err(|_| invalid)?;
    let stage = tempfile::tempdir().map_err(failed)?;
    if plan.shots.iter().any(|shot| shot.jpeg_digest.is_some()) {
        photos::stage_stills(app, &db.studio_items().map_err(failed)?, plan, stage.path())?;
    }
    let cues = captions::timeline(db, plan).map_err(failed)?;
    let props = design
        .props(db, cache(app)?, plan, stage.path(), &cues)
        .map_err(|_| invalid)?;
    let fingerprint = revision::digest((design, &props)).map_err(failed)?;
    Ok(Projection {
        frames,
        props,
        fingerprint,
    })
}

async fn preview(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(request): Json<Request>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let projection = project(&app, &db, id, &request.revision, &request.design)?;
        Ok(Json(serde_json::json!({"version":1, "fps":crate::edit::FPS, "frames":projection.frames,
            "props":projection.props, "fingerprint":projection.fingerprint, "renderer":available()})))
    }).await.map_err(failed)?
}
