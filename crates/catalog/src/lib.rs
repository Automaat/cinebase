//! Searchable, file-level catalog. Probing and analysis are opt-in.

pub mod audio;
mod captures;
mod culling;
pub mod events;
pub use culling::{Cull, CullDecision, CullFlag, Recommendation};
pub mod digest;
mod ideas;
pub mod ingest;
pub use ideas::{Idea, Inspiration};
mod insights;
pub use insights::{Cue, Scene};
mod inventory;
mod lightroom;
pub use lightroom::LightroomLink;
mod metadata;
mod moments;
mod projects;
mod timelines;
pub use projects::Project;
pub use timelines::{TimelineScope, TimelineSource};
mod queue;
mod studio;
mod trips;
pub use captures::Variant;
pub use inventory::probe_entries;
pub use inventory::{Entry, inventory, scan, scan_inbox};
pub use metadata::Metadata;
pub use metadata::{exposure_label, probe, probe_arrival, timestamp, timestamp_ms};
pub use moments::{Hit, Moment, Query, Ranking};
pub use queue::{Job, ManifestFile};
pub use studio::{Export, Pick, StudioItem, is_jpeg, xmp};
pub use trips::{JournalWrite, Trip};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct Asset {
    pub id: i64,
    pub collection: String,
    pub path: String,
    pub kind: String,
    pub bytes: i64,
    pub tags: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Counts {
    pub photos: i64,
    pub videos: i64,
    pub bytes: i64,
}

pub struct Catalog(Connection);

impl Catalog {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS assets (
                id INTEGER PRIMARY KEY,
                collection TEXT NOT NULL,
                path TEXT NOT NULL,
                kind TEXT NOT NULL,
                bytes INTEGER NOT NULL,
                tags TEXT NOT NULL DEFAULT '',
                UNIQUE(collection,path)
            );
            CREATE INDEX IF NOT EXISTS by_kind ON assets(kind, id);
            CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5(
                collection, path, tags, tokenize='unicode61 remove_diacritics 2'
            );
            CREATE TRIGGER IF NOT EXISTS index_asset AFTER INSERT ON assets BEGIN
                INSERT INTO terms(rowid, collection, path, tags)
                VALUES(new.id,new.collection,new.path,new.tags);
            END;
            CREATE TRIGGER IF NOT EXISTS index_tags AFTER UPDATE OF tags ON assets BEGIN
                UPDATE terms SET tags=new.tags WHERE rowid=new.id;
            END;",
        )?;
        captures::migrate(&mut db)?;
        Ok(Self(db))
    }

    pub fn read_only(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.prepare("SELECT * FROM indexed_media, scenes, speech LIMIT 0")
            .context("run stats once to upgrade the catalog")?;
        Ok(Self(db))
    }

    /// Pin the WAL snapshot for a multi-step export until the handle is dropped.
    pub fn read_view(path: &Path) -> Result<Self> {
        let db = Self::read_only(path)?;
        db.0.execute_batch("BEGIN DEFERRED")?;
        // BEGIN alone leaves the snapshot unpinned between online backup steps.
        db.0.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
        Ok(db)
    }

    /// Copy a consistent snapshot, including committed WAL pages, to a new file.
    pub fn snapshot(&self, path: &Path) -> Result<()> {
        std::fs::File::create_new(path)?;
        let mut output = Connection::open(path)?;
        rusqlite::backup::Backup::new(&self.0, &mut output)?.run_to_completion(
            256,
            std::time::Duration::from_millis(1),
            None,
        )?;
        Ok(())
    }

    /// Validate a standalone backup without migrating or repairing it.
    pub fn verify_snapshot(path: &Path) -> Result<()> {
        let db = Self::read_only(path)?;
        let result: String =
            db.0.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        anyhow::ensure!(result == "ok", "catalog integrity check failed");
        Ok(())
    }

    /// Imports are additive. A partial card transfer must never prune earlier entries.
    pub fn import(&mut self, collection: &str, entries: &[Entry]) -> Result<Counts> {
        ensure!(!collection.trim().is_empty(), "empty collection name");
        let tx = self.0.transaction()?;
        captures::merge(&tx, collection, entries)?;
        tx.commit()?;
        self.counts(Some(collection))
    }

    pub fn counts(&self, collection: Option<&str>) -> Result<Counts> {
        Ok(self.0.query_row(
            "SELECT count(*) FILTER(WHERE kind='photo'),count(*) FILTER(WHERE kind='video'),
                coalesce(sum(bytes),0) FROM captures WHERE ?1 IS NULL OR collection=?1",
            [collection],
            |row| {
                Ok(Counts {
                    photos: row.get(0)?,
                    videos: row.get(1)?,
                    bytes: row.get(2)?,
                })
            },
        )?)
    }

    pub fn tag(&self, id: i64, tags: &str) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE assets SET tags=?1 WHERE id=(SELECT owner FROM links WHERE id=?2)",
                params![tags, id]
            )? == 1,
            "unknown asset {id}"
        );
        Ok(())
    }

    pub fn get(&self, id: i64) -> Result<Asset> {
        Ok(self.0.query_row(
            "SELECT id,collection,path,kind,bytes,tags FROM captures WHERE id=(SELECT owner FROM links WHERE id=?1)",
            [id],
            read_asset,
        )?)
    }

    /// Quote each term so user input never becomes FTS operators or column filters.
    pub fn search(
        &self,
        text: &str,
        collection: Option<&str>,
        kind: Option<&str>,
        limit: u32,
    ) -> Result<Vec<Asset>> {
        ensure!((1..=200).contains(&limit), "limit must be 1..=200");
        self.page(text, collection, kind, limit, 0)
    }

    pub fn page(
        &self,
        text: &str,
        collection: Option<&str>,
        kind: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Asset>> {
        ensure!(
            (1..=200).contains(&limit) && text.len() <= 1024,
            "invalid page or query"
        );
        let query = text
            .split_whitespace()
            .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let (source, order) = if query.is_empty() {
            ("captures a", "a.id")
        } else {
            (
                "captures a JOIN (SELECT owner, min(rank) score FROM terms(?5) JOIN links l ON l.id=terms.rowid GROUP BY owner) h ON h.owner=a.id",
                "h.score,a.id",
            )
        };
        let sql = format!(
            "SELECT a.id,a.collection,a.path,a.kind,a.bytes,a.tags
            FROM {source} WHERE (?1 IS NULL OR a.collection=?1) AND (?2 IS NULL OR a.kind=?2)
            ORDER BY {order} LIMIT ?3 OFFSET ?4"
        );
        let mut stmt = self.0.prepare(&sql)?;
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&collection, &kind, &limit, &offset];
        if !query.is_empty() {
            args.push(&query);
        }
        Ok(stmt
            .query_map(args.as_slice(), read_asset)?
            .collect::<rusqlite::Result<_>>()?)
    }
}

fn read_asset(row: &rusqlite::Row<'_>) -> rusqlite::Result<Asset> {
    Ok(Asset {
        id: row.get(0)?,
        collection: row.get(1)?,
        path: row.get(2)?,
        kind: row.get(3)?,
        bytes: row.get(4)?,
        tags: row.get(5)?,
    })
}
