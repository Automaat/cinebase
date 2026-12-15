use super::{App, Json, Path, State, StatusCode, Web, failed};
use cinebase_catalog::events::{EventEdit, EventIndex, labels::LabelKind};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub(super) struct Timeline {
    #[serde(flatten)]
    index: EventIndex,
    map: Vec<(i64, f64, f64)>,
    species: Vec<&'static str>,
    places: Vec<&'static str>,
}

// Project onto a local plane. Never send absolute coordinates to clients.
fn project(index: &EventIndex) -> Vec<(i64, f64, f64)> {
    let mut fixes = index
        .events
        .iter()
        .flat_map(|e| &e.sources)
        .filter_map(|s| Some((s.asset, s.gps?)));
    let Some((_, [lat, lon])) = fixes.clone().next() else {
        return Vec::new();
    };
    let mut points = Vec::new();
    let (mut left, mut right, mut bottom, mut top) = (0_f64, 0_f64, 0_f64, 0_f64);
    for (asset, [y, x]) in &mut fixes {
        let x = ((x - lon + 180.).rem_euclid(360.) - 180.) * lat.to_radians().cos();
        let y = y - lat;
        left = left.min(x);
        right = right.max(x);
        top = top.max(y);
        bottom = bottom.min(y);
        points.push((asset, x, y));
    }
    let scale = ((right - left) / 280.)
        .max((top - bottom) / 120.)
        .max(f64::EPSILON);
    for (_, x, y) in &mut points {
        *x = 160. + (*x - (left + right) / 2.) / scale;
        *y = 80. - (*y - (bottom + top) / 2.) / scale;
    }
    points
}

pub(super) async fn list(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<Timeline>> {
    tokio::task::spawn_blocking(move || {
        let index = app
            .db
            .lock()
            .map_err(failed)?
            .trip_events(trip)
            .map_err(|_| StatusCode::NOT_FOUND)?;
        Ok(Json(Timeline {
            species: LabelKind::Species.choices().collect(),
            places: LabelKind::Place.choices().collect(),
            map: project(&index),
            index,
        }))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    revision: String,
    asset: i64,
    edit: EventEdit,
}

pub(super) async fn edit(
    State(app): State<App>,
    Path(trip): Path<i64>,
    Json(change): Json<Change>,
) -> Web<Json<()>> {
    tokio::task::spawn_blocking(move || {
        app.db
            .lock()
            .map_err(failed)?
            .edit_event(trip, &change.revision, change.asset, change.edit)
            .map_err(|_| StatusCode::CONFLICT)?;
        Ok(Json(()))
    })
    .await
    .map_err(failed)?
}
