use super::{App, Web, failed, ideas::shot, timelines};
use crate::edit::{FPS, Look, Plan, Reveal, Sound};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use cinebase_catalog::{
    Catalog, Cull, CullFlag, Project,
    events::{EventIndex, EventSource},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Format {
    Cinematic,
    Photo,
    Travel,
    BehindScenes,
    Vlog,
    Carousel,
    Sequence,
}

use Format::*;

impl Format {
    fn profile(self) -> (&'static str, &'static str, &'static str, usize, u32) {
        match self {
            Cinematic => (
                "reel",
                "Filmowa rolka",
                "Zacznij od ruchu i zmieniaj perspektywę.",
                5,
                2,
            ),
            Photo => (
                "photo",
                "Historia zdjęcia",
                "Co wydarzyło się tuż przed zdjęciem?",
                4,
                4,
            ),
            Travel => (
                "reel",
                "Opowieść z drogi",
                "Pokaż, jak zmienia się otoczenie po drodze.",
                6,
                5,
            ),
            BehindScenes => (
                "reel",
                "Za kulisami",
                "Zestaw przygotowania z efektem końcowym.",
                3,
                6,
            ),
            Vlog => (
                "vlog",
                "Vlog z rozdziałami",
                "Otwórz dziennik podróży od pierwszego wydarzenia.",
                12,
                10,
            ),
            Carousel => (
                "album",
                "Karuzela zdjęć",
                "Zacznij od okładki i rozwiń serię w szczegółach.",
                8,
                0,
            ),
            Sequence => (
                "reel",
                "Seria relacji",
                "Krótkie momenty, jeden po drugim.",
                3,
                3,
            ),
        }
    }
}

#[derive(Serialize)]
struct Beat {
    event: i64,
    asset: i64,
    camera: usize,
    start_ms: i64,
    frames: u32,
    jpeg: bool,
    audio: bool,
    speech: bool,
    accepted: bool,
    recent: bool,
    chapter: Option<String>,
}

#[derive(Serialize)]
struct Story {
    format: Format,
    title: &'static str,
    hook: String,
    beats: Vec<Beat>,
    gaps: BTreeMap<i64, Vec<&'static str>>,
}

#[derive(Serialize)]
pub(super) struct Slate {
    revision: String,
    stories: Vec<Story>,
    recent: Vec<(i64, Vec<i64>)>,
}

struct Take<'a> {
    source: &'a EventSource,
    camera: usize,
    event: i64,
    start: i64,
    end: i64,
    accepted: bool,
    speech: bool,
    recent: Option<usize>,
    uses: usize,
}

pub(super) fn range(s: &EventSource, cull: Option<&Cull>) -> Option<(i64, i64, bool, bool)> {
    if cull.is_some_and(|c| {
        matches!(
            c.effective(),
            CullFlag::Reject | CullFlag::AudioOnly | CullFlag::Duplicate | CullFlag::Alternative
        )
    }) {
        return None;
    }
    if s.jpeg {
        return Some((0, 4000, false, cull.is_some_and(|c| c.decision.is_some())));
    }
    let (start, end, speech, accepted) = if let Some(c) = cull {
        (
            c.info.start_ms,
            c.info.end_ms,
            c.info.speech,
            c.decision.is_some_and(|d| {
                matches!(d, CullFlag::Best | CullFlag::Keeper | CullFlag::Highlight)
            }),
        )
    } else if let Some(q) = &s.quote {
        (q.start_ms, q.end_ms, true, false)
    } else {
        (
            s.broll.as_ref().map_or(0, |b| b.start_ms),
            s.broll.as_ref().map_or(s.duration_ms, |b| b.end_ms),
            false,
            false,
        )
    };
    let end = end.min(s.duration_ms);
    (start >= 0 && end.saturating_sub(start) >= 34).then_some((start, end, speech, accepted))
}

impl Take<'_> {
    fn at(&self) -> Option<i64> {
        self.source.utc_ms.map(|ms| ms.saturating_add(self.start))
    }

    fn duration_before(&self, reveal: Option<i64>) -> i64 {
        let duration = self.end - self.start;
        self.at().zip(reveal).map_or(duration, |(start, end)| {
            duration.min(end.saturating_sub(start))
        })
    }
}

fn choose(format: Format, takes: &mut [Take<'_>], index: &EventIndex) -> Option<Story> {
    let (_, title, prompt, limit, seconds) = format.profile();
    let minimum = if format == Cinematic { 1 } else { 2 };
    let mut picked: Vec<usize> = Vec::new();
    let mut events = BTreeSet::new();
    let mut cameras = BTreeSet::new();
    // Undated footage remains eligible when the clock cannot establish order.
    let earliest = takes
        .iter()
        .filter(|t| !t.source.jpeg)
        .min_by_key(|t| t.at());
    for pos in 0..limit {
        let photo = format == Carousel || (format == Photo && pos == 0);
        let first = picked.first().map(|&i| &takes[i]);
        let next = takes
            .iter()
            .enumerate()
            .filter(|(i, t)| !picked.contains(i) && t.source.jpeg == photo)
            .filter(|(_, t)| {
                if format != Photo {
                    true
                } else if let Some(hero) = first {
                    t.duration_before(hero.at()) >= 34
                        && (pos < 2 || t.source.collection == takes[picked[1]].source.collection)
                } else {
                    earliest.is_some_and(|clip| clip.duration_before(t.at()) >= 34)
                }
            })
            .filter(|(_, t)| t.recent.is_none() || pos < minimum)
            .min_by_key(|(_, t)| {
                let companion =
                    first.is_some_and(|a| a.source.simultaneous.contains(&t.source.asset));
                let same_event = first.is_some_and(|a| a.event == t.event);
                let timing = first
                    .and_then(|a| a.at().zip(t.at()))
                    .map(|(a, b)| (b > a, a.abs_diff(b)));
                (
                    t.recent.map(|n| 8 - n).unwrap_or_default(),
                    match format {
                        Photo => !same_event,
                        BehindScenes if pos == 0 => t.source.simultaneous.is_empty(),
                        BehindScenes => !companion,
                        Travel | Vlog => events.contains(&t.event),
                        _ => false,
                    },
                    if format == Photo {
                        timing.unwrap_or((true, u64::MAX))
                    } else {
                        (false, 0)
                    },
                    t.uses,
                    !t.accepted,
                    cameras.contains(&t.camera),
                    match format {
                        Vlog => !t.speech,
                        Cinematic => t.speech,
                        _ => false,
                    },
                )
            })
            .map(|(i, _)| i);
        let Some(i) = next else { break };
        events.insert(takes[i].event);
        cameras.insert(takes[i].camera);
        picked.push(i);
    }
    if picked.len() < minimum {
        return None;
    }
    let mut reveal = None;
    if format == Photo {
        reveal = takes[picked[0]].at();
        // Proximity selects the lead-in, aligned capture order determines playback.
        picked[1..].sort_by_key(|&i| (takes[i].at().unwrap_or(i64::MAX), i));
        picked.rotate_left(1);
    }
    if matches!(format, Travel | Vlog | Sequence) {
        picked.sort_unstable();
    }
    let mut chapters = BTreeSet::new();
    let mut beats = vec![];
    for i in picked {
        let t = &mut takes[i];
        t.uses += 1;
        let s = t.source;
        let frames = if format == Carousel {
            0
        } else {
            let duration = t.duration_before(if s.jpeg { None } else { reveal });
            (duration.min(i64::from(seconds) * 1000) * i64::from(FPS) / 1000) as u32
        };
        let chapter = (format == Vlog && chapters.insert(t.event))
            .then(|| format!("Rozdział {} · Wydarzenie {}", chapters.len(), t.event));
        beats.push(Beat {
            asset: s.asset,
            event: t.event,
            camera: t.camera,
            start_ms: t.start,
            frames,
            jpeg: s.jpeg,
            audio: s.audio && !s.jpeg,
            speech: t.speech,
            accepted: t.accepted,
            recent: t.recent.is_some(),
            chapter,
        });
    }
    let gaps = index
        .events
        .iter()
        .filter(|e| events.contains(&e.id))
        .map(|e| (e.id, e.gaps.clone()))
        .collect();
    let first = &beats[0];
    let opening = if first.jpeg {
        "Okładka"
    } else if !first.audio {
        "Niemy kadr"
    } else if first.speech {
        "Wypowiedź"
    } else {
        "Dźwięk otoczenia"
    };
    let hook = format!(
        "{prompt} {opening} · #{} · {} ms",
        first.asset, first.start_ms
    );
    Some(Story {
        format,
        title,
        hook,
        beats,
        gaps,
    })
}

fn generate(db: &Catalog, trip: i64) -> Result<Slate> {
    let index = db.trip_events(trip)?;
    let culls: BTreeMap<_, _> = db
        .culls(trip)?
        .into_iter()
        .map(|c| (c.info.asset, c))
        .collect();
    let recent = db.recent_story_uses(trip)?;
    let mut cameras = BTreeMap::new();
    let mut takes = vec![];
    let mut sources = vec![];
    for e in &index.events {
        for s in &e.sources {
            let Some((start, end, speech, accepted)) = range(s, culls.get(&s.asset)) else {
                continue;
            };
            let number = cameras.len() + 1;
            let camera = *cameras.entry((&s.collection, &s.camera)).or_insert(number);
            sources.push((s.asset, s.moment, s.bytes, &s.jpeg_digest, s.audio));
            takes.push(Take {
                source: s,
                event: e.id,
                camera,
                start,
                end,
                speech,
                accepted,
                uses: 0,
                recent: recent.iter().position(|(_, ids)| ids.contains(&s.asset)),
            });
        }
    }
    let stories: Vec<_> = [
        Cinematic,
        Photo,
        Travel,
        BehindScenes,
        Vlog,
        Carousel,
        Sequence,
    ]
    .into_iter()
    .filter_map(|f| choose(f, &mut takes, &index))
    .collect();
    let revision = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            index.revision,
            sources,
            culls,
            &recent,
            &stories
        ))?)
    );
    Ok(Slate {
        revision,
        stories,
        recent,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Approval {
    revision: String,
    format: Format,
    approve: bool,
}

fn create(db: &Catalog, trip: i64, approval: Approval) -> Result<i64> {
    ensure!(approval.approve, "approval required");
    db.create_planned_project(
        |db| {
            let slate = generate(db, trip)?;
            ensure!(slate.revision == approval.revision, "slate changed");
            let story = slate
                .stories
                .into_iter()
                .find(|s| s.format == approval.format)
                .context("unavailable format")?;
            let project = Project {
                id: 0,
                version: 0,
                trip,
                kind: story.format.profile().0.into(),
                title: story.title.into(),
                goal: story.hook.clone(),
                source: "Plan wyjazdu".into(),
                assets: story.beats.iter().map(|b| b.asset).collect(),
                outputs: vec![],
                modified: 0,
            };
            Ok((project, story))
        },
        |db, scope, story| {
            let mut plan = Plan {
                version: 1,
                name: story.title.into(),
                shots: vec![],
                audio: vec![],
                sound: Default::default(),
            };
            let mut at_frame = 0;
            for b in &story.beats {
                let mut segment = shot(b.asset, b.start_ms, b.frames, Look::Native);
                segment.title = b.chapter.clone().unwrap_or_default();
                if b.jpeg {
                    segment.fit = true;
                    segment.jpeg_digest = scope.sources[&b.asset].revision.clone();
                    segment.reveal = Some(Reveal {
                        full: segment.jpeg_digest.is_some(),
                        ..Default::default()
                    });
                }
                if b.audio {
                    plan.audio.push(Sound {
                        asset: b.asset,
                        start_ms: b.start_ms,
                        frames: b.frames,
                        at_frame,
                        gain_db: 0.,
                        speech: b.speech,
                    });
                }
                at_frame += b.frames;
                plan.shots.push(segment);
            }
            plan.default_speech_cleanup();
            timelines::initial_story(db, scope, plan)
        },
    )
}

pub(super) async fn list(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<Slate>> {
    tokio::task::spawn_blocking(move || {
        let db = app.db.lock().map_err(failed)?;
        generate(&db, trip)
            .map(Json)
            .map_err(|_| StatusCode::NOT_FOUND)
    })
    .await
    .map_err(failed)?
}

pub(super) async fn approve(
    State(app): State<App>,
    Path(trip): Path<i64>,
    Json(data): Json<Approval>,
) -> Web<Json<serde_json::Value>> {
    if !data.approve {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    tokio::task::spawn_blocking(move || {
        let db = app.db.lock().map_err(failed)?;
        let id = create(&db, trip, data).map_err(|_| StatusCode::CONFLICT)?;
        Ok(Json(serde_json::json!({"project":id})))
    })
    .await
    .map_err(failed)?
}
