pub mod backup;
mod digest;
mod direction;
mod elevenlabs;
mod events;
mod grading;
mod graphics;
pub(crate) use graphics::route_path;
mod ideas;
mod inbox;
mod lightroom_sync;
mod music;
pub(crate) use music::{bed as music_bed, tracks as music_tracks};
mod photos;
mod projects;
mod publications;
mod routes;
mod slate;
mod sound;
mod styles;
mod timelines;
pub(crate) use timelines::contract::{EditPlan, kit_opening};
mod voice;
use crate::{
    lightroom,
    vision::{Encoder, MODEL},
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use cinebase_catalog::{Catalog, Pick, Ranking};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

struct FileLock(std::fs::File);

impl FileLock {
    fn acquire(file: std::fs::File) -> Result<Self, std::fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // A concurrent FFmpeg launch can retain the open file description until exec.
        let _ = self.0.unlock();
    }
}

#[derive(clap::Args)]
pub struct Options {
    #[command(flatten)]
    backups: backup::Schedule,
    #[command(flatten)]
    notifications: digest::Notifications,
    #[arg(long, default_value_t = 8787)]
    port: u16,
    /// Optional Tailscale IPv4 on this machine
    #[arg(long, requires = "peer")]
    tail_ip: Option<Ipv4Addr>,
    /// Allowed remote Tailscale IPv4. Repeat for each device
    #[arg(long, requires = "tail_ip")]
    peer: Vec<Ipv4Addr>,
    #[arg(long)]
    model: Option<PathBuf>,
    /// Dedicated JPEG export directory
    #[arg(long)]
    exports: Option<PathBuf>,
    #[arg(long, default_value = "lightroom")]
    collection: String,
    /// Absolute path to a trusted Lightroom MCP stdio launcher
    #[arg(long, requires = "cache")]
    lightroom_mcp: Option<PathBuf>,
    /// Absolute path to a trusted offline caption translator
    #[arg(long, requires = "cache")]
    caption_translator: Option<PathBuf>,
    /// Trusted browser derivatives, keyed by capture ID
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Private server-side API key file for paid local music and sound requests
    #[arg(long, requires = "cache")]
    elevenlabs_key_file: Option<PathBuf>,
    /// Dedicated source COLLECTION=/absolute/path. Repeat for more inboxes
    #[arg(long, requires = "cache")]
    inbox: Vec<inbox::Inbox>,
    /// Local whisper-cli, speech.bin and vad.bin directory for inbox videos
    #[arg(long, requires = "inbox")]
    inbox_speech: Option<PathBuf>,
}

struct Studio {
    visuals: crate::visuals::Index,
    tracks: crate::visuals::tracking::Tracks,
    fonts: Vec<crate::typography::Typeface>,
    study: crate::study::Report,
    lightroom_busy: Mutex<Option<i64>>,
    styling: Mutex<()>,
    reviewing: Mutex<()>,
    photography: Mutex<()>,
    path: PathBuf,
    jobs: Mutex<ideas::Jobs>,
    db: Mutex<Catalog>,
    encoder: Mutex<Encoder>,
    options: Options,
    report: Mutex<Value>,
    backup: Mutex<backup::Status>,
    delivery: Mutex<digest::Delivery>,
}
type App = Arc<Studio>;
type Web<T> = Result<T, StatusCode>;

fn failed<E: std::fmt::Display>(err: E) -> StatusCode {
    eprintln!("Studio: {err}");
    StatusCode::INTERNAL_SERVER_ERROR
}

fn allowed(ip: Ipv4Addr) -> bool {
    u32::from(ip) >> 22 == u32::from(Ipv4Addr::new(100, 64, 0, 0)) >> 22
}

async fn guard(
    State(app): State<App>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Web<Response> {
    let opts = &app.options;
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let local = addr.ip().is_loopback()
        && (host == format!("127.0.0.1:{}", opts.port)
            || host == format!("localhost:{}", opts.port));
    let remote = opts.tail_ip.is_some_and(|ip| {
        host == format!("{ip}:{}", opts.port)
            && (addr.ip() == ip || opts.peer.iter().any(|peer| addr.ip() == *peer))
    });
    if req.uri().path().starts_with("/api/elevenlabs")
        && (!local
            || req.headers().get_all(header::HOST).iter().count() != 1
            || req
                .headers()
                .get_all(header::ORIGIN)
                .iter()
                .any(|v| v != format!("http://{host}").as_str())
            || req
                .headers()
                .get_all("sec-fetch-site")
                .iter()
                .any(|v| v != "same-origin" && v != "none")
            || ["forwarded", "x-forwarded-for", "x-forwarded-host"]
                .iter()
                .any(|h| req.headers().contains_key(*h)))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !(local || remote)
        || (req.uri().path() != "/"
            && req
                .headers()
                .get("sec-fetch-site")
                .is_some_and(|v| v == "cross-site"))
        || (req.method() == Method::POST
            && req.headers().get("x-cinebase").is_none_or(|v| v != "1"))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut res = next.run(req).await;
    for (name, value) in [
        (
            "content-security-policy",
            "default-src 'self'; img-src 'self' data:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
        ),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cache-control", "private, no-store"),
    ] {
        res.headers_mut()
            .insert(name, header::HeaderValue::from_static(value));
    }
    Ok(res)
}

impl Studio {
    fn cache(&self, id: i64, ext: &str) -> Option<PathBuf> {
        let file = self.options.cache.as_ref()?.join(format!("{id}.{ext}"));
        file.symlink_metadata().ok()?.is_file().then_some(file)
    }
}

fn watch_source(app: &Studio) -> Option<&str> {
    app.options
        .exports
        .as_ref()
        .map(|_| app.options.collection.as_str())
}

async fn save_trip(
    State(app): State<App>,
    Json(data): Json<cinebase_catalog::Trip>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let mut db = app.db.lock().map_err(failed)?;
        let id = db
            .save_trip(&data, watch_source(&app))
            .map_err(|_| StatusCode::CONFLICT)?;
        if let Some(trip) = db.trips().map_err(failed)?.iter().find(|t| t.id == id) {
            let mut judge = crate::culling::Judge::cached(app.options.cache.as_deref());
            if let Err(e) =
                crate::culling::refresh(&mut db, trip, &app.study, &app.visuals, &mut judge)
            {
                eprintln!("Studio selection refresh failed: {e}");
            }
        }
        Ok(Json(json!({"id":id})))
    })
    .await
    .map_err(failed)?
}

async fn culls(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<Value>> {
    let db = app.db.lock().map_err(failed)?;
    Ok(Json(json!(db.culls(trip).map_err(failed)?)))
}

async fn decide_cull(
    State(app): State<App>,
    Json(data): Json<cinebase_catalog::CullDecision>,
) -> Web<Json<Value>> {
    let db = app.db.lock().map_err(failed)?;
    db.decide_cull(&data).map_err(|_| StatusCode::CONFLICT)?;
    Ok(Json(json!({"ok":true})))
}

async fn library(State(app): State<App>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = app.db.lock().map_err(failed)?;
        let items = db.studio_items().map_err(failed)?;
        let playable: Vec<_> = items
            .iter()
            .filter(|i| i.kind == "video" && app.cache(i.id, "mp4").is_some())
            .map(|i| i.id)
            .collect();
        let report = app.report.lock().map_err(failed)?.clone();
        let boards = db.picks().map_err(failed)?;
        let trips = db.trips().map_err(failed)?;
        let sources = trips
            .iter()
            .flat_map(|trip| trip.collections.iter().map(move |c| (c, trip)))
            .collect::<std::collections::HashMap<_, _>>();
        let days = items
            .iter()
            .filter_map(|i| Some((i.id, sources.get(&i.collection)?.day(i)?)))
            .collect::<std::collections::BTreeMap<_, _>>();
        Ok(Json(json!({
            "backup":app.backup.lock().map_err(failed)?.report(),
            "lightroomAvailable":app.options.lightroom_mcp.is_some(),"trips":trips,"days":days,"watch":watch_source(&app),"items":items, "playable":playable, "boards":boards,"visuals":app.visuals,
            "sync":report, "semantic":app.options.model.is_some(),"typography":!app.fonts.is_empty()
        })))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
struct Search {
    trip: Option<i64>,
    day: Option<String>,
    q: String,
    kind: Option<String>,
    collection: Option<String>,
}

async fn search(State(app): State<App>, Query(params): Query<Search>) -> Web<Json<Value>> {
    if params.q.trim().is_empty() || params.q.len() > 512 {
        return Err(StatusCode::BAD_REQUEST);
    }
    tokio::task::spawn_blocking(move || {
        let v = app
            .encoder
            .lock()
            .map_err(failed)?
            .text(&params.q)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let db = app.db.lock().map_err(failed)?;
        let query = cinebase_catalog::Query {
            text: &params.q,
            collection: params.collection.as_deref(),
            embedding: v.as_deref().map(|x| (MODEL, x)),
            ranking: Ranking::Exact,
            limit: 50,
            offset: 0,
        };
        let kind = params.kind.as_deref();
        let hits = if let Some(id) = params.trip {
            let trips = db.trips().map_err(failed)?;
            let trip = trips
                .iter()
                .find(|t| t.id == id)
                .ok_or(StatusCode::NOT_FOUND)?;
            let day = match params.day.as_deref() {
                None => None,
                Some("unknown") => Some(None),
                Some(s) => Some(Some(s.parse::<i64>().map_err(|_| StatusCode::BAD_REQUEST)?)),
            };
            let ids = db
                .studio_items()
                .map_err(failed)?
                .iter()
                .filter(|i| trip.includes(i) && day.is_none_or(|d| trip.day(i) == d))
                .map(|i| i.id)
                .collect();
            db.studio_search_within(&query, kind, &ids)
        } else {
            db.studio_search(&query, kind)
        }
        .map_err(failed)?;
        Ok(Json(json!(hits)))
    })
    .await
    .map_err(failed)?
}

async fn pick(State(app): State<App>, Json(data): Json<(Pick, bool)>) -> Web<Json<Value>> {
    let db = app.db.lock().map_err(failed)?;
    db.pick(&data.0, data.1)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(json!(db.picks().map_err(failed)?)))
}

async fn image(State(app): State<App>, Path(id): Path<i64>) -> Web<Response> {
    let (data, export) = {
        let db = app.db.lock().map_err(failed)?;
        (
            db.studio_image(id)
                .map_err(failed)?
                .ok_or(StatusCode::NOT_FOUND)?,
            db.export_digest(id).map_err(failed)?.is_some(),
        )
    };
    if !export && let Some(path) = app.cache(id, "jpg") {
        return Ok(ServeFile::new(path)
            .oneshot(Request::new(axum::body::Body::empty()))
            .await
            .map_err(failed)?
            .into_response());
    }
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], data).into_response())
}
async fn moment(State(app): State<App>, Path(id): Path<i64>) -> Web<Response> {
    let data = app
        .db
        .lock()
        .map_err(failed)?
        .thumbnail(id)
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], data).into_response())
}
async fn video(State(app): State<App>, Path(id): Path<i64>, req: Request) -> Web<Response> {
    if !app
        .db
        .lock()
        .map_err(failed)?
        .studio_video(id)
        .map_err(failed)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let path = app.cache(id, "mp4").ok_or(StatusCode::NOT_FOUND)?;
    Ok(ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(failed)?
        .into_response())
}

async fn insights(State(app): State<App>, Path(id): Path<i64>) -> Web<Json<Value>> {
    let db = app.db.lock().map_err(failed)?;
    if db.studio_image(id).map_err(failed)?.is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(
        json!({"visual":app.visuals.get(&id),"speech":db.speech(id).map_err(failed)?,"scenes":db.scenes(id).map_err(failed)?}),
    ))
}

fn cut_file(cache: &std::path::Path, slug: &str, file: &str) -> Option<PathBuf> {
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || !matches!(
            file,
            "vertical.mp4"
                | "landscape.mp4"
                | "edit.json"
                | "captioned.mp4"
                | "speech.srt"
                | "graphics.json"
                | "vlog.json"
        )
    {
        return None;
    }
    let root = cache.join("edits");
    let folder = root.join(slug);
    if !root.symlink_metadata().ok()?.is_dir() || !folder.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let path = if matches!(file, "captioned.mp4" | "speech.srt") {
        let sub = folder.join("captions");
        if !sub.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        sub.join(if file == "captioned.mp4" {
            "vertical.mp4"
        } else {
            file
        })
    } else {
        folder.join(file)
    };
    path.symlink_metadata().ok()?.is_file().then_some(path)
}

fn list_cuts(cache: &std::path::Path) -> Vec<Value> {
    let mut list = Vec::new();
    let Ok(dirs) = std::fs::read_dir(cache.join("edits")) else {
        return list;
    };
    for entry in dirs.flatten() {
        let Ok(slug) = entry.file_name().into_string() else {
            continue;
        };
        let Some(file) = cut_file(cache, &slug, "edit.json") else {
            continue;
        };
        if !["vertical.mp4", "landscape.mp4"]
            .iter()
            .all(|f| cut_file(cache, &slug, f).is_some())
        {
            continue;
        }
        let modified = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_secs());
        let Some(plan) = std::fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice::<crate::edit::Plan>(&b).ok())
        else {
            continue;
        };
        let frames = plan
            .shots
            .iter()
            .map(|s| u64::from(s.play_frames()))
            .sum::<u64>();
        let mut chapters = vec![];
        let mut checks = vec![];
        let mut start = 0_u64;
        for shot in &plan.shots {
            if let Some(f) = &shot.finish
                && !f.warnings.is_empty()
            {
                checks.push(json!({"frame":start,"warnings":f.warnings}));
            }
            if !shot.title.trim().is_empty() {
                chapters.push(json!({"frame":start,"title":shot.title}));
            }
            start += u64::from(shot.play_frames());
        }
        let captions = cut_file(cache, &slug, "captioned.mp4").is_some()
            && cut_file(cache, &slug, "speech.srt").is_some();
        let assets = plan
            .shots
            .iter()
            .map(|s| s.asset)
            .chain(plan.audio.iter().map(|a| a.asset))
            .collect::<std::collections::BTreeSet<_>>();
        list.push(json!({"checks":checks,"assets":assets,"music":music::info(&entry.path()),"captions":captions,"slug":slug,"name":plan.name,"shots":plan.shots.len(),"frames":frames,"modified":modified,"chapters":chapters}));
    }
    projects::group(&mut list, cache);
    list.sort_by(|a, b| {
        b["modified"]
            .as_u64()
            .cmp(&a["modified"].as_u64())
            .then_with(|| b["slug"].as_str().cmp(&a["slug"].as_str()))
    });
    list
}

async fn cuts(State(app): State<App>) -> Web<Json<Vec<Value>>> {
    tokio::task::spawn_blocking(move || {
        Json(
            app.options
                .cache
                .as_deref()
                .map(list_cuts)
                .unwrap_or_default(),
        )
    })
    .await
    .map_err(failed)
}

async fn cut(
    State(app): State<App>,
    Path((slug, file)): Path<(String, String)>,
    req: Request,
) -> Web<Response> {
    let path = app
        .options
        .cache
        .as_deref()
        .and_then(|c| cut_file(c, &slug, &file))
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(failed)?
        .into_response())
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("web/index.html")) }))
        .route(
            "/studio.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("web/studio.css"),
                )
            }),
        )
        .route(
            "/studio.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/studio.js"),
                )
            }),
        )
        .route(
            "/direction.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/direction.js"),
                )
            }),
        )
        .route(
            "/api/direction",
            get(direction::discover).post(direction::prepare),
        )
        .route("/api/direction/agent", post(direction::narrative))
        .route("/api/direction/runs", get(direction::runs))
        .route("/api/direction/{id}/choice", post(direction::choose))
        .route(
            "/grading.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/grading.js"),
                )
            }),
        )
        .route(
            "/api/grading/{id}",
            get(grading::options).post(grading::apply),
        )
        .route("/api/insights/{id}", get(insights))
        .route("/api/ideas", get(ideas::list).post(ideas::add))
        .route("/api/ideas/{id}/feedback", post(ideas::feedback))
        .route("/api/ideas/{id}/generate", post(ideas::generate_ideas))
        .route(
            "/typography.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/typography.js"),
                )
            }),
        )
        .route("/api/styles/{slug}", get(styles::list).post(styles::export))
        .route("/api/styles/{slug}/preview", post(styles::preview))
        .route(
            "/api/styles/{slug}/tracks",
            get(styles::tracks::read)
                .post(styles::tracks::edit)
                .layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route("/api/styles/{slug}/cover", post(styles::tracks::cover))
        .route(
            "/tracks.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/tracks.js"),
                )
            }),
        )
        .route("/styles/{slug}/{id}", get(styles::movie))
        .route(
            "/photography.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/photography.js"),
                )
            }),
        )
        .route("/api/photos/{id}", get(photos::matches))
        .route(
            "/api/carousels",
            post(photos::carousel).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/photo-story", post(photos::story))
        .route("/album/{id}/{file}", get(photos::download))
        .route(
            "/music.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/music.js"),
                )
            }),
        )
        .route(
            "/graphics.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/graphics.js"),
                )
            }),
        )
        .route("/api/graphics", get(graphics::options).post(graphics::make))
        .route("/api/music", get(music::list).post(music::score))
        .route(
            "/elevenlabs.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/elevenlabs.js"),
                )
            }),
        )
        .merge(elevenlabs::routes())
        .route("/api/sound/{slug}", get(sound::options))
        .route("/api/sound/{slug}/compare", post(sound::compare))
        .route(
            "/voice.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/voice.js"),
                )
            }),
        )
        .route(
            "/api/voice/{source}",
            post(voice::upload).layer(DefaultBodyLimit::max(crate::sound::voice::LIMIT)),
        )
        .route("/api/voice/{source}/{take}", get(voice::audio))
        .route(
            "/api/vlog",
            post(direction::vlog::create).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/vlog.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/vlog.js"),
                )
            }),
        )
        .route("/api/projects/{trip}", get(projects::list))
        .route(
            "/api/publications/{trip}",
            get(publications::list)
                .post(publications::update)
                .layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/publications.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/publications.js"),
                )
            }),
        )
        .route(
            "/api/slate/{trip}",
            get(slate::list)
                .post(slate::approve)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/routes",
            post(routes::preview).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/routes.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/routes.js"),
                )
            }),
        )
        .route(
            "/api/projects/{id}/timeline",
            get(timelines::read)
                .post(timelines::patch)
                .layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .merge(timelines::review::routes())
        .merge(timelines::variants::routes())
        .merge(timelines::kit::routes())
        .route(
            "/api/projects/{id}/timeline/render",
            post(timelines::preview),
        )
        .route(
            "/timelines.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/timelines.js"),
                )
            }),
        )
        .route(
            "/api/projects",
            post(projects::save).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/projects.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/projects.js"),
                )
            }),
        )
        .route(
            "/workspace.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("web/workspace.css"),
                )
            }),
        )
        .route("/api/cuts", get(cuts))
        .route("/cut/{slug}/{file}", get(cut))
        .route(
            "/api/trips",
            post(save_trip).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/trips.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/trips.js"),
                )
            }),
        )
        .route("/api/lightroom/{trip}", get(lightroom_sync::status))
        .route(
            "/api/lightroom/collections",
            post(lightroom_sync::collections),
        )
        .route("/api/lightroom/save", post(lightroom_sync::save))
        .route("/api/lightroom/sync", post(lightroom_sync::start))
        .route(
            "/api/events/{trip}",
            get(events::list)
                .post(events::edit)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/events.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/events.js"),
                )
            }),
        )
        .route("/api/culls/{trip}", get(culls))
        .route("/api/culls", post(decide_cull))
        .route(
            "/culling.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/culling.js"),
                )
            }),
        )
        .route("/api/library", get(library))
        .route("/api/digest", get(digest::list))
        .route(
            "/digest.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/digest.js"),
                )
            }),
        )
        .route("/api/imports", get(inbox::list))
        .route("/api/imports/{id}/{action}", post(inbox::control))
        .route("/api/search", get(search))
        .route("/api/pick", post(pick))
        .route("/image/{id}", get(image))
        .route("/moment/{id}", get(moment))
        .route("/video/{id}", get(video))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

fn watch(app: App, mut db: Catalog, root: PathBuf) {
    let mut previous = lightroom::Seen::default();
    loop {
        let o = &app.options;
        let result = lightroom::sync(
            &mut db,
            &o.collection,
            &root,
            o.model.as_deref(),
            &mut previous,
        );
        let report = match result {
            Ok(r) => json!(r),
            Err(err) => {
                eprintln!("Lightroom: {err}");
                json!({"error":true})
            }
        };
        if let Ok(mut lock) = app.report.lock() {
            *lock = report;
        }
        std::thread::sleep(Duration::from_secs(30));
    }
}

pub fn serve(path: PathBuf, options: Options) -> Result<()> {
    ensure!(
        options.port != 0
            && options.tail_ip.is_none_or(allowed)
            && options.peer.iter().copied().all(allowed),
        "expected a fixed port and Tailscale IPv4 addresses"
    );
    ensure!(
        !options.collection.starts_with("lightroom-mcp-"),
        "reserved Lightroom source"
    );
    if let Some(exe) = &options.lightroom_mcp {
        ensure!(
            exe.is_absolute() && exe.is_file(),
            "expected an absolute Lightroom MCP launcher path"
        );
    }
    inbox::check_destinations(&path, &options)?;
    let fonts = options
        .cache
        .as_ref()
        .map(|p| p.join("typefaces.json"))
        .filter(|p| p.is_file())
        .and_then(|p| match crate::typography::load(&p) {
            Ok(fonts) => Some(fonts),
            Err(err) => {
                eprintln!("Studio typography disabled: {err}");
                None
            }
        })
        .unwrap_or_default();
    let study = options
        .cache
        .as_ref()
        .map(|p| p.join("study.json"))
        .filter(|p| p.is_file())
        .and_then(|path| match direction::load_study(&path) {
            Ok(study) => Some(study),
            Err(err) => {
                eprintln!("Studio study unavailable: {err}");
                None
            }
        })
        .unwrap_or_default();
    let mut db = Catalog::open(&path)?;
    let (visuals, tracks) = if let Some(cache) = &options.cache {
        let items = db.studio_items()?;
        (
            crate::visuals::load(cache, &db, &items, &study)?,
            crate::visuals::tracking::load(cache, &items),
        )
    } else {
        Default::default()
    };
    let mut judge = crate::culling::Judge::cached(options.cache.as_deref());
    for trip in db.trips()? {
        if let Err(e) = crate::culling::refresh(&mut db, &trip, &study, &visuals, &mut judge) {
            eprintln!("Studio selection refresh failed: {e}");
        }
    }
    let app = Arc::new(Studio {
        lightroom_busy: Mutex::default(),
        visuals,
        tracks,
        study,
        fonts,
        photography: Mutex::default(),
        styling: Mutex::default(),
        reviewing: Mutex::default(),
        path: path.clone(),
        jobs: Mutex::default(),
        db: Mutex::new(db),
        encoder: Mutex::new(Encoder::new(options.model.as_deref(), false)?),
        options,
        backup: Mutex::default(),
        delivery: Mutex::default(),
        report: Mutex::new(Value::Null),
    });
    let options = &app.options;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?
        .block_on(async {
            let routes = router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
            let local = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, options.port)).await?;
            let exports = options
                .exports
                .clone()
                .map(|root| Catalog::open(&path).map(|db| (root, db)))
                .transpose()?;
            inbox::start(&path, options)?;
            digest::start(&app)?;
            if let Some((root, db)) = exports {
                let worker = app.clone();
                std::thread::spawn(move || watch(worker, db, root));
            }
            if options.backups.backup_dir.is_some() {
                let worker = app.clone();
                std::thread::spawn(move || backup::schedule(worker));
            }
            if options.lightroom_mcp.is_some() {
                tokio::spawn(lightroom_sync::schedule(app.clone()));
            }
            if let Some(ip) = options.tail_ip {
                let remote = routes.clone();
                let port = options.port;
                tokio::spawn(async move {
                    loop {
                        match tokio::net::TcpListener::bind((ip, port)).await {
                            Ok(socket) => {
                                let _ = axum::serve(socket, remote.clone()).await;
                            }
                            Err(err) => eprintln!("Tailscale listener: {err}"),
                        }
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    }
                });
            }
            eprintln!("Cinebase Studio at http://{}", local.local_addr()?);
            axum::serve(local, routes).await?;
            Ok(())
        })
}

#[cfg(test)]
mod tests {
    mod audio_review;
    pub(super) mod route_remix;
    use super::*;
    use axum::body::Body;

    fn request(host: &str, ip: &str, route: &str) -> axum::http::request::Builder {
        Request::builder()
            .uri(route)
            .extension(ConnectInfo(ip.parse::<SocketAddr>().unwrap()))
            .header(header::HOST, host)
    }

    #[test]
    fn only_public_preview_files_are_servable() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("edits/v1");
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["vertical.mp4", "mix.wav", "vertical.otio"] {
            std::fs::write(folder.join(name), b"test").unwrap();
        }
        assert!(cut_file(dir.path(), "v1", "vertical.mp4").is_some());
        assert!(list_cuts(dir.path()).is_empty());
        for (slug, file) in [
            ("../v1", "vertical.mp4"),
            ("v1", "mix.wav"),
            ("v1", "vertical.otio"),
            ("v1", "../edit.json"),
            ("v1", "captions/cues.json"),
            ("v1", "director.json"),
        ] {
            assert!(cut_file(dir.path(), slug, file).is_none());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.join("mix.wav"), folder.join("landscape.mp4"))
                .unwrap();
            assert!(cut_file(dir.path(), "v1", "landscape.mp4").is_none());
            std::os::unix::fs::symlink(&folder, folder.join("captions")).unwrap();
            assert!(cut_file(dir.path(), "v1", "captioned.mp4").is_none());
        }
    }

    pub(super) fn test_studio() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.mp4"), b"0123456789").unwrap();
        let mut db = Catalog::open(&dir.path().join("studio.sqlite")).unwrap();
        let mut files = cinebase_catalog::inventory("10\0clip.mp4\0".as_bytes()).unwrap();
        files[0].metadata = Some(cinebase_catalog::Metadata {
            gps: Some([12.345678, 56.789123]),
            ..Default::default()
        });
        db.import("trip", &files).unwrap();
        db.save_trip(
            &cinebase_catalog::Trip {
                id: 0,
                version: 0,
                name: "Coast".into(),
                offset: 0,
                cover: None,
                collections: ["trip".into()].into(),
            },
            None,
        )
        .unwrap();
        db.replace_moments(
            1,
            "test",
            &[cinebase_catalog::Moment {
                start_ms: 0,
                end_ms: 1000,
                preview: vec![0],
                embedding: vec![1.],
                transcript: String::new(),
                labels: String::new(),
            }],
        )
        .unwrap();
        db.resume_inboxes(&[("card", "/private/card"), ("inactive", "/private/other")])
            .unwrap();
        for collection in ["card", "inactive"] {
            db.queue_arrival(collection, "hidden-path/take.mp4", &"a".repeat(64))
                .unwrap();
        }
        let app = Arc::new(Studio {
            lightroom_busy: Mutex::default(),
            fonts: vec![],
            study: Default::default(),
            visuals: Default::default(),
            tracks: Default::default(),
            photography: Mutex::default(),
            styling: Mutex::default(),
            reviewing: Mutex::default(),
            path: dir.path().join("studio.sqlite"),
            jobs: Mutex::default(),
            db: Mutex::new(db),
            encoder: Mutex::new(Encoder::new(None, false).unwrap()),
            report: Mutex::new(Value::Null),
            backup: Mutex::default(),
            delivery: Mutex::default(),
            options: Options {
                notifications: Default::default(),
                backups: Default::default(),
                port: 8787,
                tail_ip: Some("100.64.0.1".parse().unwrap()),
                peer: vec!["100.64.0.2".parse().unwrap()],
                model: None,
                exports: None,
                collection: "edits".into(),
                inbox: vec!["card=/private/card".parse().unwrap()],
                inbox_speech: None,
                lightroom_mcp: None,
                caption_translator: None,
                elevenlabs_key_file: None,
                cache: Some(dir.path().to_owned()),
            },
        });
        (dir, app)
    }

    #[test]
    fn inboxes_exclude_new_catalog_and_backup_destinations() {
        let (dir, mut app) = test_studio();
        let options = &mut Arc::get_mut(&mut app).unwrap().options;
        let root = dir.path().join("card");
        std::fs::create_dir(&root).unwrap();
        options.inbox = vec![
            format!("nas={}", root.canonicalize().unwrap().display())
                .parse()
                .unwrap(),
        ];
        let db = dir.path().join("local.sqlite");
        assert!(inbox::check_destinations(&root.join("db.sqlite"), options).is_err());
        options.backups.backup_dir = Some(root.join("private"));
        assert!(inbox::check_destinations(&db, options).is_err());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
        options.backups.backup_dir = Some(dir.path().join("private"));
        inbox::check_destinations(&db, options).unwrap();
    }

    #[tokio::test]
    async fn voice_uploads_are_private_immutable_and_bounded() {
        use crate::sound::voice;
        use std::fs;
        let (dir, studio) = test_studio();
        let edit = dir.path().join("edits/demo");
        fs::create_dir_all(&edit).unwrap();
        let plan = json!({"version":1,"name":"Test","shots":[{"asset":1,"start_ms":0,"frames":30}],"audio":[]});
        fs::write(edit.join("edit.json"), plan.to_string()).unwrap();
        let app = router(studio.clone());
        let req = |path: &str| request("127.0.0.1:8787", "127.0.0.1:5682", path);
        let upload = |at, marker, bytes: Vec<u8>| {
            app.clone().oneshot(
                req(&format!("/api/voice/demo?at_frame={at}"))
                    .method(Method::POST)
                    .header("X-Cinebase", marker)
                    .body(Body::from(bytes))
                    .unwrap(),
            )
        };
        let wav = voice::fixture(15);
        assert_eq!(
            upload(0, "0", wav.clone()).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        for (at, data) in [
            (0, vec![0; wav.len()]),
            (0, wav[..44].to_vec()),
            (30, wav.clone()),
        ] {
            assert_eq!(
                upload(at, "1", data).await.unwrap().status(),
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
        let mut next = wav.clone();
        next[46] = 100;
        for data in [wav.clone(), wav.clone(), next] {
            assert_eq!(upload(3, "1", data).await.unwrap().status(), StatusCode::OK);
        }
        let Json(options) = sound::options(State(studio.clone()), Path("demo".into()))
            .await
            .unwrap();
        assert_eq!(options["takes"].as_array().unwrap().len(), 2);
        let take = voice::store(dir.path(), "demo", 3, &wav).unwrap();
        let path = format!("/api/voice/demo/{}", take.id);
        let res = app
            .oneshot(req(&path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.headers()["cache-control"], "private, no-store");
        assert_eq!(
            axum::body::to_bytes(res.into_body(), wav.len())
                .await
                .unwrap(),
            wav
        );
        for (source, at, start, len, gain) in [
            ("demo", 22, 0, 10, 0),
            ("demo", 0, 10, 6, 0),
            ("demo", 0, 0, 1, 7),
            ("demo", 0, 0, 0, 0),
            ("other", 0, 0, 1, 0),
        ] {
            let request = json!({"source":"demo","sound":{"voice":{"source":source,
                "take":take.id,"at_frame":at,"start_frame":start,"frames":len,"gain_db":gain}}});
            let result = music::score(
                State(studio.clone()),
                Json(serde_json::from_value(request).unwrap()),
            )
            .await;
            assert_eq!(result.unwrap_err(), StatusCode::BAD_REQUEST);
        }
        assert!(voice::read(dir.path(), "../demo", &take.id).is_err());
        assert!(voice::read(dir.path(), "demo", "../other").is_err());
        let path = dir
            .path()
            .join("voice/demo")
            .join(format!("{}.wav", take.id));
        fs::write(path, voice::fixture(14)).unwrap();
        assert!(voice::read(dir.path(), "demo", &take.id).is_err());
        assert_eq!(
            fs::read_to_string(edit.join("edit.json")).unwrap(),
            plan.to_string()
        );
    }

    #[tokio::test]
    async fn review_rejects_busy_render_and_invalid_movie_keys() {
        let (dir, studio) = test_studio();
        let app = router(studio.clone());
        let local = |url: &str| request("127.0.0.1:8787", "127.0.0.1:5000", url);
        let post = local("/api/projects/1/timeline/2/review")
            .method(Method::POST)
            .header("x-cinebase", "1")
            .body(Body::empty())
            .unwrap();
        let handler = app.clone();
        let response = tokio::task::spawn_blocking(move || {
            let _guard = studio.reviewing.lock().unwrap();
            tokio::runtime::Handle::current()
                .block_on(handler.oneshot(post))
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(response.status(), 429);
        let folder = dir.path().join("review");
        std::fs::create_dir(&folder).unwrap();
        let status = |key: String| {
            let handler = app.clone();
            let get = local(&format!("/review/{key}"))
                .body(Body::empty())
                .unwrap();
            async move { handler.oneshot(get).await.unwrap().status() }
        };
        for key in ["f".repeat(63), "g".repeat(64), "a".repeat(65)] {
            std::fs::write(folder.join(format!("{key}.mp4")), b"private").unwrap();
            assert_eq!(status(key).await, 404);
        }
        let key = "a".repeat(64);
        let video = folder.join(format!("{key}.mp4"));
        std::fs::write(&video, b"review").unwrap();
        assert_eq!(status(key.clone()).await, 200);
        #[cfg(unix)]
        {
            let alias = "b".repeat(64);
            std::os::unix::fs::symlink(&video, folder.join(format!("{alias}.mp4"))).unwrap();
            assert_eq!(status(alias).await, 404);
            let other = dir.path().join("other");
            std::fs::rename(&folder, &other).unwrap();
            std::os::unix::fs::symlink(other, folder).unwrap();
            assert_eq!(status(key).await, 404);
        }
    }

    #[tokio::test]
    async fn sound_requests_validate_handles_and_reuse_only_matching_mixes() {
        use std::fs;
        let (dir, app) = test_studio();
        let cache = dir.path();
        let edit = cache.join("edits/vlog-test");
        fs::create_dir_all(&edit).unwrap();
        let plan: crate::edit::Plan = serde_json::from_value(json!({
            "version":1,"name":"Test","shots":[{"asset":1,"start_ms":0,"frames":30}],
            "audio":[{"asset":1,"start_ms":500,"at_frame":15,"frames":15,"speech":true}]
        }))
        .unwrap();
        fs::write(edit.join("edit.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
        fs::write(edit.join("vlog.json"), r#"{"track":"bed.wav"}"#).unwrap();
        let config = br#"{"caption_font":"font.ttf"}"#.to_vec();
        fs::write(cache.join("director.json"), &config).unwrap();
        fs::create_dir(cache.join("music")).unwrap();
        let track = cache.join("music/bed.wav");
        fs::write(&track, [1]).unwrap();
        let stamp = track.metadata().unwrap();
        let hash = direction::digest(&(
            "music-v1",
            "vlog-test",
            "bed.wav",
            stamp.len(),
            stamp.modified().unwrap(),
            &plan,
            &config,
            Value::Null,
        ))
        .unwrap();
        let legacy = format!("music-{hash}");
        let ready = cache.join("edits").join(&legacy);
        fs::create_dir(&ready).unwrap();
        for file in ["edit.json", "vertical.mp4", "landscape.mp4"] {
            fs::write(ready.join(file), []).unwrap();
        }
        let Json(options) = sound::options(State(app.clone()), Path("vlog-test".into()))
            .await
            .unwrap();
        assert_eq!(options["events"][0]["lead"], 15);
        let score = |data| {
            music::score(
                State(app.clone()),
                Json(serde_json::from_value(data).unwrap()),
            )
        };
        let Json(job) = score(json!({"source":"vlog-test","track":"bed.wav"}))
            .await
            .unwrap();
        assert_eq!(job["id"], legacy);
        assert_eq!(job["status"], "ready");
        let invalid = json!({"source":"vlog-test","handles":{"event":0,"lead":16,"tail":0}});
        assert_eq!(score(invalid).await.unwrap_err(), StatusCode::BAD_REQUEST);
        let missing = json!({"source":"vlog-test","sound":{"layers":[
            {"file":"missing.wav","at_frame":0,"frames":30,"gain_db":0}
        ]}});
        assert_eq!(score(missing).await.unwrap_err(), StatusCode::BAD_REQUEST);
        let request = json!({"source":"vlog-test","sound":{"target_lufs":-20},
            "handles":{"event":0,"lead":15,"tail":0}});
        fs::write(ready.join("edit.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
        fs::write(
            ready.join("music.json"),
            json!({
                "source":"vlog-test","track":"bed.wav","bpm":null,"aligned":0,"ducked":true
            })
            .to_string(),
        )
        .unwrap();
        let take =
            crate::sound::voice::store(cache, "vlog-test", 2, &crate::sound::voice::fixture(6))
                .unwrap();
        let remix = json!({"source":legacy,"sound":{"voice":{"source":"vlog-test",
            "take":take.id,"at_frame":2,"start_frame":1,"frames":5,"gain_db":0}}});
        fs::remove_file(track).unwrap();
        assert_eq!(
            score(remix.clone()).await.unwrap_err(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            score(request.clone()).await.unwrap_err(),
            StatusCode::BAD_REQUEST
        );
        app.jobs.lock().unwrap().directing = Some("busy".into());
        fs::write(cache.join("music/bed.wav"), [1]).unwrap();
        assert_eq!(score(remix).await.unwrap_err(), StatusCode::CONFLICT);
        assert_eq!(score(request).await.unwrap_err(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn route_import_requires_write_guard_and_returns_relative_cells_only() {
        let (_dir, studio) = test_studio();
        let app = router(studio);
        let xml = format!(
            r#"<gpx><trk><name>{}</name><trkseg>
            <trkpt lat="12.345678" lon="11"><time>2025-01-01T00:00:00Z</time></trkpt>
            <trkpt lat="12.345678" lon="11.001"><time>2025-01-01T00:00:30Z</time></trkpt>
            </trkseg></trk></gpx>"#,
            "private".repeat(800)
        );
        let data = json!({"xml":xml,"trim_start_s":0,"trim_end_s":0,"correction_s":10});
        for (marker, code) in [("0", 403), ("1", 200)] {
            let req = request("127.0.0.1:8787", "127.0.0.1:5000", "/api/routes")
                .method(Method::POST)
                .header("Content-Type", "application/json")
                .header("X-Cinebase", marker)
                .body(Body::from(data.to_string()))
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), code);
            if code == 200 {
                assert_eq!(res.headers()["cache-control"], "private, no-store");
                let route = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
                let body = std::str::from_utf8(&route).unwrap();
                assert!(!body.contains("12.345678") && !body.contains("private"));
                assert_eq!(
                    serde_json::from_slice::<Value>(&route).unwrap()["segments"][0][1]["x"],
                    1
                );
            }
        }
    }

    #[tokio::test]
    async fn private_hosts_range_playback_and_write_guard() {
        let (_dir, studio) = test_studio();
        let app = router(studio);
        let local = "127.0.0.1:8787";
        let peer = "127.0.0.1:5000";
        let tail = "100.64.0.1:8787";
        let response = app
            .clone()
            .oneshot(
                request(local, peer, "/api/imports")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let data = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let sources: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(sources.as_array().unwrap().len(), 1);
        assert_eq!(sources[0]["jobs"][0]["name"], "take.mp4");
        assert!(!sources.to_string().contains("hidden-path"));
        for (route, token, status) in [
            ("/api/imports/1/cancel", "0", 403),
            ("/api/imports/2/cancel", "1", 409),
            ("/api/imports/1/cancel", "1", 200),
            ("/api/imports/1/retry", "1", 200),
            ("/api/imports/1/retry", "1", 409),
        ] {
            let response = app
                .clone()
                .oneshot(
                    request(local, peer, route)
                        .method(Method::POST)
                        .header("X-Cinebase", token)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
        }
        let events = "/api/events/1";
        let get_events = || async {
            let res = app
                .clone()
                .oneshot(request(local, peer, events).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()["cache-control"], "private, no-store");
            serde_json::from_slice::<Value>(
                &axum::body::to_bytes(res.into_body(), 8192).await.unwrap(),
            )
            .unwrap()
        };
        let timeline = get_events().await;
        assert_eq!(timeline["map"], json!([[1, 160.0, 80.0]]));
        assert!(!timeline.to_string().contains("12.345678"));
        let change =
            json!({"revision":timeline["revision"],"asset":1,"edit":{"op":"rename","name":"Port"}});
        for (marker, code) in [("0", 403), ("1", 200), ("1", 409)] {
            let req = request(local, peer, events)
                .method(Method::POST)
                .header("Content-Type", "application/json")
                .header("X-Cinebase", marker)
                .body(Body::from(change.to_string()))
                .unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), code);
        }
        let current = get_events().await;
        assert!(
            current["species"]
                .as_array()
                .unwrap()
                .contains(&json!("bielik"))
        );
        let label = json!({"revision":current["revision"],"asset":1,
            "edit":{"op":"label","kind":"species","value":"bielik"}});
        let req = request(local, peer, events)
            .method(Method::POST)
            .header("Content-Type", "application/json")
            .header("X-Cinebase", "1")
            .body(Body::from(label.to_string()))
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 200);
        let reviewed = get_events().await;
        assert_eq!(reviewed["map"], json!([]));
        assert!(reviewed["events"][0]["place"].is_null());
        assert_eq!(
            reviewed["events"][0]["sources"][0]["labels"]["species"],
            json!({"value":"bielik","confidence":null})
        );
        for (host, ip, status) in [
            (local, peer, 200),
            ("untrusted.local", peer, 403),
            (tail, "100.64.0.2:3000", 200),
            (tail, "100.64.0.3:3000", 403),
            (local, "100.64.0.2:3000", 403),
        ] {
            let res = app
                .clone()
                .oneshot(
                    request(host, ip, "/api/library")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), status);
            if status == 200 {
                let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let response: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(
                    response["backup"],
                    json!({
                        "enabled":false, "running":false, "failed":false,
                        "lastSuccess":null, "ageSeconds":null
                    })
                );
            }
        }
        let res = app
            .clone()
            .oneshot(
                request(local, peer, "/video/1")
                    .header("Range", "bytes=2-5")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(res.headers()["content-range"], "bytes 2-5/10");
        assert_eq!(
            axum::body::to_bytes(res.into_body(), 10).await.unwrap(),
            "2345"
        );
        let req = request(local, peer, "/api/pick")
            .method(Method::POST)
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(req).await.unwrap().status(), 403);
    }
}
