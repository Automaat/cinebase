use anyhow::{Context, Result, ensure};
use std::io::BufRead;
use std::path::{Component, Path};
use walkdir::WalkDir;

#[derive(Debug)]
pub struct Entry {
    pub(crate) path: String,
    pub(crate) kind: &'static str,
    pub(crate) bytes: i64,
    pub metadata: Option<crate::Metadata>,
    pub(crate) audio: Option<crate::audio::Measurement>,
}

impl Entry {
    pub fn path(&self) -> &str {
        &self.path
    }
}

pub(crate) fn entry(path: &Path, size: u64) -> Result<Option<Entry>> {
    let path = path.strip_prefix(".").unwrap_or(path);
    ensure!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "expected a relative media path"
    );
    let name = path.to_str().context("filename must be UTF-8")?;
    if size == 0
        || path.iter().any(|c| {
            let part = c.to_string_lossy();
            part.starts_with('.') || part.eq_ignore_ascii_case("THMBNL")
        })
    {
        return Ok(None);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "arw" | "dng" | "cr2" | "cr3" | "nef" | "raf" | "orf" | "rw2" | "jpg" | "jpeg" | "heic"
        | "heif" | "hif" | "png" | "tif" | "tiff" | "webp" => "photo",
        "xmp" | "xml" => "sidecar",
        "lrf" | "mp4" | "mov" | "m4v" | "mxf" | "mts" | "m2ts" | "avi" | "mkv" | "webm" => "video",
        _ => return Ok(None),
    };
    Ok(Some(Entry {
        path: name.to_owned(),
        kind,
        bytes: size.try_into()?,
        metadata: None,
        audio: None,
    }))
}

pub fn scan(root: &Path) -> Result<Vec<Entry>> {
    scan_directory(root, false)
}

/// A watched directory can lose an entry during enumeration.
pub fn scan_inbox(root: &Path) -> Result<Vec<Entry>> {
    scan_directory(root, true)
}

fn scan_directory(root: &Path, watching: bool) -> Result<Vec<Entry>> {
    ensure!(root.is_dir(), "expected a readable media directory");
    let vanished = |err: &walkdir::Error| {
        watching
            && err.depth() > 0
            && err
                .io_error()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let mut entries = Vec::new();
    for item in WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
    {
        let item = match item {
            Err(err) if vanished(&err) => continue,
            other => other?,
        };
        if !item.file_type().is_file() {
            continue;
        }
        let metadata = match item.metadata() {
            Err(err) if vanished(&err) => continue,
            other => other?,
        };
        if let Some(e) = entry(item.path().strip_prefix(root)?, metadata.len())? {
            entries.push(e);
        }
    }
    Ok(entries)
}

/// GNU find -printf '%s\0%P\0'. A NUL delimiter preserves spaces and newlines.
pub fn inventory(mut input: impl BufRead) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut field = Vec::new();
    while input.read_until(0, &mut field)? != 0 {
        ensure!(field.pop() == Some(0), "truncated size");
        let size = std::str::from_utf8(&field)?.parse::<u64>()?;
        field.clear();
        input.read_until(0, &mut field)?;
        ensure!(field.pop() == Some(0), "truncated path");
        if let Some(e) = entry(Path::new(std::str::from_utf8(&field)?), size)? {
            entries.push(e);
        }
        field.clear();
    }
    Ok(entries)
}

pub fn probe_entries(root: &Path, entries: &mut [Entry]) -> Result<()> {
    for entry in entries {
        entry.metadata = Some(
            crate::metadata::probe(&root.join(&entry.path), entry.kind)
                .with_context(|| format!("inspect {}", entry.path))?,
        );
    }
    Ok(())
}
