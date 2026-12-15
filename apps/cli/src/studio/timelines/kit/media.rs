use super::Issue;
use crate::{edit::FPS, render::ffmpeg};
use serde_json::Value;
use std::{path::Path, process::Command};

fn seconds(stream: &Value, key: &str) -> Option<f64> {
    stream[key]
        .as_str()?
        .parse()
        .ok()
        .filter(|x: &f64| x.is_finite())
}

fn probe(file: &Path) -> Option<Value> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-f",
            "mov",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(file)
        .output()
        .ok()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn inspect(file: &Path, frames: u32, landscape: bool) -> Result<bool, Issue> {
    let data = probe(file).ok_or("damaged")?;
    let streams = data["streams"].as_array().ok_or("damaged")?;
    let find = |kind| streams.iter().find(|s| s["codec_type"] == kind);
    let video = find("video").ok_or("damaged")?;
    let (w, h) = if landscape { (1280, 720) } else { (720, 1280) };
    if video["codec_name"] != "h264"
        || video["width"] != w
        || video["height"] != h
        || video["sample_aspect_ratio"]
            .as_str()
            .is_some_and(|r| r != "1:1")
        || video["side_data_list"]
            .as_array()
            .is_some_and(|list| list.iter().any(|side| side.get("rotation").is_some()))
    {
        return Err("format");
    }
    let duration = f64::from(frames) / f64::from(FPS);
    let aligned = |s: &Value, tolerance: f64| {
        seconds(s, "duration").is_some_and(|d| (d - duration).abs() <= tolerance)
            && seconds(s, "start_time").is_some_and(|t| t.abs() <= tolerance)
    };
    if !aligned(video, 0.003)
        || video["nb_frames"].as_str().and_then(|v| v.parse().ok()) != Some(frames)
        || video["avg_frame_rate"] != "30/1"
    {
        return Err("timing");
    }
    let Some(audio) = find("audio") else {
        return Ok(false);
    };
    if audio["codec_name"] != "aac" || !aligned(audio, 0.05) {
        return Err("soundTiming");
    }
    Ok(true)
}

fn input(file: &Path) -> Command {
    let mut cmd = ffmpeg();
    cmd.args(["-protocol_whitelist", "file", "-f", "mov", "-i"])
        .arg(file);
    cmd
}

// Remux only the rendered picture and mix. Drop chapters, tags and H.264 user data.
pub(super) fn clean(
    source: &Path,
    dest: &Path,
    frames: u32,
    landscape: bool,
) -> Result<bool, Issue> {
    let audio = inspect(source, frames, landscape)?;
    let result = input(source)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-map_chapters",
            "-1",
            "-map_metadata",
            "-1",
            "-map_metadata:s",
            "-1",
            "-c",
            "copy",
            "-bsf:v",
            "filter_units=remove_types=6",
            "-movflags",
            "+faststart",
        ])
        .arg(dest)
        .output()
        .map_err(|_| "damaged")?;
    if !result.status.success() || inspect(dest, frames, landscape)? != audio {
        return Err("damaged");
    }
    // Count decoded frames and listen through the end, including a silent AAC track.
    let mut decode = input(dest);
    decode.args([
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
        "-v",
        "info",
        "-nostats",
        "-progress",
        "pipe:1",
    ]);
    if audio {
        decode.args(["-af", "volumedetect"]);
    }
    let output = decode
        .args(["-f", "null", "-"])
        .output()
        .map_err(|_| "damaged")?;
    if !output.status.success()
        || !String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("frame="))
            .next_back()
            .is_some_and(|n| n.trim() == frames.to_string())
    {
        return Err("damaged");
    }
    if !audio {
        return Ok(true);
    }
    let log = String::from_utf8_lossy(&output.stderr);
    let peak = log
        .lines()
        .find_map(|line| {
            line.split_once("max_volume: ")?
                .1
                .split_whitespace()
                .next()?
                .parse::<f32>()
                .ok()
        })
        .ok_or("soundTiming")?;
    Ok(peak <= -80.)
}

pub(super) fn cover(file: &Path, frame: u32) -> Result<Vec<u8>, Issue> {
    let result = input(file)
        .args([
            "-vf",
            &format!("select=eq(n\\,{frame})"),
            "-frames:v",
            "1",
            "-map_metadata",
            "-1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "2",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()
        .map_err(|_| "cover")?;
    if !result.status.success() || result.stdout.is_empty() {
        return Err("cover");
    }
    Ok(result.stdout)
}
