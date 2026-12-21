use super::{Attempt, DAILY, Status, Value, Web, json};
use crate::studio::{FileLock, Options};
use rustix::fs::{Mode, OFlags, open};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

const UNAVAILABLE: Status = Status::SERVICE_UNAVAILABLE;

fn unavailable<E>(_: E) -> Status {
    UNAVAILABLE
}

fn owned(meta: &fs::Metadata) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o022 == 0
}

fn private_file(path: &Path) -> Web<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty()).map_err(unavailable)?);
    let meta = file.metadata().map_err(unavailable)?;
    if !meta.is_file()
        || !owned(&meta)
        || meta.nlink() != 1
        || !matches!(meta.mode() & 0o777, 0o600 | 0o400)
    {
        return Err(UNAVAILABLE);
    }
    Ok(file)
}

pub(super) fn key(options: &Options) -> Web<String> {
    let path = options.elevenlabs_key_file.as_deref().ok_or(UNAVAILABLE)?;
    let parent = path.parent().ok_or(UNAVAILABLE)?;
    let meta = parent.symlink_metadata().map_err(unavailable)?;
    if !path.is_absolute() || !meta.is_dir() || !owned(&meta) || meta.mode() & 0o777 != 0o700 {
        return Err(UNAVAILABLE);
    }
    let dir = parent.canonicalize().map_err(unavailable)?;
    for root in options
        .cache
        .iter()
        .chain(&options.exports)
        .chain(&options.backups.backup_dir)
        .chain(options.inbox.iter().map(|inbox| &inbox.root))
    {
        if dir.starts_with(root) || root.canonicalize().is_ok_and(|r| dir.starts_with(r)) {
            return Err(UNAVAILABLE);
        }
    }
    for ancestor in dir.ancestors() {
        if ancestor.join(".git").try_exists().map_err(unavailable)? {
            return Err(UNAVAILABLE);
        }
    }
    let mut value = String::new();
    private_file(path)?
        .take(1026)
        .read_to_string(&mut value)
        .map_err(unavailable)?;
    if value.ends_with('\n') {
        value.pop();
    }
    if value.is_empty() || value.len() > 1024 || !value.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(UNAVAILABLE);
    }
    Ok(value)
}

fn directory(path: &Path, create: bool) -> Web<bool> {
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => File::open(path.parent().ok_or(UNAVAILABLE)?)
                .and_then(|d| d.sync_all())
                .map_err(unavailable)?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            _ => return Err(UNAVAILABLE),
        }
    }
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() && owned(&meta) => Ok(true),
        Err(e) if !create && e.kind() == ErrorKind::NotFound => Ok(false),
        _ => Err(UNAVAILABLE),
    }
}

pub(super) fn now() -> Web<u64> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(unavailable)?
        .as_secs())
}

pub(super) fn remaining(records: &[Attempt]) -> Web<usize> {
    let day = now()? / 86_400;
    Ok(DAILY.saturating_sub(records.iter().filter(|a| a.created / 86_400 >= day).count()))
}

pub(super) struct Store {
    cache: PathBuf,
    ledger: PathBuf,
}

impl Store {
    pub(super) fn new(cache: &Path) -> Web<Self> {
        if !directory(cache, false)? {
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            cache: cache.to_owned(),
            ledger: cache.join(".elevenlabs"),
        })
    }

    pub(super) fn lock(&self) -> Web<FileLock> {
        directory(&self.ledger, true)?;
        let file = File::from(
            open(
                self.ledger.join("lock"),
                OFlags::CREATE
                    | OFlags::RDWR
                    | OFlags::CLOEXEC
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(unavailable)?,
        );
        if !file.metadata().map_err(unavailable)?.is_file() {
            return Err(UNAVAILABLE);
        }
        FileLock::acquire(file).map_err(|_| Status::TOO_MANY_REQUESTS)
    }

    pub(super) fn records(&self) -> Web<Vec<Attempt>> {
        let mut items = Vec::new();
        if directory(&self.ledger, false)? {
            for entry in self.ledger.read_dir().map_err(unavailable)? {
                let name = entry.map_err(unavailable)?.file_name();
                if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) {
                    items.push(self.lookup(id)?.ok_or(UNAVAILABLE)?);
                }
            }
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.created));
        Ok(items)
    }

    pub(super) fn lookup(&self, id: &str) -> Web<Option<Attempt>> {
        if id.len() != 64 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Status::NOT_FOUND);
        }
        let path = self.ledger.join(format!("{id}.json"));
        if !directory(&self.ledger, false)? || !path.try_exists().map_err(unavailable)? {
            return Ok(None);
        }
        let item: Attempt =
            serde_json::from_reader(private_file(&path)?.take(1024)).map_err(unavailable)?;
        if item.id != id {
            return Err(UNAVAILABLE);
        }
        Ok(Some(item))
    }

    pub(super) fn reserve(&self, item: &Attempt) -> Web<PathBuf> {
        if remaining(&self.records()?)? == 0 {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        let dir = self.cache.join(item.kind.folder());
        directory(&dir, true)?;
        let output = dir.join(item.filename());
        if output.symlink_metadata().is_ok() {
            return Err(Status::CONFLICT);
        }
        // A crash after this point must never let a replay spend credits again.
        let mut tmp = tempfile::NamedTempFile::new_in(&self.ledger).map_err(unavailable)?;
        serde_json::to_writer(&mut tmp, item).map_err(unavailable)?;
        tmp.as_file().sync_all().map_err(unavailable)?;
        tmp.persist_noclobber(self.ledger.join(format!("{}.json", item.id)))
            .map_err(unavailable)?;
        File::open(&self.ledger)
            .and_then(|f| f.sync_all())
            .map_err(unavailable)?;
        Ok(output)
    }

    pub(super) fn audio(&self, item: &Attempt) -> Web<Option<File>> {
        let dir = self.cache.join(item.kind.folder());
        let path = dir.join(item.filename());
        if !directory(&dir, false)? || !path.try_exists().map_err(unavailable)? {
            return Ok(None);
        }
        let mut file = private_file(&path)?;
        super::transport::validate(&mut file, item.duration_ms)?;
        Ok(Some(file))
    }

    pub(super) fn summary(&self, item: &Attempt) -> Web<Value> {
        let ready = self.audio(item)?.is_some();
        Ok(json!({"id":item.id,"kind":item.kind,"variant":item.variant,
            "duration_ms":item.duration_ms,"created":item.created,
            "state":if ready {"cached"} else {"reserved"},
            "file":ready.then(|| item.filename())}))
    }
}
