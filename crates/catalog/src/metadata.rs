use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs::File, io::BufReader, path::Path, process::Command};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    pub camera: Option<String>,
    pub rating: Option<i32>,
    pub keywords: Vec<String>,
    pub gps: Option<[f64; 2]>,
    pub captured: Option<String>,
    pub orientation: Option<u32>,
    pub rotation: Option<i64>,
    pub timecode: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timecode_conflict: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unreadable_timecode: bool,
    pub fps: Option<String>,
    pub possible_vfr: Option<bool>,
    pub frames: Option<u64>,
    pub duration_ms: Option<u64>,
    pub audio: Vec<String>,
    pub gamma: Option<String>,
    pub gamut: Option<String>,
    pub profile_source: Option<String>,
    pub profile_confidence: Option<String>,
}

fn string(v: &Value) -> Option<String> {
    v.as_str().map(String::from)
}

fn timecode_tags(stream: &Value) -> impl Iterator<Item = &str> {
    stream["tags"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| key.eq_ignore_ascii_case("timecode"))
        .map(|(_, value)| value.as_str().unwrap_or_default())
}

fn video(data: &Value) -> Result<Metadata> {
    let streams = data["streams"].as_array().context("missing streams")?;
    let v = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .context("no video stream")?;
    let audio = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .map(|s| {
            format!(
                "{}/{}/{}",
                s["sample_rate"].as_str().unwrap_or("?"),
                s["channels"],
                s["channel_layout"].as_str().unwrap_or("?")
            )
        })
        .collect();
    let rotation = v["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|s| s["rotation"].as_i64()))
        .or_else(|| v["tags"]["rotate"].as_str()?.parse().ok());
    let fps = string(&v["avg_frame_rate"]).filter(|f| f != "0/0");
    let possible_vfr = fps
        .as_ref()
        .zip(v["r_frame_rate"].as_str())
        .map(|(avg, base)| avg != base);
    // An unreferenced tmcd track has no matching tag on the video stream.
    let mut clocks = [v, &data["format"]]
        .into_iter()
        .chain(streams.iter().filter(|s| s["codec_type"] == "data"))
        .flat_map(timecode_tags);
    let timecode = clocks.next();
    let timecode_conflict = clocks.any(|tc| Some(tc) != timecode);
    // ffprobe can exit successfully but omit the tag for an invalid drop-frame flag.
    let unreadable_timecode = streams.iter().any(|s| {
        s["codec_tag_string"] == "tmcd" && timecode_tags(s).all(|tc| tc.trim().is_empty())
    });
    Ok(Metadata {
        captured: string(&data["format"]["tags"]["creation_time"])
            .or_else(|| string(&v["tags"]["creation_time"])),
        rotation,
        timecode: timecode
            .filter(|_| !timecode_conflict && !unreadable_timecode)
            .map(String::from),
        timecode_conflict,
        unreadable_timecode,
        frames: v["nb_frames"].as_str().and_then(|s| s.parse().ok()),
        duration_ms: v["duration"]
            .as_str()
            .or_else(|| data["format"]["duration"].as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s > 0.)
            .map(|s| (s * 1000.).round() as u64),
        fps,
        possible_vfr,
        audio,
        ..Default::default()
    })
}

pub fn probe(path: &Path, kind: &str) -> Result<Metadata> {
    probe_format(path, kind, None)
}

pub fn probe_arrival(path: &Path, kind: &str) -> Result<Metadata> {
    probe_format(path, kind, Some("mov"))
}

fn probe_format(path: &Path, kind: &str, format: Option<&str>) -> Result<Metadata> {
    let mut m = Metadata::default();
    match kind {
        "video" => {
            let mut probe = Command::new("ffprobe");
            if let Some(format) = format {
                probe.args(["-f", format]);
            }
            let out = probe
                .args([
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-of",
                    "json",
                    "-show_streams",
                    "-show_format",
                    "-i",
                ])
                .arg(path)
                .output()?;
            ensure!(out.status.success(), "ffprobe rejected media");
            return video(&serde_json::from_slice(&out.stdout)?);
        }
        "photo" => {
            let mut reader = BufReader::new(File::open(path)?);
            if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
                let field = |tag| exif.get_field(tag, exif::In::PRIMARY);
                let text = |tag| {
                    field(tag).map(|f| f.display_value().to_string().trim_matches('"').to_owned())
                };
                let degrees = |tag, reference| -> Option<f64> {
                    let exif::Value::Rational(r) = &field(tag)?.value else {
                        return None;
                    };
                    let [d, m, s] = r.as_slice() else { return None };
                    let angle = d.to_f64() + m.to_f64() / 60. + s.to_f64() / 3600.;
                    let sign = match text(reference)?.as_str() {
                        "N" | "E" => 1.,
                        "W" | "S" => -1.,
                        _ => return None,
                    };
                    angle.is_finite().then_some(angle * sign)
                };
                m.gps = degrees(exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef)
                    .zip(degrees(exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef))
                    .map(|(lat, lon)| [lat, lon]);
                m.camera = text(exif::Tag::Model);
                m.captured = text(exif::Tag::DateTimeOriginal).map(|mut local| {
                    if let Some(sub) = text(exif::Tag::SubSecTimeOriginal)
                        && !sub.is_empty()
                        && sub.bytes().all(|v| v.is_ascii_digit())
                    {
                        local.push('.');
                        local.push_str(&sub[..sub.len().min(3)]);
                    }
                    if let Some(zone) = text(exif::Tag::OffsetTimeOriginal) {
                        let stamped = format!("{}{zone}", local.replace(' ', "T"));
                        if timestamp(&stamped, 0).is_some() {
                            return stamped;
                        }
                    }
                    local
                });
                m.orientation = field(exif::Tag::Orientation).and_then(|f| f.value.get_uint(0));
            }
        }
        _ => {
            ensure!(
                path.metadata()?.len() <= 4 * 1024 * 1024,
                "oversized sidecar"
            );
            let xml = std::fs::read_to_string(path)?;
            let doc = roxmltree::Document::parse(&xml)?;
            for node in doc.descendants().filter(|n| n.is_element()) {
                let value = node.attribute("value").map(String::from);
                match node.tag_name().name() {
                    "Device" => m.camera = node.attribute("modelName").map(String::from),
                    "CreationDate" => m.captured = value,
                    "Item" => match node.attribute("name") {
                        Some("CaptureGammaEquation") => {
                            m.gamma = value;
                            m.profile_source = Some("camera_xml".into());
                            m.profile_confidence = Some("declared".into());
                        }
                        Some("CaptureColorPrimaries") => m.gamut = value,
                        _ => (),
                    },
                    _ => (),
                }
            }
        }
    }
    Ok(m)
}

/// Naive photo EXIF needs a camera offset. Explicit offsets take precedence.
pub fn timestamp(raw: &str, offset_minutes: i32) -> Option<i64> {
    timestamp_ms(raw, offset_minutes).map(|ms| ms.div_euclid(1000))
}

pub fn timestamp_ms(raw: &str, offset_minutes: i32) -> Option<i64> {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let text = raw.replace(' ', "T");
    if let Ok(date) = OffsetDateTime::parse(&text, &Rfc3339) {
        return Some(date.unix_timestamp() * 1000 + i64::from(date.millisecond()));
    }
    let fractional = text.as_bytes().get(19) == Some(&b'.')
        && (21..=29).contains(&text.len())
        && text.as_bytes()[20..].iter().all(u8::is_ascii_digit);
    if (text.len() != 19 && !fractional) || !(-840..=840).contains(&offset_minutes) {
        return None;
    }
    OffsetDateTime::parse(&format!("{text}Z"), &Rfc3339)
        .ok()
        .map(|d| {
            (d.unix_timestamp() - i64::from(offset_minutes) * 60) * 1000
                + i64::from(d.millisecond())
        })
}

/// Only numeric exposure settings may appear in a public render.
pub fn exposure_label(jpeg: &[u8]) -> Option<String> {
    use exif::{In, Reader, Tag, Value};
    let data = Reader::new()
        .read_from_container(&mut std::io::Cursor::new(jpeg))
        .ok()?;
    let number = |tag| {
        let Value::Rational(r) = &data.get_field(tag, In::PRIMARY)?.value else {
            return None;
        };
        let v = r.first()?.to_f64();
        (v.is_finite() && (0.000001..=100_000.).contains(&v)).then_some(v)
    };
    let mut parts = Vec::new();
    if let Some(mm) = number(Tag::FocalLength) {
        parts.push(format!("{mm:.0} mm"));
    }
    if let Some(f) = number(Tag::FNumber) {
        parts.push(format!("f/{f:.1}"));
    }
    if let Some(t) = number(Tag::ExposureTime) {
        parts.push(shutter_label(t));
    }
    if let Some(iso) = data
        .get_field(Tag::PhotographicSensitivity, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .filter(|n| *n > 0)
    {
        parts.push(format!("ISO {iso}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn shutter_label(seconds: f64) -> String {
    let reciprocal = 1. / seconds;
    if seconds < 1. && (reciprocal - reciprocal.round()).abs() < 1e-8 {
        format!("1/{reciprocal:.0} s")
    } else {
        format!("{seconds} s")
    }
}

#[test]
fn shutter_labels_preserve_fractional_seconds() {
    assert_eq!(shutter_label(0.4), "0.4 s");
    assert_eq!(shutter_label(0.3), "0.3 s");
    assert_eq!(shutter_label(10. / 4000.), "1/400 s");
    assert_eq!(shutter_label(1.5), "1.5 s");
}

#[test]
fn camera_wall_time_and_explicit_offsets_agree() {
    let utc = timestamp("2025-06-02T00:12:34.000Z", 0).unwrap();
    assert_eq!(timestamp("2025-06-02 02:12:34", 120), Some(utc));
    assert_eq!(
        timestamp_ms("2025-06-02 02:12:34.457", 120),
        Some(utc * 1000 + 457)
    );
    assert_eq!(timestamp("2025-06-01T20:12:34-04:00", 120), Some(utc));
    assert_eq!(timestamp("2025-06-01 20:12:34", -240), Some(utc));
    assert_eq!(timestamp("no date", 120), None);
}

pub(crate) fn compare(a: &Metadata, b: &Metadata) -> &'static str {
    let parse = |s: &str| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
    };
    let dates = a
        .captured
        .as_deref()
        .and_then(parse)
        .zip(b.captured.as_deref().and_then(parse));
    if a.frames.zip(b.frames).is_some_and(|(x, y)| x != y)
        || a.duration_ms
            .zip(b.duration_ms)
            .is_some_and(|(x, y)| x.abs_diff(y) > 1)
        || a.fps
            .as_ref()
            .zip(b.fps.as_ref())
            .is_some_and(|(x, y)| x != y)
        || dates.is_some_and(|(x, y)| (x - y).abs() > time::Duration::SECOND)
        || a.audio != b.audio
    {
        return "mismatch";
    }
    if dates.is_none()
        || a.frames.zip(b.frames).is_none()
        || a.duration_ms.zip(b.duration_ms).is_none()
        || a.fps.as_ref().zip(b.fps.as_ref()).is_none()
        || a.possible_vfr == Some(true)
        || b.possible_vfr == Some(true)
    {
        "unverified"
    } else {
        "verified"
    }
}

#[test]
fn probe_preserves_rate_and_rotation() {
    let v=video(&serde_json::json!({"streams":[{"codec_type":"video","avg_frame_rate":"24000/1001",
        "r_frame_rate":"30000/1001","side_data_list":[{"rotation":-90}],"tags":{"timecode":"01:00:00:00"}}]})).unwrap();
    assert_eq!(v.possible_vfr, Some(true));
    assert_eq!(v.rotation, Some(-90));
    assert_eq!(v.timecode.as_deref(), Some("01:00:00:00"));
    assert!(v.gamma.is_none());
}

#[test]
fn camera_clocks_require_agreement() {
    let mut data = serde_json::json!({"streams":[
        {"codec_type":"video"},
        {"codec_type":"audio","tags":{"timecode":"00:00:00:00"}},
        {"codec_type":"data","tags":{"TIMECODE":"01:02:03;04"}}
    ]});
    assert_eq!(
        video(&data).unwrap().timecode.as_deref(),
        Some("01:02:03;04")
    );
    data["streams"][0]["tags"] = serde_json::json!({"timecode":"01:02:03;04"});
    assert!(!video(&data).unwrap().timecode_conflict);
    data["format"] = serde_json::json!({"tags":{"timecode":"01:02:03:04"}});
    let conflict = video(&data).unwrap();
    assert!(conflict.timecode_conflict);
    assert!(conflict.timecode.is_none());
}

#[test]
fn unreadable_clock_track_is_not_an_absent_clock() {
    let mut data = serde_json::json!({"streams":[
        {"codec_type":"video"},
        {"codec_type":"data","codec_tag_string":"gpmd"}
    ]});
    assert!(!video(&data).unwrap().unreadable_timecode);
    data["streams"][1]["codec_tag_string"] = "tmcd".into();
    assert!(video(&data).unwrap().unreadable_timecode);
    data["streams"][0]["tags"] = serde_json::json!({"timecode":"01:00:00:00"});
    let invalid = video(&data).unwrap();
    assert!(invalid.unreadable_timecode && invalid.timecode.is_none());
    data["streams"][1]["tags"] = serde_json::json!({"TIMECODE":"01:00:00:00"});
    assert!(!video(&data).unwrap().unreadable_timecode);
}
