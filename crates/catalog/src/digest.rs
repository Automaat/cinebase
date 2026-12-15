//! Terminal import counts for the private Studio inbox.
use crate::Catalog;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;

#[test]
fn daily_counts_include_history_outside_the_recent_job_list() -> Result<()> {
    let mut db = Catalog::open(std::path::Path::new(":memory:"))?;
    db.resume_inboxes(&[("card", "/test/card"), ("other", "/test/other")])?;
    for i in 0..25 {
        db.queue_arrival("card", &format!("{i}.jpg"), &"a".repeat(64))?;
    }
    db.0.execute("UPDATE ingest_jobs SET state='ready',updated=100+id", [])?;
    db.0.execute(
        "INSERT INTO jobs(collection,root,manifest,state) VALUES ('card','/test','[]','retry')",
        [],
    )?;
    assert_eq!(db.inbox("card")?.jobs.len(), 20);
    let totals = db.import_totals(102, 124)?;
    assert_eq!(totals["card"].ready, 25);
    assert_eq!(totals["card"].today, 23);
    assert_eq!(totals["card"].retries, 1);
    assert_eq!(totals["other"].ready, 0);
    Ok(())
}

#[derive(Default, Serialize)]
pub struct Imports {
    pub nas: bool,
    pub online: Option<bool>,
    pub ready: i64,
    pub today: i64,
    pub failed: i64,
    pub manifests: i64,
    pub retries: i64,
    pub latest: Option<i64>,
}

impl Catalog {
    /// Count all arrivals, independently of the paged job history.
    pub fn import_totals(&self, first: i64, last: i64) -> Result<BTreeMap<String, Imports>> {
        let mut totals = BTreeMap::new();
        let mut sources = self.0.prepare(
            "SELECT s.collection, CASE WHEN s.checked IS NOT NULL THEN s.online END,
             count(*) FILTER(WHERE j.state='ready'),
             count(*) FILTER(WHERE j.state='ready' AND j.updated BETWEEN ? AND ?),
             count(*) FILTER(WHERE j.state='failed'),
             max(j.updated) FILTER(WHERE j.state IN ('ready','failed'))
             FROM ingest_sources s LEFT JOIN ingest_jobs j ON j.collection=s.collection
             GROUP BY s.collection",
        )?;
        let mut rows = sources.query(params![first, last])?;
        while let Some(row) = rows.next()? {
            totals.insert(
                row.get::<_, String>(0)?,
                Imports {
                    nas: true,
                    online: row.get(1)?,
                    ready: row.get(2)?,
                    today: row.get(3)?,
                    failed: row.get(4)?,
                    latest: row.get(5)?,
                    ..Default::default()
                },
            );
        }
        let mut batches = self.0.prepare(
            "SELECT collection, count(*) FILTER(WHERE state='ready'),
             count(*) FILTER(WHERE state='retry') FROM jobs GROUP BY collection",
        )?;
        let mut rows = batches.query([])?;
        while let Some(row) = rows.next()? {
            let item = totals.entry(row.get(0)?).or_default();
            item.manifests = row.get(1)?;
            item.retries = row.get(2)?;
        }
        Ok(totals)
    }

    pub fn notification_receipt(&self, destination: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT fingerprint FROM notification_receipts WHERE destination=?",
                [destination],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn record_notification(&self, destination: &str, fingerprint: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO notification_receipts(destination,fingerprint) VALUES(?,?)
             ON CONFLICT(destination) DO UPDATE SET fingerprint=excluded.fingerprint",
            params![destination, fingerprint],
        )?;
        Ok(())
    }
}
