use crate::{Catalog, Trip, moments::floats};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CullFlag {
    Best,
    Keeper,
    Alternative,
    Duplicate,
    Reject,
    Highlight,
    AudioOnly,
    Review,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Recommendation {
    pub asset: i64,
    pub moment: i64,
    pub scene: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub score: u8,
    pub flag: CullFlag,
    pub group: i64,
    pub reason: String,
    pub speech: bool,
    pub quote: String,
    pub highlight: bool,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Cull {
    #[serde(flatten)]
    pub info: Recommendation,
    pub decision: Option<CullFlag>,
    pub preferred: Option<i64>,
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<crate::audio::Excerpt>,
}

impl Cull {
    pub fn effective(&self) -> CullFlag {
        if self.decision.is_none() && self.preferred.is_some() && self.info.flag == CullFlag::Best {
            CullFlag::Alternative
        } else {
            self.decision.unwrap_or(self.info.flag)
        }
    }
}

// Keep visual recommendations on disk. A refresh or rendition change can invalidate audio alone.
fn prefer_dialogue(rows: &mut [Cull]) {
    let mut groups = std::collections::BTreeMap::<_, Vec<usize>>::new();
    for (i, row) in rows.iter().enumerate() {
        groups.entry(row.info.group).or_default().push(i);
    }
    for group in groups.values() {
        if group.len() < 2 {
            continue;
        }
        let Some(&leader) = group.iter().find(|&&i| rows[i].info.flag == CullFlag::Best) else {
            continue;
        };
        let pinned = group
            .iter()
            .copied()
            .find(|&i| matches!(rows[i].decision, Some(CullFlag::Best | CullFlag::Highlight)));
        if pinned == Some(leader) {
            continue;
        }
        let score = |i: usize| rows[i].audio.as_ref()?.clarity;
        let Some(mut best) = score(leader) else {
            continue;
        };
        let quote = rows[leader].info.quote.to_lowercase();
        // The stored 240-character preview can hide a different ending.
        if quote.trim().is_empty() || quote.chars().count() >= 240 {
            continue;
        }
        let mut winner = leader;
        for &i in group {
            if rows[i].info.flag == CullFlag::Alternative
                && pinned.is_none_or(|pin| pin == i)
                && matches!(
                    rows[i].decision,
                    None | Some(CullFlag::Best | CullFlag::Highlight | CullFlag::Keeper)
                )
                && rows[i].info.quote.to_lowercase() == quote
                && let Some(s) = score(i)
                && s > best
            {
                winner = i;
                best = s;
            }
        }
        if winner == leader {
            continue;
        }
        let id = rows[winner].info.asset;
        for &i in group {
            rows[i].info.group = id;
        }
        rows[leader].info.flag = CullFlag::Alternative;
        rows[winner].info.flag = CullFlag::Best;
        rows[winner].info.highlight = rows[leader].info.highlight;
        rows[leader].info.highlight = false;
        rows[leader].info.reason = format!("Powtórzona wypowiedź · wyraźniej w ujęciu {id}");
        let old = &rows[leader].info;
        rows[winner].info.reason = format!(
            "Wyraźniejsza wypowiedź · {}–{} ms · porównaj z ujęciem {} ({}–{} ms)",
            rows[winner].info.start_ms,
            rows[winner].info.end_ms,
            old.asset,
            old.start_ms,
            old.end_ms
        );
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CullDecision {
    pub trip: i64,
    pub asset: i64,
    pub version: i64,
    pub decision: Option<CullFlag>,
}

impl Catalog {
    pub fn closest_moment(&self, asset: i64, ms: i64) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT id FROM moments WHERE asset=? ORDER BY abs((start_ms+end_ms)/2-?),id LIMIT 1",
            params![asset, ms],
            |r| r.get(0),
        )?)
    }

    pub fn moment_vector(&self, moment: i64, model: &str) -> Result<Option<Vec<f32>>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .0
            .query_row(
                "SELECT embedding FROM moments WHERE id=? AND model=?",
                params![moment, model],
                |r| Ok(floats(&r.get::<_, Vec<u8>>(0)?)),
            )
            .optional()?)
    }

    pub fn publish_culls(&mut self, trip: &Trip, rows: &[Recommendation]) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.query_row(
            "SELECT id FROM trips WHERE id=? AND version=?",
            params![trip.id, trip.version],
            |_| Ok(()),
        )?;

        {
            let mut write = tx.prepare(
                "INSERT INTO cull_rows(trip,asset,info) VALUES(?,?,?)
                ON CONFLICT(trip,asset) DO UPDATE SET info=excluded.info,version=version+1,valid=1
                WHERE info!=excluded.info OR valid=0",
            )?;
            for row in rows {
                ensure!(
                    row.start_ms >= 0 && row.start_ms < row.end_ms,
                    "invalid range"
                );
                write.execute(params![trip.id, row.asset, serde_json::to_string(row)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn culls(&self, trip: i64) -> Result<Vec<Cull>> {
        let mut stmt = self
            .0
            .prepare("SELECT info,decision,version FROM trip_culls WHERE trip=? ORDER BY asset")?;
        let mut rows = stmt.query([trip])?;
        let mut results = vec![];
        while let Some(row) = rows.next()? {
            let info: Recommendation = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
            let audio = if info.speech && !info.quote.is_empty() {
                self.audio_quality(info.asset)?
                    .map(|r| r.excerpt(info.start_ms, info.end_ms))
            } else {
                None
            };
            results.push(Cull {
                preferred: None,
                info,
                audio,
                decision: row
                    .get::<_, Option<String>>(1)?
                    .map(|s| serde_json::from_str(&s))
                    .transpose()?,
                version: row.get(2)?,
            });
        }
        prefer_dialogue(&mut results);
        let choices = results
            .iter()
            .filter(|r| matches!(r.decision, Some(CullFlag::Best | CullFlag::Highlight)))
            .map(|r| (r.info.group, r.info.asset))
            .collect::<std::collections::BTreeMap<_, _>>();
        for row in &mut results {
            row.preferred = choices
                .get(&row.info.group)
                .copied()
                .filter(|id| *id != row.info.asset);
        }
        Ok(results)
    }

    pub fn decide_cull(&self, d: &CullDecision) -> Result<()> {
        let value = d.decision.map(|f| serde_json::to_string(&f)).transpose()?;
        let changed = self.0.execute(
            "UPDATE cull_rows SET decision=?1,version=version+1
            WHERE trip=?2 AND asset=?3 AND version=?4
            AND EXISTS (SELECT 1 FROM trip_culls WHERE trip=?2 AND asset=?3)",
            params![value, d.trip, d.asset, d.version],
        )?;
        ensure!(changed == 1, "selection changed");
        Ok(())
    }
}
