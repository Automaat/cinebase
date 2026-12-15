use crate::{
    analyze,
    vision::{Encoder, MODEL},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Asset, Catalog, Export, Metadata, is_jpeg, probe, scan, xmp};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

#[derive(Serialize, Default)]
pub struct Report {
    indexed: usize,
    unchanged: usize,
    failed: usize,
}

pub type Seen = std::collections::HashMap<String, (u64, std::time::SystemTime)>;

pub fn sync(
    db: &mut Catalog,
    collection: &str,
    root: &Path,
    model: Option<&Path>,
    previous: &mut Seen,
) -> Result<Report> {
    let root = root.canonicalize()?;
    let mut encoder = None;
    let mut report = Report::default();
    for file in scan(&root)?.iter().filter(|e| is_jpeg(e.path())) {
        let info = root.join(file.path()).symlink_metadata()?;
        let stamp = (info.len(), info.modified()?);
        if previous.get(file.path()) == Some(&stamp) {
            report.unchanged += 1;
            continue;
        }
        match import(
            db,
            collection,
            &root,
            file.path(),
            model,
            &mut encoder,
            None,
        ) {
            Ok(changed) => {
                previous.insert(file.path().to_string(), stamp);
                if changed {
                    report.indexed += 1
                } else {
                    report.unchanged += 1
                }
            }
            Err(e) => {
                eprintln!("cannot import {}: {e:#}", file.path());
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

fn embedded_xmp(mut data: &[u8], meta: &mut Metadata) {
    let prefix = b"http://ns.adobe.com/xap/1.0/\0";
    data = &data[2..];
    while data.len() >= 4 && data[0] == 255 && data[1] != 0xda {
        let end = 2 + usize::from(u16::from_be_bytes([data[2], data[3]]));
        let Some(segment) = data.get(4..end) else {
            break;
        };
        if data[1] == 0xe1
            && let Some(xml) = segment.strip_prefix(prefix)
        {
            xmp(xml, meta);
            break;
        }
        data = &data[end..];
    }
}

pub(super) fn import(
    db: &mut Catalog,
    collection: &str,
    root: &Path,
    name: &str,
    model: Option<&Path>,
    encoder: &mut Option<Encoder>,
    stars: Option<u8>,
) -> Result<bool> {
    let path = root.join(name);
    ensure!(
        path.canonicalize()? == path
            && path.is_file()
            && path.metadata()?.len() <= 128 * 1024 * 1024,
        "unsafe or oversized file"
    );
    let bytes = fs::read(&path)?;
    ensure!(
        bytes.starts_with(&[255, 216]) && bytes.ends_with(&[255, 217]),
        "incomplete JPEG"
    );
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let backend = if model.is_some() {
        MODEL
    } else {
        "rgb-grid-v1"
    };
    if stars.is_none() && db.export_current(collection, name, &digest, backend)? {
        return Ok(false);
    }
    // Decode an immutable snapshot, including during an in-place Lightroom export.
    let tmp = tempfile::tempdir()?;
    let snapshot = tmp.path().join("export.jpg");
    fs::write(&snapshot, &bytes)?;
    let mut metadata = probe(&snapshot, "photo")?;
    embedded_xmp(&bytes, &mut metadata);
    if let Some(value) = stars {
        metadata.rating = Some(i32::from(value));
    }
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&snapshot)
        .args([
            "-frames:v",
            "1",
            "-map_metadata",
            "-1",
            "-vf",
            "scale=1600:1600:force_original_aspect_ratio=decrease",
            "-c:v",
            "mjpeg",
            "-q:v",
            "3",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()?;
    ensure!(
        output.status.success() && output.stdout.starts_with(&[255, 216]),
        "invalid JPEG"
    );
    let asset = Asset {
        id: 0,
        path: "export.jpg".into(),
        kind: "photo".into(),
        collection: collection.into(),
        bytes: bytes.len() as i64,
        tags: String::new(),
    };
    if encoder.is_none() {
        *encoder = Some(Encoder::new(model, true)?);
    }
    let mut moment = analyze::decode(
        &asset,
        tmp.path(),
        None,
        encoder.as_mut().context("missing encoder")?,
    )?
    .remove(0);
    for kw in &metadata.keywords {
        if moment.labels.len() + kw.len() < 512 {
            moment.labels.push(' ');
            moment.labels.push_str(kw);
        }
    }
    db.publish_export(
        collection,
        Export {
            path: name,
            size: bytes.len() as u64,
            digest: &digest,
            metadata,
            image: &output.stdout,
            moment,
            model: backend,
        },
    )?;
    Ok(true)
}

#[test]
fn jpeg_xmp_rating_and_keywords() {
    let mut bytes = vec![255, 216, 255, 225];
    let mut segment = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    segment.extend_from_slice(br#"<a xmlns:xmp="urn:xmp" xmlns:dc="urn:dc" xmlns:rdf="urn:rdf" xmp:Rating="4"><dc:subject><rdf:Bag><rdf:li>harbor</rdf:li></rdf:Bag></dc:subject></a>"#);
    bytes.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
    bytes.extend_from_slice(&segment);
    let mut m = Metadata::default();
    embedded_xmp(&bytes, &mut m);
    assert_eq!(m.rating, Some(4));
    assert_eq!(m.keywords, ["harbor"]);
}
