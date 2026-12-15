//! Trip-local, derived event index. Edits are anchored to capture IDs.
pub mod labels;
use crate::{Catalog, Cue, Metadata, is_jpeg, metadata::timestamp_ms};
use anyhow::{Context, Result, ensure};
use labels::{LabelKind, Labels};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Debug, Serialize)]
pub struct EventIndex {
    pub trip: i64,
    pub offset: i32,
    pub revision: String,
    pub events: Vec<TripEvent>,
}

#[derive(Debug, Serialize)]
pub struct TripEvent {
    pub id: i64,
    pub day: Option<i64>,
    pub name: Option<String>,
    pub activity: Option<String>,
    pub place: Option<i64>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub gaps: Vec<&'static str>,
    pub sources: Vec<EventSource>,
}

#[derive(Debug, Serialize)]
pub struct EventSource {
    pub asset: i64,
    pub collection: String,
    pub camera: String,
    pub correction: i32,
    pub utc_ms: Option<i64>,
    pub duration_ms: i64,
    pub jpeg: bool,
    pub place: Option<i64>,
    pub scene: Option<String>,
    pub labels: Labels,
    pub quote: Option<Cue>,
    pub broll: Option<Span>,
    pub simultaneous: Vec<i64>,
    #[serde(skip)]
    pub moment: i64,
    #[serde(skip)]
    pub bytes: i64,
    #[serde(skip)]
    pub jpeg_digest: Option<String>,
    #[serde(skip)]
    pub audio: bool,
    #[serde(skip)]
    pub gps: Option<[f64; 2]>,
    #[serde(skip)]
    boundary: Option<bool>,
    #[serde(skip)]
    name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Span {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EventEdit {
    Label {
        kind: LabelKind,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        value: Option<String>,
    },
    Clock {
        seconds: i32,
    },
    Rename {
        name: String,
    },
    Split,
    Merge,
}

impl Catalog {
    pub fn trip_events(&self, trip: i64) -> Result<EventIndex> {
        if self.0.is_autocommit() {
            let tx = self.0.unchecked_transaction()?;
            return index(&tx, trip);
        }
        index(&self.0, trip)
    }

    pub fn edit_event(
        &mut self,
        trip: i64,
        revision: &str,
        asset: i64,
        edit: EventEdit,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        let current = index(&tx, trip)?;
        ensure!(revision == current.revision, "timeline changed");
        let (position, event) = current
            .events
            .iter()
            .enumerate()
            .find(|(_, e)| e.sources.iter().any(|s| s.asset == asset))
            .context("unknown trip asset")?;
        match edit {
            EventEdit::Label { kind, value } => {
                labels::review(&tx, trip, asset, kind, value.as_deref())?;
            }
            EventEdit::Clock { seconds } => {
                ensure!(
                    (-86400..=86400).contains(&seconds),
                    "invalid clock correction"
                );
                let source = event.sources.iter().find(|s| s.asset == asset).unwrap();
                tx.execute(
                    "INSERT INTO event_clocks(trip,collection,camera,seconds) VALUES(?,?,?,?)
                    ON CONFLICT(trip,collection,camera) DO UPDATE SET seconds=excluded.seconds",
                    params![trip, source.collection, source.camera, seconds],
                )?;
            }
            EventEdit::Rename { name } => {
                let name = name.trim();
                ensure!(
                    asset == event.id
                        && name.chars().count() <= 80
                        && !name.chars().any(char::is_control),
                    "invalid event name"
                );
                tx.execute(
                    "INSERT INTO event_edits(trip,asset,name) VALUES(?,?,nullif(?,''))
                    ON CONFLICT(trip,asset) DO UPDATE SET name=excluded.name",
                    params![trip, asset, name],
                )?;
            }
            EventEdit::Split | EventEdit::Merge => {
                let split = matches!(edit, EventEdit::Split);
                if split {
                    ensure!(asset != event.id, "already split");
                } else {
                    ensure!(
                        asset == event.id
                            && position > 0
                            && current.events[position - 1].day == event.day,
                        "no preceding event on this day"
                    );
                }
                tx.execute(
                    "INSERT INTO event_edits(trip,asset,boundary) VALUES(?,?,?)
                    ON CONFLICT(trip,asset) DO UPDATE SET boundary=excluded.boundary",
                    params![trip, asset, split],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn index(db: &Connection, trip: i64) -> Result<EventIndex> {
    let (offset, version): (i32, i64) = db.query_row(
        "SELECT offset_minutes,version FROM trips WHERE id=?",
        [trip],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut clocks =
        db.prepare("SELECT collection,camera,seconds FROM event_clocks WHERE trip=?")?;
    let corrections = clocks
        .query_map([trip], |r| {
            Ok((
                (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                r.get::<_, i32>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let mut media = db.prepare(
        "SELECT i.id,i.kind,i.path,i.collection,
        coalesce(i.metadata,(SELECT metadata FROM links WHERE owner=i.id AND role='proxy' LIMIT 1)),
        e.name,e.boundary,(SELECT max(end_ms) FROM moments WHERE asset=i.id),
        (SELECT label FROM moments m JOIN scenes s ON m.id=s.moment WHERE m.asset=i.id
         ORDER BY quality DESC,m.start_ms LIMIT 1), json_extract(p.cues,'$[0]'),
         i.moment_id,i.bytes,i.digest
        FROM trip_sources t JOIN indexed_media i ON i.collection=t.collection
        LEFT JOIN event_edits e ON e.asset=i.id AND e.trip=t.trip
        LEFT JOIN speech p ON p.asset=i.id
        WHERE t.trip=? AND i.start_ms=0",
    )?;
    let mut span = db.prepare(
        "SELECT start_ms,end_ms,transcript FROM moments
        WHERE asset=? AND (trim(transcript)='')=? ORDER BY start_ms LIMIT 1",
    )?;
    let mut labels = labels::read(db, trip)?;
    let mut rows = media.query([trip])?;
    let mut sources = Vec::new();
    while let Some(row) = rows.next()? {
        let jpeg = row.get::<_, String>(1)? != "video";
        if jpeg && !is_jpeg(&row.get::<_, String>(2)?) {
            continue;
        }
        let asset: i64 = row.get(0)?;
        let metadata: Metadata = row
            .get::<_, Option<String>>(4)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default();
        let collection: String = row.get(3)?;
        let camera = metadata.camera.unwrap_or_default();
        let correction = *corrections
            .get(&(collection.clone(), camera.clone()))
            .unwrap_or(&0);
        let utc_ms = metadata
            .captured
            .as_deref()
            .and_then(|s| timestamp_ms(s, offset))
            .map(|ms| ms + i64::from(correction) * 1000);
        let mut quote: Option<Cue> = row
            .get::<_, Option<String>>(9)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?;
        let mut broll = None;
        if !jpeg {
            if quote.is_none() {
                quote = span
                    .query_row(params![asset, false], |r| {
                        Ok(Cue {
                            start_ms: r.get(0)?,
                            end_ms: r.get(1)?,
                            text: r.get(2)?,
                        })
                    })
                    .optional()?;
            }
            broll = span
                .query_row(params![asset, true], |r| {
                    Ok(Span {
                        start_ms: r.get(0)?,
                        end_ms: r.get(1)?,
                    })
                })
                .optional()?;
        }
        if let Some(q) = &mut quote {
            q.text = q.text.chars().take(180).collect();
        }
        sources.push(EventSource {
            asset,
            moment: row.get(10)?,
            bytes: row.get(11)?,
            jpeg_digest: row.get(12)?,
            audio: !metadata.audio.is_empty(),
            labels: labels.remove(&asset).unwrap_or_default(),
            collection,
            camera,
            correction,
            utc_ms,
            jpeg,
            place: None,
            name: row.get(5)?,
            boundary: row.get(6)?,
            duration_ms: row.get(7)?,
            scene: row
                .get::<_, Option<String>>(8)?
                .map(|s| s.chars().take(80).collect()),
            gps: metadata
                .gps
                .filter(|[lat, lon]| lat.abs() <= 90. && lon.abs() <= 180.),
            quote,
            broll,
            simultaneous: Vec::new(),
        });
    }
    sources.sort_by_key(|s| (s.utc_ms.unwrap_or(i64::MAX), s.asset));
    align(&mut sources);
    let mut events = group(sources, offset);
    labels::hide_wildlife_locations(&mut events);
    let revision = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(trip, version, &events))?)
    );
    Ok(EventIndex {
        trip,
        offset,
        revision,
        events,
    })
}

// Keep one active angle per camera, even in a burst of simultaneous stills.
fn align(sources: &mut [EventSource]) {
    let mut active = BTreeMap::new();
    for i in 0..sources.len() {
        let (earlier, rest) = sources.split_at_mut(i);
        let s = &mut rest[0];
        let Some(now) = s.utc_ms else { break };
        let key = (s.collection.clone(), s.camera.clone());
        active.retain(|_, (end, _)| *end > now);
        for (camera, &(_, j)) in &active {
            if *camera == key {
                continue;
            }
            let other: &mut EventSource = &mut earlier[j];
            if other.simultaneous.len() < 8 {
                other.simultaneous.push(s.asset);
            }
            s.simultaneous.push(other.asset);
            if s.simultaneous.len() == 8 {
                break;
            }
        }
        let end = now.saturating_add(s.duration_ms);
        if active.get(&key).is_none_or(|(until, _)| *until < end) {
            active.insert(key, (end, i));
        }
    }
}

fn nearby([lat, lon]: [f64; 2], [y, x]: [f64; 2]) -> bool {
    let a = ((lat - y).to_radians() / 2.).sin().powi(2)
        + lat.to_radians().cos()
            * y.to_radians().cos()
            * ((lon - x).to_radians() / 2.).sin().powi(2);
    a <= (0.5_f64 / 6371.).sin().powi(2)
}

fn group(sources: Vec<EventSource>, offset: i32) -> Vec<TripEvent> {
    let mut events: Vec<TripEvent> = Vec::new();
    let mut places = Vec::new();
    // Infer boundaries independently so one manual cut cannot move another.
    let mut automatic_place = None;
    let mut automatic_activity = None;
    let mut automatic_end = None;
    for mut s in sources {
        let day = s
            .utc_ms
            .map(|t| (t + i64::from(offset) * 60000).div_euclid(86400000));
        let end = s.utc_ms.map(|t| t.saturating_add(s.duration_ms));
        let place = s.gps.map(|gps| {
            if let Some(&(id, _)) = places.iter().find(|(_, p)| nearby(*p, gps)) {
                return id;
            }
            places.push((s.asset, gps));
            s.asset
        });
        let activity = s
            .scene
            .clone()
            .or_else(|| s.quote.as_ref().map(|q| q.text.chars().take(48).collect()));
        s.place = place;
        let new_day = events.last().is_none_or(|e| day != e.day);
        let automatic = new_day
            || s.utc_ms.zip(automatic_end).is_none_or(|(now, until)| {
                let gap = now.saturating_sub(until);
                gap >= 45 * 60000
                    || (gap >= 0 && place.zip(automatic_place).is_some_and(|(a, b)| a != b))
                    || (gap >= 5 * 60000
                        && activity
                            .as_ref()
                            .zip(automatic_activity.as_ref())
                            .is_some_and(|(a, b)| a != b))
            });
        if automatic {
            automatic_place = place;
            automatic_activity = activity.clone();
            automatic_end = end;
        } else {
            automatic_place = automatic_place.or(place);
            automatic_activity = automatic_activity.or_else(|| activity.clone());
            automatic_end = automatic_end.max(end);
        }
        if new_day || s.boundary.unwrap_or(automatic) {
            events.push(TripEvent {
                id: s.asset,
                day,
                name: s.name.clone(),
                activity: None,
                place: None,
                start_ms: s.utc_ms,
                end_ms: end,
                gaps: vec!["quote", "broll", "jpeg"],
                sources: Vec::new(),
            });
        }
        let event = events.last_mut().unwrap();
        event.end_ms = event.end_ms.max(end);
        event.activity = event.activity.take().or(activity);
        event.place = event.place.or(place);
        event.gaps.retain(|gap| match *gap {
            "quote" => s.quote.is_none(),
            "broll" => s.broll.is_none(),
            _ => !s.jpeg,
        });
        event.sources.push(s);
    }
    events
}
