use super::{App, Web, failed, slate};
use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, Uri},
};
use cinebase_catalog::{Catalog, JournalWrite};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod metrics;
use metrics::Metrics;

#[cfg(test)]
mod tests;

#[derive(Default, Deserialize, Serialize)]
struct Journal {
    references: BTreeMap<i64, Reference>,
    calendar: BTreeMap<String, Publication>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    title: String,
    url: String,
    asset: Option<i64>,
    opening: Opening,
    hook: String,
    seconds: Vec<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Opening {
    Speech,
    Photo,
    Scene,
}

#[derive(Deserialize, Serialize)]
struct Publication {
    reference: i64,
    title: String,
    day: String,
    published: bool,
    metrics: Metrics,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    revision: i64,
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Add {
        reference: Reference,
        authorized: bool,
    },
    Remove {
        reference: i64,
    },
    Plan {
        reference: i64,
        title: String,
        day: String,
    },
    Schedule {
        id: String,
        day: String,
        published: bool,
    },
    Delete {
        id: String,
    },
    Import {
        data: String,
    },
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.contains(char::is_control)
}

fn link(value: &str) -> bool {
    value.len() <= 2048
        && value.starts_with("https://")
        && !value.contains(['\\', ' '])
        && value.parse::<Uri>().is_ok_and(|uri| {
            uri.authority().is_some_and(|a| {
                !a.as_str().contains('@')
                    && a.host().split('.').all(|label| {
                        !label.is_empty()
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    && (a.as_str() == a.host() || a.port_u16().is_some_and(|port| port > 0))
            })
        })
}

fn date(value: &str) -> bool {
    value.len() == 10
        && !value.starts_with("0000")
        && time::Date::parse(
            value,
            &time::format_description::well_known::Iso8601::DEFAULT,
        )
        .is_ok_and(|day| day.to_string() == value)
}

const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

impl Journal {
    fn apply(&mut self, trip: i64, edit: Edit) -> Web<Option<i64>> {
        match edit.change {
            Change::Add {
                reference: r,
                authorized,
            } => {
                if self.references.len() >= 500
                    || !text(&r.title, 100)
                    || !text(&r.hook, 240)
                    || (r.url.is_empty() && r.asset.is_none())
                    || (!r.url.is_empty() && !link(&r.url))
                    || (r.asset.is_some() && !authorized)
                    || !(2..=30).contains(&r.seconds.len())
                    || !r.seconds.iter().all(|s| (1..=3600).contains(s))
                {
                    return Err(INVALID);
                }
                let asset = r.asset;
                self.references.insert(edit.revision + 1, r);
                return Ok(asset);
            }
            Change::Remove { reference } => {
                if self.calendar.values().any(|p| p.reference == reference)
                    || self.references.remove(&reference).is_none()
                {
                    return Err(INVALID);
                }
            }
            Change::Plan {
                reference,
                title,
                day,
            } => {
                if self.calendar.len() >= 1000
                    || !text(&title, 100)
                    || !date(&day)
                    || !self.references.contains_key(&reference)
                {
                    return Err(INVALID);
                }
                self.calendar.insert(
                    format!("{trip}-{}", edit.revision + 1),
                    Publication {
                        reference,
                        title,
                        day,
                        published: false,
                        metrics: Metrics::default(),
                    },
                );
            }
            Change::Schedule { id, day, published } => {
                let post = self.calendar.get_mut(&id).ok_or(INVALID)?;
                if !date(&day) || (!published && post.metrics != Metrics::default()) {
                    return Err(INVALID);
                }
                post.day = day;
                post.published = published;
            }
            Change::Delete { id } => {
                self.calendar.remove(&id).ok_or(INVALID)?;
            }
            Change::Import { data } => {
                metrics::import(&data, &mut self.calendar)?;
            }
        }
        Ok(None)
    }
}

#[derive(Serialize)]
struct Candidate {
    asset: i64,
    event: i64,
    start: i64,
    end: i64,
    speech: bool,
    jpeg: bool,
    accepted: bool,
}

#[derive(Serialize)]
pub(super) struct View {
    revision: i64,
    journal: Journal,
    candidates: Vec<Candidate>,
}

fn read(db: &Catalog, trip: i64) -> Web<(i64, Journal)> {
    let (revision, document) = db
        .publication_journal(trip)
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let journal = document
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .unwrap_or_default();
    Ok((revision, journal))
}

fn view(db: &Catalog, trip: i64) -> Web<View> {
    let (revision, journal) = read(db, trip)?;
    let index = db.trip_events(trip).map_err(failed)?;
    let culls: BTreeMap<_, _> = db
        .culls(trip)
        .map_err(failed)?
        .into_iter()
        .map(|c| (c.info.asset, c))
        .collect();
    let excluded: BTreeSet<_> = journal
        .references
        .values()
        .filter_map(|r| r.asset)
        .collect();
    let mut candidates = Vec::new();
    for event in index.events {
        for s in event.sources {
            if excluded.contains(&s.asset) {
                continue;
            }
            if let Some((start, end, speech, accepted)) = slate::range(&s, culls.get(&s.asset)) {
                candidates.push(Candidate {
                    asset: s.asset,
                    event: event.id,
                    start,
                    end,
                    speech,
                    jpeg: s.jpeg,
                    accepted,
                });
            }
        }
    }
    Ok(View {
        revision,
        journal,
        candidates,
    })
}

fn save(db: &mut Catalog, trip: i64, edit: Edit) -> Web<i64> {
    let (revision, mut journal) = read(db, trip)?;
    if revision != edit.revision {
        return Err(StatusCode::CONFLICT);
    }
    let attachment = journal.apply(trip, edit)?;
    let document = serde_json::to_string(&journal).map_err(failed)?;
    match db
        .save_publication_journal(trip, revision, &document, attachment)
        .map_err(failed)?
    {
        JournalWrite::Saved => Ok(revision + 1),
        JournalWrite::Conflict => Err(StatusCode::CONFLICT),
        JournalWrite::InvalidAttachment => Err(INVALID),
    }
}

pub(super) async fn list(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<View>> {
    tokio::task::spawn_blocking(move || {
        let db = app.db.lock().map_err(failed)?;
        view(&db, trip).map(Json)
    })
    .await
    .map_err(failed)?
}

pub(super) async fn update(
    State(app): State<App>,
    Path(trip): Path<i64>,
    Json(edit): Json<Edit>,
) -> Web<Json<i64>> {
    tokio::task::spawn_blocking(move || {
        let mut db = app.db.lock().map_err(failed)?;
        save(&mut db, trip, edit).map(Json)
    })
    .await
    .map_err(failed)?
}
