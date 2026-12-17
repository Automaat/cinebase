use super::{
    App, Config, Web,
    agent::repeated,
    cache, digest, failed,
    planner::{Pitch, Scope},
    schedule, stories,
};
use crate::{
    captions::Captions,
    edit::{FPS, Look, Plan, Sound},
    render::Render,
    studio::{ideas::shot, music},
    visuals::tracking,
};
use anyhow::{Result, ensure};
use axum::{Json, extract::State, http::StatusCode};
use cinebase_catalog::{Catalog, StudioItem, is_jpeg, timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};

const BRIDGE: u32 = 3 * FPS;
const MAX_DAYS: usize = 14;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Input {
    scope: Scope,
    title: String,
    seconds: u32,
    track: Option<String>,
    #[serde(default)]
    omit: HashSet<i64>,
    #[serde(default)]
    prefer: HashSet<i64>,
    #[serde(default)]
    titles: BTreeMap<i64, String>,
    render: Option<String>,
}

#[derive(Serialize)]
struct Passage {
    asset: i64,
    start_ms: i64,
    frames: u32,
    text: String,
    rank: u32,
    audio: Option<cinebase_catalog::audio::Excerpt>,
}

fn passage(p: &Pitch, quality: u8) -> Option<Passage> {
    let mut best = None;
    for (i, l) in p.lines.iter().enumerate() {
        let mut frames = l.frames;
        let mut text = l.text.clone();
        for next in &p.lines[i + 1..] {
            let gap = next.start_ms - l.start_ms - i64::from(frames) * 1000 / i64::from(FPS);
            let end = (next.start_ms - l.start_ms) * i64::from(FPS) / 1000 + i64::from(next.frames);
            if !(0..=400).contains(&gap) || end > i64::from(21 * FPS) || repeated(&text, &next.text)
            {
                break;
            }
            text.push(' ');
            text.push_str(&next.text);
            frames = end as u32;
        }
        if frames < 4 * FPS || text.len() > 1200 {
            continue;
        }
        let rank = u32::from(quality) / 4
            + (frames / FPS).min(13) * 2
            + u32::from(i == 0) * 20
            + u32::from(p.select_ms == Some(l.start_ms)) * 12
            + u32::from(text.contains('?')) * 3
            + u32::from(text.starts_with(char::is_uppercase)) * 8
            + u32::from(p.preferred.is_none()) * 40;
        if best.as_ref().is_none_or(|b: &Passage| rank > b.rank) {
            best = Some(Passage {
                audio: None,
                asset: l.asset,
                start_ms: l.start_ms,
                frames,
                text,
                rank,
            });
        }
    }
    best
}

fn day(item: &StudioItem, offset: i32) -> Option<i64> {
    Some((timestamp(item.captured.as_deref()?, offset)? + i64::from(offset) * 60).div_euclid(86400))
}

struct Day<'a> {
    number: i64,
    clips: Vec<(&'a Pitch, Passage)>,
    photo: Option<&'a StudioItem>,
}

fn select<'a>(
    db: &Catalog,
    input: &Input,
    items: &'a [StudioItem],
    pitches: &'a [Pitch],
    views: &crate::visuals::Index,
) -> Result<Vec<Day<'a>>> {
    let by_id = items.iter().map(|i| (i.id, i)).collect::<BTreeMap<_, _>>();
    let mut days = BTreeMap::new();
    for p in pitches {
        if input.omit.contains(&p.asset) {
            continue;
        }
        let Some(d) = by_id.get(&p.asset).and_then(|i| day(i, input.scope.offset)) else {
            continue;
        };
        let Some(mut line) = passage(p, views.get(&p.asset).map_or(60, |v| v.score)) else {
            continue;
        };
        let end = line.start_ms + i64::from(line.frames) * 1000 / i64::from(FPS);
        line.audio = db
            .audio_quality(line.asset)?
            .map(|r| r.excerpt(line.start_ms, end));
        days.entry(d)
            .or_insert_with(|| Day {
                number: d,
                clips: vec![],
                photo: None,
            })
            .clips
            .push((p, line));
    }
    for i in items {
        if i.kind != "photo"
            || i.collection != input.scope.photos
            || !is_jpeg(&i.path)
            || input.omit.contains(&i.id)
        {
            continue;
        }
        if let Some(d) = day(i, input.scope.offset).and_then(|k| days.get_mut(&k)) {
            let rank = |a: &StudioItem| {
                (
                    a.rating.unwrap_or_default(),
                    a.revision.is_some(),
                    Reverse(a.id),
                )
            };
            if d.photo.is_none_or(|p| rank(i) > rank(p)) {
                d.photo = Some(i)
            }
        }
    }
    let mut days = days.into_values().collect::<Vec<_>>();
    // Sample the whole trip when the chapter count exceeds the preview budget.
    let count = days.len().min(MAX_DAYS).min((input.seconds / 24) as usize);
    if days.len() > count {
        let keep = (0..count)
            .map(|i| i * (days.len() - 1) / (count - 1))
            .collect::<HashSet<_>>();
        days = days
            .into_iter()
            .enumerate()
            .filter(|(i, _)| keep.contains(i))
            .map(|(_, d)| d)
            .collect();
    }
    let mut remaining = input.seconds * FPS;
    let mut left = days.len() as u32;
    let mut chosen = Vec::<String>::new();
    for d in &mut days {
        let extra = if input.track.is_some() {
            BRIDGE * (1 + u32::from(d.photo.is_some()))
        } else {
            0
        };
        let mut budget = remaining / left - extra;
        left -= 1;
        d.clips
            .sort_by_key(|(_, l)| (!input.prefer.contains(&l.asset), Reverse(l.rank), l.asset));
        crate::propose::prefer_clearer(&mut d.clips, |(p, l)| {
            if p.reviewed || input.prefer.contains(&l.asset) || l.frames > budget {
                return None;
            }
            Some((&l.text, l.audio.as_ref()?.clarity?))
        });
        let mut n = 0;
        d.clips.retain(|(_, l)| {
            if n == 6 || l.frames > budget || chosen.iter().any(|text| repeated(text, &l.text)) {
                return false;
            }
            n += 1;
            chosen.push(l.text.clone());
            budget -= l.frames;
            remaining -= l.frames;
            true
        });
        d.clips.sort_by_key(|(p, _)| {
            (
                timestamp(
                    by_id[&p.asset].captured.as_deref().unwrap_or_default(),
                    input.scope.offset,
                ),
                p.asset,
            )
        });
        if !d.clips.is_empty() {
            remaining -= extra
        }
    }
    days.retain(|d| !d.clips.is_empty());
    Ok(days)
}

fn assemble(input: &Input, days: &[Day<'_>], look: &Look) -> (Plan, Vec<Value>) {
    let mut used = HashSet::new();
    let mut chapters = vec![];
    let mut plan = Plan {
        version: 1,
        name: input.title.clone(),
        audio: vec![],
        sound: Default::default(),
        shots: vec![],
    };
    let mut at = 0;
    for (i, d) in days.iter().enumerate() {
        let start = at;
        let first = plan.shots.len();
        let title = input
            .titles
            .get(&d.number)
            .cloned()
            .unwrap_or_else(|| format!("Dzień {}", i + 1));
        let mut quotes = vec![];
        for (j, (p, line)) in d.clips.iter().enumerate() {
            let last = j + 1 == d.clips.len();
            let overlay = last && input.track.is_none() && d.photo.is_some();
            let insert = p
                .cutaways
                .iter()
                .find(|c| !used.contains(&c.asset) && !input.omit.contains(&c.asset));
            let intro = j == 0 && input.track.is_some() && insert.is_some();
            let trim = if !overlay && insert.is_some() && (intro || line.frames >= 6 * FPS) {
                BRIDGE
            } else {
                0
            };
            if let Some(c) = insert.filter(|_| trim > 0) {
                plan.shots
                    .push(shot(c.asset, c.start_ms, trim, look.clone()));
                used.insert(c.asset);
            }
            if intro {
                at += trim
            }
            plan.audio.push(Sound {
                asset: line.asset,
                start_ms: line.start_ms,
                at_frame: at,
                frames: line.frames,
                speech: true,
                gain_db: 0.,
            });
            let offset = if intro { 0 } else { trim };
            let frames = line.frames - offset - if overlay { BRIDGE } else { 0 };
            plan.shots.push(shot(
                line.asset,
                line.start_ms + i64::from(offset) * 1000 / i64::from(FPS),
                frames,
                look.clone(),
            ));
            quotes.push(json!({"asset":line.asset,"start_ms":line.start_ms,"frames":line.frames,"text":line.text,"at":at,"audio":line.audio}));
            at += line.frames;
        }
        if let Some(photo) = d.photo {
            let mut s = shot(photo.id, 0, BRIDGE, Look::Native);
            s.fit = true;
            plan.shots.push(s);
            if input.track.is_some() {
                at += BRIDGE
            }
        }
        if plan.shots[first].frames > BRIDGE && plan.shots[first].asset == d.clips[0].0.asset {
            let mut rest = plan.shots[first].clone();
            rest.start_ms += 3000;
            rest.frames -= BRIDGE;
            plan.shots[first].frames = BRIDGE;
            plan.shots.insert(first + 1, rest);
        }
        let opener = &mut plan.shots[first];
        opener.title = title.clone();
        opener.subtitle = if i == 0 {
            input.title.clone()
        } else {
            format!("{:02}  /  {:02}", i + 1, days.len())
        };
        chapters.push(json!({"day":d.number,"title":title,"at":start,"frames":at-start,"photo":d.photo.map(|p|p.id),"revision":d.photo.and_then(|p|p.revision.as_ref()),"quotes":quotes,"cover":opener.asset}));
    }
    if let Some(s) = plan.shots.last_mut() {
        s.fade_out = true
    }
    (plan, chapters)
}

struct Job {
    route: Option<crate::studio::routes::Route>,
    db: Catalog,
    cfg: Config,
    plan: Plan,
    preview: Value,
    track: Option<(String, u64, std::time::SystemTime)>,
    collection: String,
    slug: String,
}

fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.len() <= 100 && !title.chars().any(char::is_control)
}
fn prepare(app: &App, input: &Input) -> Web<Job> {
    let cache = cache(app)?;
    if !(120..=540).contains(&input.seconds)
        || !valid_title(&input.title)
        || input.titles.len() > 64
        || input.titles.values().any(|s| !valid_title(s))
        || input.omit.len() > 512
        || input.prefer.len() > 512
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let track_stamp = if let Some(name) = &input.track {
        if !music::tracks(cache).contains(name) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let meta = cache.join("music").join(name).metadata().map_err(failed)?;
        Some((name, meta.len(), meta.modified().map_err(failed)?))
    } else {
        None
    };
    let db = Catalog::read_view(&app.path).map_err(failed)?;
    db.check_project_kind(input.scope.project, "vlog")
        .map_err(|_| StatusCode::CONFLICT)?;
    let pitches = stories(app, &db, &input.scope)?;
    let items = db.project_items(input.scope.project).map_err(failed)?;
    let days = select(&db, input, &items, &pitches, &app.visuals).map_err(failed)?;
    if days.len() < 2 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let config = fs::read(cache.join("director.json")).map_err(failed)?;
    let cfg: Config = serde_json::from_slice(&config).map_err(failed)?;
    let look = cfg
        .luts
        .get(&input.scope.collection)
        .map(|p| Look::from_lut(p))
        .transpose()
        .map_err(failed)?
        .unwrap_or_default();
    let (mut plan, chapters) = assemble(input, &days, &look);
    let tracked = tracking::apply(&mut plan, &app.tracks, None);
    let overrides = crate::finishing::load(cache).map_err(failed)?;
    crate::finishing::attach(&db, cache, &mut plan, &overrides).map_err(failed)?;
    plan.default_speech_cleanup();
    let frames = plan.validate(&db).map_err(failed)?;
    if frames < 60 * FPS {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let route = crate::studio::timelines::animation(&db, input.scope.project)?;
    let speech = crate::sound::cleanup::identity(
        &db,
        cache,
        plan.audio.iter().filter(|a| a.speech).map(|a| a.asset),
    )
    .map_err(failed)?;
    let mut id = digest(&("vlog-v1", &plan, &chapters, &track_stamp, &config, speech))?;
    if let Some(layer) = &route {
        id = digest(&("route-v1", id, layer))?;
    }
    let slug = format!("vlog-{id}");
    let preview = json!({"id":slug,"scope":input.scope,"title":input.title,"seconds":input.seconds,"frames":frames,"tracked":tracked,"track":input.track,"chapters":chapters,"shots":plan.shots.len()});
    Ok(Job {
        route,
        db,
        cfg,
        plan,
        preview,
        track: track_stamp.map(|(name, len, time)| (name.clone(), len, time)),
        collection: input.scope.collection.clone(),
        slug,
    })
}

impl Job {
    fn run(mut self, cache: &Path) -> Result<()> {
        let root = cache.join("edits");
        fs::create_dir_all(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "invalid edits folder");
        let stage = tempfile::tempdir_in(&root)?;
        let output = stage.path().join("render");
        let frames = self.plan.validate(&self.db)?;
        let music = if let Some((track, len, modified)) = self.track {
            ensure!(music::tracks(cache).contains(&track), "track unavailable");
            let path = cache.join("music").join(track);
            if let Some(grid) = music::analyze(&path)? {
                self.preview["aligned"] = json!(music::align(&mut self.plan, &grid));
                ensure!(self.plan.validate(&self.db)? == frames, "duration changed");
            }
            let bed = stage.path().join("bed.wav");
            music::bed(&path, &bed, &self.plan, frames)?;
            let stamp = path.symlink_metadata()?;
            ensure!(
                stamp.is_file() && stamp.len() == len && stamp.modified()? == modified,
                "track changed during assembly"
            );
            Some(bed)
        } else {
            None
        };
        let path = stage.path().join("plan.json");
        fs::write(&path, serde_json::to_vec(&self.plan)?)?;
        Render {
            plan: path,
            cache: cache.to_owned(),
            output: output.clone(),
            masters: None,
            font: Some(self.cfg.caption_font.clone()),
            face: self.cfg.caption_face,
            music,
            luts: self
                .cfg
                .luts
                .get(&self.collection)
                .and_then(|p| p.parent().map(Path::to_owned)),
            finish: false,
            hd: false,
        }
        .render(&self.db)?;
        if let Some(route) = self.route {
            route.composite(&output, frames)?;
        }
        Captions {
            folder: output.clone(),
            font: Some(self.cfg.caption_font),
            face: self.cfg.caption_face,
            cues: None,
        }
        .run(&self.db)?;
        fs::write(
            output.join("vlog.json"),
            serde_json::to_vec_pretty(&self.preview)?,
        )?;
        ensure!(!root.join(&self.slug).try_exists()?, "existing edit");
        fs::rename(output, root.join(self.slug))?;
        Ok(())
    }
}

pub(in crate::studio) async fn create(
    State(app): State<App>,
    Json(data): Json<Input>,
) -> Web<Json<Value>> {
    let project = data.scope.project;
    let worker = app.clone();
    let (job, render) =
        tokio::task::spawn_blocking(move || prepare(&worker, &data).map(|j| (j, data.render)))
            .await
            .map_err(failed)??;
    let Some(token) = render else {
        let mut preview = job.preview;
        if project.is_some() {
            preview["plan"] = json!(job.plan);
        }
        return Ok(Json(preview));
    };
    if token != job.slug {
        return Err(StatusCode::CONFLICT);
    }
    let family = job.slug.clone();
    let result = schedule(app.clone(), job.slug.clone(), move |cache| job.run(cache))?;
    super::super::projects::record(&app, project, &family)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::planner::Insert;
    use super::*;
    use crate::propose::phrases;
    use cinebase_catalog::Cue;

    fn input() -> Input {
        serde_json::from_value(json!({"scope":{"collection":"trip","photos":"trip","offset":120},"title":"Trip","seconds":120})).unwrap()
    }
    fn item(id: i64, day: i64, photo: bool) -> StudioItem {
        StudioItem {
            id,
            moment: id,
            path: format!("{id}.{}", if photo { "jpg" } else { "mp4" }),
            collection: "trip".into(),
            kind: if photo {
                "photo".into()
            } else {
                "video".into()
            },
            duration: 30000,
            captured: Some(format!("2026-03-{day:02} 12:00:00")),
            camera: None,
            rating: None,
            keywords: vec![],
            tags: String::new(),
            revision: None,
        }
    }
    fn pitch(id: i64) -> Pitch {
        let lines = phrases(
            id,
            &[Cue {
                start_ms: 200,
                end_ms: 14200,
                text: format!("Day {id} along bay {id}."),
            }],
            &[],
        );
        Pitch {
            reviewed: false,
            select_ms: None,
            asset: id,
            preferred: None,
            hook: 200,
            lines,
            cutaways: vec![Insert {
                asset: id + 100,
                moment: id,
                start_ms: 0,
                label: "sea".into(),
                gap: 0,
            }],
            photo: None,
        }
    }
    #[test]
    fn photo_and_video_share_local_day_even_at_midnight() {
        let mut video = item(1, 1, false);
        video.captured = Some("2026-03-01T22:30:00Z".into());
        assert_eq!(day(&video, 120), day(&item(2, 2, true), 120));
        assert_ne!(day(&video, 0), day(&item(2, 2, true), 0));
    }
    #[test]
    fn sample_first_and_last_days_within_budget() {
        let db = Catalog::open(Path::new(":memory:")).unwrap();
        let mut req = input();
        req.track = Some("test.wav".into());
        let items = (1..=15).map(|i| item(i, i, false)).collect::<Vec<_>>();
        let clips = (1..=15).map(pitch).collect::<Vec<_>>();
        let selected = select(&db, &req, &items, &clips, &Default::default()).unwrap();
        assert_eq!(selected.len(), 5);
        assert_eq!(selected[0].clips[0].1.asset, 1);
        assert_eq!(selected.last().unwrap().clips[0].1.asset, 15);
        let (plan, chapters) = assemble(&req, &selected, &Look::Native);
        assert_eq!(chapters.len(), 5);
        assert_eq!(plan.audio[0].at_frame, BRIDGE);
        assert!(plan.shots.iter().map(|s| s.frames).sum::<u32>() <= req.seconds * FPS);
    }
    #[test]
    fn jpeg_finale_keeps_full_audio_and_never_uses_log() {
        let db = Catalog::open(Path::new(":memory:")).unwrap();
        let mut req = input();
        let mut raw = item(3, 1, true);
        raw.path = "image.ARW".into();
        raw.rating = Some(5);
        let items = [item(1, 1, false), item(2, 1, true), raw];
        let clips = [pitch(1)];
        for scored in [false, true] {
            req.track = scored.then(|| "music.wav".into());
            let days = select(&db, &req, &items, &clips, &Default::default()).unwrap();
            let (plan, chapters) = assemble(&req, &days, &Look::LogPreview);
            let last = plan.shots.last().unwrap();
            assert!(last.fit && last.fade_out);
            assert_eq!(last.asset, 2);
            assert_eq!(last.look, Look::Native);
            let total = plan.shots.iter().map(|s| s.frames).sum::<u32>();
            assert_eq!(total, 14 * FPS + if scored { BRIDGE * 2 } else { 0 });
            assert_eq!(chapters[0]["frames"], total);
            assert_eq!(plan.audio[0].frames, 14 * FPS);
        }
        req.omit.insert(2);
        let days = select(&db, &req, &items, &clips, &Default::default()).unwrap();
        assert!(days[0].photo.is_none());
        req.omit.insert(1);
        assert!(
            select(&db, &req, &items, &clips, &Default::default())
                .unwrap()
                .is_empty()
        );
    }
}
