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

#[derive(clap::Args)]
pub struct Options {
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
    /// Trusted browser derivatives, keyed by capture ID
    #[arg(long)]
    cache: Option<PathBuf>,
}

struct Studio {
    db: Mutex<Catalog>,
    encoder: Mutex<Encoder>,
    options: Options,
    report: Mutex<Value>,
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
            "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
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
        Ok(Json(json!({
            "items":items, "playable":playable, "boards":boards,
            "sync":report, "semantic":app.options.model.is_some()
        })))
    })
    .await
    .map_err(failed)?
}

#[derive(Deserialize)]
struct Search {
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
        let hits = db
            .studio_search(
                &cinebase_catalog::Query {
                    text: &params.q,
                    collection: params.collection.as_deref(),
                    embedding: v.as_deref().map(|x| (MODEL, x)),
                    ranking: Ranking::Exact,
                    limit: 50,
                    offset: 0,
                },
                params.kind.as_deref(),
            )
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
    let data = app
        .db
        .lock()
        .map_err(failed)?
        .studio_image(id)
        .map_err(failed)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if let Some(path) = app.cache(id, "jpg") {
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
        .route("/api/library", get(library))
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
    let app = Arc::new(Studio {
        db: Mutex::new(Catalog::open(&path)?),
        encoder: Mutex::new(Encoder::new(options.model.as_deref(), false)?),
        options,
        report: Mutex::new(Value::Null),
    });
    let options = &app.options;
    if let Some(root) = options.exports.clone() {
        let db = Catalog::open(&path)?;
        let worker = app.clone();
        std::thread::spawn(move || watch(worker, db, root));
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?
        .block_on(async {
            let routes = router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
            let local = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, options.port)).await?;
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
    use super::*;
    use axum::body::Body;

    fn request(host: &str, ip: &str, route: &str) -> axum::http::request::Builder {
        Request::builder()
            .uri(route)
            .extension(ConnectInfo(ip.parse::<SocketAddr>().unwrap()))
            .header(header::HOST, host)
    }

    #[tokio::test]
    async fn private_hosts_range_playback_and_write_guard() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.mp4"), b"0123456789").unwrap();
        let mut db = Catalog::open(&dir.path().join("studio.sqlite")).unwrap();
        db.import(
            "trip",
            &cinebase_catalog::inventory("10\0clip.mp4\0".as_bytes()).unwrap(),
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
        let app = router(Arc::new(Studio {
            db: Mutex::new(db),
            encoder: Mutex::new(Encoder::new(None, false).unwrap()),
            report: Mutex::new(Value::Null),
            options: Options {
                port: 8787,
                tail_ip: Some("100.64.0.1".parse().unwrap()),
                peer: vec!["100.64.0.2".parse().unwrap()],
                model: None,
                exports: None,
                collection: "edits".into(),
                cache: Some(dir.path().to_owned()),
            },
        }));
        let local = "127.0.0.1:8787";
        let peer = "127.0.0.1:5000";
        let tail = "100.64.0.1:8787";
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
