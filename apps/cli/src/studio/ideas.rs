use super::{App, Web, failed};
use crate::{
    captions::Captions,
    edit::{FPS, Look, Plan, Shot, Sound},
    propose::{Line, select, spoken_lines},
    render::Render,
    vision::MODEL,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use cinebase_catalog::{Catalog, Cue, Inspiration, Query, Ranking};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub caption_font: PathBuf,
    #[serde(default)]
    pub caption_face: u32,
    #[serde(default)]
    pub luts: BTreeMap<String, PathBuf>,
}

impl Config {
    pub(super) fn render(
        &self,
        db: &Catalog,
        collection: &str,
        plan: &Plan,
        cache: &std::path::Path,
        output: &std::path::Path,
        route: Option<&super::routes::Route>,
    ) -> Result<()> {
        let path = output
            .parent()
            .context("missing staging directory")?
            .join("plan.json");
        fs::write(&path, serde_json::to_vec(plan)?)?;
        Render {
            plan: path,
            cache: cache.to_owned(),
            output: output.to_owned(),
            masters: None,
            font: None,
            face: 0,
            music: None,
            luts: self
                .luts
                .get(collection)
                .and_then(|p| p.parent().map(|p| p.to_owned())),
            finish: false,
            hd: false,
        }
        .render(db)?;
        if let Some(route) = route {
            route.composite(output, plan.validate(db)?)?;
        }
        Captions {
            folder: output.to_owned(),
            font: Some(self.caption_font.clone()),
            face: self.caption_face,
            cues: None,
        }
        .run(db)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Jobs {
    pub running: Option<i64>,
    pub directing: Option<String>,
    pub stage: Option<&'static str>,
    pub last_failure: Option<String>,
    pub failed: HashSet<i64>,
}

struct Speech {
    collection: String,
    asset: i64,
    cues: Vec<Cue>,
    audio: Option<cinebase_catalog::audio::Report>,
}

fn speech(db: &Catalog, app: &App) -> Result<Vec<Speech>> {
    let mut tracks = vec![];
    for item in db.studio_items()? {
        if item.kind == "video" && app.cache(item.id, "mp4").is_some() {
            let cues = db.speech(item.id)?;
            if !cues.is_empty() {
                tracks.push(Speech {
                    audio: db.audio_quality(item.id)?,
                    collection: item.collection,
                    asset: item.id,
                    cues,
                });
            }
        }
    }
    Ok(tracks)
}

fn matches(tracks: &[Speech], collection: &str, topic: &str) -> Vec<Line> {
    let terms = topic
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let lines = tracks
        .iter()
        .filter(|s| s.collection == collection)
        .flat_map(|s| spoken_lines(s.asset, &s.cues, &terms, s.audio.as_ref()))
        .collect();
    select(lines, 42).0
}

fn suggestions(tracks: &[Speech]) -> Vec<Value> {
    let mut ideas = vec![];
    let collections = tracks
        .iter()
        .map(|t| &t.collection)
        .collect::<std::collections::BTreeSet<_>>();
    for collection in collections {
        for (title, topic, visual, photo) in [
            (
                "Jak wygląda noc na wyprawie?",
                "noc, zasną, spać, polarn",
                "midnight sun over a harbor",
                false,
            ),
            (
                "Co było najtrudniejsze na szlaku?",
                "buty, butach, lewy but, rzekę",
                "hiking boots in snow",
                false,
            ),
            (
                "Jak ładuję sprzęt w podróży?",
                "ładow, prąd, gniazdk",
                "camera batteries charging",
                false,
            ),
            (
                "Zanim zrobiłem to zdjęcie",
                "zdję, fotk, fotograf",
                "wildlife photography",
                true,
            ),
            ("Jak wygląda wachta?", "wacht", "sailing boat at sea", false),
            (
                "Co udało się zobaczyć?",
                "niedźwied, lisy, lisk, renifer",
                "arctic wildlife",
                false,
            ),
            (
                "Co spakowałem na wyjazd?",
                "plecak, zabrał, sprzęt",
                "travel backpack",
                false,
            ),
        ] {
            let lines = matches(tracks, collection, topic);
            if let Some(first) = lines.first() {
                ideas.push(json!({"title":title,"topic":topic,"visual":visual,"photo_required":photo,"collection":collection,"count":lines.len(),"quote":first.text}));
            }
        }
    }
    ideas.sort_by_key(|i| std::cmp::Reverse(i["count"].as_u64()));
    ideas
}

fn slug(id: i64, v: char) -> String {
    format!("idea-{id}-{v}")
}

fn ready(app: &App, id: i64) -> bool {
    app.options.cache.as_ref().is_some_and(|cache| {
        ['a', 'b', 'c']
            .iter()
            .all(|v| super::cut_file(cache, &slug(id, *v), "captioned.mp4").is_some())
    })
}

fn board(app: &App) -> Result<Value> {
    let db = Catalog::read_only(&app.path)?;
    let tracks = speech(&db, app)?;
    let mut cards = vec![];
    let enabled = app
        .options
        .cache
        .as_ref()
        .is_some_and(|p| p.join("director.json").is_file());
    for idea in db.ideas()? {
        let b = &idea.brief;
        let lines = matches(&tracks, &b.collection, &b.topic);
        let id = idea.id;
        let jobs = app.jobs.lock().map_err(|_| anyhow::anyhow!("job lock"))?;
        let status = if jobs.running == Some(id) {
            "rendering"
        } else if ready(app, id) {
            "ready"
        } else if b.photo_required && b.photo.is_none() {
            "photo"
        } else if lines.is_empty() {
            "speech"
        } else if jobs.failed.contains(&id) {
            "failed"
        } else {
            "draft"
        };
        cards.push(json!({"idea":idea,"lines":lines,"status":status}));
    }
    Ok(
        json!({"cards":cards,"suggestions":suggestions(&tracks),"enabled":enabled,"running":app.jobs.lock().map_err(|_|anyhow::anyhow!("job lock"))?.running}),
    )
}

pub(super) async fn list(State(app): State<App>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || board(&app).map(Json).map_err(failed))
        .await
        .map_err(failed)?
}

pub(super) async fn add(State(app): State<App>, Json(data): Json<Inspiration>) -> Web<Json<i64>> {
    app.db
        .lock()
        .map_err(failed)?
        .add_idea(&data)
        .map(Json)
        .map_err(|_| StatusCode::BAD_REQUEST)
}

pub(super) async fn feedback(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(text): Json<String>,
) -> Web<Json<bool>> {
    app.db
        .lock()
        .map_err(failed)?
        .idea_feedback(id, &text)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(true))
}

pub(super) fn shot(asset: i64, start_ms: i64, frames: u32, look: Look) -> Shot {
    Shot {
        speed: vec![],
        asset,
        start_ms,
        frames,
        look,
        finish: None,
        focus_x: 0.5,
        focus_y: 0.5,
        pan: vec![],
        exposure: 0.,
        zoom_to: 1.,
        title: String::new(),
        subtitle: String::new(),
        fade_out: false,
        fit: false,
        reveal: None,
        jpeg_digest: None,
    }
}

fn assemble(b: &Inspiration, lines: &[Line], look: &Look) -> Plan {
    let mut plan = Plan {
        version: 1,
        name: b.title.clone(),
        audio: vec![],
        sound: Default::default(),
        shots: vec![],
    };
    let mut at = 0;
    for line in lines {
        plan.audio.push(Sound {
            asset: line.asset,
            start_ms: line.start_ms,
            at_frame: at,
            frames: line.frames,
            gain_db: 0.,
            speech: true,
        });
        let first = if at == 0 {
            (3 * FPS).min(line.frames)
        } else {
            line.frames
        };
        plan.shots
            .push(shot(line.asset, line.start_ms, first, look.clone()));
        if first < line.frames {
            plan.shots.push(shot(
                line.asset,
                line.start_ms + 3000,
                line.frames - first,
                look.clone(),
            ));
        }
        at += line.frames;
    }
    if let Some(id) = b.photo {
        let mut still = shot(id, 0, 3 * FPS, Look::Native);
        still.fit = true;
        plan.shots.push(still);
    }
    if let Some(last) = plan.shots.last_mut() {
        last.fade_out = true;
    }
    plan.default_speech_cleanup();
    plan
}

fn generate(app: &App, id: i64) -> Result<()> {
    let cache = app.options.cache.as_ref().context("missing cache")?;
    let cfg: Config = serde_json::from_slice(&fs::read(cache.join("director.json"))?)?;
    let db = Catalog::read_only(&app.path)?;
    let b = db
        .ideas()?
        .into_iter()
        .find(|i| i.id == id)
        .context("missing idea")?
        .brief;
    ensure!(!b.photo_required || b.photo.is_some(), "missing photo");
    if let Some(photo) = b.photo {
        ensure!(
            db.studio_items()?
                .iter()
                .any(|i| i.id == photo && i.revision.is_some()),
            "missing export"
        );
    }
    let lines = matches(&speech(&db, app)?, &b.collection, &b.topic);
    ensure!(!lines.is_empty(), "no speech");
    let lut = cfg.luts.get(&b.collection);
    let look = lut
        .map(|p| Look::from_lut(p))
        .transpose()?
        .unwrap_or_default();
    let mut plan = assemble(&b, &lines, &look);
    let mut used = lines.iter().map(|l| l.asset).collect::<HashSet<_>>();
    let embedding = app
        .encoder
        .lock()
        .map_err(|_| anyhow::anyhow!("model lock"))?
        .text(&b.visual)?;
    let hits = db.studio_search(
        &Query {
            text: &b.visual,
            collection: Some(&b.collection),
            embedding: embedding.as_deref().map(|v| (MODEL, v)),
            ranking: Ranking::Exact,
            limit: 50,
            offset: 0,
        },
        Some("video"),
    )?;
    let opening = &plan.shots[0];
    let ms = (opening.frames * 1000).div_ceil(FPS) as i64;
    let mut variants = vec![opening.clone()];
    for h in hits {
        if !used.insert(h.asset_id) || app.cache(h.asset_id, "mp4").is_none() {
            continue;
        }
        let duration = db.indexed_duration(h.asset_id)?;
        if duration < ms {
            continue;
        }
        let mut alt = opening.clone();
        alt.asset = h.asset_id;
        alt.start_ms = ((h.start_ms + h.end_ms - ms) / 2).clamp(0, duration - ms);
        variants.push(alt);
        if variants.len() == 3 {
            break;
        }
    }
    ensure!(variants.len() == 3, "need two distinct matching cutaways");
    let root = cache.join("edits");
    fs::create_dir_all(&root)?;
    ensure!(root.symlink_metadata()?.is_dir(), "invalid edits folder");
    let stage = tempfile::tempdir_in(&root)?;
    let mut outputs = vec![];
    let overrides = crate::finishing::load(cache)?;
    for (v, opening) in ['a', 'b', 'c'].into_iter().zip(variants) {
        let slug = slug(id, v);
        let output = stage.path().join(&slug);
        ensure!(!root.join(&slug).try_exists()?, "existing edit");
        plan.name = format!("{} · {}", b.title, v.to_ascii_uppercase());
        plan.shots[0] = opening;
        crate::finishing::attach(&db, cache, &mut plan, &overrides)?;
        cfg.render(&db, &b.collection, &plan, cache, &output, None)?;
        outputs.push((output, root.join(slug)));
    }
    for (source, target) in outputs {
        fs::rename(source, target)?;
    }
    Ok(())
}

pub(super) async fn generate_ideas(State(app): State<App>, Path(id): Path<i64>) -> Web<Json<bool>> {
    if !app
        .db
        .lock()
        .map_err(failed)?
        .ideas()
        .map_err(failed)?
        .iter()
        .any(|i| i.id == id)
    {
        return Err(StatusCode::NOT_FOUND);
    }
    {
        let mut jobs = app.jobs.lock().map_err(failed)?;
        if jobs.running.is_some() || jobs.directing.is_some() || ready(&app, id) {
            return Err(StatusCode::CONFLICT);
        }
        jobs.running = Some(id);
        jobs.failed.remove(&id);
    }
    tokio::spawn(async move {
        let worker = app.clone();
        let result = tokio::task::spawn_blocking(move || generate(&worker, id)).await;
        if let Ok(mut jobs) = app.jobs.lock() {
            jobs.running = None;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("Idea {id}: {result:?}");
                jobs.failed.insert(id);
            }
        }
    });
    Ok(Json(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_collection_and_photo_finale() {
        let tracks = ["north", "south"].map(|c| Speech {
            audio: None,
            collection: c.into(),
            asset: 1,
            cues: vec![Cue {
                start_ms: 200,
                end_ms: 5800,
                text: "Czas na moją nocną wachtę.".into(),
            }],
        });
        let b = Inspiration {
            collection: "north".into(),
            title: "Rejs".into(),
            topic: "wacht".into(),
            visual: "sea".into(),
            source: String::new(),
            photo_required: true,
            photo: Some(5),
        };
        let lines = matches(&tracks, &b.collection, &b.topic);
        assert!(matches(&tracks, "other", &b.topic).is_empty());
        assert_eq!(lines.len(), 1);
        assert!(!suggestions(&tracks).is_empty());
        let plan = assemble(&b, &lines, &Look::LogPreview);
        assert_eq!(plan.audio.len(), 1);
        assert_eq!(plan.audio[0].frames, 168);
        assert_eq!(plan.shots.len(), 3);
        assert_eq!(plan.shots[0].frames, 90);
        assert_eq!(plan.shots[1].start_ms, 3200);
        assert_eq!(plan.shots[1].frames, 78);
        assert_eq!(plan.shots[2].asset, 5);
        assert_eq!(plan.shots[2].look, Look::Native);
    }
}
