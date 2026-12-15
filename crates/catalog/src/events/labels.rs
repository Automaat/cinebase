use super::TripEvent;
use crate::{
    Catalog, Trip, is_jpeg,
    moments::{floats, normalized},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LabelKind {
    Species,
    Place,
}

impl LabelKind {
    fn key(self) -> &'static str {
        match self {
            Self::Species => "species",
            Self::Place => "place",
        }
    }

    // The empty label competes with named classes but can never be suggested.
    fn prompts(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Species => &[
                ("", "a landscape or people without wildlife"),
                ("", "an animal of another species"),
                ("maskonur", "an Atlantic puffin with a colorful beak"),
                ("bielik", "a white-tailed eagle"),
                ("renifer", "a reindeer"),
                ("lis polarny", "an arctic fox"),
                ("niedźwiedź polarny", "a polar bear"),
                ("mors", "a walrus with tusks"),
                ("orka", "an orca whale"),
                ("humbak", "a humpback whale"),
            ],
            Self::Place => &[
                ("", "indoors or a close up of a person or object"),
                ("", "a landscape of another kind"),
                ("las", "a forest full of trees"),
                ("góry", "a mountain landscape"),
                ("lodowiec", "a glacier with blue ice"),
                ("plaża", "a beach on the coast"),
                ("morze", "the open sea"),
                ("port", "a harbor with moored boats"),
                ("miasto", "an urban street with buildings"),
            ],
        }
    }

    pub fn choices(self) -> impl Iterator<Item = &'static str> {
        self.prompts().iter().map(|p| p.0).filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Serialize)]
pub struct Label {
    pub value: Option<String>,
    // Only machine suggestions carry a score. A reviewed null value means unknown.
    pub confidence: Option<f32>,
}

#[derive(Default, Debug, Serialize)]
pub struct Labels {
    pub species: Option<Label>,
    pub place: Option<Label>,
    #[serde(skip)]
    wildlife: bool,
    #[serde(skip)]
    companion: bool,
}

impl Labels {
    pub fn approved(&self) -> impl Iterator<Item = &str> {
        [&self.species, &self.place]
            .into_iter()
            .flatten()
            .filter(|l| l.confidence.is_none())
            .filter_map(|l| l.value.as_deref())
    }
}

pub(super) fn read(db: &Connection, trip: i64) -> Result<BTreeMap<i64, Labels>> {
    let mut result = BTreeMap::<i64, Labels>::new();
    if !db.table_exists(None, "event_labels")? {
        return Ok(result);
    }
    // A transfer preserves site protection while decisions stay in their original trip.
    let mut stmt = db.prepare(
        "SELECT l.asset,l.kind,l.value,l.confidence,l.trip FROM event_labels l
         JOIN assets a ON a.id=l.asset JOIN trip_sources t ON t.collection=a.collection
         WHERE t.trip=?1 AND (l.trip=?1 OR (l.kind='species' AND l.value IS NOT NULL))",
    )?;
    let mut rows = stmt.query([trip])?;
    while let Some(row) = rows.next()? {
        let labels = result.entry(row.get(0)?).or_default();
        let kind = row.get_ref(1)?.as_str()?;
        let value: Option<String> = row.get(2)?;
        labels.wildlife |= kind == "species" && value.is_some();
        if row.get::<_, i64>(4)? != trip {
            continue;
        }
        let slot = match kind {
            "species" => &mut labels.species,
            "place" => &mut labels.place,
            _ => continue,
        };
        *slot = Some(Label {
            value,
            confidence: row.get(3)?,
        });
    }
    if db.table_exists(None, "event_companions")? {
        let mut protected = db.prepare(
            "SELECT DISTINCT c.companion FROM event_companions c
             JOIN assets a ON a.id=c.companion JOIN trip_sources t ON t.collection=a.collection
             JOIN event_labels l ON l.asset=c.sighting
             WHERE t.trip=? AND l.kind='species' AND l.value IS NOT NULL",
        )?;
        for id in protected.query_map([trip], |row| row.get::<_, i64>(0))? {
            result.entry(id?).or_default().companion = true;
        }
    }
    Ok(result)
}

// Record only asset links while the old trip still supplies the clock offsets.
// The original species decision remains the authority for hiding the companion.
pub(crate) fn protect_detached_companions(db: &Connection, trip: &Trip) -> Result<()> {
    let mut existing = db.prepare("SELECT collection FROM trip_sources WHERE trip=?")?;
    let mut removed = false;
    for collection in existing.query_map([trip.id], |r| r.get::<_, String>(0))? {
        if !trip.collections.contains(&collection?) {
            removed = true;
            break;
        }
    }
    if !removed
        || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM event_labels l
             JOIN assets a ON a.id=l.asset JOIN trip_sources t ON t.collection=a.collection
             WHERE t.trip=? AND l.kind='species' AND l.value IS NOT NULL)",
            [trip.id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    let index = super::index(db, trip.id)?;
    let sources: Vec<_> = index
        .events
        .iter()
        .flat_map(|e| &e.sources)
        .filter_map(|s| Some((s.utc_ms?, s)))
        .collect();
    let mut link =
        db.prepare("INSERT OR IGNORE INTO event_companions(sighting,companion) VALUES(?,?)")?;
    for (i, &(start, a)) in sources.iter().enumerate() {
        for &(next, b) in &sources[i + 1..] {
            if next >= start.saturating_add(a.duration_ms) {
                break;
            }
            if (!a.labels.wildlife && !b.labels.wildlife)
                || a.collection == b.collection
                || (trip.collections.contains(&a.collection)
                    && trip.collections.contains(&b.collection))
            {
                continue;
            }
            if a.labels.wildlife {
                link.execute([a.asset, b.asset])?;
            }
            if b.labels.wildlife {
                link.execute([b.asset, a.asset])?;
            }
        }
    }
    Ok(())
}

pub(super) fn review(
    db: &Connection,
    trip: i64,
    asset: i64,
    kind: LabelKind,
    value: Option<&str>,
) -> Result<()> {
    ensure!(
        value.is_none_or(|v| kind.choices().any(|choice| v == choice)),
        "invalid label"
    );
    db.execute(
        "INSERT INTO event_labels(trip,asset,kind,value) VALUES(?,?,?,?)
        ON CONFLICT(trip,asset,kind) DO UPDATE SET value=excluded.value,confidence=NULL",
        params![trip, asset, kind.key(), value],
    )?;
    Ok(())
}

pub(super) fn hide_wildlife_locations(events: &mut [TripEvent]) {
    // Walk chronological intervals across event boundaries. The displayed list of
    // simultaneous angles is capped, so it cannot define the privacy boundary.
    let sightings: Vec<_> = events
        .iter()
        .flat_map(|e| &e.sources)
        .filter(|s| s.labels.wildlife)
        .filter_map(|s| {
            let start = s.utc_ms?;
            Some((start, start.saturating_add(s.duration_ms)))
        })
        .collect();
    let mut sightings = sightings.into_iter().peekable();
    let mut private = BTreeSet::new();
    let mut fixes = Vec::new();
    for e in events.iter_mut() {
        let protected = e.sources.iter().any(|s| {
            if s.labels.wildlife || s.labels.companion {
                return true;
            }
            let Some(start) = s.utc_ms else { return false };
            while sightings.peek().is_some_and(|&(_, end)| end <= start) {
                sightings.next();
            }
            sightings
                .peek()
                .is_some_and(|&(other, _)| other < start.saturating_add(s.duration_ms))
        });
        if protected {
            for s in &mut e.sources {
                private.extend(s.place.take());
                fixes.extend(s.gps.take());
            }
        }
    }
    // Clusters are anchored at the first fix, so a nearby point can fall across an edge.
    for s in events.iter().flat_map(|e| &e.sources) {
        if let (Some(place), Some(gps)) = (s.place, s.gps)
            && !private.contains(&place)
            && fixes.iter().any(|&p| super::nearby(p, gps))
        {
            private.insert(place);
        }
    }
    for e in events {
        for s in &mut e.sources {
            if s.place.is_some_and(|id| private.contains(&id)) {
                s.place = None;
                s.gps = None;
            }
        }
        e.place = e.sources.iter().find_map(|s| s.place);
    }
}

struct Concept {
    kind: LabelKind,
    label: &'static str,
    vector: Vec<f32>,
}

fn suggestion<'a>(
    kind: LabelKind,
    concepts: &'a [Concept],
    scores: &[f32],
) -> Option<(&'a str, f32)> {
    let mut ranked = concepts
        .iter()
        .zip(scores)
        .filter(|(c, _)| c.kind == kind)
        .collect::<Vec<_>>();
    ranked.sort_by(|a, b| b.1.total_cmp(a.1));
    let (best, &score) = ranked[0];
    let margin = score - ranked[1].1;
    (!best.label.is_empty() && score >= 0.15 && margin >= 0.015)
        .then_some((best.label, margin.min(1.)))
}

impl Catalog {
    /// Compare local indexed frames to a fixed vocabulary, retaining human decisions.
    pub fn suggest_labels(
        &mut self,
        trip: i64,
        model: &str,
        mut encode: impl FnMut(&str) -> Result<Vec<f32>>,
    ) -> Result<usize> {
        let kinds = [LabelKind::Species, LabelKind::Place];
        let mut concepts = Vec::new();
        for kind in kinds {
            for &(label, prompt) in kind.prompts() {
                concepts.push(Concept {
                    kind,
                    label,
                    vector: normalized(&encode(prompt)?)?,
                });
            }
        }
        let tx = self.0.transaction()?;
        tx.query_row("SELECT id FROM trips WHERE id=?", [trip], |_| Ok(()))?;
        tx.execute(
            "DELETE FROM event_labels WHERE trip=?1 AND confidence IS NOT NULL
             AND asset IN (SELECT a.id FROM assets a JOIN trip_sources t
                           ON a.collection=t.collection WHERE t.trip=?1)",
            [trip],
        )?;
        let mut count = 0;
        {
            let mut stmt = tx.prepare(
                "SELECT i.id,i.kind,i.path
                FROM trip_sources t JOIN indexed_media i ON i.collection=t.collection
                WHERE t.trip=? AND i.start_ms=0",
            )?;
            let mut frames =
                tx.prepare("SELECT embedding FROM moments WHERE asset=? AND model=?")?;
            let mut rows = stmt.query([trip])?;
            while let Some(source) = rows.next()? {
                if source.get_ref(1)?.as_str()? != "video" && !is_jpeg(source.get_ref(2)?.as_str()?)
                {
                    continue;
                }
                let asset: i64 = source.get(0)?;
                let mut scores = vec![f32::NEG_INFINITY; concepts.len()];
                let mut images = frames.query(params![asset, model])?;
                while let Some(frame) = images.next()? {
                    let image = floats(frame.get_ref(0)?.as_blob()?);
                    for (concept, best) in concepts.iter().zip(&mut scores) {
                        ensure!(
                            image.len() == concept.vector.len(),
                            "model dimension mismatch"
                        );
                        let cosine = image
                            .iter()
                            .zip(&concept.vector)
                            .map(|(a, b)| a * b)
                            .sum::<f32>();
                        *best = best.max(cosine);
                    }
                }
                for kind in kinds {
                    let Some((label, confidence)) = suggestion(kind, &concepts, &scores) else {
                        continue;
                    };
                    count += tx.execute(
                        "INSERT INTO event_labels(trip,asset,kind,value,confidence)
                        VALUES(?,?,?,?,?) ON CONFLICT(trip,asset,kind) DO NOTHING",
                        params![trip, asset, kind.key(), label, confidence],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(count)
    }
}
