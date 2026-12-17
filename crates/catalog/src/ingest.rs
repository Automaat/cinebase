//! Durable, single-consumer Studio inbox. Source paths and hashes stay local.
use crate::{Catalog, Cue, Metadata, Moment, captures, inventory};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::path::Path;

pub const CAPACITY: i64 = 32;

#[derive(Serialize)]
pub struct Source {
    pub collection: String,
    pub online: bool,
    pub checked: Option<i64>,
    pub jobs: Vec<Job>,
}

#[derive(Serialize)]
pub struct Job {
    pub id: i64,
    pub name: String,
    pub state: String,
    pub stage: String,
    pub updated: i64,
    pub asset: Option<i64>,
    #[serde(skip)]
    pub path: String,
    #[serde(skip)]
    pub digest: String,
}

pub struct Analysis<'a> {
    pub moments: &'a [Moment],
    pub model: &'a str,
    pub speech: Option<&'a [Cue]>,
}

fn read_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let path: String = row.get(5)?;
    Ok(Job {
        id: row.get(0)?,
        name: path.rsplit('/').next().unwrap_or_default().into(),
        state: row.get(1)?,
        stage: row.get(2)?,
        updated: row.get(3)?,
        asset: row.get(4)?,
        path,
        digest: row.get(6)?,
    })
}

impl Catalog {
    /// Called only after taking the exclusive worker lock for this catalog.
    pub fn resume_inboxes(&mut self, sources: &[(&str, &str)]) -> Result<()> {
        let tx = self.0.transaction()?;
        // A typo before the first arrival must not reserve a source forever.
        for (collection, root) in sources {
            tx.execute(
                "DELETE FROM ingest_sources WHERE (collection=? OR root=?)
                AND NOT EXISTS(SELECT 1 FROM ingest_jobs WHERE collection=ingest_sources.collection)
                AND NOT EXISTS(SELECT 1 FROM assets WHERE collection=ingest_sources.collection)",
                params![collection, root],
            )?;
        }
        for &(collection, root) in sources {
            tx.execute(
                "INSERT OR IGNORE INTO ingest_sources(collection,root)
            SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM assets WHERE collection=?1)",
                params![collection, root],
            )?;
            ensure!(
                tx.execute(
                    "UPDATE ingest_sources SET online=0,checked=NULL WHERE collection=? AND root=?",
                    params![collection, root]
                )? == 1,
                "use a dedicated collection and the original inbox root"
            );
            tx.execute("UPDATE ingest_jobs SET state='queued',stage='verify' WHERE collection=? AND state='running'", [collection])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn staging_directory(&self, cache: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT name FROM ingest_staging WHERE cache=?",
                [cache],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn track_staging(&self, cache: &str, name: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO ingest_staging(cache,name) VALUES(?,?)",
            [cache, name],
        )?;
        Ok(())
    }

    pub fn forget_staging(&self, cache: &str, name: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM ingest_staging WHERE cache=? AND name=?",
            [cache, name],
        )?;
        Ok(())
    }

    pub fn inbox_health(&self, collection: &str, online: bool) -> Result<()> {
        self.0.execute(
            "UPDATE ingest_sources SET online=?, checked=unixepoch() WHERE collection=?",
            params![online, collection],
        )?;
        Ok(())
    }

    pub fn inbox(&self, collection: &str) -> Result<Source> {
        let (online, checked) = self.0.query_row(
            "SELECT online,checked FROM ingest_sources WHERE collection=?",
            [collection],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let jobs = self.0.prepare("SELECT id,state,stage,updated,asset,path,digest FROM ingest_jobs
            WHERE collection=?1 AND (state!='ready' OR id IN
            (SELECT id FROM ingest_jobs WHERE collection=?1 AND state='ready' ORDER BY updated DESC,id DESC LIMIT 20))
            ORDER BY state='ready',state!='running',updated DESC,id DESC")?
            .query_map([collection],read_job)?.collect::<rusqlite::Result<_>>()?;
        Ok(Source {
            collection: collection.into(),
            online,
            checked,
            jobs,
        })
    }

    /// Keep a durable tombstone for cancellations and one identity per immutable path.
    pub fn queue_arrival(&self, collection: &str, path: &str, digest: &str) -> Result<bool> {
        let ext = Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        ensure!(
            matches!(ext.as_str(), "lrf" | "mp4" | "mov" | "jpg" | "jpeg")
                && inventory::entry(Path::new(path), 1)?.is_some()
                && digest.len() == 64
                && digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid arrival"
        );
        Ok(self.0.execute("INSERT INTO ingest_jobs(collection,path,digest,priority)
            SELECT ?1,?2,?3,?4 WHERE (SELECT count(*) FROM ingest_jobs WHERE collection=?1 AND state IN ('queued','running')) < ?5
            ON CONFLICT(collection,path) DO NOTHING",params![collection,path,digest,ext!="lrf",CAPACITY])?==1)
    }

    pub fn claim_arrival(&self, collection: &str) -> Result<Option<Job>> {
        Ok(self.0.query_row("UPDATE ingest_jobs SET state='running',stage='verify',updated=unixepoch()
            WHERE id=(SELECT id FROM ingest_jobs WHERE collection=? AND state='queued' ORDER BY priority,id LIMIT 1)
            RETURNING id,state,stage,updated,asset,path,digest",[collection],read_job).optional()?)
    }

    pub fn control_arrival(&self, collection: &str, id: i64, retry: bool) -> Result<bool> {
        let changed = if retry {
            self.0.execute("UPDATE ingest_jobs SET state='queued',stage='verify',updated=unixepoch(),
             digest=CASE WHEN state='failed' AND stage='verify' THEN '' ELSE digest END
             WHERE collection=?1 AND id=?2 AND state IN ('failed','cancelled') AND
             (SELECT count(*) FROM ingest_jobs WHERE collection=?1 AND state IN ('queued','running')) < ?3",params![collection,id,CAPACITY])?
        } else {
            self.0.execute(
                "UPDATE ingest_jobs SET state='cancelled',updated=unixepoch()
             WHERE collection=?1 AND id=?2 AND state IN ('queued','running')",
                params![collection, id],
            )?
        };
        Ok(changed == 1)
    }

    pub fn arrival_known(&self, collection: &str, path: &str) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM ingest_jobs WHERE collection=? AND path=?)",
            )?
            .query_row(params![collection, path], |r| r.get(0))?)
    }

    pub fn retry_checksum(&self, job: &mut Job, digest: String) -> Result<()> {
        ensure!(
            digest.len() == 64
                && digest.bytes().all(|c| c.is_ascii_hexdigit())
                && self.0.execute(
                    "UPDATE ingest_jobs SET digest=? WHERE id=? AND state='running' AND digest=''",
                    params![digest, job.id]
                )? == 1,
            "invalid checksum retry"
        );
        job.digest = digest;
        Ok(())
    }

    pub fn arrival_stage(&self, id: i64, stage: &str) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE ingest_jobs SET stage=?,updated=unixepoch() WHERE id=? AND state='running'",
                params![stage, id]
            )? == 1,
            "import cancelled"
        );
        Ok(())
    }

    pub fn fail_arrival(&self, id: i64, offline: bool) -> Result<()> {
        self.0.execute(
            "UPDATE ingest_jobs SET state=?,updated=unixepoch() WHERE id=? AND state='running'",
            params![if offline { "queued" } else { "failed" }, id],
        )?;
        Ok(())
    }

    /// Reconcile a late companion without replacing the first rendition's analysis.
    /// No analysis means probe for that fast path and roll back if decoding is needed.
    pub fn publish_arrival(
        &mut self,
        job: &Job,
        size: u64,
        metadata: Metadata,
        audio: Option<crate::audio::Measurement>,
        analysis: Option<Analysis<'_>>,
        install: impl FnOnce(i64) -> Result<()>,
    ) -> Result<bool> {
        let mut entry = inventory::entry(Path::new(&job.path), size)?.context("missing media")?;
        entry.metadata = Some(metadata);
        entry.audio = audio;
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let collection:String = tx.query_row("SELECT collection FROM ingest_jobs WHERE id=? AND path=? AND digest=? AND state='running'",
            params![job.id,job.path,job.digest],|r| r.get(0)).context("import cancelled")?;
        captures::merge(&tx, &collection, &[entry])?;
        let (id, paired): (i64, bool) = tx.query_row(
            "SELECT l.owner,l.id!=l.owner AND l.status IN ('verified','unverified')
            AND EXISTS(SELECT 1 FROM moments WHERE asset=l.owner)
            FROM assets a JOIN links l ON a.id=l.id WHERE a.collection=? AND a.path=?",
            params![collection, job.path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !paired {
            let Some(data) = analysis else {
                return Ok(false);
            };
            Self::write_moments(&tx, id, data.model, data.moments)?;
            if let Some(cues) = data.speech {
                Self::write_speech(&tx, id, cues)?;
            }
            install(id)?;
        }
        tx.execute("UPDATE ingest_jobs SET state='ready',stage='done',updated=unixepoch(),asset=? WHERE id=?",params![id,job.id])?;
        tx.commit()?;
        Ok(true)
    }
}
