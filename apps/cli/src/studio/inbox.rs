use super::{App, Json, Options, State, StatusCode, Web, failed};
#[cfg(all(test, unix))]
mod tests;
use crate::{
    analyze, cache, enrich, lightroom,
    vision::{Encoder, MODEL},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{
    Asset, Catalog,
    ingest::{Analysis, Job, Source},
    is_jpeg, probe_arrival, scan_inbox,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Inbox {
    pub(super) collection: String,
    pub(super) root: PathBuf,
}

impl std::str::FromStr for Inbox {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (collection, root) = value
            .split_once('=')
            .ok_or("expected COLLECTION=/absolute/path")?;
        let root = PathBuf::from(root);
        if collection.trim().is_empty()
            || collection.trim() != collection
            || collection.len() > 512
            || collection.starts_with("lightroom-mcp-")
            || !root.is_absolute()
            || root.parent().is_none()
            || root
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("expected dedicated collection and absolute inbox path");
        }
        Ok(Self {
            collection: collection.into(),
            root,
        })
    }
}

fn worker_lock(path: &Path) -> Result<super::FileLock> {
    // macOS coordinates flock with SQLite's record locks on the database itself.
    let mut name = path.as_os_str().to_owned();
    name.push(".inbox.lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(name)?;
    super::FileLock::acquire(lock).context("another Studio inbox worker owns this catalog")
}

// Resolve the parent before SQLite or the scheduler creates a new destination.
fn destination(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    if absolute.try_exists()? {
        return Ok(absolute.canonicalize()?);
    }
    let parent = absolute.parent().context("missing destination parent")?;
    Ok(parent
        .canonicalize()?
        .join(absolute.file_name().context("invalid destination")?))
}

pub(super) fn check_destinations(path: &Path, options: &Options) -> Result<()> {
    if options.inbox.is_empty() {
        return Ok(());
    }
    let db = destination(path)?;
    let backup = options
        .backups
        .backup_dir
        .as_deref()
        .map(destination)
        .transpose()?;
    for inbox in &options.inbox {
        let root = &inbox.root;
        ensure!(
            !db.starts_with(root)
                && backup
                    .as_ref()
                    .is_none_or(|b| !b.starts_with(root) && !root.starts_with(b)),
            "separate inboxes from the catalog and backups"
        );
    }
    Ok(())
}

pub(super) fn start(path: &Path, options: &Options) -> Result<()> {
    if options.inbox.is_empty() {
        return Ok(());
    }
    let path = path.canonicalize()?;
    let lock = worker_lock(&path)?;
    let cache = options
        .cache
        .as_ref()
        .context("missing cache")?
        .canonicalize()?;
    ensure!(cache.is_dir(), "expected an existing private cache");
    let mut db = Catalog::open(&path)?;
    let mut sources = Vec::new();
    let mut bindings = Vec::new();
    for inbox in &options.inbox {
        let root = &inbox.root;
        ensure!(
            !path.starts_with(root)
                && !root.starts_with(&cache)
                && !cache.starts_with(root)
                && options
                    .inbox
                    .iter()
                    .filter(|other| root.starts_with(&other.root)
                        || other.collection == inbox.collection)
                    .count()
                    == 1,
            "use separate inboxes, cache and catalog"
        );
        if let Some(exports) = &options.exports {
            let exports = exports.canonicalize()?;
            ensure!(
                inbox.collection != options.collection
                    && !exports.starts_with(root)
                    && !root.starts_with(exports),
                "keep Lightroom exports separate"
            );
        }
        if root.exists() {
            ensure!(
                root.canonicalize()? == *root && root.is_dir(),
                "use a canonical inbox directory"
            );
        }
        bindings.push((
            inbox.collection.as_str(),
            root.to_str().context("expected UTF-8 inbox path")?,
        ));
        sources.push(Watcher::new(inbox.clone()));
    }
    reclaim_staging(&db, &cache)?;
    db.resume_inboxes(&bindings)?;
    let engine = options.inbox_speech.clone();
    let model = options.model.clone();
    std::thread::Builder::new()
        .name("cinebase-inbox".into())
        .spawn(move || {
            let _lock = lock;
            loop {
                let mut worked = false;
                for source in &mut sources {
                    match source.tick(&mut db, &cache, model.as_deref(), engine.as_deref()) {
                        Ok(active) => worked |= active,
                        Err(err) => eprintln!("Inbox: {err}"),
                    }
                }
                if !worked {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
        })?;
    Ok(())
}

struct Watcher {
    source: Inbox,
    previous: lightroom::Seen,
    scanned: Option<Instant>,
    online: bool,
}

impl Watcher {
    fn new(source: Inbox) -> Self {
        Self {
            source,
            previous: Default::default(),
            scanned: None,
            online: false,
        }
    }

    fn check_mount(&self) -> Result<()> {
        let mut marker = String::new();
        open_file(&self.source.root, ".cinebase-inbox")?
            .take(1025)
            .read_to_string(&mut marker)?;
        ensure!(
            marker.len() <= 1024 && marker.trim() == self.source.collection,
            "inbox marker missing or mismatched"
        );
        Ok(())
    }

    fn discover(&mut self, db: &Catalog) -> Result<()> {
        let Inbox { collection, root } = &self.source;
        ensure!(root.canonicalize()? == *root, "inbox moved");
        self.check_mount()?;
        let mut files = scan_inbox(root)?;
        files.sort_by_key(|e| !e.path().to_ascii_lowercase().ends_with(".lrf"));
        let mut seen = lightroom::Seen::default();
        for entry in files {
            let path = entry.path();
            let lower = path.to_ascii_lowercase();
            if !(is_jpeg(path)
                || [".lrf", ".mov", ".mp4"]
                    .iter()
                    .any(|ext| lower.ends_with(ext)))
                || db.arrival_known(collection, path)?
            {
                continue;
            }
            let info = match root.join(path).symlink_metadata() {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                other => other?,
            };
            let stamp = (info.len(), info.modified()?);
            if self.previous.get(path) == Some(&stamp)
                && let Ok(digest) = checksum(root, path)
                && db.queue_arrival(collection, path, &digest)?
            {
                continue;
            }
            seen.insert(path.to_owned(), stamp);
        }
        self.previous = seen;
        Ok(())
    }

    fn tick(
        &mut self,
        db: &mut Catalog,
        cache: &Path,
        model: Option<&Path>,
        engine: Option<&Path>,
    ) -> Result<bool> {
        if self
            .scanned
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.online = self.discover(db).is_ok();
            if !self.online {
                self.previous.clear();
            }
            db.inbox_health(&self.source.collection, self.online)?;
            self.scanned = Some(Instant::now());
        }
        if !self.online {
            return Ok(false);
        }
        let Some(mut job) = db.claim_arrival(&self.source.collection)? else {
            return Ok(false);
        };
        if let Err(err) = self
            .check_mount()
            .and_then(|_| process(db, &self.source.root, &mut job, cache, model, engine))
        {
            eprintln!("Inbox job {}: {err}", job.id);
            if self.check_mount().is_err() {
                self.online = false;
                db.inbox_health(&self.source.collection, false)?;
            }
            db.fail_arrival(job.id, !self.online)?;
        }
        Ok(true)
    }
}

// Open every component relative to a pinned directory, even during a NAS rename.
#[cfg(unix)]
fn open_file(root: &Path, relative: &str) -> Result<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let mut file = File::open("/")?;
    let mut components = root
        .strip_prefix("/")?
        .components()
        .chain(Path::new(relative).components())
        .peekable();
    while let Some(part) = components.next() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "invalid inbox path"
        );
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if components.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        file = openat(&file, part.as_os_str(), flags, Mode::empty())?.into();
    }
    ensure!(file.metadata()?.is_file(), "expected regular file");
    Ok(file)
}

#[cfg(not(unix))]
fn open_file(_: &Path, _: &str) -> Result<File> {
    anyhow::bail!("inbox requires Unix directory handles")
}

fn checksum(root: &Path, path: &str) -> Result<String> {
    let mut text = String::new();
    open_file(root, &format!("{path}.sha256"))?
        .take(1025)
        .read_to_string(&mut text)?;
    let hash = text.split_whitespace().next().context("empty digest")?;
    ensure!(
        text.len() <= 1024 && hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid digest"
    );
    Ok(hash.to_ascii_lowercase())
}

fn snapshot(root: &Path, job: &Job, target: &Path) -> Result<u64> {
    let mut input = open_file(root, &job.path)?;
    let before = input.metadata()?;
    let mut file = File::create_new(target)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    let mut size = 0;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= before.len(), "source growing");
        digest.update(&buffer[..n]);
        file.write_all(&buffer[..n])?;
    }
    let after = open_file(root, &job.path)?.metadata()?;
    ensure!(
        size > 0
            && size == before.len()
            && size == after.len()
            && before.modified()? == after.modified()?
            && format!("{:x}", digest.finalize()) == job.digest
            && checksum(root, &job.path)? == job.digest,
        "source changed or incomplete"
    );
    Ok(size)
}

const STAGING_PREFIX: &str = ".tmp-inbox-";

// Only the registered directory in the configured cache belongs to this worker.
fn reclaim_staging(db: &Catalog, cache: &Path) -> Result<()> {
    let key = cache.to_str().context("expected UTF-8 cache")?;
    if let Some(name) = db.staging_directory(key)? {
        ensure!(
            name.starts_with(STAGING_PREFIX) && Path::new(&name).file_name() == Some(name.as_ref()),
            "invalid staging registration"
        );
        match fs::remove_dir_all(cache.join(&name)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            other => other?,
        }
        db.forget_staging(key, &name)?;
    }
    Ok(())
}

fn process(
    db: &mut Catalog,
    root: &Path,
    job: &mut Job,
    cache: &Path,
    model: Option<&Path>,
    engine: Option<&Path>,
) -> Result<()> {
    if job.digest.is_empty() {
        db.retry_checksum(job, checksum(root, &job.path)?)?;
    }
    reclaim_staging(db, cache)?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(cache)?;
    let dir = staging.path();
    let key = cache.to_str().context("expected UTF-8 cache")?;
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid staging name")?
        .to_owned();
    db.track_staging(key, &name)?;
    let result = prepare(db, root, job, cache, model, engine, dir);
    staging.close()?;
    db.forget_staging(key, &name)?;
    result
}

fn prepare(
    db: &mut Catalog,
    root: &Path,
    job: &Job,
    cache: &Path,
    model: Option<&Path>,
    engine: Option<&Path>,
    dir: &Path,
) -> Result<()> {
    let photo = is_jpeg(&job.path);
    let kind = if photo { "photo" } else { "video" };
    let input = dir.join(if photo { "input.jpg" } else { "input.mov" });
    let size = snapshot(root, job, &input)?;
    if photo {
        ensure!(size <= 128 * 1024 * 1024, "oversized JPEG");
        let bytes = fs::read(&input)?;
        ensure!(
            bytes.starts_with(&[255, 216]) && bytes.ends_with(&[255, 217]),
            "incomplete JPEG"
        );
    }
    let metadata = probe_arrival(&input, kind)?;
    let audio = if photo {
        None
    } else {
        Some(db.arrival_audio(&input, &job.digest, !metadata.audio.is_empty())?)
    };
    if !photo && db.publish_arrival(job, size, metadata.clone(), audio.clone(), None, |_| Ok(()))? {
        return Ok(());
    }
    db.arrival_stage(job.id, "proxy")?;
    if !photo {
        cache::encode(&input, dir, 0, "mp4", Some("mov"))?;
    }
    cache::encode(
        &input,
        dir,
        0,
        "jpg",
        Some(if photo { "mjpeg" } else { "mov" }),
    )?;
    fs::remove_file(input)?;
    db.arrival_stage(job.id, "index")?;
    let path = if photo { "0.jpg" } else { "0.mp4" };
    let asset = Asset {
        id: 0,
        path: path.into(),
        kind: kind.into(),
        bytes: dir.join(path).metadata()?.len().try_into()?,
        tags: String::new(),
        collection: String::new(),
    };
    let mut encoder = Encoder::new(model, true)?;
    let moments = analyze::decode(&asset, dir, None, &mut encoder)?;
    let speech = if let Some(engine) = engine.filter(|_| !photo) {
        db.arrival_stage(job.id, "speech")?;
        Some(enrich::recognize(
            engine,
            &dir.join(path),
            moments.last().context("missing frames")?.end_ms,
        )?)
    } else {
        None
    };
    db.arrival_stage(job.id, "publish")?;
    let analysis = Analysis {
        moments: &moments,
        model: if model.is_some() {
            MODEL
        } else {
            "rgb-grid-v1"
        },
        speech: speech.as_deref(),
    };
    db.publish_arrival(job, size, metadata, audio, Some(analysis), |id| {
        if !photo {
            fs::rename(dir.join("0.mp4"), cache.join(format!("{id}.mp4")))?;
        }
        fs::rename(dir.join("0.jpg"), cache.join(format!("{id}.jpg")))?;
        Ok(())
    })?;
    Ok(())
}

pub(super) async fn list(State(app): State<App>) -> Web<Json<Vec<Source>>> {
    let db = app.db.lock().map_err(failed)?;
    app.options
        .inbox
        .iter()
        .map(|source| db.inbox(&source.collection))
        .collect::<Result<Vec<_>>>()
        .map(Json)
        .map_err(failed)
}

pub(super) async fn control(
    State(app): State<App>,
    super::Path((id, action)): super::Path<(i64, String)>,
) -> Web<Json<bool>> {
    let retry = match action.as_str() {
        "retry" => true,
        "cancel" => false,
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let db = app.db.lock().map_err(failed)?;
    for source in &app.options.inbox {
        if db
            .control_arrival(&source.collection, id, retry)
            .map_err(failed)?
        {
            return Ok(Json(true));
        }
    }
    Err(StatusCode::CONFLICT)
}
