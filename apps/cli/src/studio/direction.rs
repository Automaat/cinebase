mod agent;
pub(super) mod planner;
pub(super) mod vlog;
pub(super) use agent::narrative;

use super::{App, Web, cut_file, failed, ideas::Config};
use crate::edit::Look;
use anyhow::{Result, ensure};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use cinebase_catalog::Catalog;
use planner::{Brief, Pitch, Scope, Version, scan, variants};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path as FsPath, PathBuf},
};

pub(super) fn digest(data: &impl serde::Serialize) -> Web<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(data).map_err(failed)?)
    ))
}

pub(super) fn cache(app: &App) -> Web<&FsPath> {
    app.options
        .cache
        .as_deref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

pub(super) fn load_study(path: &FsPath) -> Result<crate::study::Report> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn stories(app: &App, db: &Catalog, scope: &Scope) -> Web<Vec<Pitch>> {
    if !scope.valid() {
        return Err(StatusCode::BAD_REQUEST);
    }
    scan(db, scope, &app.study, &app.visuals, |asset| {
        app.cache(asset, "mp4").is_some()
    })
    .map_err(failed)
}

pub(super) async fn discover(
    State(app): State<App>,
    Query(scope): Query<Scope>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        let mut results = vec![];
        for pitch in stories(&app, &db, &scope)? {
            results.push(json!({"pitch":pitch,"revision":digest(&pitch)?}));
        }
        let enabled = cache(&app)?.join("director.json").is_file();
        let agent = enabled && agent::installed(cache(&app)?);
        Ok(Json(
            json!({"stories":results,"enabled":enabled,"agent":agent,"tracking":!app.tracks.is_empty()}),
        ))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    brief: Brief,
    revision: String,
    render: Option<String>,
}

struct Batch {
    route: Option<super::routes::Route>,
    db: Catalog,
    cfg: Config,
    brief: Brief,
    versions: Vec<Version>,
    review: Value,
    id: String,
}

fn assemble(app: &App, request: Request) -> Web<Batch> {
    let brief = request.brief;
    let db = Catalog::read_view(&app.path).map_err(failed)?;
    db.check_project_kind(brief.scope.project, "reel")
        .map_err(|_| StatusCode::CONFLICT)?;
    let pitches = stories(app, &db, &brief.scope)?;
    let pitch = pitches
        .iter()
        .find(|p| p.asset == brief.asset)
        .ok_or(StatusCode::CONFLICT)?;
    if digest(pitch)? != request.revision {
        return Err(StatusCode::CONFLICT);
    }
    let config =
        fs::read(cache(app)?.join("director.json")).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let cfg: Config = serde_json::from_slice(&config).map_err(failed)?;
    let look = cfg
        .luts
        .get(&brief.scope.collection)
        .map(|p| Look::from_lut(p))
        .transpose()
        .map_err(failed)?
        .unwrap_or_default();
    let mut versions =
        variants(pitch, &brief, &look).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let overrides = crate::finishing::load(cache(app)?).map_err(failed)?;
    for v in &mut versions {
        if brief.auto_frame {
            crate::visuals::tracking::apply(&mut v.plan, &app.tracks, None);
        }
        crate::finishing::attach(&db, cache(app)?, &mut v.plan, &overrides).map_err(failed)?;
        v.plan.validate(&db).map_err(failed)?;
    }
    let route = super::timelines::animation(&db, brief.scope.project)?;
    let mut id = digest(&(
        &request.revision,
        &brief,
        &versions,
        crate::sound::cleanup::identity(
            &db,
            cache(app)?,
            versions
                .iter()
                .flat_map(|v| v.plan.audio.iter().map(|a| a.asset)),
        )
        .map_err(failed)?,
        &cfg.caption_font,
        cfg.caption_face,
    ))?;
    if let Some(layer) = &route {
        id = digest(&("route-v1", id, layer))?;
    }
    let title = pitch
        .lines
        .iter()
        .find(|l| l.start_ms == brief.hook)
        .unwrap()
        .text
        .clone();
    let mut cuts = Vec::new();
    for v in &versions {
        let shots = v
            .plan
            .shots
            .iter()
            .map(|s| {
                json!({
                    "asset":s.asset, "frames":s.frames, "start_ms":s.start_ms
                })
            })
            .collect::<Vec<_>>();
        cuts.push(json!({
            "key":v.key, "label":v.label, "frames":v.frames,
            "slug":slug(&id,v.key), "quotes":v.quotes, "shots":shots
        }));
    }
    let mut review = json!({"id":id,"title":title,"brief":brief,"cuts":cuts});
    if request.render.is_none() && agent::installed(cache(app)?) {
        review["endings"] = agent::endings(&db, &pitches, pitch, &brief)?;
    }
    Ok(Batch {
        route,
        db,
        cfg,
        brief,
        versions,
        review,
        id,
    })
}

fn slug(id: &str, key: char) -> String {
    format!("story-{id}-{key}")
}

fn complete(cache: &FsPath, slug: &str) -> bool {
    [
        "edit.json",
        "captioned.mp4",
        "speech.srt",
        "vertical.mp4",
        "landscape.mp4",
    ]
    .iter()
    .all(|f| cut_file(cache, slug, f).is_some())
}

fn directory(cache: &FsPath, id: &str) -> Option<PathBuf> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(
        cut_file(cache, &slug(id, 'a'), "edit.json")?
            .parent()?
            .to_owned(),
    )
}

fn read_review(cache: &FsPath, id: &str) -> Option<Value> {
    let root = directory(cache, id)?;
    let path = root.join("review.json");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut review: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    if review["id"] != id
        || !review["cuts"]
            .as_array()?
            .iter()
            .all(|v| complete(cache, v["slug"].as_str().unwrap_or_default()))
    {
        return None;
    }
    let choice = root.join("choice.json");
    if choice.symlink_metadata().is_ok_and(|m| m.is_file()) {
        review["choice"] = serde_json::from_slice(&fs::read(choice).ok()?).ok()?;
    }
    review["created"] = json!(
        path.metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs()
    );
    Some(review)
}

impl Batch {
    fn run(self, cache: &FsPath) -> Result<()> {
        let root = cache.join("edits");
        fs::create_dir_all(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "invalid edits folder");
        let stage = tempfile::tempdir_in(&root)?;
        // Publish A last. A retry can reuse complete siblings after a restart.
        for v in self.versions.iter().rev() {
            let name = slug(&self.id, v.key);
            let dest = root.join(&name);
            if v.key != 'a' && complete(cache, &name) {
                continue;
            }
            ensure!(!dest.try_exists()?, "existing edit");
            let output = stage.path().join(&name);
            self.cfg.render(
                &self.db,
                &self.brief.scope.collection,
                &v.plan,
                cache,
                &output,
                self.route.as_ref(),
            )?;
            if v.key == 'a' {
                fs::write(
                    output.join("review.json"),
                    serde_json::to_vec(&self.review)?,
                )?;
            }
            fs::rename(output, dest)?;
        }
        Ok(())
    }
}

pub(super) async fn prepare(State(app): State<App>, Json(data): Json<Request>) -> Web<Json<Value>> {
    let project = data.brief.scope.project;
    let requested = data.render.clone();
    let worker = app.clone();
    let batch = tokio::task::spawn_blocking(move || assemble(&worker, data))
        .await
        .map_err(failed)??;
    let Some(id) = requested else {
        let mut review = batch.review;
        if project.is_some() {
            review["plan"] = json!(batch.versions[0].plan);
        }
        return Ok(Json(review));
    };
    if id != batch.id {
        return Err(StatusCode::CONFLICT);
    }
    let family = format!("story-{id}");
    let result = schedule(app.clone(), id, move |cache| batch.run(cache))?;
    super::projects::record(&app, project, &family)?;
    Ok(result)
}

pub(super) fn schedule(
    app: App,
    id: String,
    run: impl FnOnce(&FsPath) -> Result<()> + Send + 'static,
) -> Web<Json<Value>> {
    let cache = cache(&app)?.to_owned();
    {
        let mut jobs = app.jobs.lock().map_err(failed)?;
        if ((id.starts_with("music-")
            || id.starts_with("graphics-")
            || id.starts_with("vlog-")
            || id.starts_with("timeline-"))
            && ["edit.json", "vertical.mp4", "landscape.mp4"]
                .iter()
                .all(|file| cut_file(&cache, &id, file).is_some()))
            || read_review(&cache, &id).is_some()
        {
            return Ok(Json(json!({"id":id,"status":"ready"})));
        }
        if jobs.running.is_some() || jobs.directing.is_some() {
            return Err(StatusCode::CONFLICT);
        }
        jobs.directing = Some(id.clone());
        jobs.last_failure = None;
    }
    let response = json!({"id":id,"status":"rendering"});
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || run(&cache)).await;
        if let Ok(mut jobs) = app.jobs.lock() {
            jobs.stage = None;
            jobs.directing = None;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("Story {id}: {result:?}");
                jobs.last_failure = Some(id);
            }
        }
    });
    Ok(Json(response))
}

pub(super) async fn runs(State(app): State<App>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let cache = cache(&app)?;
        // Read status first so a just-finished batch cannot disappear between refreshes.
        let (running, failed_id, busy, stage) = {
            let jobs = app.jobs.lock().map_err(failed)?;
            (
                jobs.directing.clone(),
                jobs.last_failure.clone(),
                jobs.running.is_some() || jobs.directing.is_some(),
                jobs.stage,
            )
        };
        let mut reviews = vec![];
        let root = cache.join("edits");
        if root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            for entry in fs::read_dir(root).map_err(failed)?.flatten() {
                let name = entry.file_name();
                let id = name
                    .to_str()
                    .and_then(|s| s.strip_prefix("story-"))
                    .and_then(|s| s.strip_suffix("-a"));
                if let Some(review) = id.and_then(|id| read_review(cache, id)) {
                    reviews.push(review);
                }
            }
        }
        reviews.sort_by_key(|r| std::cmp::Reverse(r["created"].as_u64()));
        Ok(Json(json!({
            "runs":reviews, "running":running, "failed":failed_id, "busy":busy, "stage":stage
        })))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    key: Option<char>,
}

fn save(cache: &FsPath, id: &str, choice: Option<char>) -> Web<()> {
    let root = directory(cache, id).ok_or(StatusCode::NOT_FOUND)?;
    let review = read_review(cache, id).ok_or(StatusCode::NOT_FOUND)?;
    if let Some(key) = choice
        && !review["cuts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["key"] == json!(key))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let file = tempfile::NamedTempFile::new_in(&root).map_err(failed)?;
    serde_json::to_writer(&file, &choice).map_err(failed)?;
    file.persist(root.join("choice.json")).map_err(failed)?;
    Ok(())
}

pub(super) async fn choose(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(data): Json<Choice>,
) -> Web<Json<bool>> {
    tokio::task::spawn_blocking(move || {
        save(cache(&app)?, &id, data.key)?;
        Ok(Json(true))
    })
    .await
    .map_err(failed)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_batches_accept_a_persisted_choice() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        let id = "e".repeat(64);
        assert!(directory(cache, "../outside").is_none());
        let a = slug(&id, 'a');
        let b = slug(&id, 'b');
        let first = cache.join("edits").join(&a);
        let second = cache.join("edits").join(&b);
        for folder in [&first, &second] {
            fs::create_dir_all(folder.join("captions")).unwrap();
            for f in [
                "vertical.mp4",
                "landscape.mp4",
                "edit.json",
                "captions/vertical.mp4",
            ] {
                fs::write(folder.join(f), []).unwrap();
            }
        }
        let review = json!({"id":id,"cuts":[{"key":"a","slug":a},{"key":"b","slug":b}]});
        fs::write(
            first.join("review.json"),
            serde_json::to_vec(&review).unwrap(),
        )
        .unwrap();
        fs::write(first.join("captions/speech.srt"), []).unwrap();
        assert_eq!(save(cache, &id, Some('b')), Err(StatusCode::NOT_FOUND));
        fs::write(second.join("captions/speech.srt"), []).unwrap();
        assert_eq!(save(cache, &id, Some('c')), Err(StatusCode::BAD_REQUEST));
        save(cache, &id, Some('b')).unwrap();
        assert_eq!(read_review(cache, &id).unwrap()["choice"], "b");
        save(cache, &id, None).unwrap();
        assert!(read_review(cache, &id).unwrap()["choice"].is_null());
    }
}
