use crate::{Catalog, Entry, captures, inventory::entry, metadata};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Serialize)]
pub struct Job {
    pub id: i64,
    pub collection: String,
    pub state: String,
    pub error: Option<String>,
}

fn validate(file: &ManifestFile) -> Result<Entry> {
    ensure!(
        file.sha256.len() == 64 && file.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid SHA-256"
    );
    ensure!(
        !file.path.contains('\0') && file.path.split('/').all(|c| !matches!(c, "" | "." | "..")),
        "unsafe manifest path"
    );
    entry(Path::new(&file.path), file.bytes)?.context("unsupported or empty file")
}

fn verify(db: &Catalog, root: &Path, files: Vec<ManifestFile>) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut stamps = Vec::new();
    for file in files {
        let mut row = validate(&file)?;
        let path = root.join(&file.path);
        ensure!(
            path.canonicalize()? == path && path.is_file(),
            "unexpected symlink or non-file"
        );
        let before = path.metadata()?;
        ensure!(
            before.len() == file.bytes,
            "size mismatch for {}",
            file.path
        );
        let mut sha = Sha256::new();
        let size = io::copy(&mut File::open(&path)?, &mut sha)?;
        ensure!(
            size == file.bytes
                && format!("{:x}", sha.finalize()).eq_ignore_ascii_case(&file.sha256),
            "checksum mismatch for {}",
            file.path
        );
        row.metadata = Some(metadata::probe(&path, row.kind)?);
        stamps.push((path, before.len(), before.modified()?));
        entries.push(row);
    }
    db.prepare_audio(root, &mut entries)?;
    for (path, size, modified) in stamps {
        let after = path.symlink_metadata()?;
        ensure!(
            after.is_file() && after.len() == size && after.modified()? == modified,
            "file changed during verification"
        );
    }
    Ok(entries)
}

impl Catalog {
    pub fn enqueue(&self, collection: &str, root: &Path, files: &[ManifestFile]) -> Result<Job> {
        ensure!(
            !collection.trim().is_empty() && !files.is_empty() && root.is_dir(),
            "expected collection, directory and files"
        );
        let mut paths = HashSet::new();
        for f in files {
            validate(f)?;
            ensure!(paths.insert(&f.path), "duplicate manifest path");
        }
        let root = root.canonicalize()?;
        self.0.execute(
            "INSERT INTO jobs(collection,root,manifest,state) VALUES(?,?,?,'pending')",
            params![
                collection,
                root.to_str().context("non UTF-8 root")?,
                serde_json::to_string(files)?
            ],
        )?;
        self.job(self.0.last_insert_rowid())
    }

    pub fn job(&self, id: i64) -> Result<Job> {
        Ok(self.0.query_row(
            "SELECT collection,state,error FROM jobs WHERE id=?",
            [id],
            |r| {
                Ok(Job {
                    id,
                    collection: r.get(0)?,
                    state: r.get(1)?,
                    error: r.get(2)?,
                })
            },
        )?)
    }

    /// Retrying a job after a crash rechecks the entire batch before atomic publication.
    pub fn work(&mut self, id: i64) -> Result<Job> {
        let job = self.job(id)?;
        if job.state == "ready" {
            return Ok(job);
        }
        let (root, manifest): (String, String) =
            self.0
                .query_row("SELECT root,manifest FROM jobs WHERE id=?", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        let root = PathBuf::from(root);
        let files = serde_json::from_str(&manifest)?;
        self.0.execute(
            "UPDATE jobs SET state='checking',error=NULL WHERE id=? AND state!='ready'",
            [id],
        )?;
        let result = verify(self, &root, files).and_then(|entries| {
            let tx = self.0.transaction()?;
            if tx.execute(
                "UPDATE jobs SET state='ready',error=NULL WHERE id=? AND state!='ready'",
                [id],
            )? == 1
            {
                captures::merge(&tx, &job.collection, &entries)?;
            }
            tx.commit()?;
            Ok(())
        });
        if let Err(e) = result {
            self.0.execute(
                "UPDATE jobs SET state='retry',error=? WHERE id=? AND state!='ready'",
                params![e.to_string(), id],
            )?;
            return Err(e);
        }
        self.job(id)
    }
}
