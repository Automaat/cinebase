use super::Web;
use anyhow::{Context, Result, ensure};
use axum::{Json, http::StatusCode};
use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

mod render;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Import {
    xml: String,
    correction_s: i32,
    trim_start_s: u32,
    trim_end_s: u32,
    #[serde(default)]
    hide_s: Vec<[u32; 2]>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Route {
    correction_s: i32,
    segments: Vec<Vec<Point>>,
    pub(super) animation: Option<Animation>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    utc_ms: i64,
    x: i32,
    y: i32,
    elevation: Option<i32>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Animation {
    pub(super) at_frame: u32,
    pub(super) frames: u32,
}

pub(super) async fn preview(Json(input): Json<Import>) -> Web<Json<Route>> {
    tokio::task::spawn_blocking(move || {
        input
            .parse()
            .map(Json)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

const MAX_POINTS: usize = 512;
const GAP_MS: i64 = 300_000;

fn child<'a>(node: Node<'a, '_>, tag: &str) -> Result<Option<Node<'a, 'a>>> {
    let mut matches = node.children().filter(|n| n.has_tag_name(tag));
    let first = matches.next();
    ensure!(matches.next().is_none(), "duplicate field");
    Ok(first)
}

fn field<'a>(node: Node<'a, '_>, tag: &str) -> Result<&'a str> {
    child(node, tag)?
        .and_then(|n| n.text())
        .map(str::trim)
        .context("missing field")
}

struct Fix {
    ms: i64,
    location: Option<(f64, f64)>,
    elevation: Option<i32>,
    start: bool,
}

impl Fix {
    fn read(n: Node<'_, '_>, watch: bool, start: bool) -> Result<Self> {
        let stamp = field(n, if watch { "Time" } else { "time" })?;
        let ms = i64::try_from(
            OffsetDateTime::parse(stamp, &Rfc3339)?.unix_timestamp_nanos() / 1_000_000,
        )?;
        let location = if watch {
            match child(n, "Position")? {
                Some(pos) => Some((
                    field(pos, "LatitudeDegrees")?,
                    field(pos, "LongitudeDegrees")?,
                )),
                None => None,
            }
        } else {
            Some((
                n.attribute("lat").context("latitude")?,
                n.attribute("lon").context("longitude")?,
            ))
        };
        let location = if let Some((lat, lon)) = location {
            let (lat, lon) = (lat.parse::<f64>()?, lon.parse::<f64>()?);
            ensure!(
                (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon),
                "invalid location"
            );
            Some((lat, lon))
        } else {
            None
        };
        let elevation = if let Some(e) = child(n, if watch { "AltitudeMeters" } else { "ele" })? {
            let height = e
                .text()
                .context("missing elevation")?
                .trim()
                .parse::<f64>()?;
            ensure!((-12000.0..=20000.0).contains(&height), "invalid elevation");
            Some((height / 5.).round() as i32 * 5)
        } else {
            None
        };
        Ok(Self {
            ms,
            location,
            elevation,
            start,
        })
    }
}

// A stationary pause can outlast the time trim. Mask return visits as well.
fn near_endpoint((lat, lon): (f64, f64), (y, x): (f64, f64)) -> bool {
    let dy = ((lat - y).to_radians() / 2.).sin();
    let dx = ((lon - x).to_radians() / 2.).sin();
    let haversine = dy * dy + y.to_radians().cos() * lat.to_radians().cos() * dx * dx;
    haversine <= (100.0_f64 / (2. * 6_371_000.)).sin().powi(2)
}

impl Import {
    fn parse(&self) -> Result<Route> {
        ensure!(
            self.xml.len() <= 12 * 1024 * 1024
                && self.hide_s.len() <= 32
                && self.hide_s.iter().all(|[a, b]| a < b)
                && self.correction_s.unsigned_abs() <= 86400,
            "invalid options"
        );
        let doc = Document::parse_with_options(
            &self.xml,
            ParsingOptions {
                nodes_limit: 1_500_000,
                allow_dtd: false,
                ..Default::default()
            },
        )?;
        let root = doc.root_element();
        let watch = root.has_tag_name("TrainingCenterDatabase");
        ensure!(watch || root.has_tag_name("gpx"), "unsupported track");
        let (track, sample) = if watch {
            ("Track", "Trackpoint")
        } else {
            ("trkseg", "trkpt")
        };
        let mut fixes = Vec::new();
        let mut previous_lap = None;
        for seg in root.descendants().filter(|n| n.has_tag_name(track)) {
            let Some(parent) = seg.parent_element() else {
                continue;
            };
            if !(if watch {
                parent.has_tag_name("Lap") || parent.has_tag_name("Course")
            } else {
                parent.has_tag_name("trk")
            }) {
                continue;
            }
            // Watch auto-laps split one continuous activity into separate Track elements.
            let lap = parent.has_tag_name("Lap").then_some(parent);
            let joins_lap = lap
                .zip(previous_lap)
                .is_some_and(|(current, prior): (Node, Node)| {
                    current != prior
                        && current.parent_element() == prior.parent_element()
                        && current
                            .parent_element()
                            .is_some_and(|n| n.has_tag_name("Activity"))
                });
            previous_lap = lap;
            for (i, n) in seg
                .children()
                .filter(|n| n.has_tag_name(sample))
                .enumerate()
            {
                ensure!(fixes.len() < 100_000, "too many fixes");
                let fix = Fix::read(n, watch, i == 0 && !joins_lap)?;
                ensure!(
                    fixes.last().is_none_or(|p: &Fix| p.ms < fix.ms),
                    "unordered samples"
                );
                fixes.push(fix);
            }
        }
        let first = fixes.first().context("empty track")?.ms;
        let positioned = || fixes.iter().filter_map(|f| Some((f.ms, f.location?)));
        let (start_ms, start) = positioned().next().context("missing positions")?;
        let (end_ms, end) = positioned().next_back().unwrap();
        let seconds = |s: u32| i64::from(s) * 1000;
        let hidden = self
            .hide_s
            .iter()
            .map(|[a, b]| (first + seconds(*a), first + seconds(*b)))
            .collect::<Vec<_>>();
        let mut segments = Vec::new();
        let mut points = Vec::new();
        let mut origin = None;
        let mut prev = first;
        for fix in fixes {
            let visible = fix.ms >= start_ms + seconds(self.trim_start_s)
                && fix.ms <= end_ms - seconds(self.trim_end_s)
                && fix.location.is_some_and(|p| {
                    (self.trim_start_s == 0 || !near_endpoint(p, start))
                        && (self.trim_end_s == 0 || !near_endpoint(p, end))
                })
                && !hidden.iter().any(|&(a, b)| (a..=b).contains(&fix.ms));
            // A hidden interval between two samples must break the line too.
            if fix.start
                || fix.ms - prev > GAP_MS
                || !visible
                || hidden.iter().any(|&(a, b)| prev < a && b < fix.ms)
            {
                if points.len() >= 2 {
                    segments.push(std::mem::take(&mut points));
                }
                points.clear();
            }
            prev = fix.ms;
            let Some((lat, lon)) = fix.location.filter(|_| visible) else {
                continue;
            };
            let (y, x) = *origin.get_or_insert((lat, lon));
            let dx = (lon - x + 180.).rem_euclid(360.) - 180.;
            // Relative 100 m cells. No absolute origin or track metadata leaves this function.
            points.push(Point {
                utc_ms: fix.ms + i64::from(self.correction_s) * 1000,
                x: (dx * y.to_radians().cos() * 1112.).round() as i32,
                y: ((lat - y) * 1112.).round() as i32,
                elevation: fix.elevation,
            });
        }
        if points.len() >= 2 {
            segments.push(points);
        }
        ensure!(
            !segments.is_empty() && segments.len() * 2 <= MAX_POINTS,
            "no drawable track or too many gaps"
        );
        simplify(&mut segments);
        let route = Route {
            correction_s: self.correction_s,
            segments,
            animation: None,
        };
        route.validate()?;
        Ok(route)
    }
}

impl Route {
    pub(super) fn from_bundle(bytes: &[u8]) -> Result<Self> {
        let route: Self = serde_json::from_slice(bytes)?;
        route.validate()?;
        ensure!(
            route.animation.is_some()
                && route.correction_s == 0
                && route.segments[0][0].utc_ms == 0,
            "invalid route layer"
        );
        Ok(route)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.correction_s.unsigned_abs() <= 86400
                && !self.segments.is_empty()
                && self.segments.iter().all(|s| s.len() >= 2)
                && self.segments.iter().map(Vec::len).sum::<usize>() <= MAX_POINTS,
            "invalid route"
        );
        let mut prev = None;
        for p in self.segments.iter().flatten() {
            ensure!(
                (-62_135_596_800_000..=253_402_300_799_999).contains(&p.utc_ms)
                    && prev.is_none_or(|t| t < p.utc_ms)
                    && p.x.unsigned_abs() <= 201000
                    && p.y.unsigned_abs() <= 201000
                    && p.elevation
                        .is_none_or(|z| (-12000..=20000).contains(&z) && z % 5 == 0),
                "bad point"
            );
            prev = Some(p.utc_ms);
        }
        if let Some(a) = &self.animation {
            ensure!(
                (30..=900).contains(&a.frames) && a.at_frame <= 18000 - a.frames,
                "invalid animation"
            );
        }
        Ok(())
    }
}

// Split the worst time-interpolated span first, keeping both sides of every gap.
fn simplify(segments: &mut [Vec<Point>]) {
    let mut keep = std::collections::BTreeSet::new();
    let mut heap = std::collections::BinaryHeap::new();
    let consider = |s: usize, lo: usize, hi: usize, heap: &mut std::collections::BinaryHeap<_>| {
        let line = &segments[s];
        let (a, b) = (&line[lo], &line[hi]);
        let mut worst = (0, 0);
        for (i, p) in line.iter().enumerate().take(hi).skip(lo + 1) {
            let t = (p.utc_ms - a.utc_ms) as f64 / (b.utc_ms - a.utc_ms) as f64;
            let delta = |l: i32, r: i32, v: i32| (f64::from(v - l) - t * f64::from(r - l)).abs();
            let z = match (a.elevation, b.elevation, p.elevation) {
                (Some(l), Some(r), Some(v)) => delta(l, r, v) / 5.,
                (None, None, None) => 0.,
                _ => 1.,
            };
            // Two rounded grid positions can differ by up to one cell on each axis.
            let error = (delta(a.x, b.x, p.x).hypot(delta(a.y, b.y, p.y)) / 2.).max(z);
            worst = worst.max(((error * 100.).round() as u64, i));
        }
        if worst.0 >= 75 {
            heap.push((worst.0, s, lo, worst.1, hi));
        }
    };
    for (s, line) in segments.iter().enumerate() {
        let end = line.len() - 1;
        keep.extend([(s, 0), (s, end)]);
        consider(s, 0, end, &mut heap);
    }
    while keep.len() < MAX_POINTS {
        let Some((_, s, lo, i, hi)) = heap.pop() else {
            break;
        };
        keep.insert((s, i));
        consider(s, lo, i, &mut heap);
        consider(s, i, hi, &mut heap);
    }
    for (s, line) in segments.iter_mut().enumerate() {
        let mut i = 0;
        line.retain(|_| {
            let retain = keep.contains(&(s, i));
            i += 1;
            retain
        });
    }
}
