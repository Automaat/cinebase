mod storage;
#[cfg(test)]
mod tests;
mod transport;

use super::{App, Web, direction};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode as Status, header},
    response::Response,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use storage::Store;

const DAILY: usize = 10;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/elevenlabs", get(status))
        .route("/api/elevenlabs/prepare", post(prepare))
        .route("/api/elevenlabs/generate", post(generate))
        .route("/api/elevenlabs/audio/{id}", get(audio))
        .layer(DefaultBodyLimit::max(32 * 1024))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Music,
    Effect,
}

impl Kind {
    fn folder(self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Effect => "sounds",
        }
    }

    fn limits(self) -> (u32, u32, usize) {
        match self {
            Self::Music => (3000, 600_000, 4100),
            Self::Effect => (500, 30_000, 450),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    kind: Kind,
    prompt: String,
    duration_ms: u32,
    variant: u8,
}

impl Spec {
    fn id(&self) -> Web<String> {
        let (min, max, chars) = self.kind.limits();
        if !(min..=max).contains(&self.duration_ms)
            || !(1..=99).contains(&self.variant)
            || self.prompt.trim().is_empty()
            || self.prompt.trim() != self.prompt
            || self.prompt.chars().count() > chars
            || self.prompt.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(Status::BAD_REQUEST);
        }
        direction::digest(&("elevenlabs-v1", self))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    spec: Spec,
    id: String,
    confirm_cost: bool,
}

#[derive(Serialize, Deserialize)]
struct Attempt {
    id: String,
    kind: Kind,
    duration_ms: u32,
    variant: u8,
    created: u64,
}

impl Attempt {
    fn filename(&self) -> String {
        format!("eleven-{}.wav", self.id)
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Web<T> + Send + 'static) -> Web<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
}

async fn status(State(app): State<App>) -> Web<Json<Value>> {
    blocking(move || {
        let mut variants = Vec::new();
        let mut unavailable = 0;
        let mut remaining = 0;
        let mut reason = "missing_cache";
        if let Ok(cache) = direction::cache(&app) {
            let store = Store::new(cache)?;
            let records = store.records()?;
            remaining = storage::remaining(&records)?;
            for item in records {
                match store.summary(&item) {
                    Ok(summary) => variants.push(summary),
                    Err(_) => unavailable += 1,
                }
            }
            reason = if app.options.elevenlabs_key_file.is_none() {
                "missing_key"
            } else if storage::key(&app.options).is_err() {
                "invalid_key"
            } else if transport::check_ffmpeg().is_err() {
                "missing_ffmpeg"
            } else {
                "ready"
            };
        }
        Ok(Json(
            json!({"enabled":reason=="ready","reason":reason,"daily_limit":DAILY,
            "remaining":remaining,"variants":variants,"unavailable":unavailable}),
        ))
    })
    .await
}

type Input<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

async fn prepare(State(app): State<App>, body: Input<Spec>) -> Web<Json<Value>> {
    let Json(spec) = body.map_err(|_| Status::BAD_REQUEST)?;
    let id = spec.id()?;
    blocking(move || {
        let store = Store::new(direction::cache(&app)?)?;
        if let Some(item) = store.lookup(&id)? {
            return Ok(Json(store.summary(&item)?));
        }
        storage::key(&app.options)?;
        transport::check_ffmpeg()?;
        if storage::remaining(&store.records()?)? == 0 {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        Ok(Json(
            json!({"id":id,"state":"confirmation_required","kind":spec.kind,
            "duration_ms":spec.duration_ms,"variant":spec.variant}),
        ))
    })
    .await
}

async fn generate(State(app): State<App>, body: Input<Order>) -> Web<Json<Value>> {
    let Json(order) = body.map_err(|_| Status::BAD_REQUEST)?;
    blocking(move || execute(&app.options, order, transport::post).map(Json)).await
}

fn execute(
    options: &super::Options,
    order: Order,
    send: impl FnOnce(&str, &str, Value) -> Web<Vec<u8>>,
) -> Web<Value> {
    let Order {
        spec,
        id,
        confirm_cost,
    } = order;
    if !confirm_cost || spec.id()? != id {
        return Err(Status::BAD_REQUEST);
    }
    let store = Store::new(
        options
            .cache
            .as_deref()
            .ok_or(Status::SERVICE_UNAVAILABLE)?,
    )?;
    let _lock = store.lock()?;
    if let Some(item) = store.lookup(&id)? {
        return store.summary(&item);
    }
    let key = storage::key(options)?;
    transport::check_ffmpeg()?;
    let item = Attempt {
        id,
        kind: spec.kind,
        duration_ms: spec.duration_ms,
        variant: spec.variant,
        created: storage::now()?,
    };
    let output = store.reserve(&item)?;
    let (url, body) = transport::payload(&spec);
    let bytes = send(&key, url, body)?;
    transport::decode(&bytes, spec.duration_ms, &output)?;
    store.summary(&item)
}

async fn audio(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Web<Response> {
    use std::io::{Seek, SeekFrom};
    use tokio::io::AsyncReadExt;
    let (file, len, range) = blocking(move || {
        let store = Store::new(direction::cache(&app)?)?;
        let item = store.lookup(&id)?.ok_or(Status::NOT_FOUND)?;
        let mut file = store.audio(&item)?.ok_or(Status::NOT_FOUND)?;
        let len = file.metadata().map_err(|_| Status::NOT_FOUND)?.len();
        let mut range = None;
        if let Some(value) = headers.get(header::RANGE) {
            let invalid = Status::RANGE_NOT_SATISFIABLE;
            let ranges =
                http_range_header::parse_range_header(value.to_str().map_err(|_| invalid)?)
                    .and_then(|parsed| parsed.validate(len))
                    .map_err(|_| invalid)?;
            let [part] = ranges.as_slice() else {
                return Err(invalid);
            };
            file.seek(SeekFrom::Start(*part.start()))
                .map_err(|_| invalid)?;
            range = Some(part.clone());
        }
        Ok((file, len, range))
    })
    .await?;
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::ACCEPT_RANGES, "bytes");
    let size = if let Some(part) = range {
        response = response.status(Status::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{len}", part.start(), part.end()),
        );
        part.end() - part.start() + 1
    } else {
        len
    };
    let stream = tokio_util::io::ReaderStream::new(tokio::fs::File::from_std(file).take(size));
    response
        .header(header::CONTENT_LENGTH, size)
        .body(axum::body::Body::from_stream(stream))
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)
}
