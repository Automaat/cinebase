use crate::{
    Catalog,
    moments::{floats, normalized},
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Serialize)]
pub struct Scene {
    pub moment: i64,
    pub asset: i64,
    pub start_ms: i64,
    pub label: String,
    pub quality: f32,
}

impl Catalog {
    pub fn indexed_duration(&self, id: i64) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT max(end_ms) FROM indexed_media WHERE id=?",
            [id],
            |r| r.get(0),
        )?)
    }
    pub fn needs_speech(&self, id: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM speech WHERE asset=?1)
            AND NOT EXISTS(SELECT 1 FROM moments WHERE asset=?1 AND transcript!='')",
            [id],
            |r| r.get(0),
        )?)
    }

    pub fn speech(&self, id: i64) -> Result<Vec<Cue>> {
        let raw: Option<String> = self
            .0
            .query_row("SELECT cues FROM speech WHERE asset=?", [id], |r| r.get(0))
            .optional()?;
        Ok(raw
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default())
    }

    pub fn set_speech(&mut self, asset: i64, cues: &[Cue]) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::write_speech(&tx, asset, cues)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn write_speech(
        tx: &rusqlite::Transaction<'_>,
        asset: i64,
        cues: &[Cue],
    ) -> Result<()> {
        let windows=tx.prepare("SELECT moment_id,start_ms,end_ms FROM indexed_media WHERE id=? AND kind='video' ORDER BY start_ms")?
            .query_map([asset],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let duration = windows.last().map_or(0, |w| w.2);
        ensure!(
            duration > 0
                && cues.iter().all(|c| c.start_ms >= 0
                    && c.start_ms < c.end_ms
                    && c.end_ms <= duration
                    && !c.text.trim().is_empty()),
            "invalid speech timeline"
        );
        for (id, start, end) in windows {
            let text = cues
                .iter()
                .filter(|c| c.start_ms < end && c.end_ms > start)
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            ensure!(text.len() <= 2048, "oversized transcript");
            tx.execute(
                "UPDATE moments SET transcript=? WHERE id=?",
                params![text, id],
            )?;
        }
        tx.execute("INSERT INTO speech(asset,cues) VALUES(?,?) ON CONFLICT(asset) DO UPDATE SET cues=excluded.cues",params![asset,serde_json::to_string(cues)?])?;
        Ok(())
    }

    pub fn scenes(&self, asset: i64) -> Result<Vec<Scene>> {
        let mut stmt=self.0.prepare("SELECT s.moment,i.start_ms,s.label,s.quality FROM indexed_media i JOIN scenes s ON i.moment_id=s.moment WHERE i.id=? ORDER BY i.start_ms")?;
        Ok(stmt
            .query_map([asset], |r| {
                Ok(Scene {
                    moment: r.get(0)?,
                    asset,
                    start_ms: r.get(1)?,
                    label: r.get(2)?,
                    quality: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn classify(
        &mut self,
        model: &str,
        labels: &[(&str, Vec<f32>)],
        quality: impl Fn(&[u8]) -> Result<f32>,
    ) -> Result<usize> {
        let classes = labels
            .iter()
            .map(|(label, v)| Ok((*label, normalized(v)?)))
            .collect::<Result<Vec<_>>>()?;
        ensure!(!classes.is_empty(), "no visual concepts");
        let mut updates = vec![];
        {
            let mut stmt=self.0.prepare("SELECT m.id,m.embedding,m.preview FROM indexed_media i JOIN moments m ON i.moment_id=m.id WHERE m.model=?")?;
            let mut rows = stmt.query([model])?;
            while let Some(r) = rows.next()? {
                let vector = floats(r.get_ref(1)?.as_blob()?);
                let mut best = ("", f32::NEG_INFINITY);
                for (label, v) in &classes {
                    ensure!(v.len() == vector.len(), "model dimension mismatch");
                    let score = vector.iter().zip(v).map(|(a, b)| a * b).sum::<f32>();
                    if score > best.1 {
                        best = (label, score);
                    }
                }
                let score = quality(r.get_ref(2)?.as_blob()?)?;
                ensure!((0.0..=1.0).contains(&score), "invalid quality");
                updates.push((r.get::<_, i64>(0)?, best.0, score));
            }
        }
        let tx = self.0.transaction()?;
        for (id, label, score) in &updates {
            tx.execute("INSERT INTO scenes(moment,label,quality) VALUES(?,?,?) ON CONFLICT(moment) DO UPDATE SET label=excluded.label,quality=excluded.quality",params![id,label,score])?;
        }
        tx.commit()?;
        Ok(updates.len())
    }
}
