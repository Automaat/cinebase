use crate::{Catalog, StudioItem, TimelineScope};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub version: i64,
    pub trip: i64,
    pub kind: String,
    pub title: String,
    pub goal: String,
    pub source: String,
    pub assets: BTreeSet<i64>,
    #[serde(default, skip_deserializing)]
    pub outputs: Vec<String>,
    #[serde(default, skip_deserializing)]
    pub modified: i64,
}

impl Catalog {
    pub fn projects(&self, trip: i64) -> Result<Vec<Project>> {
        let mut stmt = self.0.prepare(
            "SELECT id,version,kind,title,goal,source,assets,modified
        FROM projects WHERE trip=? ORDER BY modified DESC,id DESC",
        )?;
        let mut links = self
            .0
            .prepare("SELECT family FROM project_outputs WHERE project=? ORDER BY family")?;
        let mut rows = stmt.query([trip])?;
        let mut out = vec![];
        while let Some(row) = rows.next()? {
            let id = row.get::<_, i64>(0)?;
            out.push(Project {
                id,
                version: row.get(1)?,
                trip,
                kind: row.get(2)?,
                title: row.get(3)?,
                goal: row.get(4)?,
                source: row.get(5)?,
                assets: serde_json::from_str(row.get_ref(6)?.as_str()?)?,
                modified: row.get(7)?,
                outputs: links
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            });
        }
        Ok(out)
    }

    pub fn save_project(&mut self, p: &Project) -> Result<i64> {
        let tx = self.0.transaction()?;
        let id = Self::write_project(&tx, p)?;
        tx.commit()?;
        Ok(id)
    }

    /// Validate the selection and seed its timeline under one writer lock.
    pub fn create_planned_project<T>(
        &self,
        select: impl FnOnce(&Self) -> Result<(Project, T)>,
        draft: impl FnOnce(&Self, &TimelineScope, T) -> Result<String>,
    ) -> Result<i64> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.0,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let (project, selection) = select(self)?;
        ensure!(project.id == 0, "expected new project");
        let id = Self::write_project(&tx, &project)?;
        let scope = self.timeline_scope(id)?;
        let document = draft(self, &scope, selection)?;
        tx.execute(
            "INSERT INTO project_timelines(project,version,document) VALUES(?,?,?)",
            params![id, scope.version, document],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Version one is the immutable selection at approval, before manual edits.
    pub fn recent_story_uses(&self, trip: i64) -> Result<Vec<(i64, Vec<i64>)>> {
        let mut stmt = self.0.prepare(
            "SELECT p.id, t.document FROM projects p JOIN project_timelines t ON t.project=p.id
             WHERE p.trip=? AND t.version=1 ORDER BY p.id DESC LIMIT 8",
        )?;
        let mut rows = stmt.query([trip])?;
        let mut uses = Vec::new();
        while let Some(row) = rows.next()? {
            #[derive(Deserialize)]
            struct Selection {
                revisions: std::collections::BTreeMap<i64, Option<String>>,
            }
            let selection: Selection = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            uses.push((row.get(0)?, selection.revisions.into_keys().collect()));
        }
        Ok(uses)
    }

    fn write_project(tx: &rusqlite::Transaction<'_>, p: &Project) -> Result<i64> {
        ensure!(
            matches!(p.kind.as_str(), "reel" | "photo" | "vlog" | "album")
                && !p.title.trim().is_empty()
                && p.title.chars().count() <= 80
                && !p.title.chars().any(char::is_control)
                && p.goal.chars().count() <= 220
                && p.source.chars().count() <= 120
                && (1..=20000).contains(&p.assets.len()),
            "invalid project"
        );
        let mut videos = 0;
        let mut photos = 0;
        {
            let mut query = tx.prepare(
                "SELECT DISTINCT i.id,i.kind FROM indexed_media i
                JOIN trip_sources s ON s.collection=i.collection WHERE s.trip=? AND i.start_ms=0",
            )?;
            let mut rows = query.query([p.trip])?;
            while let Some(r) = rows.next()? {
                if p.assets.contains(&r.get::<_, i64>(0)?) {
                    match r.get_ref(1)?.as_str()? {
                        "video" => videos += 1,
                        "photo" => photos += 1,
                        _ => {}
                    }
                }
            }
        }
        ensure!(
            videos + photos == p.assets.len()
                && match p.kind.as_str() {
                    "album" => photos >= 2,
                    "photo" => photos > 0 && videos > 0,
                    _ => videos > 0,
                },
            "invalid source selection"
        );
        let assets = serde_json::to_string(&p.assets)?;
        let id = if p.id == 0 {
            ensure!(p.version == 0, "invalid version");
            tx.execute(
                "INSERT INTO projects(trip,kind,title,goal,source,assets) VALUES(?,?,?,?,?,?)",
                params![p.trip, p.kind, p.title.trim(), p.goal, p.source, assets],
            )?;
            tx.last_insert_rowid()
        } else {
            let changed = tx.execute(
                "UPDATE projects SET title=?, goal=?, source=?, assets=?,
                version=version+1, modified=unixepoch()
                WHERE id=? AND version=? AND trip=? AND kind=?",
                params![
                    p.title.trim(),
                    p.goal,
                    p.source,
                    assets,
                    p.id,
                    p.version,
                    p.trip,
                    p.kind
                ],
            )?;
            ensure!(changed == 1, "project changed");
            p.id
        };
        Ok(id)
    }

    pub fn check_project_kind(&self, id: Option<i64>, expected: &str) -> Result<()> {
        if let Some(id) = id {
            let kind: String =
                self.0
                    .query_row("SELECT kind FROM projects WHERE id=?", [id], |r| r.get(0))?;
            ensure!(kind == expected, "wrong project format");
        }
        Ok(())
    }

    pub fn project_items(&self, project: Option<i64>) -> Result<Vec<StudioItem>> {
        let mut items = self.studio_items()?;
        if let Some(id) = project {
            let (trip, assets) =
                self.0
                    .query_row("SELECT trip,assets FROM projects WHERE id=?", [id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })?;
            let trip = self
                .trips()?
                .into_iter()
                .find(|t| t.id == trip)
                .context("missing trip")?;
            let assets: BTreeSet<i64> = serde_json::from_str(&assets)?;
            items.retain(|i| trip.includes(i) && assets.contains(&i.id));
            ensure!(items.len() == assets.len(), "project sources changed");
        }
        Ok(items)
    }

    pub fn record_output(&mut self, id: i64, family: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        ensure!(
            tx.execute("UPDATE projects SET modified=unixepoch() WHERE id=?", [id])? == 1,
            "missing project"
        );
        tx.execute(
            "INSERT OR IGNORE INTO project_outputs(project,family) VALUES(?,?)",
            params![id, family],
        )?;
        tx.commit()?;
        Ok(())
    }
}
