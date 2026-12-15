use super::{App, Web, cut_file, direction, failed};
use crate::{edit::Plan, sound::voice};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use cinebase_catalog::Catalog;
use serde::Deserialize;
use std::fs;

#[derive(Deserialize)]
pub(super) struct Position {
    at_frame: u32,
}

pub(super) async fn upload(
    State(app): State<App>,
    Path(source): Path<String>,
    Query(position): Query<Position>,
    wav: Bytes,
) -> Web<Json<voice::Take>> {
    tokio::task::spawn_blocking(move || {
        let cache = direction::cache(&app)?;
        let file = cut_file(cache, &source, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
        let plan: Plan =
            serde_json::from_slice(&fs::read(file).map_err(failed)?).map_err(failed)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        if position.at_frame >= plan.validate(&db).map_err(failed)?
            || source.starts_with("music-")
            || source.starts_with("graphics-")
        {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        voice::store(cache, &source, position.at_frame, &wav)
            .map(Json)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
    })
    .await
    .map_err(failed)?
}

pub(super) async fn audio(
    State(app): State<App>,
    Path((source, take)): Path<(String, String)>,
) -> Web<Response> {
    tokio::task::spawn_blocking(move || {
        let cache = direction::cache(&app)?;
        cut_file(cache, &source, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
        let data = voice::read(cache, &source, &take).map_err(|_| StatusCode::NOT_FOUND)?;
        Ok(([(header::CONTENT_TYPE, "audio/wav")], data).into_response())
    })
    .await
    .map_err(failed)?
}
