//! Read one private Classic collection through a host-configured local MCP server.
use super::{App, Web, failed};
use crate::{lightroom, vision::Encoder};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use cinebase_catalog::{Catalog, LightroomLink, is_jpeg};
use rmcp::{
    RoleClient, ServiceExt, model::CallToolRequestParams, service::RunningService,
    transport::TokioChildProcess,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{process::Command, runtime::Runtime, time::timeout};

struct Client {
    service: RunningService<RoleClient, ()>,
    runtime: Runtime,
}

fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

impl Client {
    fn connect(app: &App) -> Result<Self> {
        let exe = app
            .options
            .lightroom_mcp
            .as_ref()
            .context("Lightroom MCP is not configured")?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let service = runtime.block_on(async {
            let mut command = Command::new(exe);
            command.kill_on_drop(true);
            let transport = TokioChildProcess::new(command)?;
            timeout(Duration::from_secs(15), ().serve(transport))
                .await?
                .map_err(anyhow::Error::from)
        })?;
        Ok(Self { runtime, service })
    }

    fn call(&self, name: &'static str, args: Value) -> Result<Value> {
        let params = CallToolRequestParams::new(name)
            .with_arguments(args.as_object().context("expected arguments")?.clone());
        let reply = self.runtime.block_on(async {
            let seconds = if name == "export_photos" { 360 } else { 45 };
            timeout(Duration::from_secs(seconds), self.service.call_tool(params)).await
        })??;
        ensure!(
            reply.is_error != Some(true),
            "Lightroom tool failed: {name}"
        );
        let text = reply
            .content
            .first()
            .and_then(|b| b.as_text())
            .context("no MCP result")?;
        Ok(serde_json::from_str(&text.text)?)
    }

    fn catalog(&self) -> Result<String> {
        let info = self.call("get_catalog_info", json!({}))?;
        let path = info["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing catalog")?;
        Ok(hash(path))
    }

    fn pages(&self, album: Option<&str>) -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        let mut total = None;
        loop {
            let mut args = json!({"offset":rows.len(),"limit":100});
            let (tool, key) = if let Some(name) = album {
                args["collection_name"] = json!(name);
                args["include_revision"] = json!(true);
                ("get_collection_photos", "photos")
            } else {
                ("list_collections", "collections")
            };
            let data = self.call(tool, args)?;
            let count = data["count"].as_u64().context("missing count")?;
            ensure!(
                count <= 100_000 && *total.get_or_insert(count) == count,
                "collection changed"
            );
            // Lua may encode an empty table as an object.
            let page = match &data[key] {
                Value::Array(values) => values.as_slice(),
                Value::Object(map) if count == 0 && map.is_empty() => &[],
                _ => anyhow::bail!("missing page"),
            };
            let more = data["has_more"].as_bool().context("missing page marker")?;
            ensure!(
                page.len() <= 100 && (!more || !page.is_empty()),
                "invalid page"
            );
            rows.extend_from_slice(page);
            ensure!(
                rows.len() as u64 <= count && more == ((rows.len() as u64) < count),
                "incomplete page"
            );
            if !more {
                return Ok(rows);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Photo {
    id: u64,
    uuid: String,
    #[serde(default)]
    rating: Option<u8>,
    last_edit_time: Option<f64>,
    edit_count: Option<u64>,
}

impl Photo {
    fn revision(&self, quality: u8) -> Option<String> {
        self.last_edit_time?;
        Some(json!([self.last_edit_time, self.edit_count, self.rating, quality]).to_string())
    }
    fn key(&self) -> String {
        // Both the collection and revision table are already scoped to a trip.
        hash(&self.uuid)
    }
}

fn photos(rows: Vec<Value>) -> Result<Vec<Photo>> {
    let mut seen = HashSet::new();
    let mut ids = HashSet::new();
    rows.into_iter()
        .map(|row| {
            let mut row = row;
            if let Some(id) = row["id"].as_str() {
                row["id"] = json!(id.parse::<u64>()?);
            }
            let p: Photo = serde_json::from_value(row)?;
            ensure!(
                p.id > 0
                    && ids.insert(p.id)
                    && !p.uuid.trim().is_empty()
                    && seen.insert(p.uuid.clone())
                    && p.rating.unwrap_or(0) <= 5,
                "invalid or duplicate photo"
            );
            Ok(p)
        })
        .collect()
}

fn directory(app: &App, trip: i64) -> Result<PathBuf> {
    let cache = app
        .options
        .cache
        .as_ref()
        .context("missing cache")?
        .canonicalize()?;
    let root = cache.join(format!("lightroom-mcp-{trip}"));
    if !root.try_exists()? {
        fs::create_dir(&root)?
    }
    ensure!(
        root.canonicalize()? == root && root.is_dir(),
        "unsafe export folder"
    );
    Ok(root)
}

#[derive(Debug, Default, PartialEq)]
struct Report {
    imported: usize,
    unchanged: usize,
    failed: usize,
}

fn process_photos(
    photos: impl Iterator<Item = Photo>,
    mut import: impl FnMut(&Photo) -> Result<bool>,
    check_catalog: impl Fn() -> Result<()>,
) -> Result<Report> {
    let mut report = Report::default();
    for photo in photos {
        match import(&photo) {
            Ok(true) => report.imported += 1,
            Ok(false) => report.unchanged += 1,
            Err(error) => {
                // A failed rendition is local to one item. Losing the connection
                // or changing catalogs must stop the entire batch.
                check_catalog()?;
                eprintln!("Lightroom photo {}: {error:#}", photo.id);
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

fn sync(app: &App, link: &LightroomLink) -> Result<Report> {
    let client = Client::connect(app)?;
    ensure!(client.catalog()? == link.catalog, "different catalog");
    // A bare name can fall back to a nested collection in Classic. Require
    // the exact listed path even when a top-level collection was removed.
    ensure!(
        client
            .pages(None)?
            .iter()
            .filter(|row| row["name"] == link.album)
            .count()
            == 1,
        "collection moved or ambiguous"
    );
    let list = photos(client.pages(Some(&link.album))?)?;
    ensure!(client.catalog()? == link.catalog, "catalog changed");
    let root = directory(app, link.trip)?;
    let mut db = Catalog::open(&app.path)?;
    let mut encoder: Option<Encoder> = None;
    let backend = if app.options.model.is_some() {
        crate::vision::MODEL
    } else {
        "rgb-grid-v1"
    };
    let check_catalog = || -> Result<()> {
        ensure!(client.catalog()? == link.catalog, "catalog changed");
        Ok(())
    };
    let eligible = list
        .into_iter()
        .filter(|p| p.rating.unwrap_or(0) >= link.stars);
    process_photos(
        eligible,
        |photo| {
            let key = photo.key();
            let revision = photo
                .revision(link.quality)
                .map(|rev| format!("{}:{backend}:{rev}", link.catalog));
            let name = format!("{key}.jpg");
            let target = root.join(&name);
            if let Some(rev) = &revision
                && target.symlink_metadata().is_ok_and(|m| m.is_file())
                && db.lightroom_current(link.trip, &key, rev)?
            {
                return Ok(false);
            }
            let stage = tempfile::tempdir_in(&root)?;
            check_catalog()?;
            let result = client.call(
                "export_photos",
                json!({
                    "photo_ids":[photo.id.to_string()],"destination":stage.path(),
                    "format":"jpeg","quality":link.quality,"on_existing":"skip"
                }),
            )?;
            ensure!(
                result["success"] == true && result["complete"] == true && result["exported"] == 1,
                "incomplete export"
            );
            check_catalog()?;
            let mut entries = fs::read_dir(stage.path())?;
            let entry = entries.next().context("no JPEG")??;
            ensure!(
                entries.next().is_none()
                    && entry.file_type()?.is_file()
                    && is_jpeg(&entry.file_name().to_string_lossy()),
                "unexpected export"
            );
            let staged = stage.path().join(&name);
            fs::rename(entry.path(), &staged)?;
            // A crash between publishing the preview and moving the JPEG must
            // force a retry even if the user reverts the photo in Classic.
            db.mark_lightroom_photo(link.trip, &key, "")?;
            lightroom::import(
                &mut db,
                &link.source(),
                stage.path(),
                &name,
                app.options.model.as_deref(),
                &mut encoder,
                Some(photo.rating.unwrap_or(0)),
            )?;
            fs::rename(staged, target)?;
            db.mark_lightroom_photo(link.trip, &key, revision.as_deref().unwrap_or(""))?;
            Ok(true)
        },
        check_catalog,
    )
}

struct Slot(App);
impl Slot {
    fn take(app: &App, trip: i64) -> Web<Self> {
        if app.options.lightroom_mcp.is_none() {
            return Err(StatusCode::NOT_FOUND);
        }
        let mut active = app.lightroom_busy.lock().map_err(failed)?;
        if active.is_some() {
            return Err(StatusCode::CONFLICT);
        }
        *active = Some(trip);
        Ok(Self(app.clone()))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.lightroom_busy.lock() {
            *active = None;
        }
    }
}

fn links(app: &App) -> Web<Vec<LightroomLink>> {
    app.db
        .lock()
        .map_err(failed)?
        .lightroom_links()
        .map_err(failed)
}

pub(super) async fn status(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<Value>> {
    let active = *app.lightroom_busy.lock().map_err(failed)?;
    let link = links(&app)?.into_iter().find(|l| l.trip == trip);
    Ok(Json(
        json!({"link":link,"busy":active.is_some(),"running":active==Some(trip)}),
    ))
}

fn albums(app: &App) -> Result<Value> {
    let client = Client::connect(app)?;
    let catalog = client.catalog()?;
    let mut names = Vec::new();
    for row in client.pages(None)? {
        names.push(
            row["name"]
                .as_str()
                .context("missing album name")?
                .to_owned(),
        );
    }
    ensure!(catalog == client.catalog()?, "catalog changed");
    Ok(json!({"catalog":catalog,"albums":names}))
}

pub(super) async fn collections(State(app): State<App>) -> Web<Json<Value>> {
    let slot = Slot::take(&app, 0)?;
    tokio::task::spawn_blocking(move || albums(&slot.0).map(Json).map_err(failed))
        .await
        .map_err(failed)?
}

pub(super) async fn save(
    State(app): State<App>,
    Json(data): Json<LightroomLink>,
) -> Web<Json<Value>> {
    let _slot = Slot::take(&app, 0)?;
    let mut db = app.db.lock().map_err(failed)?;
    db.save_lightroom_link(&data)
        .map_err(|_| StatusCode::CONFLICT)?;
    let link = db
        .lightroom_links()
        .map_err(failed)?
        .into_iter()
        .find(|l| l.trip == data.trip);
    Ok(Json(json!(link)))
}

#[derive(Deserialize)]
pub(super) struct Request {
    trip: i64,
    version: i64,
}

fn launch(app: &App, request: Request) -> Web<()> {
    let slot = Slot::take(app, request.trip)?;
    let link = links(app)?
        .into_iter()
        .find(|l| l.trip == request.trip && l.version == request.version)
        .ok_or(StatusCode::CONFLICT)?;
    tokio::task::spawn_blocking(move || {
        let app = &slot.0;
        let result = sync(app, &link);
        let ok = result.as_ref().is_ok_and(|r| r.failed == 0);
        let report = match result {
            Ok(Report {
                imported,
                unchanged,
                failed,
            }) => {
                let mut summary = format!("Zaimportowano {imported} · Bez zmian {unchanged}");
                if failed > 0 {
                    summary.push_str(&format!(" · Nieudane eksporty: {failed}. Sprawdź filmy i dostępność zdjęć w Classic."));
                }
                summary
            }
            Err(e) => {
                eprintln!("Lightroom sync: {e:#}");
                "Przerwano import. Sprawdź Classic, wersję MCP, katalog, kolekcję i dostępność zdjęć. Spróbuj ponownie.".to_owned()
            }
        };
        if let Ok(db) = app.db.lock()
            && let Err(e) = db.finish_lightroom(&link, ok, &report)
        {
            failed(e);
        }
    });
    Ok(())
}

pub(super) async fn start(
    State(app): State<App>,
    Json(request): Json<Request>,
) -> Web<Json<Value>> {
    launch(&app, request)?;
    Ok(Json(json!({"started":true})))
}

fn due(link: &LightroomLink, now: i64) -> bool {
    link.minutes > 0
        && link
            .attempt
            .is_none_or(|t| now.saturating_sub(t) >= i64::from(link.minutes) * 60)
}

pub(super) async fn schedule(app: App) {
    loop {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        if let Ok(links) = links(&app)
            && let Some(l) = links.into_iter().find(|l| due(l, now))
        {
            let _ = launch(
                &app,
                Request {
                    trip: l.trip,
                    version: l.version,
                },
            );
        }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_cover_edits_rating_and_quality() {
        let row = json!({"id":1,"uuid":"A","lastEditTime":0.0,"editCount":0,"rating":4});
        let mut photo = photos(vec![row.clone()]).unwrap().pop().unwrap();
        let initial = photo.revision(95).unwrap();
        assert_ne!(photo.revision(90).unwrap(), initial);
        photo.rating = Some(5);
        assert_ne!(photo.revision(95).unwrap(), initial);
        photo.rating = Some(4);
        photo.last_edit_time = Some(0.125);
        assert_ne!(photo.revision(95).unwrap(), initial);
        photo.last_edit_time = None;
        assert!(photo.revision(95).is_none());
        assert!(photos(vec![row.clone(), row.clone()]).is_err());
        assert!(photos(vec![row, json!({"id":"1","uuid":"B"})]).is_err());
        assert!(photos(vec![json!({"id":1})]).is_err());
        assert!(photos(vec![json!({"id":"path","uuid":"a"})]).is_err());
    }

    #[test]
    fn mixed_collection_continues_after_one_failed_export() {
        let list = || {
            photos(
                (1..=3)
                    .map(|id| json!({"id":id,"uuid":id.to_string()}))
                    .collect(),
            )
            .unwrap()
            .into_iter()
        };
        let import = |photo: &Photo| -> Result<bool> {
            ensure!(photo.id != 2, "not a JPEG");
            Ok(photo.id == 3)
        };
        let report = process_photos(list(), import, || Ok(())).unwrap();
        assert_eq!(
            report,
            Report {
                imported: 1,
                unchanged: 1,
                failed: 1
            }
        );
        let mut visited = Vec::new();
        assert!(
            process_photos(
                list(),
                |p| {
                    visited.push(p.id);
                    import(p)
                },
                || anyhow::bail!("catalog changed")
            )
            .is_err()
        );
        assert_eq!(visited, vec![1, 2]);
    }

    #[test]
    fn stable_uuid_keeps_the_same_path_across_catalogs() {
        let key =
            |id: u64, uuid: &str| photos(vec![json!({"id":id,"uuid":uuid})]).unwrap()[0].key();
        assert_eq!(key(1, "A"), hash("A"));
        assert_eq!(key(1, "A"), key(2, "A"));
        assert_ne!(key(1, "A"), key(1, "B"));
    }

    #[test]
    fn manual_links_never_run_on_timer() {
        let mut link:LightroomLink=serde_json::from_value(json!({
            "trip":1,"version":1,"album":"A","catalog":"a".repeat(64),"minutes":0,"stars":0,"quality":90
        })).unwrap();
        assert!(!due(&link, 999));
        link.minutes = 5;
        assert!(due(&link, 999));
        link.attempt = Some(999);
        assert!(!due(&link, 1298));
        assert!(due(&link, 1299));
    }
}
