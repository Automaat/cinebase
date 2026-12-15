use crate::Catalog;
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::Serialize;
use std::collections::HashSet;

pub struct Moment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub transcript: String,
    pub labels: String,
    pub preview: Vec<u8>,
    pub embedding: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Ranking {
    Exact,
    Approximate,
}

pub struct Query<'a> {
    pub text: &'a str,
    pub collection: Option<&'a str>,
    pub embedding: Option<(&'a str, &'a [f32])>,
    pub ranking: Ranking,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Serialize, Debug)]
pub struct Hit {
    pub moment_id: i64,
    pub asset_id: i64,
    pub kind: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub labels: String,
    pub transcript: String,
    pub score: f32,
    pub signals: Vec<&'static str>,
}

pub(crate) fn normalized(v: &[f32]) -> Result<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(
        norm.is_finite() && norm > 0. && v.len() <= 4096,
        "invalid embedding"
    );
    Ok(v.iter().map(|x| x / norm).collect())
}

pub(crate) fn floats(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect()
}

fn lexical(field: &str, terms: &[String]) -> bool {
    let lower = field.to_lowercase();
    !terms.is_empty() && terms.iter().all(|word| lower.contains(word))
}

impl Catalog {
    pub fn replace_moments(&mut self, asset: i64, model: &str, items: &[Moment]) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::write_moments(&tx, asset, model, items)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn write_moments(
        tx: &rusqlite::Transaction<'_>,
        asset: i64,
        model: &str,
        items: &[Moment],
    ) -> Result<()> {
        ensure!(
            !items.is_empty() && !model.is_empty(),
            "no moments or model"
        );
        tx.query_row("SELECT id FROM captures WHERE id=?", [asset], |_| Ok(()))?;
        let mut last = 0;
        for m in items {
            ensure!(
                m.start_ms >= last
                    && m.end_ms > m.start_ms
                    && m.preview.len() <= 32768
                    && m.transcript.len() <= 2048
                    && m.labels.len() <= 512,
                "invalid span or oversized moment"
            );
            last = m.end_ms;
            let blob: Vec<_> = normalized(&m.embedding)?
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            tx.execute("INSERT INTO moments(asset,start_ms,end_ms,transcript,labels,preview,embedding,model)
                VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(asset,start_ms) DO UPDATE SET
                end_ms=excluded.end_ms,transcript=excluded.transcript,labels=excluded.labels,
                preview=excluded.preview,embedding=excluded.embedding,model=excluded.model",
                params![asset,m.start_ms,m.end_ms,m.transcript,m.labels,m.preview,blob,model])?;
        }
        let keep: HashSet<_> = items.iter().map(|m| m.start_ms).collect();
        let starts = tx
            .prepare("SELECT start_ms FROM moments WHERE asset=?")?
            .query_map([asset], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for s in starts.into_iter().filter(|s| !keep.contains(s)) {
            tx.execute(
                "DELETE FROM moments WHERE asset=? AND start_ms=?",
                params![asset, s],
            )?;
        }
        Ok(())
    }

    pub fn context(&self, id: i64) -> Result<(Vec<Hit>, Vec<u8>)> {
        let (asset, start, jpeg): (i64, i64, Vec<u8>) = self.0.query_row(
            "SELECT asset,start_ms,preview FROM moments WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut stmt=self.0.prepare("SELECT m.id,a.id,a.kind,start_ms,end_ms,labels,transcript FROM moments m JOIN captures a ON m.asset=a.id
            WHERE asset=?1 AND start_ms BETWEEN coalesce((SELECT max(start_ms) FROM moments WHERE asset=?1 AND start_ms<?2),?2)
            AND coalesce((SELECT min(start_ms) FROM moments WHERE asset=?1 AND start_ms>?2),?2) ORDER BY start_ms")?;
        let hits = stmt
            .query_map(params![asset, start], read_hit)?
            .collect::<rusqlite::Result<_>>()?;
        Ok((hits, jpeg))
    }

    pub fn similar(&self, id: i64, limit: usize, offset: usize) -> Result<Vec<Hit>> {
        self.similar_media(id, limit, offset, None, None)
    }

    pub fn similar_media(
        &self,
        id: i64,
        limit: usize,
        offset: usize,
        collection: Option<&str>,
        kind: Option<&str>,
    ) -> Result<Vec<Hit>> {
        let (model, blob): (String, Vec<u8>) = self.0.query_row(
            "SELECT model,embedding FROM moments WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.rank(
            &Query {
                text: "",
                collection,
                embedding: Some((&model, &floats(&blob))),
                ranking: Ranking::Exact,
                limit,
                offset,
            },
            Some(id),
            kind,
            None,
        )
    }

    pub fn moments(&self, query: &Query<'_>) -> Result<Vec<Hit>> {
        self.rank(query, None, None, None)
    }

    pub fn studio_search(&self, query: &Query<'_>, kind: Option<&str>) -> Result<Vec<Hit>> {
        self.rank(query, None, kind, None)
    }

    pub fn studio_search_within(
        &self,
        query: &Query<'_>,
        kind: Option<&str>,
        assets: &HashSet<i64>,
    ) -> Result<Vec<Hit>> {
        self.rank(query, None, kind, Some(assets))
    }

    fn rank(
        &self,
        q: &Query<'_>,
        exclude: Option<i64>,
        kind: Option<&str>,
        assets: Option<&HashSet<i64>>,
    ) -> Result<Vec<Hit>> {
        ensure!(
            (1..=50).contains(&q.limit) && q.offset <= 10000 && q.text.len() <= 512,
            "invalid query or page"
        );
        let terms: Vec<_> = q.text.split_whitespace().map(str::to_lowercase).collect();
        let vector = q.embedding.map(|(_, v)| normalized(v)).transpose()?;
        ensure!(
            !terms.is_empty() || vector.is_some(),
            "missing search terms"
        );
        let mut stmt=self.0.prepare("SELECT m.id,a.id,a.kind,m.start_ms,m.end_ms,m.labels,m.transcript,a.tags,m.model,m.embedding,a.digest,coalesce(s.label,'')
            FROM moments m JOIN indexed_media a ON m.id=a.moment_id LEFT JOIN scenes s ON s.moment=m.id WHERE (?1 IS NULL OR a.collection=?1) AND (?2 IS NULL OR a.kind=?2 OR (?2='export' AND a.digest IS NOT NULL)) ORDER BY m.id")?;
        let mut rows = stmt.query([q.collection, kind])?;
        let mut ranked = Vec::new();
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            if let Some(ids) = assets
                && !ids.contains(&row.get::<_, i64>(1)?)
            {
                continue;
            }
            let mut h = read_hit(row)?;
            if Some(h.moment_id) == exclude {
                continue;
            }
            let model = row.get_ref(8)?.as_str()?;
            let blob = row.get_ref(9)?.as_blob()?;
            for (field, signal) in [
                (h.transcript.as_str(), "transcript"),
                (h.labels.as_str(), "labels"),
                (row.get_ref(7)?.as_str()?, "tags"),
            ] {
                if lexical(field, &terms) {
                    h.signals.push(signal);
                    h.score += 1.;
                }
            }
            if let Some(vec) = &vector
                && q.embedding.is_some_and(|(m, _)| m == model)
                && blob.len() == 4 * vec.len()
            {
                let candidate = floats(blob);
                let (score, signal) = match q.ranking {
                    Ranking::Exact => (
                        candidate.iter().zip(vec).map(|(x, y)| x * y).sum::<f32>(),
                        "cosine",
                    ),
                    Ranking::Approximate => {
                        let equal = candidate
                            .iter()
                            .zip(vec)
                            .filter(|(x, y)| x.is_sign_positive() == y.is_sign_positive())
                            .count();
                        (2. * equal as f32 / vec.len() as f32 - 1., "sign_agreement")
                    }
                };
                h.score += score;
                h.signals.push(signal);
            }
            if lexical(row.get_ref(11)?.as_str()?, &terms) {
                h.signals.push("scene");
                h.score += 0.08;
            }
            if h.signals.is_empty() {
                continue;
            }
            if !matches!(row.get_ref(10)?, rusqlite::types::ValueRef::Null) && exclude.is_none() {
                h.score += 0.005;
                h.signals.push("lightroom");
            }
            // Suppress repeated frames within one match set without collapsing different speech.
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hash = DefaultHasher::new();
            (blob, model, &h.transcript, &h.labels, &h.signals).hash(&mut hash);
            if seen.insert(hash.finish()) {
                ranked.push(h);
            }
        }
        ranked.sort_by(|x, y| {
            y.score
                .total_cmp(&x.score)
                .then(x.moment_id.cmp(&y.moment_id))
        });
        Ok(ranked.into_iter().skip(q.offset).take(q.limit).collect())
    }
}

fn read_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<Hit> {
    Ok(Hit {
        moment_id: row.get(0)?,
        asset_id: row.get(1)?,
        kind: row.get(2)?,
        start_ms: row.get(3)?,
        end_ms: row.get(4)?,
        labels: row.get(5)?,
        transcript: row.get(6)?,
        score: 0.,
        signals: vec![],
    })
}
