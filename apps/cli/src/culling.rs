use crate::{
    study::{Report, STEP, Sample},
    vision::MODEL,
    visuals,
};
use anyhow::{Result, ensure};
use cinebase_catalog::{
    Catalog, Cue, CullFlag as Flag, Recommendation, StudioItem, Trip, timestamp,
};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Options {
    cache: PathBuf,
    #[arg(long)]
    trip: Option<i64>,
    /// Compare the two highest ranked frames per group with the installed vision model
    #[arg(long)]
    judge: bool,
}

struct Candidate {
    row: Recommendation,
    at: Option<i64>,
    phrases: BTreeSet<String>,
    hashes: Vec<u64>,
    embedding: Vec<f32>,
}

fn phrases(cues: &[Cue]) -> BTreeSet<String> {
    let words = cues
        .iter()
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .windows(4)
        .map(|w| w.join(" "))
        .collect()
}

fn technical(s: &Sample) -> f32 {
    let detail = (s.detail / 7.).min(1.);
    let movement = (s.motion / 24.).min(1.);
    let exposure = 1. - ((s.light - 0.45).abs() * 1.8 + s.clipped).min(1.);
    45. * detail + 30. * (1. - movement) + 25. * exposure
}

fn problem(s: &Sample) -> Option<&'static str> {
    if s.clipped > 0.45 || !(0.065..0.94).contains(&s.light) {
        Some("skrajna ekspozycja")
    } else if s.detail < 1.2 {
        Some("mało detali")
    } else if s.motion > 30. {
        Some("gwałtowny ruch")
    } else {
        None
    }
}

fn span(samples: &[Sample], start: i64, end: i64) -> &[Sample] {
    let n = samples.len();
    &samples[n.min((start / STEP) as usize)..n.min(((end + STEP - 1) / STEP) as usize)]
}

fn quality(samples: &[Sample]) -> u8 {
    if samples.is_empty() {
        return 0;
    }
    let sum: f32 = samples
        .iter()
        .map(|s| technical(s) - if problem(s).is_some() { 48. } else { 0. })
        .sum();
    (sum / samples.len() as f32).round().clamp(0., 100.) as u8
}

// Score overlapping ranges rather than letting a bad start spoil a useful shot.
fn best_range(samples: &[Sample], duration: i64, cues: &[Cue]) -> (i64, i64, String) {
    let lines = crate::propose::phrases(0, cues, &[]);
    let spoken = lines
        .iter()
        .filter_map(|l| {
            let end = (l.start_ms + i64::from(l.frames) * 1000 / 30).min(duration);
            if end <= l.start_ms {
                return None;
            }
            let bonus = 10 * u16::from(l.text.ends_with(['.', '!', '?']))
                + 8 * u16::from((3000..=11000).contains(&(end - l.start_ms)));
            Some((
                bonus + u16::from(quality(span(samples, l.start_ms, end))),
                l.start_ms,
                end,
                &l.text,
            ))
        })
        .max_by_key(|(score, start, ..)| (*score, Reverse(*start)));
    if let Some((_, start, end, text)) = spoken {
        return (start, end, text.chars().take(240).collect());
    }
    let width = duration.min(4000);
    let last = duration - width;
    let start = (0..=last)
        .step_by(STEP as usize)
        .chain([last])
        .max_by_key(|&s| (quality(span(samples, s, s + width)), Reverse(s)))
        .unwrap_or(0);
    (start, start + width, String::new())
}

fn candidate(
    db: &Catalog,
    item: &StudioItem,
    trip: &Trip,
    report: &Report,
    views: &visuals::Index,
) -> Result<Candidate> {
    let id = item.id;
    let cues = db.speech(id)?;
    let bytes = db.get(id)?.bytes;
    let samples = report
        .get(&id)
        .filter(|c| {
            c.collection == item.collection
                && c.path == item.path
                && c.duration == item.duration
                && c.bytes == bytes
                && (c.duration - c.samples.len() as i64 * STEP).abs() <= STEP
        })
        .map_or(&[][..], |c| c.samples.as_slice());
    let (start_ms, end_ms, quote) = best_range(samples, item.duration, &cues);
    let window = span(samples, start_ms, end_ms);
    let moment = db.closest_moment(id, (start_ms + end_ms) / 2)?;
    let visual = views.get(&id);
    let tech = quality(window);
    let score = if window.is_empty() {
        visual.map_or(0, |v| v.score)
    } else {
        visual.map_or(tech, |v| {
            ((u16::from(tech) * 4 + u16::from(v.quality) * 20) / 5) as u8
        })
    };
    let bad = window.iter().filter_map(problem).collect::<Vec<_>>();
    let speech = !quote.is_empty();
    let (flag, reason) = if window.is_empty() {
        (Flag::Review, "Brak aktualnych pomiarów obrazu".to_string())
    } else if bad.len() * 2 >= window.len()
        || visual.is_some_and(|v| v.quality == 1)
        || item.duration < 900
    {
        let why = if item.duration < 900 {
            "bardzo krótki klip"
        } else if bad.len() * 2 >= window.len() {
            bad[0]
        } else {
            "niska ocena obrazu przez model"
        };
        if !cues.is_empty() {
            (Flag::AudioOnly, format!("Sprawdź głos · {why}"))
        } else {
            (Flag::Reject, format!("Sprawdź ujęcie · {why}"))
        }
    } else if !cues.is_empty() && !speech {
        (Flag::Review, "Niepełna lub krótka wypowiedź".into())
    } else if speech {
        (Flag::Keeper, "Wybrana wypowiedź z transkrypcji".into())
    } else {
        (
            Flag::Keeper,
            format!("Najlepszy fragment · obraz {tech}/100"),
        )
    };
    Ok(Candidate {
        row: Recommendation {
            asset: id,
            moment,
            scene: db
                .scenes(id)?
                .into_iter()
                .find(|s| s.moment == moment)
                .map(|s| s.label)
                .unwrap_or_default(),
            start_ms,
            end_ms,
            score,
            flag,
            group: id,
            reason,
            speech: !cues.is_empty(),
            quote,
            highlight: false,
        },
        at: item
            .captured
            .as_deref()
            .and_then(|s| timestamp(s, trip.offset)),
        phrases: phrases(&cues),
        hashes: [1, 3, 5]
            .iter()
            .filter_map(|k| window.get(window.len() * k / 6).map(|s| s.hash))
            .collect(),
        embedding: db.moment_vector(moment, MODEL)?.unwrap_or_default(),
    })
}

fn related(a: &Candidate, b: &Candidate) -> Option<(Flag, &'static str)> {
    let gap =
        a.at.zip(b.at)
            .map(|(x, y)| x.abs_diff(y))
            .unwrap_or(u64::MAX);
    if a.row.speech || b.row.speech {
        if gap <= 1200 && a.phrases.intersection(&b.phrases).take(3).count() == 3 {
            return Some((Flag::Alternative, "Powtórzona wypowiedź"));
        }
        return None;
    }
    let distance = a
        .hashes
        .iter()
        .zip(&b.hashes)
        .map(|(a, b)| (a ^ b).count_ones())
        .sum::<u32>();
    let hashes = a.hashes.len() == 3 && b.hashes.len() == 3;
    if gap > 1800 && (!hashes || distance > 15) {
        return None;
    }
    let cosine = if a.embedding.len() == b.embedding.len() {
        a.embedding
            .iter()
            .zip(&b.embedding)
            .map(|(a, b)| a * b)
            .sum::<f32>()
    } else {
        0.
    };
    if hashes && distance <= 15 && (cosine >= 0.94 || distance == 0) {
        Some((Flag::Duplicate, "Niemal identyczny obraz"))
    } else if gap <= 1800 && (cosine >= 0.90 || (hashes && distance <= 32 && cosine >= 0.80)) {
        Some((Flag::Alternative, "Podobny kadr w tym samym czasie"))
    } else {
        None
    }
}

// Compare to the group leader only. A chain of weak matches must not merge unrelated scenes.
fn group(mut candidates: Vec<Candidate>) -> Vec<Vec<Candidate>> {
    candidates.sort_by_key(|c| (Reverse(c.row.score), c.row.asset));
    let mut groups: Vec<Vec<Candidate>> = vec![];
    for mut c in candidates {
        if c.row.flag == Flag::Keeper
            && let Some((g, (flag, why))) = groups
                .iter_mut()
                .filter(|g| g[0].row.flag == Flag::Keeper)
                .find_map(|g| related(&g[0], &c).map(|m| (g, m)))
        {
            c.row.flag = flag;
            c.row.reason = why.into();
            g.push(c);
        } else {
            groups.push(vec![c]);
        }
    }
    groups
}

#[derive(Default)]
pub struct Judge<'a> {
    cache: Option<&'a Path>,
    enabled: bool,
    model: Option<visuals::model::Model>,
    comparisons: usize,
}

impl<'a> Judge<'a> {
    pub fn cached(cache: Option<&'a Path>) -> Self {
        Self {
            cache,
            ..Default::default()
        }
    }

    fn compare(
        &mut self,
        db: &Catalog,
        a: &Recommendation,
        b: &Recommendation,
    ) -> Result<Option<bool>> {
        use sha2::{Digest, Sha256};
        let Some(cache) = self.cache else {
            return Ok(None);
        };
        let root = cache.join("culling");
        let left = db.thumbnail(a.moment)?;
        let right = db.thumbnail(b.moment)?;
        let digest = Sha256::new()
            .chain_update(b"take-v1")
            .chain_update(&left)
            .chain_update(&right)
            .finalize();
        let file = root.join(format!("{digest:x}.json"));
        if let Some(choice) = fs::read(&file)
            .ok()
            .and_then(|v| serde_json::from_slice::<bool>(&v).ok())
        {
            return Ok(Some(choice));
        }
        if !self.enabled {
            return Ok(None);
        }
        let mut sheet = image::RgbImage::new(448, 224);
        for (x, bytes) in [(0, left), (224, right)] {
            let frame = image::load_from_memory(&bytes)?
                .resize(224, 224, image::imageops::FilterType::Triangle)
                .into_rgb8();
            image::imageops::replace(
                &mut sheet,
                &frame,
                x + (224 - i64::from(frame.width())) / 2,
                (224 - i64::from(frame.height())) / 2,
            );
        }
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&sheet)?;
        if self.model.is_none() {
            self.model = Some(visuals::model::Model::start(cache)?);
        }
        let result:Value=self.model.as_ref().unwrap().inspect(&jpeg,
            "Two takes of a travel scene, left and right. Choose the better composition for a travel story. Prefer a clear subject, expressive moment and clean edges. If equivalent, prefer left.",
            json!({"type":"object","properties":{"pick":{"enum":["left","right"],"type":"string"}},"required":["pick"],"additionalProperties":false}))?;
        let pick = result["pick"].as_str();
        ensure!(
            matches!(pick, Some("left" | "right")),
            "invalid visual comparison"
        );
        let right = pick == Some("right");
        fs::create_dir_all(&root)?;
        fs::write(file, serde_json::to_vec(&right)?)?;
        self.comparisons += 1;
        Ok(Some(right))
    }
}

// Keep different days, subjects and compositions in the shortlist, even when
// the most textured shots all show the same place.
fn highlights(groups: &mut [Vec<Candidate>], offset: i32) {
    let mut days = std::collections::BTreeMap::new();
    let mut scenes = std::collections::BTreeMap::new();
    let mut nearest = vec![0.0_f32; groups.len()];
    let day = |c: &Candidate| {
        c.at.map(|at| (at + i64::from(offset) * 60).div_euclid(86400))
    };
    for _ in 0..groups.len().div_ceil(10).min(60) {
        let Some((index, _)) = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                let r = &g[0].row;
                !r.highlight
                    && matches!(r.flag, Flag::Best | Flag::Keeper)
                    && r.score >= 72
                    && r.end_ms - r.start_ms >= 2000
            })
            .max_by_key(|(i, g)| {
                let c = &g[0];
                let seen = days.get(&day(c)).copied().unwrap_or(0);
                let similar = scenes.get(&c.row.scene).copied().unwrap_or(0);
                let merit = i32::from(c.row.score) + 32 * i32::from(seen == 0 && day(c).is_some())
                    - 3 * seen
                    - 9 * similar
                    - ((nearest[*i] - 0.72).max(0.) * 120.) as i32;
                (merit, Reverse(c.row.asset))
            })
        else {
            break;
        };
        let picked = &mut groups[index][0];
        *days.entry(day(picked)).or_insert(0) += 1;
        *scenes.entry(picked.row.scene.clone()).or_insert(0) += 1;
        picked.row.highlight = true;
        if picked.row.flag == Flag::Keeper {
            picked.row.flag = Flag::Highlight;
        }
        let vector = &groups[index][0].embedding;
        for (g, max) in groups.iter().zip(&mut nearest) {
            let other = &g[0].embedding;
            if vector.len() == other.len() && !g[0].row.highlight {
                *max = max.max(vector.iter().zip(other).map(|(x, y)| x * y).sum());
            }
        }
    }
}

pub fn refresh(
    db: &mut Catalog,
    trip: &Trip,
    report: &Report,
    views: &visuals::Index,
    judge: &mut Judge<'_>,
) -> Result<Value> {
    let candidates = db
        .studio_items()?
        .iter()
        .filter(|i| i.kind == "video" && trip.includes(i))
        .map(|i| candidate(db, i, trip, report, views))
        .collect::<Result<Vec<_>>>()?;
    let mut groups = group(candidates);
    let mut compared = 0;
    for g in groups.iter_mut().filter(|g| g.len() > 1) {
        let choice = judge.compare(db, &g[0].row, &g[1].row)?;
        if choice.is_some() {
            compared += 1;
        }
        // Only change a close result when the preference survives swapping the images.
        if choice == Some(true)
            && g[0].row.score - g[1].row.score <= 6
            && judge.compare(db, &g[1].row, &g[0].row)? == Some(false)
        {
            g[0].row.flag = g[1].row.flag;
            g[0].row.reason = g[1].row.reason.clone();
            g.swap(0, 1);
        }
        let id = g[0].row.asset;
        for c in g.iter_mut() {
            c.row.group = id;
        }
        g[0].row.flag = Flag::Best;
        g[0].row.reason = format!(
            "Najlepszy z {} ujęć · {}",
            g.len(),
            if choice.is_some() {
                "obraz i porównanie AI"
            } else {
                "ocena obrazu"
            }
        );
    }
    highlights(&mut groups, trip.offset);
    let multi = groups.iter().filter(|g| g.len() > 1).count();
    let rows = groups
        .into_iter()
        .flatten()
        .map(|c| c.row)
        .collect::<Vec<_>>();
    db.publish_culls(trip, &rows)?;
    Ok(
        json!({"trip":trip.id,"videos":rows.len(),"groups":multi,"compared":compared,
        "highlights":rows.iter().filter(|r|r.highlight).count()}),
    )
}

pub fn run(db: &mut Catalog, o: Options) -> Result<Value> {
    let report = serde_json::from_slice(&fs::read(o.cache.join("study.json"))?)?;
    let views = visuals::load(&o.cache, db, &db.studio_items()?, &report)?;
    let mut judge = Judge {
        enabled: o.judge,
        ..Judge::cached(Some(&o.cache))
    };
    let mut results = vec![];
    for t in db
        .trips()?
        .iter()
        .filter(|t| o.trip.is_none_or(|id| t.id == id))
    {
        results.push(refresh(db, t, &report, &views, &mut judge)?);
    }
    ensure!(!results.is_empty(), "no matching trip");
    Ok(json!({"trips":results,"new_comparisons":judge.comparisons}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cinebase_catalog::{CullDecision, Moment, inventory};
    fn samples(count: usize) -> Vec<Sample> {
        (0..count)
            .map(|i| Sample {
                light: 0.45,
                detail: 6.,
                motion: 1.,
                clipped: 0.,
                hash: i as u64,
            })
            .collect()
    }

    #[test]
    fn find_clean_window_and_keep_phrase_boundaries() {
        let mut s = samples(40);
        for f in &mut s[..12] {
            f.detail = 0.;
        }
        for f in &mut s[28..] {
            f.motion = 70.;
        }
        assert_eq!(best_range(&s, 10000, &[]), (3000, 7000, String::new()));
        let cue = Cue {
            start_ms: 2000,
            end_ms: 5000,
            text: "Dokąd płyniemy tym razem?".into(),
        };
        let r = best_range(&s, 10000, &[cue]);
        assert_eq!((r.0, r.1), (2000, 5000));
        assert_eq!(best_range(&[], 300, &[]).1, 300);
    }

    fn take(id: i64, at: i64, score: u8) -> Candidate {
        Candidate {
            row: Recommendation {
                asset: id,
                moment: id,
                start_ms: 0,
                end_ms: 4000,
                score,
                flag: Flag::Keeper,
                group: id,
                reason: String::new(),
                speech: false,
                quote: String::new(),
                scene: String::new(),
                highlight: false,
            },
            at: Some(at),
            phrases: BTreeSet::new(),
            hashes: vec![0; 3],
            embedding: vec![1., 0.],
        }
    }

    #[test]
    fn group_duplicates_but_protect_different_speech_and_dates() {
        let a = take(1, 0, 85);
        let mut b = take(2, 200, 94);
        assert_eq!(related(&a, &b).unwrap().0, Flag::Duplicate);
        b.hashes = vec![u64::MAX; 3];
        let groups = group(vec![a, b]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0][0].row.asset, 2);
        assert_eq!(groups[0][1].row.flag, Flag::Alternative);
        let mut a = take(3, 0, 70);
        let mut b = take(4, 1, 80);
        a.row.speech = true;
        b.row.speech = true;
        assert!(related(&a, &b).is_none());
        let words = phrases(&[Cue {
            start_ms: 0,
            end_ms: 4000,
            text: "tu widzimy piękny widok na góry".into(),
        }]);
        a.phrases = words.clone();
        b.phrases = words;
        assert!(related(&a, &b).is_some());
        b.at = Some(86400);
        assert!(related(&a, &b).is_none());
    }

    #[test]
    fn highlights_span_days_and_skip_problem_clips() {
        let mut groups = (0..20).map(|i| vec![take(i, 0, 93)]).collect::<Vec<_>>();
        groups[19][0].at = Some(86400);
        groups[19][0].row.score = 75;
        groups[0][0].row.flag = Flag::Reject;
        highlights(&mut groups, 0);
        assert!(groups[19][0].row.highlight);
        assert!(!groups[0][0].row.highlight);
        assert_eq!(groups.iter().filter(|g| g[0].row.highlight).count(), 2);
    }

    #[test]
    fn reviews_survive_refresh_and_stale_clients_cannot_overwrite_them() {
        let mut db = Catalog::open(":memory:".as_ref()).unwrap();
        db.import("camera", &inventory("10\0clip.mp4\0".as_bytes()).unwrap())
            .unwrap();
        let m = Moment {
            start_ms: 0,
            end_ms: 4000,
            preview: vec![1],
            embedding: vec![1., 0.],
            transcript: String::new(),
            labels: String::new(),
        };
        db.replace_moments(1, MODEL, std::slice::from_ref(&m))
            .unwrap();
        let mut trip = Trip {
            id: 0,
            version: 0,
            name: "Test".into(),
            offset: 0,
            cover: None,
            collections: ["camera".to_owned()].into(),
        };
        trip.id = db.save_trip(&trip, None).unwrap();
        trip.version = 1;
        let mut judge = Judge::default();
        let views = Default::default();
        let mut report = Report::new();
        refresh(&mut db, &trip, &report, &views, &mut judge).unwrap();
        let get = |db: &Catalog| db.culls(trip.id).unwrap().pop().unwrap();
        assert_eq!(get(&db).effective(), Flag::Review);
        let mut d = CullDecision {
            trip: trip.id,
            asset: 1,
            version: get(&db).version,
            decision: Some(Flag::Reject),
        };
        db.decide_cull(&d).unwrap();
        assert!(db.decide_cull(&d).is_err());
        report.insert(
            1,
            crate::study::Capture {
                path: "clip.mp4".into(),
                collection: "camera".into(),
                bytes: 10,
                duration: 4000,
                samples: samples(16),
            },
        );
        refresh(&mut db, &trip, &report, &views, &mut judge).unwrap();
        assert_eq!(get(&db).effective(), Flag::Reject);
        assert_eq!(get(&db).info.flag, Flag::Highlight);
        d.version = get(&db).version;
        db.replace_moments(1, MODEL, &[m]).unwrap();
        assert!(db.culls(trip.id).unwrap().is_empty());
        refresh(&mut db, &trip, &report, &views, &mut judge).unwrap();
        assert_eq!(get(&db).effective(), Flag::Reject);
        assert!(db.decide_cull(&d).is_err());
        d.version = get(&db).version;
        d.decision = None;
        db.decide_cull(&d).unwrap();
        assert_eq!(get(&db).effective(), Flag::Highlight);
        trip.collections.clear();
        db.save_trip(&trip, None).unwrap();
        assert!(db.culls(trip.id).unwrap().is_empty());
        assert_eq!(db.studio_items().unwrap().len(), 1);
    }
}
