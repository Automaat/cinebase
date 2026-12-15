use crate::Catalog;
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightroomLink {
    pub trip: i64,
    pub version: i64,
    pub catalog: String,
    pub album: String,
    pub minutes: u32,
    pub stars: u8,
    pub quality: u8,
    #[serde(default, skip_deserializing)]
    pub attempt: Option<i64>,
    #[serde(default, skip_deserializing)]
    pub success: Option<i64>,
    #[serde(default, skip_deserializing)]
    pub report: Option<String>,
}

impl LightroomLink {
    pub fn source(&self) -> String {
        format!("lightroom-mcp-{}", self.trip)
    }
}

impl Catalog {
    pub fn lightroom_links(&self) -> Result<Vec<LightroomLink>> {
        let mut stmt = self.0.prepare(
            "SELECT trip,version,catalog,album,minutes,stars,quality,attempt,success,report
        FROM lightroom_links ORDER BY COALESCE(attempt,0),trip",
        )?;
        Ok(stmt
            .query_map([], |r| {
                Ok(LightroomLink {
                    trip: r.get(0)?,
                    version: r.get(1)?,
                    catalog: r.get(2)?,
                    album: r.get(3)?,
                    minutes: r.get(4)?,
                    stars: r.get(5)?,
                    quality: r.get(6)?,
                    attempt: r.get(7)?,
                    success: r.get(8)?,
                    report: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_lightroom_link(&mut self, data: &LightroomLink) -> Result<()> {
        ensure!(
            data.catalog.len() == 64
                && data.catalog.bytes().all(|b| b.is_ascii_hexdigit())
                && data.trip > 0
                && data.version >= 0
                && !data.album.trim().is_empty()
                && data.album.len() <= 1024
                && !data.album.chars().any(char::is_control)
                && (data.minutes == 0 || (5..=1440).contains(&data.minutes))
                && data.stars <= 5
                && (1..=100).contains(&data.quality),
            "invalid Lightroom settings"
        );
        let tx = self.0.transaction()?;
        if data.version == 0 {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM trip_sources WHERE trip=?",
                [data.trip],
                |r| r.get(0),
            )?;
            ensure!(count < 64, "too many sources");
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE collection=?)",
                [data.source()],
                |r| r.get(0),
            )?;
            ensure!(!occupied, "source already in use");
            tx.execute(
                "INSERT INTO trip_sources(collection,trip) VALUES(?,?)",
                params![data.source(), data.trip],
            )?;
            ensure!(
                tx.execute("UPDATE trips SET version=version+1 WHERE id=?", [data.trip])? == 1,
                "unknown trip"
            );
            tx.execute(
                "INSERT INTO lightroom_links(trip,version,catalog,album,minutes,stars,quality)
                VALUES(?,1,?,?,?,?,?)",
                params![
                    data.trip,
                    data.catalog,
                    data.album,
                    data.minutes,
                    data.stars,
                    data.quality
                ],
            )?;
        } else {
            let updated=tx.execute("UPDATE lightroom_links SET version=version+1,catalog=?,album=?,minutes=?,stars=?,quality=?,
                report=NULL,attempt=NULL,success=NULL WHERE trip=? AND version=?",
                params![data.catalog,data.album,data.minutes,data.stars,data.quality,data.trip,data.version])?;
            ensure!(updated == 1, "stale Lightroom settings");
        }
        tx.commit()?;
        Ok(())
    }

    pub fn lightroom_current(&self, trip: i64, photo: &str, revision: &str) -> Result<bool> {
        Ok(self.0.query_row("SELECT EXISTS(SELECT 1 FROM lightroom_revisions WHERE trip=? AND photo=? AND revision=?)",
            params![trip,photo,revision], |r|r.get(0))?)
    }

    pub fn mark_lightroom_photo(&self, trip: i64, photo: &str, revision: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO lightroom_revisions(trip,photo,revision) VALUES(?,?,?)
            ON CONFLICT(trip,photo) DO UPDATE SET revision=excluded.revision",
            params![trip, photo, revision],
        )?;
        Ok(())
    }
    pub fn finish_lightroom(&self, link: &LightroomLink, ok: bool, report: &str) -> Result<()> {
        self.0.execute("UPDATE lightroom_links SET attempt=unixepoch(),success=CASE WHEN ? THEN unixepoch() ELSE success END,
            report=? WHERE trip=? AND version=?",params![ok,report,link.trip,link.version])?;
        Ok(())
    }
}
