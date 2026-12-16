use crate::{Catalog, is_jpeg};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Serialize)]
pub struct TimelineSource {
    pub collection: String,
    pub kind: String,
    pub moment: i64,
    pub duration: i64,
    pub bytes: i64,
    pub revision: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct TimelineScope {
    pub project: i64,
    pub version: i64,
    pub trip: i64,
    pub kind: String,
    pub sources: BTreeMap<i64, TimelineSource>,
}

impl Catalog {
    pub fn studio_namespace(&self) -> Result<String> {
        Ok(self.0.query_row(
            "SELECT namespace FROM studio_identity WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn add_timeline_note(
        &self,
        project: i64,
        version: i64,
        frame: u32,
        text: &str,
    ) -> Result<()> {
        self.0.execute(
            "INSERT INTO timeline_notes(project,version,frame,body) VALUES(?,?,?,?)",
            params![project, version, frame, text],
        )?;
        Ok(())
    }

    pub fn timeline_notes(&self, project: i64, version: i64) -> Result<Vec<(u32, String)>> {
        let mut stmt = self.0.prepare(
            "SELECT frame,body FROM timeline_notes WHERE project=? AND version=? ORDER BY frame,id",
        )?;
        Ok(stmt
            .query_map(params![project, version], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn project_version(&self, id: i64) -> Result<i64> {
        Ok(self
            .0
            .query_row("SELECT version FROM projects WHERE id=?", [id], |row| {
                row.get(0)
            })?)
    }

    pub fn timeline_scope(&self, project: i64) -> Result<TimelineScope> {
        let (version, trip, kind, count) = self.0.query_row(
            "SELECT version,trip,kind,json_array_length(assets) FROM projects WHERE id=?",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?)),
        )?;
        let mut stmt = self.0.prepare(
            "SELECT i.id,i.collection,i.kind,i.path,i.moment_id,i.bytes,i.digest,
             (SELECT max(end_ms) FROM moments WHERE asset=i.id)
             FROM projects p JOIN json_each(p.assets) a
             JOIN indexed_media i ON i.id=a.value AND i.start_ms=0
             JOIN trip_sources s ON s.trip=p.trip AND s.collection=i.collection
             WHERE p.id=?",
        )?;
        let mut rows = stmt.query([project])?;
        let mut sources = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let mut kind: String = row.get(2)?;
            // Legacy project pools can include unused non-JPEG stills.
            if kind == "photo" && !is_jpeg(row.get_ref(3)?.as_str()?) {
                kind = "unsupported".into();
            }
            sources.insert(
                row.get(0)?,
                TimelineSource {
                    collection: row.get(1)?,
                    kind,
                    moment: row.get(4)?,
                    bytes: row.get(5)?,
                    revision: row.get(6)?,
                    duration: row.get(7)?,
                },
            );
        }
        ensure!(sources.len() as i64 == count, "project sources changed");
        Ok(TimelineScope {
            project,
            version,
            trip,
            kind,
            sources,
        })
    }

    pub fn timeline_document(&self, project: i64, version: Option<i64>) -> Result<Option<String>> {
        Ok(self.0.query_row(
            "SELECT document FROM project_timelines WHERE project=?1 AND (?2 IS NULL OR version=?2)
             ORDER BY version DESC LIMIT 1", params![project,version], |r|r.get(0)).optional()?)
    }

    /// Settings changes can advance a project without appending a timeline.
    pub fn timeline_at_project_version(
        &self,
        project: i64,
        version: i64,
    ) -> Result<Option<String>> {
        Ok(self.0.query_row(
            "SELECT document FROM project_timelines WHERE project=? AND version<=? ORDER BY version DESC LIMIT 1",
            params![project,version], |r|r.get(0)).optional()?)
    }

    pub fn annotated_versions(&self, project: i64) -> Result<Vec<(i64, i64)>> {
        let mut stmt = self.0.prepare(
            "SELECT version,created FROM project_timelines
             WHERE project=?1 AND version IN (SELECT version FROM timeline_notes WHERE project=?1)
             ORDER BY version DESC",
        )?;
        Ok(stmt
            .query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn timeline_history(&self, project: i64) -> Result<Vec<(i64, i64)>> {
        let mut stmt=self.0.prepare(
            "SELECT version,created FROM project_timelines WHERE project=? ORDER BY version DESC LIMIT 30")?;
        Ok(stmt
            .query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn append_timeline(&self, scope: &TimelineScope, document: &str) -> Result<()> {
        // Recheck the validated selection after acquiring the SQLite writer lock.
        let tx = self.0.unchecked_transaction()?;
        ensure!(
            tx.execute(
                "UPDATE projects SET modified=unixepoch() WHERE id=? AND version=?",
                params![scope.project, scope.version]
            )? == 1
                && &self.timeline_scope(scope.project)? == scope,
            "project or sources changed"
        );
        tx.execute(
            "INSERT INTO project_timelines(project,version,document) VALUES(?,?,?)",
            params![scope.project, scope.version + 1, document],
        )?;
        tx.execute(
            "UPDATE projects SET version=version+1 WHERE id=?",
            [scope.project],
        )?;
        tx.commit()?;
        Ok(())
    }
}
