use crate::edit::{FPS, Look};

use anyhow::{Result, ensure};
use cinebase_catalog::{Catalog, Cue};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::PathBuf};

#[derive(clap::Args)]
pub struct Propose {
    pub name: String,
    pub output: PathBuf,
    #[arg(long)]
    collection: String,
    /// Explicit display LUT for video from this collection
    #[arg(long)]
    lut: Option<PathBuf>,
    /// Spoken words or stems. Repeat to match alternatives.
    #[arg(long, required = true)]
    topic: Vec<String>,
    /// Optional cutaway searches in story order
    #[arg(long)]
    visual: Vec<String>,
    #[arg(long,default_value_t=45,value_parser=clap::value_parser!(u32).range(5..=600))]
    seconds: u32,
}

#[derive(serde::Serialize)]
pub(crate) struct Line {
    pub asset: i64,
    pub start_ms: i64,
    pub frames: u32,
    pub text: String,
    score: usize,
}

pub(crate) fn phrases(asset: i64, cues: &[Cue], topics: &[String]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut first = 0;
    for (i, cue) in cues.iter().enumerate() {
        let pause = cues
            .get(i + 1)
            .is_none_or(|next| next.start_ms - cue.end_ms >= 600);
        if !pause && !cue.text.ends_with(['.', '!', '?']) {
            continue;
        }
        let start_ms = cues[first].start_ms;
        let text = cues[first..=i]
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        first = i + 1;
        let lower = text.to_lowercase();
        let score = topics.iter().filter(|t| lower.contains(*t)).count();
        let ms = cue.end_ms - start_ms;
        if (topics.is_empty() || score > 0)
            && (1800..=20000).contains(&ms)
            && text.split_whitespace().count() >= 4
        {
            lines.push(Line {
                asset,
                start_ms,
                frames: (ms * FPS as i64 / 1000) as u32,
                text,
                score,
            });
        }
    }
    lines
}

pub(crate) fn select(mut lines: Vec<Line>, seconds: u32) -> (Vec<Line>, u32) {
    lines.sort_by_key(|l| (std::cmp::Reverse(l.score), l.asset, l.start_ms));
    let mut remaining = seconds * FPS;
    let mut assets = HashSet::new();
    let mut texts = HashSet::new();
    let mut selected = Vec::new();
    for line in lines {
        if line.frames > remaining
            || assets.contains(&line.asset)
            || !texts.insert(line.text.to_lowercase())
        {
            continue;
        }
        assets.insert(line.asset);
        remaining -= line.frames;
        selected.push(line);
        if selected.len() == 100 {
            break;
        }
    }
    selected.sort_by_key(|l| l.asset);
    (selected, remaining)
}

pub fn propose(db: &Catalog, o: Propose) -> Result<Value> {
    let topics: Vec<_> = o.topic.iter().map(|s| s.trim().to_lowercase()).collect();
    ensure!(
        topics.iter().all(|t| !t.is_empty()) && !o.name.trim().is_empty(),
        "empty topic or name"
    );
    let mut lines = Vec::new();
    for item in db.studio_items()? {
        if item.kind == "video" && item.collection == o.collection {
            lines.extend(phrases(item.id, &db.speech(item.id)?, &topics));
        }
    }
    let (selected, remaining) = select(lines, o.seconds);
    ensure!(
        !selected.is_empty(),
        "no complete matching phrases within the budget"
    );
    let mut visuals = o.visual.iter().cycle();
    let mut chapters = Vec::new();
    let mut quotes = Vec::new();
    for line in selected {
        let mut shots = vec![json!({"frames":line.frames,"sync":true})];
        if line.frames >= 4 * FPS
            && let Some(query) = visuals.next()
        {
            let cut = (line.frames / 2).min(4 * FPS);
            shots[0]["frames"] = json!(line.frames - cut);
            shots.push(json!({"frames":cut,"query":query,"collection":o.collection}));
        }
        let voice = json!({"asset":line.asset,"start_ms":line.start_ms,"frames":line.frames});
        quotes.push(json!({"source":voice,"text":line.text}));
        chapters.push(json!({"voice":voice,"shots":shots}));
    }
    let mut brief = json!({"version":1,"name":o.name,"chapters":chapters});
    if let Some(path) = o.lut {
        let look = Look::from_lut(&path)?;
        brief["looks"] = json!({(o.collection):look});
    }
    serde_json::to_writer_pretty(fs::File::create_new(o.output)?, &brief)?;
    Ok(json!({"frames":o.seconds*FPS-remaining,"quotes":quotes}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keep_both_halves_of_matching_sentences() {
        let cues = vec![
            Cue {
                start_ms: 20,
                end_ms: 1270,
                text: "Czas na".into(),
            },
            Cue {
                start_ms: 1300,
                end_ms: 4020,
                text: "REJS po zatoce.".into(),
            },
            Cue {
                start_ms: 4060,
                end_ms: 7800,
                text: "Nowy dzień.".into(),
            },
        ];
        let lines = phrases(1, &cues, &["rejs".into()]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].frames, 120);
        assert_eq!(lines[0].text, "Czas na REJS po zatoce.");
    }
}
