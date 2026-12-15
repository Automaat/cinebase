use crate::{Catalog, Metadata, Moment, captures, inventory};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub struct Export<'a> {
    pub path: &'a str,
    pub size: u64,
    pub digest: &'a str,
    pub metadata: Metadata,
    pub image: &'a [u8],
    pub moment: Moment,
    pub model: &'a str,
}

#[derive(Serialize)]
pub struct StudioItem {
    pub id: i64,
    pub moment: i64,
    pub path: String,
    pub collection: String,
    pub kind: String,
    pub duration: i64,
    pub captured: Option<String>,
    pub camera: Option<String>,
    pub rating: Option<i32>,
    pub keywords: Vec<String>,
    pub tags: String,
    pub revision: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub board: String,
    pub asset: i64,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Catalog {
    pub fn export_digest(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT digest FROM exports WHERE asset=?", [id], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn export_current(
        &self,
        collection: &str,
        path: &str,
        digest: &str,
        model: &str,
    ) -> Result<bool> {
        Ok(self.0.query_row("SELECT EXISTS(SELECT 1 FROM assets a JOIN exports e ON e.asset=a.id
            JOIN moments m ON m.asset=a.id WHERE a.collection=? AND a.path=? AND e.digest=? AND m.model=?)",
            params![collection,path,digest,model],|r|r.get(0))?)
    }

    pub fn publish_export(&mut self, collection: &str, item: Export<'_>) -> Result<i64> {
        ensure!(
            !collection.trim().is_empty() && is_jpeg(item.path) && !item.image.is_empty(),
            "expected a Lightroom JPEG"
        );
        let mut file =
            inventory::entry(Path::new(item.path), item.size)?.context("empty or hidden JPEG")?;
        file.metadata = Some(item.metadata);
        let tx = self.0.transaction()?;
        captures::merge(&tx, collection, &[file])?;
        let id: i64 = tx
            .query_row(
                "SELECT id FROM captures WHERE collection=? AND path=? AND kind='photo'",
                params![collection, item.path],
                |r| r.get(0),
            )
            .context("use a dedicated collection for Lightroom exports")?;
        tx.execute(
            "INSERT INTO exports(asset,digest,image) VALUES(?,?,?)
            ON CONFLICT(asset) DO UPDATE SET digest=excluded.digest,image=excluded.image",
            params![id, item.digest, item.image],
        )?;
        Self::write_moments(&tx, id, item.model, &[item.moment])?;
        tx.commit()?;
        Ok(id)
    }

    pub fn studio_items(&self) -> Result<Vec<StudioItem>> {
        let mut stmt=self.0.prepare("SELECT i.id,i.moment_id,i.path,i.collection,i.kind,
            (SELECT max(end_ms) FROM moments WHERE asset=i.id),
            coalesce(i.metadata,(SELECT metadata FROM links WHERE owner=i.id AND role='proxy' LIMIT 1)),
            i.tags,i.digest FROM indexed_media i WHERE i.start_ms=0 ORDER BY i.digest IS NULL,i.id DESC")?;
        let mut rows = stmt.query([])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let meta: Metadata = row
                .get::<_, Option<String>>(6)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?
                .unwrap_or_default();
            items.push(StudioItem {
                id: row.get(0)?,
                moment: row.get(1)?,
                path: row.get(2)?,
                collection: row.get(3)?,
                kind: row.get(4)?,
                duration: row.get(5)?,
                captured: meta.captured,
                camera: meta.camera,
                rating: meta.rating,
                keywords: meta.keywords,
                tags: row.get(7)?,
                revision: row.get(8)?,
            });
        }
        Ok(items)
    }

    pub fn studio_video(&self, id: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM indexed_media WHERE id=? AND kind='video')",
            [id],
            |r| r.get(0),
        )?)
    }

    pub fn studio_image(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .0
            .query_row(
                "SELECT coalesce(e.image,m.preview) FROM indexed_media i
            JOIN moments m ON m.id=i.moment_id LEFT JOIN exports e ON e.asset=i.id
            WHERE i.id=? AND i.start_ms=0",
                [id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn thumbnail(&self, moment: i64) -> Result<Vec<u8>> {
        Ok(self.0.query_row(
            "SELECT m.preview FROM moments m JOIN indexed_media i ON i.moment_id=m.id WHERE m.id=?",
            [moment],
            |r| r.get(0),
        )?)
    }

    pub fn picks(&self) -> Result<Vec<Pick>> {
        let mut stmt = self
            .0
            .prepare("SELECT board,asset,start_ms,end_ms FROM picks ORDER BY id")?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Pick {
                    board: r.get(0)?,
                    asset: r.get(1)?,
                    start_ms: r.get(2)?,
                    end_ms: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn pick(&self, p: &Pick, keep: bool) -> Result<()> {
        ensure!(
            !p.board.trim().is_empty()
                && p.board.len() <= 100
                && p.start_ms >= 0
                && p.end_ms > p.start_ms,
            "invalid selection"
        );
        let values = params![p.board, p.asset, p.start_ms, p.end_ms];
        if keep {
            let ok: bool = self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM indexed_media WHERE id=? AND end_ms>=?)",
                params![p.asset, p.end_ms],
                |r| r.get(0),
            )?;
            ensure!(ok, "range outside indexed capture");
            self.0.execute(
                "INSERT OR IGNORE INTO picks(board,asset,start_ms,end_ms) VALUES(?,?,?,?)",
                values,
            )?;
        } else {
            self.0.execute(
                "DELETE FROM picks WHERE board=? AND asset=? AND start_ms=? AND end_ms=?",
                values,
            )?;
        }
        Ok(())
    }
}

pub fn is_jpeg(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("jpg") || s.eq_ignore_ascii_case("jpeg"))
}

pub fn xmp(bytes: &[u8], meta: &mut Metadata) {
    let Ok(data) = std::str::from_utf8(bytes) else {
        return;
    };
    let Ok(doc) = roxmltree::Document::parse(data) else {
        return;
    };
    for n in doc.descendants().filter(|n| n.is_element()) {
        let rating = n
            .attributes()
            .find(|a| a.name() == "Rating")
            .map(|a| a.value())
            .or_else(|| {
                if n.tag_name().name() == "Rating" {
                    n.text()
                } else {
                    None
                }
            });
        if let Some(value) = rating
            .and_then(|v| v.parse().ok())
            .filter(|v| (-1..=5).contains(v))
        {
            meta.rating = Some(value)
        }
        if n.tag_name().name() == "subject" {
            meta.keywords = n
                .descendants()
                .filter(|v| v.tag_name().name() == "li")
                .filter_map(|v| v.text())
                .take(64)
                .map(str::to_owned)
                .collect();
        }
    }
}
