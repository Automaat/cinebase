use crate::vision::{Encoder, MODEL};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, Cue};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
pub struct Transcribe {
    /// Directory of MP4 web proxies
    cache: PathBuf,
    /// Directory with whisper-cli, speech.bin and vad.bin
    engine: PathBuf,
    #[arg(long, default_value = "pl")]
    language: String,
    #[arg(long)]
    collection: Option<String>,
    /// Import existing whisper.cpp ID.wav.json output instead of running inference
    #[arg(long)]
    results: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Output {
    transcription: Vec<Segment>,
}
#[derive(Deserialize)]
struct Segment {
    offsets: Offsets,
    text: String,
}
#[derive(Deserialize)]
struct Offsets {
    from: i64,
    to: i64,
}

fn read(file: &Path, duration: i64) -> Result<Vec<Cue>> {
    let output: Output = serde_json::from_slice(
        &std::fs::read(file).with_context(|| format!("read {}", file.display()))?,
    )?;
    Ok(output
        .transcription
        .into_iter()
        .filter_map(|s| {
            let start_ms = s.offsets.from.max(0);
            let end_ms = s.offsets.to.min(duration);
            let text = s.text.trim();
            (start_ms < end_ms && !text.is_empty()).then(|| Cue {
                start_ms,
                end_ms,
                text: text.to_owned(),
            })
        })
        .collect())
}

pub fn transcribe(db: &mut Catalog, o: Transcribe) -> Result<serde_json::Value> {
    let mut pending = Vec::new();
    let mut missing = Vec::new();
    for item in db.studio_items()? {
        if item.kind != "video"
            || o.collection.as_ref().is_some_and(|c| *c != item.collection)
            || !db.needs_speech(item.id)?
        {
            continue;
        }
        let input = o.cache.join(format!("{}.mp4", item.id));
        if !input.is_file() {
            missing.push(item.id);
            continue;
        }
        if o.results.is_none() && cinebase_catalog::probe(&input, "video")?.audio.is_empty() {
            db.set_speech(item.id, &[])?;
            continue;
        }
        pending.push((item.id, item.duration, input));
    }
    let mut spoken = 0;
    for batch in pending.chunks(24) {
        let tmp = tempfile::tempdir()?;
        let root = o.results.as_deref().unwrap_or(tmp.path());
        if o.results.is_none() {
            whisper(&o.engine, &o.language, root, batch)?;
        }
        for (id, duration, _) in batch {
            let cues = read(&root.join(format!("{id}.wav.json")), *duration)?;
            db.set_speech(*id, &cues)?;
            spoken += usize::from(!cues.is_empty());
        }
    }
    Ok(serde_json::json!({"processed":pending.len(),"with_speech":spoken,"missing":missing}))
}

fn whisper(
    engine: &Path,
    language: &str,
    root: &Path,
    batch: &[(i64, i64, PathBuf)],
) -> Result<()> {
    let mut whisper = Command::new(engine.join("whisper-cli"));
    whisper
        .arg("-m")
        .arg(engine.join("speech.bin"))
        .args(["--vad", "-vm"])
        .arg(engine.join("vad.bin"))
        .args([
            "-l", language, "-t", "6", "-bs", "2", "-bo", "2", "-np", "-oj", "-ml", "62", "-sow",
        ]);
    for (id, _, input) in batch {
        let wav = root.join(format!("{id}.wav"));
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(input)
            .args(["-ac", "1", "-ar", "16000"])
            .arg(&wav)
            .status()?;
        ensure!(status.success(), "cannot decode audio for {id}");
        whisper.arg(wav);
    }
    ensure!(whisper.output()?.status.success(), "Whisper failed");

    Ok(())
}

pub fn recognize(engine: &Path, input: &Path, duration: i64) -> Result<Vec<Cue>> {
    if cinebase_catalog::probe(input, "video")?.audio.is_empty() {
        return Ok(vec![]);
    }
    let dir = input.parent().context("missing staging directory")?;
    whisper(engine, "pl", dir, &[(0, duration, input.to_owned())])?;
    read(&dir.join("0.wav.json"), duration)
}

// Relative edge energy and exposure on the same size preview, not a focus verdict.
fn quality(jpeg: &[u8]) -> Result<f32> {
    let gray = image::load_from_memory(jpeg)?.into_luma8();
    let mut edges = 0.;
    let mut visible = 0.;
    for (x, y, p) in gray.enumerate_pixels() {
        if (12..=243).contains(&p[0]) {
            visible += 1.;
        }
        if x > 0 && y > 0 {
            edges += f32::from(p[0].abs_diff(gray[(x - 1, y)][0]))
                + f32::from(p[0].abs_diff(gray[(x, y - 1)][0]));
        }
    }
    let count = gray.len() as f32;
    Ok((edges / count / 22.).min(1.) * 0.65 + 0.35 * visible / count)
}

pub fn classify(db: &mut Catalog, path: &Path) -> Result<usize> {
    let mut encoder = Encoder::new(Some(path), false)?;
    let mut classes = vec![];
    for (label, prompt) in [
        ("port", "boats moored at a harbor"),
        ("pokład", "on the deck of a sailboat, rigging and ropes"),
        ("mgła", "thick fog on the sea, very low visibility"),
        ("góry", "a vast mountain landscape with snowy peaks"),
        ("lodowiec", "glacier ice and icebergs"),
        ("plaża", "ocean waves on the beach"),
        ("miasto", "a town with colorful houses"),
        ("wędrówka", "hikers walking along a trail"),
        ("portret", "a close-up of a person speaking to camera"),
        ("wnętrze", "indoors in a room"),
        ("jedzenie", "cooking food in a kitchen"),
        ("zwierzęta", "a photograph of wild animals in nature"),
        ("muzeum", "a museum exhibit, artifacts and displays"),
        ("detal", "close-up of an object or equipment"),
    ] {
        classes.push((label, encoder.text(prompt)?.context("missing model")?));
    }
    db.classify(MODEL, &classes, quality)
}
