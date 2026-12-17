use super::{App, Web, cut_file, direction, failed};
use crate::{
    captions::{self, Card},
    edit::{FPS, Plan},
    sound::library,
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
            let available = |ms: i64| (ms * i64::from(FPS) / 1000).min(i64::from(total)) as u32;
            events.push(json!({
                "at":timing.frame(s.at_frame), "speech":s.speech,
                "lead":s.at_frame.min(available(s.start_ms)),
                "tail":(total - s.at_frame - s.frames).min(available(duration - s.start_ms).saturating_sub(s.frames))
            }));
        }
        let cards = captions::timeline(&db, &plan).map_err(failed)?;
        let source = super::music::info(file.parent().ok_or(StatusCode::NOT_FOUND)?)
            .map_or(slug, |mix| mix.source);
        let takes = crate::sound::voice::list(cache, &source);
        let cleanup = crate::revision::optional::<crate::revision::Revision>(&file.with_file_name("revision.json"))
            .map_err(failed)?.and_then(|r| r.inputs.cleanup);
        Ok(Json(json!({"files":library(cache),"events":events,"hints":suggestions(&cards),
            "sound":plan.sound,"speech_cleanup":cleanup,"source":source,"takes":takes,"frames":playback,
            "timing":timing,"source_frames":total})))
    }).await.map_err(failed)?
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
