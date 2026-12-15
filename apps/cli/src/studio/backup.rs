mod metadata;
#[cfg(test)]
mod tests;

use super::{App, FileLock};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const DATABASE: &str = "cinebase.sqlite";
const MANIFEST: &str = "manifest.json";
const SUFFIX: &str = ".cinebase.zip";

#[derive(clap::Args)]
pub struct Create {
    /// Dedicated private directory for backups
    directory: PathBuf,
    /// Studio cache containing project and configuration files
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Retain the newest N snapshots for this database and cache
    #[arg(long, default_value = "7")]
    keep: NonZeroUsize,
}

#[derive(clap::Args, Default)]
pub(super) struct Schedule {
    /// Enable automatic backups in this dedicated private directory
    #[arg(long)]
    pub backup_dir: Option<PathBuf>,
    /// Hours between successful backups while Studio runs
    #[arg(long, requires = "backup_dir", default_value_t = 24, value_parser = clap::value_parser!(u32).range(1..))]
    backup_hours: u32,
    #[arg(long, requires = "backup_dir", default_value = "7")]
    backup_keep: Option<NonZeroUsize>,
}

#[derive(Default)]
pub(super) struct Status {
    enabled: bool,
    running: bool,
    failed: bool,
    last: Option<u64>,
    settled: Option<(bool, Option<u64>)>,
}

fn now() -> Result<Duration> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?)
}

impl Status {
    pub(super) fn notification_state(&self) -> Option<(bool, Option<u64>)> {
        self.settled
    }

    pub(super) fn begin(&mut self, last: Option<u64>) {
        self.enabled = true;
        self.last = last;
        self.running = true;
    }

    pub(super) fn finish(&mut self, result: Result<(PathBuf, u64)>) {
        self.enabled = true;
        self.running = false;
        self.failed = result.is_err();
        match result {
            Ok((_, timestamp)) => self.last = Some(timestamp),
            Err(error) => eprintln!("Studio backup: {error:#}"),
        }
        self.settled = Some((self.failed, self.last));
    }

    pub fn report(&self) -> Value {
        let age = self
            .last
            .and_then(|t| Some(now().ok()?.as_secs().saturating_sub(t)));
        json!({"enabled":self.enabled,"running":self.running,"failed":self.failed,
               "lastSuccess":self.last,"ageSeconds":age})
    }
}

pub(super) fn schedule(app: App) {
    let opts = &app.options.backups;
    let job = Create {
        directory: opts.backup_dir.clone().unwrap(),
        cache: app.options.cache.clone(),
        keep: opts.backup_keep.unwrap(),
    };
    loop {
        let result = job.update(
            &app.path,
            Some((u64::from(opts.backup_hours) * 3600, &app.backup)),
        );
        app.backup.lock().unwrap().finish(result);
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn private_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)?;
    Ok(())
}

fn private_stage(parent: &Path) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".cinebase-stage-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(builder.tempdir_in(parent)?)
}

fn copy_hash(mut input: impl Read, mut output: impl Write) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    library: String,
    created_ns: u64,
    sha256: BTreeMap<String, String>,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Manifest {
    fn name(&self) -> Result<String> {
        Ok(format!(
            "{}-{:020}-{}{}",
            self.library,
            self.created_ns,
            digest(&serde_json::to_vec(self)?),
            SUFFIX
        ))
    }

    fn timestamp(&self) -> u64 {
        self.created_ns / 1_000_000_000
    }

    fn read(zip: &mut ZipArchive<File>) -> Result<Self> {
        let mut file = zip.by_name(MANIFEST)?;
        ensure!(
            file.is_file() && file.size() <= 16 * 1024 * 1024,
            "invalid manifest"
        );
        let manifest: Self = serde_json::from_reader(&mut file)?;
        drop(file);
        ensure!(
            manifest.version == 1
                && manifest.sha256.contains_key(DATABASE)
                && manifest.sha256.len() + 1 == zip.len(),
            "invalid backup contents"
        );
        Ok(manifest)
    }
}

impl Create {
    pub fn run(&self, db: &Path) -> Result<PathBuf> {
        Ok(self.update(db, None)?.0)
    }

    fn update(
        &self,
        db: &Path,
        schedule: Option<(u64, &std::sync::Mutex<Status>)>,
    ) -> Result<(PathBuf, u64)> {
        let db = db.canonicalize()?;
        let cache = self.cache.as_deref().map(Path::canonicalize).transpose()?;
        let library = digest(&serde_json::to_vec(&(&db, &cache))?);
        if !self.directory.try_exists()? {
            private_directory(&self.directory)?;
        }
        let info = self.directory.symlink_metadata()?;
        ensure!(info.is_dir(), "expected a private backup directory");
        #[cfg(unix)]
        ensure!(
            std::os::unix::fs::PermissionsExt::mode(&info.permissions()) & 0o077 == 0,
            "backup directory must be private (0700)"
        );
        let root = self.directory.canonicalize()?;
        ensure!(
            !db.starts_with(&root)
                && cache
                    .as_ref()
                    .is_none_or(|c| !root.starts_with(c) && !c.starts_with(&root)),
            "separate backups from the catalog and cache"
        );
        let lock = FileLock::acquire(File::open(&root)?).context("backup directory busy")?;

        let previous = Self::history(&root, &library)?;
        let created_ns = u64::try_from(now()?.as_nanos())?;
        if let Some((interval, status)) = schedule {
            // After a clock correction, only past snapshots can set the next deadline.
            let latest = previous.iter().find(|(ns, _)| *ns <= created_ns);
            if let Some((ns, archive)) = latest
                && Duration::from_nanos(created_ns - ns).as_secs() < interval
            {
                let mut status = status.lock().unwrap();
                status.enabled = true;
                status.last = Some(ns / 1_000_000_000);
                return Ok((archive.clone(), ns / 1_000_000_000));
            }
            status
                .lock()
                .unwrap()
                .begin(latest.map(|(ns, _)| ns / 1_000_000_000));
        }
        let manifest = Manifest {
            version: 1,
            library,
            created_ns,
            sha256: BTreeMap::new(),
        };
        let timestamp = manifest.timestamp();
        let archive = Self::publish(&root, &db, cache.as_deref(), manifest)?;
        lock.0.sync_all()?;
        for (_, path) in previous.into_iter().skip(self.keep.get() - 1) {
            fs::remove_file(path)?;
        }
        Ok((archive, timestamp))
    }

    fn history(root: &Path, library: &str) -> Result<Vec<(u64, PathBuf)>> {
        let mut previous = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !entry.file_type()?.is_file()
                || !name.starts_with(library)
                || !name.ends_with(SUFFIX)
            {
                continue;
            }
            // Never prune unknown, renamed or unreadable archives.
            if let Ok(mut zip) = ZipArchive::new(File::open(entry.path())?)
                && let Ok(manifest) = Manifest::read(&mut zip)
                && manifest.library == library
                && manifest.name()? == name
            {
                previous.push((manifest.created_ns, entry.path()));
            }
        }
        previous.sort_unstable_by(|a, b| b.cmp(a));
        Ok(previous)
    }

    fn publish(
        root: &Path,
        db: &Path,
        cache: Option<&Path>,
        mut manifest: Manifest,
    ) -> Result<PathBuf> {
        let stage = private_stage(root)?;
        let snapshot = stage.path().join(DATABASE);
        let files = metadata::collect(cache)?;
        Catalog::read_view(db)?.snapshot(&snapshot)?;
        ensure!(
            files == metadata::collect(cache)?,
            "project files changed during backup, retry"
        );
        Catalog::verify_snapshot(&snapshot)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".cinebase-partial-")
            .tempfile_in(root)?;
        let mut zip = ZipWriter::new(temp.as_file_mut());
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .unix_permissions(0o600);
        let source = File::open(&snapshot)?;
        zip.start_file(
            DATABASE,
            opts.large_file(source.metadata()?.len() >= u32::MAX as u64),
        )?;
        manifest
            .sha256
            .insert(DATABASE.into(), copy_hash(source, &mut zip)?);
        for (name, bytes) in files {
            zip.start_file(&name, opts)?;
            zip.write_all(&bytes)?;
            manifest.sha256.insert(name, digest(&bytes));
        }
        zip.start_file(MANIFEST, opts)?;
        serde_json::to_writer(&mut zip, &manifest)?;
        zip.finish()?.sync_all()?;
        let name = manifest.name()?;
        verify(temp.reopen()?, &name, None)?;
        let archive = root.join(name);
        temp.persist_noclobber(&archive)?;
        Ok(archive)
    }
}

fn verify(archive: File, name: &str, destination: Option<&Path>) -> Result<()> {
    let mut zip = ZipArchive::new(archive)?;
    let manifest = Manifest::read(&mut zip)?;
    ensure!(
        name == manifest.name()?,
        "manifest checksum or filename mismatch"
    );
    for (name, expected) in &manifest.sha256 {
        ensure!(
            name == DATABASE || metadata::allowed(name),
            "unexpected backup path"
        );
        let input = zip.by_name(name)?;
        ensure!(
            input.is_file() && input.compression() == CompressionMethod::Stored,
            "invalid archive entry"
        );
        let actual = if let Some(dir) = destination {
            let path = dir.join(name);
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.recursive(true).create(path.parent().unwrap())?;
            let mut opts = File::options();
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            let mut out = opts.write(true).create_new(true).open(path)?;
            let hash = copy_hash(input, &mut out)?;
            out.sync_all()?;
            hash
        } else {
            copy_hash(input, io::sink())?
        };
        ensure!(*expected == actual, "backup checksum mismatch");
    }
    Ok(())
}

pub fn restore(archive: &Path, destination: &Path) -> Result<()> {
    ensure!(
        archive.symlink_metadata()?.is_file(),
        "expected a backup file"
    );
    ensure!(
        !destination.try_exists()?,
        "restore requires a new destination"
    );
    let parent = destination.parent().context("missing parent")?;
    let stage = private_stage(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?;
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid backup name")?;
    verify(File::open(archive)?, name, Some(stage.path()))?;
    Catalog::verify_snapshot(&stage.path().join(DATABASE))?;
    // Exclusive creation also rejects a destination created during verification.
    private_directory(destination)?;
    let cache = stage.path().join("cache");
    if cache.exists() {
        fs::rename(cache, destination.join("cache"))?;
    }
    fs::rename(stage.path().join(DATABASE), destination.join(DATABASE))?;
    Ok(())
}
