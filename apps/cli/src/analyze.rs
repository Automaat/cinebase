use crate::vision::{Encoder, MODEL};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, Moment, probe};
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
struct Cue {
    start_ms: i64,
    end_ms: i64,
    text: String,
}

fn labels(pixels: &[u8]) -> String {
    let mut channels = [0_u32; 3];
    for rgb in pixels.as_chunks::<3>().0 {
        for i in 0..3 {
            channels[i] += u32::from(rgb[i]);
        }
    }
    let light = match channels.iter().sum::<u32>() / pixels.len() as u32 {
        0..=75 => "ciemny dark",
        165.. => "jasny bright",
        _ => "midtone",
    };
    let peak = *channels.iter().max().unwrap();
    let color = if peak - channels.iter().min().unwrap() < 224 * 224 * 20 {
        "neutral"
    } else if peak == channels[0] {
        "czerwony red"
    } else if peak == channels[1] {
        "zielony green"
    } else {
        "niebieski blue"
    };
    format!("{light} {color}")
}

pub fn index(
    db: &mut Catalog,
    root: &Path,
    ids: &[i64],
    proxy: bool,
    transcript: Option<&Path>,
    model: Option<&Path>,
) -> Result<usize> {
    ensure!(
        ids.len() == 1 || transcript.is_none(),
        "pass one capture for a transcript"
    );
    let mut encoder = Encoder::new(model, true)?;
    let name = if model.is_some() {
        MODEL
    } else {
        "rgb-grid-v1"
    };
    let mut count = 0;
    for id in ids {
        let mut asset = db.get(*id)?;
        ensure!(
            !db.variants(asset.id)?
                .iter()
                .any(|v| v.selected && v.role == "raw"),
            "export a JPEG from Lightroom before analysis"
        );
        if proxy {
            let rendition = db
                .variants(*id)?
                .into_iter()
                .find(|r| {
                    r.role == "proxy" && !matches!(r.status.as_str(), "ambiguous" | "mismatch")
                })
                .context("no compatible proxy")?;
            asset.path = rendition.path;
            asset.bytes = rendition.bytes;
        }
        let frames = decode(&asset, root, transcript, &mut encoder)?;
        if !proxy && asset.kind == "video" {
            db.analyze_audio(root, asset.id)?;
        }
        db.replace_moments(asset.id, name, &frames)?;
        count += frames.len();
    }
    Ok(count)
}

pub(crate) fn decode(
    asset: &cinebase_catalog::Asset,
    root: &Path,
    transcript: Option<&Path>,
    encoder: &mut Encoder,
) -> Result<Vec<Moment>> {
    let root = root.canonicalize()?;
    let mut input = root.join(&asset.path).canonicalize()?;
    ensure!(
        input.starts_with(&root)
            && input.is_file()
            && input.metadata()?.len() == asset.bytes as u64,
        "missing or changed source"
    );
    let photo = asset.kind == "photo";
    let duration = if photo {
        1
    } else {
        i64::try_from(
            probe(&input, "video")?
                .duration_ms
                .context("missing duration")?,
        )?
    };
    let cues: Vec<Cue> = match transcript {
        Some(p) => serde_json::from_slice(&fs::read(p)?)?,
        None => vec![],
    };
    ensure!(
        cues.iter()
            .all(|c| c.start_ms >= 0 && c.start_ms < c.end_ms && c.end_ms <= duration),
        "invalid transcript times"
    );
    let tmp = tempfile::tempdir()?;
    if photo && cfg!(target_os = "macos") {
        let path = tmp.path().join("frame.jpg");
        if Command::new("sips")
            .args(["-s", "format", "jpeg", "-Z", "960"])
            .arg(&input)
            .arg("--out")
            .arg(&path)
            .output()?
            .status
            .success()
        {
            input = path;
        }
    }

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-i",
    ])
    .arg(input)
    .args(["-map", "0:V:0"]);
    if photo {
        cmd.args(["-frames:v", "1", "-vf", "scale=224:224"]);
    } else {
        cmd.args(["-vf", "fps=1/3:start_time=0:round=up,scale=224:224"]);
    }
    let mut child = cmd
        .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = child.stdout.take().context("missing frame pipe")?;
    let mut frames = Vec::new();
    let result = (|| -> Result<()> {
        let mut rgb = vec![0; 224 * 224 * 3];
        while output.read(&mut rgb[..1])? > 0 {
            output.read_exact(&mut rgb[1..])?;
            let start_ms = frames.len() as i64 * 3000;
            if start_ms >= duration {
                continue;
            }
            let end_ms = duration.min(start_ms + 3000);
            let transcript = cues
                .iter()
                .filter(|c| c.end_ms > start_ms && c.start_ms < end_ms)
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let mut preview = Vec::new();
            jpeg_encoder::Encoder::new(&mut preview, 60).encode(
                &rgb,
                224,
                224,
                jpeg_encoder::ColorType::Rgb,
            )?;
            frames.push(Moment {
                start_ms,
                end_ms,
                transcript,
                preview,
                labels: labels(&rgb),
                embedding: encoder.image(&rgb)?,
            });
        }
        Ok(())
    })();
    drop(output);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(
        status.success() && !frames.is_empty(),
        "no complete preview stream"
    );
    Ok(frames)
}
