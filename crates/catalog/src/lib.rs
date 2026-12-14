//! Searchable, file-level catalog. Original media is only opened for review.

mod inventory;
pub use inventory::{Entry, inventory, scan};

use anyhow::{Result, ensure};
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
        let db = Connection::open(path)?;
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
        Ok(Self(db))
    }

    /// Imports are additive. A partial card transfer must never prune earlier entries.
    pub fn import(&mut self, collection: &str, entries: &[Entry]) -> Result<Counts> {
        ensure!(!collection.trim().is_empty(), "empty collection name");
        let tx = self.0.transaction()?;
        {
            let mut upsert = tx.prepare_cached(
                "
                INSERT INTO assets(collection,path,kind,bytes) VALUES(?1,?2,?3,?4)
                ON CONFLICT(collection,path) DO UPDATE SET bytes=excluded.bytes
                WHERE assets.bytes != excluded.bytes",
            )?;
            for e in entries {
                upsert.execute(params![collection, e.path, e.kind, e.bytes])?;
            }
        }
        tx.commit()?;
        self.counts(Some(collection))
    }

    pub fn counts(&self, collection: Option<&str>) -> Result<Counts> {
        Ok(self.0.query_row(
            "SELECT count(*) FILTER(WHERE kind='photo'),count(*) FILTER(WHERE kind='video'),
                coalesce(sum(bytes),0) FROM assets WHERE ?1 IS NULL OR collection=?1",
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
            self.0
                .execute("UPDATE assets SET tags=?1 WHERE id=?2", params![tags, id])?
                == 1,
            "unknown asset {id}"
        );
        Ok(())
    }

    pub fn get(&self, id: i64) -> Result<Asset> {
        Ok(self.0.query_row(
            "SELECT id,collection,path,kind,bytes,tags FROM assets WHERE id=?1",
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
        let query = text
            .split_whitespace()
            .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let (source, order) = if query.is_empty() {
            ("assets a", "a.id")
        } else {
            ("terms(?4) JOIN assets a ON a.id=terms.rowid", "rank, a.id")
        };
        let sql = format!(
            "SELECT a.id,a.collection,a.path,a.kind,a.bytes,a.tags
            FROM {source} WHERE (?1 IS NULL OR a.collection=?1) AND (?2 IS NULL OR a.kind=?2)
            ORDER BY {order} LIMIT ?3"
        );
        let mut stmt = self.0.prepare(&sql)?;
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&collection, &kind, &limit];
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
