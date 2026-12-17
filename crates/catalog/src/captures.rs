use crate::{Catalog, Entry, Metadata, metadata};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path};

#[derive(Serialize, Debug)]
pub struct Variant {
    pub path: String,
    pub role: String,
    pub selected: bool,
    pub manual: bool,
    pub bytes: i64,
    pub status: String,
    pub metadata: Option<Metadata>,
}

fn identity(name: &str, kind: &str) -> (String, &'static str) {
    let p = Path::new(name);
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let role = match ext.as_str() {
        "lrf" => "proxy",
        "jpg" | "jpeg" | "heic" | "heif" | "hif" => "jpeg",
        "arw" | "dng" | "cr2" | "cr3" | "nef" | "raf" | "orf" | "rw2" => "raw",
        "xml" | "xmp" => "sidecar",
        _ if kind == "video" => "original",
        _ => "photo",
    };
    let mut stem = p.with_extension("");
    let family = match ext.as_str() {
        "xml" => {
            if let Some(base) = stem
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_suffix("M01"))
                && !base.is_empty()
            {
                stem = stem.with_file_name(base);
            }
            "video"
        }
        "xmp" => "photo",
        _ => kind,
    };
    (format!("{family}/{}", stem.display()), role)
}

pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    if !tx.table_exists(None, "exports")? {
        tx.execute_batch("DROP TRIGGER IF EXISTS invalidate_replaced")?;
    }
    tx.execute_batch(include_str!("schema.sql"))?;
    let missing = tx
        .prepare(
            "SELECT id,collection,path,kind FROM assets WHERE id NOT IN (SELECT id FROM links)",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut touched = BTreeSet::new();
    for (id, collection, path, kind) in missing {
        let (key, role) = identity(&path, &kind);
        tx.execute(
            "INSERT INTO links(id,collection,stem,role,owner,target) VALUES(?1,?2,?3,?4,?1,?1)",
            params![id, collection, key, role],
        )?;
        touched.insert((collection, key));
    }
    for (collection, key) in touched {
        reconcile(&tx, &collection, &key)?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn merge(tx: &Transaction, collection: &str, entries: &[Entry]) -> Result<()> {
    let mut touched = BTreeSet::new();
    let mut insert = tx.prepare_cached(
        "INSERT INTO assets(collection,path,kind,bytes) VALUES(?1,?2,?3,?4)
        ON CONFLICT(collection,path) DO UPDATE SET bytes=excluded.bytes RETURNING id",
    )?;
    let mut link=tx.prepare_cached("INSERT INTO links(id,collection,stem,role,owner,target,metadata) VALUES(?1,?2,?3,?4,?1,?1,?5)
        ON CONFLICT(id) DO UPDATE SET metadata=coalesce(excluded.metadata,links.metadata)")?;
    for e in entries {
        let id: i64 =
            insert.query_row(params![collection, e.path, e.kind, e.bytes], |r| r.get(0))?;
        let (key, role) = identity(&e.path, e.kind);
        let meta = e.metadata.as_ref().map(serde_json::to_string).transpose()?;
        link.execute(params![id, collection, key, role, meta])?;
        if let Some(audio) = &e.audio {
            audio.save(tx, id)?;
        }
        touched.insert(key);
    }
    for key in touched {
        reconcile(tx, collection, &key)?;
    }
    Ok(())
}

fn reconcile(tx: &Transaction, collection: &str, key: &str) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "SELECT id,role,metadata FROM links WHERE collection=? AND stem=? ORDER BY id",
    )?;
    let rows = stmt
        .query_map([collection, key], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let media: Vec<_> = rows.iter().filter(|r| r.1 != "sidecar").collect();
    let Some(first) = media.first() else {
        return Ok(());
    };
    let owner = first.0;
    let preferred: Vec<_> = media
        .iter()
        .filter(|r| matches!(r.1.as_str(), "original" | "raw" | "photo"))
        .collect();
    let manual: Option<i64> = tx
        .query_row(
            "SELECT p.target FROM preferences p JOIN links l ON p.target=l.id
        WHERE p.owner=? AND l.collection=? AND l.stem=?",
            params![owner, collection, key],
            |r| r.get(0),
        )
        .optional()?;
    let target = manual.unwrap_or_else(|| preferred.first().map_or(owner, |r| r.0));
    let status = if preferred.len() > 1 || media.len() - preferred.len() > 1 {
        "ambiguous"
    } else if media.len() == 2 && media.iter().any(|r| r.1 == "proxy") {
        match (&media[0].2, &media[1].2) {
            (Some(a), Some(b)) => {
                metadata::compare(&serde_json::from_str(a)?, &serde_json::from_str(b)?)
            }
            _ => "unverified",
        }
    } else if media.len() > 1 {
        "paired"
    } else if first.1 == "proxy" {
        "proxy_only"
    } else {
        "single"
    };
    // Keep conflicting media individually searchable. Never silently replace a disputed proxy.
    if matches!(status, "ambiguous" | "mismatch") {
        tx.prepare_cached(
            "UPDATE links SET owner=id,target=id,status=? WHERE collection=? AND stem=?",
        )?
        .execute([status, collection, key])?;
    } else {
        // Fold legacy tags into the capture so clearing a tag cannot leave stale FTS matches.
        if media.len() > 1 {
            let tags = tx
                .prepare_cached(
                    "SELECT a.tags FROM assets a JOIN links l ON a.id=l.id
                WHERE l.collection=? AND l.stem=? AND a.tags!='' AND l.id!=? ORDER BY a.id",
                )?
                .query_map(params![collection, key, owner], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if !tags.is_empty() {
                tx.execute(
                    "UPDATE assets SET tags=trim(tags||' '||?) WHERE id=?",
                    params![tags.join(" "), owner],
                )?;
                tx.execute("UPDATE assets SET tags='' WHERE id IN (SELECT id FROM links WHERE collection=? AND stem=? AND id!=?)",params![collection,key,owner])?;
            }
        }
        tx.prepare_cached(
            "UPDATE links SET owner=?1,target=?2,status=?3 WHERE collection=?4 AND stem=?5",
        )?
        .execute(params![owner, target, status, collection, key])?;
    }
    Ok(())
}

impl Catalog {
    /// Persist the selected rendition, or revert to automatic original/RAW selection.
    pub fn prefer(&mut self, id: i64, path: Option<&str>) -> Result<()> {
        let tx = self.0.transaction()?;
        let (owner, collection, key): (i64, String, String) = tx.query_row(
            "SELECT owner,collection,stem FROM links WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if let Some(path) = path {
            let target: i64 = tx.query_row(
                "SELECT a.id FROM assets a JOIN links l ON l.id=a.id
                WHERE l.owner=? AND a.path=? AND l.role!='sidecar'",
                params![owner, path],
                |r| r.get(0),
            )?;
            tx.execute("INSERT INTO preferences(owner,target) VALUES(?,?) ON CONFLICT(owner) DO UPDATE SET target=excluded.target",params![owner,target])?;
        } else {
            tx.execute("DELETE FROM preferences WHERE owner=?", [owner])?;
        }
        reconcile(&tx, &collection, &key)?;
        tx.commit()?;
        Ok(())
    }

    pub fn variants(&self, id: i64) -> Result<Vec<Variant>> {
        let mut stmt=self.0.prepare("SELECT a.path,l.role,a.bytes,l.status,l.metadata,l.id=l.target,EXISTS(SELECT 1 FROM preferences p WHERE p.owner=l.owner AND p.target=l.id) FROM links l JOIN assets a ON a.id=l.id
            WHERE l.owner=(SELECT owner FROM links WHERE id=?) ORDER BY l.id")?;
        let rows = stmt.query_map([id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })?;
        rows.map(|r| {
            let (path, role, bytes, status, meta, selected, manual) = r?;
            Ok(Variant {
                path,
                selected,
                manual,
                role,
                bytes,
                status,
                metadata: meta.map(|s| serde_json::from_str(&s)).transpose()?,
            })
        })
        .collect()
    }
}
