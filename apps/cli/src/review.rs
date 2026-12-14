use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use cinebase_catalog::{Asset, Catalog};
use serde::Serialize;
use std::{fs, io::Write, path::Path, process::Command};

#[derive(Serialize)]
pub struct Report {
    previews: usize,
    unavailable: Vec<i64>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn preview(root: &Path, asset: &Asset) -> Result<String> {
    let source = root.join(&asset.path).canonicalize()?;
    ensure!(
        source.starts_with(root) && source.is_file(),
        "outside media root"
    );
    ensure!(
        fs::metadata(&source)?.len() == u64::try_from(asset.bytes)?,
        "source size changed"
    );
    let tmp = tempfile::tempdir()?;
    let mut input = source;
    if cfg!(target_os = "macos") && asset.kind == "photo" {
        let photo = tmp.path().join("photo.jpg");
        let result = Command::new("sips")
            .args(["-s", "format", "jpeg", "-Z", "960"])
            .arg(&input)
            .arg("--out")
            .arg(&photo)
            .output()?;
        if result.status.success() {
            input = photo;
        }
    }
    // Re-encode also the sips output to avoid copying camera tags into the sheet.
    let result = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(input)
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=800:600:force_original_aspect_ratio=decrease",
            "-map_metadata",
            "-1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "4",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()?;
    ensure!(
        result.status.success() && result.stdout.starts_with(&[0xff, 0xd8]),
        "cannot decode preview"
    );
    Ok(STANDARD.encode(result.stdout))
}

pub fn write(
    db: &Catalog,
    collection: &str,
    root: &Path,
    output: &Path,
    ids: &[i64],
) -> Result<Report> {
    let root = root.canonicalize()?;
    ensure!(root.is_dir(), "expected a media directory");
    let mut sheet = tempfile::NamedTempFile::new_in(output.parent().unwrap_or(Path::new(".")))?;
    let mut report = Report {
        previews: 0,
        unavailable: Vec::new(),
    };
    write!(
        sheet,
        "{}<h1>{}</h1><main>",
        include_str!("sheet.html.in"),
        escape(collection)
    )?;
    for id in ids {
        let asset = db.get(*id).with_context(|| format!("unknown asset {id}"))?;
        ensure!(
            asset.collection == collection,
            "asset {id} belongs to another collection"
        );
        write!(sheet, "<figure>")?;
        match preview(&root, &asset) {
            Ok(data) => {
                write!(
                    sheet,
                    "<img alt='Preview {id}' src='data:image/jpeg;base64,{data}'>"
                )?;
                report.previews += 1;
            }
            Err(error) => {
                eprintln!("asset {id} unavailable: {error}");
                report.unavailable.push(*id);
                write!(sheet, "<div>Preview unavailable</div>")?;
            }
        }
        write!(
            sheet,
            "<figcaption><b>{} · #{id}</b> {}<p>{}</p></figcaption></figure>",
            asset.kind,
            escape(&asset.path),
            escape(&asset.tags)
        )?;
    }
    writeln!(sheet, "</main>")?;
    sheet
        .persist_noclobber(output)
        .context("create a new review sheet")?;
    Ok(report)
}

pub fn selects(db: &Catalog, output: &Path, ids: &[i64]) -> Result<Report> {
    let mut sheet = tempfile::NamedTempFile::new_in(output.parent().unwrap_or(Path::new(".")))?;
    write!(
        sheet,
        "{}<h1>Selected moments</h1><main>",
        include_str!("sheet.html.in")
    )?;
    for id in ids {
        let (context, jpeg) = db
            .context(*id)
            .with_context(|| format!("unknown moment {id}"))?;
        let hit = context
            .iter()
            .find(|h| h.moment_id == *id)
            .context("unavailable capture")?;
        let asset = db.get(hit.asset_id)?;
        let time = if asset.kind == "photo" {
            "Photo".to_owned()
        } else {
            format!(
                "Video · {:.3}–{:.3} s",
                hit.start_ms as f64 / 1000.,
                hit.end_ms as f64 / 1000.
            )
        };
        write!(
            sheet,
            "<figure><img alt='Moment {id}' src='data:image/jpeg;base64,{}'><figcaption><b>{time} · #{id}</b>{}<p>{}</p></figcaption></figure>",
            STANDARD.encode(jpeg),
            escape(&asset.path),
            escape(&hit.transcript)
        )?;
    }
    writeln!(sheet, "</main>")?;
    sheet
        .persist_noclobber(output)
        .context("create new selects sheet")?;
    Ok(Report {
        previews: ids.len(),
        unavailable: vec![],
    })
}

#[test]
fn text_is_inert() {
    assert_eq!(escape("a<&>"), "a&lt;&amp;&gt;");
}
