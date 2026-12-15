use anyhow::{Result, ensure};
use cinebase_catalog::Catalog;
use serde::Serialize;
use std::{fs, path::Path, process::Command};

#[derive(Default, Serialize)]
pub struct Report {
    prepared: usize,
    unavailable: Vec<i64>,
}

pub fn build(db: &Catalog, collection: &str, root: &Path, output: &Path) -> Result<Report> {
    let root = root.canonicalize()?;
    fs::create_dir_all(output)?;
    let dir = output.canonicalize()?;
    ensure!(
        !dir.starts_with(&root),
        "keep the cache outside the media directory"
    );
    let mut report = Report::default();
    for item in db
        .studio_items()?
        .into_iter()
        .filter(|i| i.collection == collection && i.revision.is_none())
    {
        let mut files = db.variants(item.id)?;
        files.sort_by_key(|v| v.role != "proxy");
        let source = files
            .iter()
            .filter(|v| {
                v.selected
                    || v.role == "proxy" && !matches!(v.status.as_str(), "ambiguous" | "mismatch")
            })
            .find_map(|v| {
                let p = root.join(&v.path).canonicalize().ok()?;
                (p.starts_with(&root) && p.is_file() && p.metadata().ok()?.len() == v.bytes as u64)
                    .then_some(p)
            });
        let Some(src) = source else {
            report.unavailable.push(item.id);
            continue;
        };
        if item.kind == "video" {
            encode(&src, &dir, item.id, "mp4", None)?;
        }
        encode(&src, &dir, item.id, "jpg", None)?;
        report.prepared += 1;
    }
    Ok(report)
}

pub(crate) fn encode(
    source: &Path,
    dir: &Path,
    id: i64,
    ext: &str,
    format: Option<&str>,
) -> Result<()> {
    let output = dir.join(format!("{id}.{ext}"));
    if output.is_file() && output.metadata()?.modified()? >= source.metadata()?.modified()? {
        return Ok(());
    }
    let tmp = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile_in(dir)?;
    let mut cmd = Command::new("ffmpeg");
    if let Some(format) = format {
        cmd.args(["-xerror", "-f", format]);
    }
    cmd.args([
        "-nostdin",
        "-y",
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-i",
    ])
    .arg(source)
    .args([
        "-map",
        "0:V:0",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
    ]);
    if ext == "mp4" {
        cmd.args([
            "-map",
            "0:a:0?",
            "-vf",
            "scale=1280:720:force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "20",
            "-g",
            "30",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-write_tmcd",
            "0",
        ]);
    } else {
        cmd.args([
            "-frames:v",
            "1",
            "-vf",
            "scale=1100:900:force_original_aspect_ratio=decrease",
            "-q:v",
            "3",
            "-update",
            "1",
        ]);
    }
    ensure!(
        cmd.arg(tmp.path()).status()?.success() && tmp.as_file().metadata()?.len() > 0,
        "cache generation failed for {id}"
    );
    tmp.persist(output)?;
    Ok(())
}
