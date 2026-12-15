use crate::{Catalog, StudioItem, timestamp};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trip {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub version: i64,
    pub name: String,
    pub offset: i32,
    pub cover: Option<i64>,
    pub collections: BTreeSet<String>,
}

impl Trip {
    pub fn includes(&self, item: &StudioItem) -> bool {
        self.collections.contains(&item.collection)
    }
    pub fn day(&self, item: &StudioItem) -> Option<i64> {
        let t = timestamp(item.captured.as_deref()?, self.offset)?;
        Some((t + i64::from(self.offset) * 60).div_euclid(86400))
    }
}

impl Catalog {
    pub fn trips(&self) -> Result<Vec<Trip>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,version,name,offset_minutes,cover FROM trips ORDER BY id")?;
        let mut sources = self
            .0
            .prepare("SELECT collection FROM trip_sources WHERE trip=?")?;
        Ok(stmt
            .query_map([], |r| {
                let id = r.get::<_, i64>(0)?;
                Ok(Trip {
                    id,
                    version: r.get(1)?,
                    name: r.get(2)?,
                    offset: r.get(3)?,
                    cover: r.get(4)?,
                    collections: sources
                        .query_map([id], |row| row.get(0))?
                        .collect::<rusqlite::Result<_>>()?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_trip(&mut self, trip: &Trip, watch: Option<&str>) -> Result<i64> {
        let name = trip.name.trim();
        ensure!(
            !name.is_empty()
                && name.chars().count() <= 80
                && !name.chars().any(char::is_control)
                && (-840..=840).contains(&trip.offset)
                && trip.id >= 0
                && trip.collections.len() <= 64,
            "invalid trip"
        );
        let tx = self.0.transaction()?;
        let id = if trip.id == 0 {
            ensure!(trip.version == 0, "invalid new trip");
            tx.execute(
                "INSERT INTO trips(name,offset_minutes,cover) VALUES(?,?,?)",
                params![name, trip.offset, trip.cover],
            )?;
            tx.last_insert_rowid()
        } else {
            crate::events::labels::protect_detached_companions(&tx, trip)?;
            let updated = tx.execute(
                "UPDATE trips SET name=?,offset_minutes=?,cover=?,version=version+1
                 WHERE id=? AND version=?",
                params![name, trip.offset, trip.cover, trip.id, trip.version],
            )?;
            ensure!(updated == 1, "trip changed");
            trip.id
        };
        let linked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM lightroom_links WHERE trip=?)",
            [id],
            |r| r.get(0),
        )?;
        ensure!(
            !linked || trip.collections.contains(&format!("lightroom-mcp-{id}")),
            "managed Lightroom source"
        );
        for source in &trip.collections {
            if Some(source.as_str()) != watch {
                let known = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets WHERE collection=?1
                     UNION ALL SELECT 1 FROM trip_sources WHERE collection=?1 AND trip=?2)",
                    params![source, id],
                    |row| row.get::<_, bool>(0),
                )?;
                ensure!(known, "unknown source");
            }
        }
        tx.execute("DELETE FROM trip_sources WHERE trip=?", [id])?;
        for source in &trip.collections {
            tx.execute(
                "INSERT INTO trip_sources(collection,trip) VALUES(?,?)",
                params![source, id],
            )?;
        }
        if let Some(cover) = trip.cover {
            let included = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM indexed_media i
                 JOIN trip_sources s ON s.collection=i.collection WHERE s.trip=? AND i.id=?)",
                params![id, cover],
                |row| row.get::<_, bool>(0),
            )?;
            ensure!(included, "cover outside trip");
        }
        tx.commit()?;
        Ok(id)
    }
}
