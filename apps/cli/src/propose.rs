use crate::edit::{FPS, Look};

use anyhow::{Result, ensure};
use cinebase_catalog::{
    Catalog, Cue,
    audio::{Excerpt, Report},
};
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Excerpt>,
    score: usize,
}

pub(crate) fn spoken_lines(
    asset: i64,
    cues: &[Cue],
    topics: &[String],
    report: Option<&Report>,
) -> Vec<Line> {
    let mut lines = phrases(asset, cues, topics);
    if let Some(report) = report {
        for line in &mut lines {
            let end = line.start_ms + i64::from(line.frames) * 1000 / i64::from(FPS);
            line.audio = Some(report.excerpt(line.start_ms, end));
        }
    }
    lines
}

// Only exchange measured retakes in the positions already earned by the same words.
pub(crate) fn prefer_clearer<T>(items: &mut [T], candidate: impl Fn(&T) -> Option<(&str, f32)>) {
    let mut first = std::collections::HashMap::new();
    for i in 0..items.len() {
        if let Some((text, score)) = candidate(&items[i]) {
            let (slot, best) = first.entry(text.to_lowercase()).or_insert((i, score));
            if score > *best {
                items.swap(*slot, i);
                *best = score;
            }
        }
    }
}

impl Line {
    pub(crate) fn measured(&self) -> Option<(&str, f32)> {
        Some((&self.text, self.audio.as_ref()?.clarity?))
    }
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
                audio: None,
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
    let mut alternatives = std::collections::HashMap::<_, Vec<Line>>::new();
    for line in lines {
        let key = line.text.to_lowercase();
        if selected.len() == 100
            || line.frames > remaining
            || assets.contains(&line.asset)
            || !texts.insert(key.clone())
        {
            if line.measured().is_some() {
                alternatives.entry(key).or_default().push(line);
            }
            continue;
        }
        assets.insert(line.asset);
        remaining -= line.frames;
        selected.push(line);
    }
    // Reserve all distinct quotes before spending another recording or extra frames on a retake.
    for line in &mut selected {
        let Some((text, mut best)) = line.measured() else {
            continue;
        };
        let Some(takes) = alternatives.remove(&text.to_lowercase()) else {
            continue;
        };
        let budget = remaining + line.frames;
        assets.remove(&line.asset);
        for take in takes {
            if take.frames <= budget
                && !assets.contains(&take.asset)
                && let Some((_, score)) = take.measured()
                && score > best
            {
                best = score;
                *line = take;
            }
        }
        assets.insert(line.asset);
        remaining = budget - line.frames;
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
            lines.extend(spoken_lines(
                item.id,
                &db.speech(item.id)?,
                &topics,
                db.audio_quality(item.id)?.as_ref(),
            ));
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
        quotes.push(json!({"source":voice,"text":line.text,"audio":line.audio}));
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
    fn clarity_breaks_repetitions_without_promoting_unrelated_content() {
        let line = |asset, text: &str, score, clarity| Line {
            asset,
            text: text.into(),
            start_ms: 0,
            frames: 90,
            score,
            audio: Some(Excerpt {
                start_ms: 0,
                end_ms: 3000,
                clarity,
                reasons: vec![],
                worst: None,
            }),
        };
        let repeated = "We are going sailing.";
        let lines = vec![
            line(1, repeated, 2, Some(0.6)),
            line(2, "A new journey begins.", 1, Some(1.0)),
            line(3, repeated, 2, Some(0.9)),
            line(4, repeated, 2, None),
        ];
        let (taken, remaining) = select(lines, 3);
        assert_eq!(taken[0].asset, 3);
        assert_eq!(remaining, 0);
        let (taken, _) = select(
            vec![line(1, repeated, 1, Some(0.4)), line(2, repeated, 1, None)],
            3,
        );
        assert_eq!(taken[0].asset, 1);
        let distinct = "The harbour opens at dawn.";
        let (taken, remaining) = select(
            vec![
                line(1, repeated, 1, Some(0.6)),
                line(2, repeated, 1, Some(0.9)),
                line(2, distinct, 1, Some(0.7)),
            ],
            6,
        );
        assert_eq!(
            taken
                .iter()
                .map(|l| (l.asset, l.text.as_str()))
                .collect::<Vec<_>>(),
            [(1, repeated), (2, distinct)]
        );
        assert_eq!(remaining, 0);
        let mut longer = line(3, repeated, 1, Some(1.));
        longer.frames = 91;
        let (taken, _) = select(vec![line(1, repeated, 1, Some(0.4)), longer], 3);
        assert_eq!(taken[0].asset, 1);
    }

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
