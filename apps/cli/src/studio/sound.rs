use super::{App, Web, cut_file, direction, failed};
use crate::{
    captions::{self, Card},
    edit::{FPS, Plan},
    revision::Revision,
    sound::{library, quality},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use cinebase_catalog::Catalog;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handles {
    event: usize,
    lead: u32,
    tail: u32,
}

fn millis(frames: u32) -> i64 {
    (i64::from(frames) * 1000 + i64::from(FPS) / 2) / i64::from(FPS)
}

fn source_quality(
    report: cinebase_catalog::audio::Report,
    event: &crate::edit::Sound,
    timing: &crate::timing::Timing,
) -> Value {
    let start = event.start_ms;
    let end = start + millis(event.frames);
    let frame = |ms: i64| {
        timing.timestamp(f64::from(event.at_frame) + (ms - start) as f64 * f64::from(FPS) / 1000.)
    };
    let warnings = report
        .windows
        .iter()
        .filter(|w| w.end_ms > start && w.start_ms < end && !w.assessment.reasons.is_empty())
        .map(|w| {
            json!({
                "start": frame(w.start_ms.max(start)),
                "end": frame(w.end_ms.min(end)),
                "reasons": w.assessment.reasons,
            })
        })
        .collect::<Vec<_>>();
    json!({"warnings":warnings,"clarity":report.excerpt(start,end).clarity})
}

impl Handles {
    pub(super) fn extend(&self, plan: &mut Plan, total: u32) -> Result<()> {
        let s = plan
            .audio
            .get_mut(self.event)
            .context("unknown audio event")?;
        ensure!(
            self.lead <= s.at_frame
                && millis(self.lead) <= s.start_ms
                && self.tail <= total - s.at_frame - s.frames,
            "handles outside edit"
        );
        s.start_ms -= millis(self.lead);
        s.at_frame -= self.lead;
        s.frames += self.lead + self.tail;
        Ok(())
    }
}

fn suggestions(cards: &[Card]) -> Vec<Value> {
    let normalize = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let mut hints = vec![];
    for pair in cards.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if b.start.saturating_sub(a.end) >= FPS {
            hints.push(json!({"kind":"pause","start":a.end,"end":b.start}));
        }
        let phrase = normalize(&b.text);
        if !phrase.is_empty() && normalize(&a.text) == phrase {
            hints.push(json!({"kind":"repeat","start":b.start,"end":b.end}));
        }
    }
    hints
}

pub(super) async fn options(State(app): State<App>, Path(slug): Path<String>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let cache = direction::cache(&app)?;
        let file = cut_file(cache, &slug, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
        let plan: Plan = serde_json::from_slice(&fs::read(&file).map_err(failed)?).map_err(failed)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let playback = plan.validate(&db).map_err(failed)?;
        let timing = crate::timing::Timing::new(&plan);
        let total: u32 = plan.shots.iter().map(|s| s.frames).sum();
        let mut events = Vec::new();
        for s in &plan.audio {
            let duration = db.indexed_duration(s.asset).map_err(failed)?;
            let report = db.audio_quality(s.asset).map_err(failed)?;
            let quality = report.map(|r| source_quality(r, s, &timing));
            let available = |ms: i64| (ms * i64::from(FPS) / 1000).min(i64::from(total)) as u32;
            events.push(json!({
                "at":timing.frame(s.at_frame), "speech":s.speech,"quality":quality,
                "lead":s.at_frame.min(available(s.start_ms)),
                "tail":(total - s.at_frame - s.frames).min(available(duration - s.start_ms).saturating_sub(s.frames))
            }));
        }
        let cards = captions::timeline(&db, &plan).map_err(failed)?;
        let source = super::music::info(file.parent().ok_or(StatusCode::NOT_FOUND)?)
            .map_or(slug, |mix| mix.source);
        let takes = crate::sound::voice::list(cache, &source);
        let dir = file.parent().ok_or(StatusCode::NOT_FOUND)?;
        let revision = Revision::load(dir,&plan).map_err(|_|StatusCode::CONFLICT)?;
        let report = revision.as_ref().and_then(|r|quality::read(dir,&plan,r).ok().flatten());
        let cleanup = revision.and_then(|r|r.inputs.cleanup);
        Ok(Json(json!({"files":library(cache),"events":events,"hints":suggestions(&cards),
            "mix_quality":report.as_ref().map(|(q,_)|q),"comparison":report.is_some_and(|(_,pair)|pair),
            "sound":plan.sound,"speech_cleanup":cleanup,"source":source,"takes":takes,"frames":playback,
            "timing":timing,"source_frames":total})))
    }).await.map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Compare {
    start: u32,
}

pub(super) async fn compare(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(request): Json<Compare>,
) -> Web<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let _busy = app
            .reviewing
            .try_lock()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let file =
            cut_file(direction::cache(&app)?, &slug, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
        let dir = file.parent().ok_or(StatusCode::NOT_FOUND)?;
        let plan: Plan =
            serde_json::from_slice(&fs::read(&file).map_err(failed)?).map_err(failed)?;
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let total = plan.validate(&db).map_err(failed)?;
        if request.start >= total {
            return Err(StatusCode::BAD_REQUEST);
        }
        let revision = Revision::load(dir, &plan)
            .map_err(|_| StatusCode::CONFLICT)?
            .ok_or(StatusCode::CONFLICT)?;
        if !matches!(quality::read(dir, &plan, &revision), Ok(Some((_, true)))) {
            return Err(StatusCode::CONFLICT);
        }
        quality::excerpt(dir, request.start, (total - request.start).min(FPS * 8)).map_err(failed)
    })
    .await
    .map_err(failed)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extend_only_the_selected_source_and_preserve_sync() {
        let mut plan: Plan = serde_json::from_value(json!({"version":1,"name":"A","shots":[
            {"asset":2,"start_ms":0,"frames":30},{"asset":1,"start_ms":1000,"frames":30},
            {"asset":2,"start_ms":1000,"frames":30}],"audio":[
            {"asset":1,"start_ms":1000,"at_frame":30,"frames":30,"speech":true}]}))
        .unwrap();
        let picture = serde_json::to_value(&plan.shots).unwrap();
        let mut handles = Handles {
            event: 0,
            lead: 15,
            tail: 9,
        };
        handles.extend(&mut plan, 90).unwrap();
        let s = &plan.audio[0];
        assert_eq!((s.at_frame, s.start_ms, s.frames), (15, 500, 54));
        assert_eq!(s.start_ms + millis(30 - s.at_frame), 1000);
        assert_eq!(serde_json::to_value(&plan.shots).unwrap(), picture);
        handles.tail = u32::MAX;
        assert!(handles.extend(&mut plan, 90).is_err());
    }

    #[test]
    fn flag_gaps_and_adjacent_repeated_phrases_without_editing() {
        let cards = [
            Card {
                start: 0,
                end: 30,
                text: "Śnieg, tu!".into(),
            },
            Card {
                start: 60,
                end: 90,
                text: "śnieg tu".into(),
            },
            Card {
                start: 91,
                end: 120,
                text: "śnieg tam".into(),
            },
        ];
        assert_eq!(
            suggestions(&cards),
            [
                json!({"kind":"pause","start":30,"end":60}),
                json!({"kind":"repeat","start":60,"end":90}),
            ]
        );
    }
}
