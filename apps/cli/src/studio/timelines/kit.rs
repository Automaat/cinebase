use super::{Document, Preview, load, selected_plan};
use crate::{
    captions::subtitles,
    edit::Plan,
    studio::{
        App, Web, cut_file,
        direction::{cache, digest},
        failed, photos,
        styles::tracks::{self, Tracks},
    },
    typography::Typeface,
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Seek, Write},
    path::Path as FsPath,
};
use tokio_util::io::ReaderStream;
use zip::{ZipWriter, write::SimpleFileOptions};

mod media;
mod privacy;
#[cfg(test)]
mod tests;

type Issue = &'static str;
pub(super) const VERSION: u32 = 3;
type Check<T> = std::result::Result<T, Issue>;

pub(in crate::studio) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/kit.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../web/kit.js"),
                )
            }),
        )
        .route(
            "/api/kits/{slug}",
            post(prepare).layer(DefaultBodyLimit::max(16 * 1024)),
        )
}

#[derive(Serialize, Deserialize)]
struct Seal {
    #[serde(default)]
    version_id: u32,
    #[serde(default)]
    timeline_version: Option<i64>,
    #[serde(default)]
    opening_digest: Option<String>,
    project: i64,
    version: i64,
    source: String,
    edit: String,
    vertical: String,
    landscape: String,
    private_scene: bool,
}

fn hash(path: &FsPath) -> Result<String> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected regular render"
    );
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

pub(super) fn identity(db: &Catalog, dir: &FsPath) -> Result<Option<(i64, Document)>> {
    let Some(seal) = crate::revision::optional::<Seal>(&dir.join("kit.json"))? else {
        return Ok(None);
    };
    ensure!(
        seal.version_id == VERSION && seal.edit == hash(&dir.join("edit.json"))?,
        "stale kit"
    );
    let doc = if let Some(version) = seal.timeline_version {
        let opening: Option<super::Design> = crate::revision::optional(&dir.join("opening.json"))?;
        ensure!(
            opening.as_ref().map(crate::revision::digest).transpose()? == seal.opening_digest,
            "missing or stale kit opening"
        );
        Document {
            version,
            source: seal.source,
            opening,
            ..Default::default()
        }
    } else {
        let raw = db
            .timeline_at_project_version(seal.project, seal.version)?
            .ok_or_else(|| anyhow::anyhow!("missing legacy kit timeline"))?;
        let doc: Document = serde_json::from_str(&raw)?;
        ensure!(doc.source == seal.source, "stale legacy kit");
        doc
    };
    Ok(Some((seal.project, doc)))
}

fn current(db: &Catalog, id: i64, revision: &Preview) -> Check<(Document, u32)> {
    let (_, _, frames) = selected_plan(db, id, revision).map_err(|_| "stale")?;
    let doc = load(db, id, None).map_err(|_| "stale")?;
    if doc.locks.len() != 3 {
        return Err("unlocked");
    }
    Ok((doc, frames))
}

fn private_overlay(plan: &Plan, labels: &[impl AsRef<str>], range: std::ops::Range<u32>) -> bool {
    let mut start = 0;
    for shot in &plan.shots {
        if start >= range.end {
            break;
        }
        start += shot.play_frames();
        if start <= range.start {
            continue;
        }
        let visible: Vec<_> = labels
            .iter()
            .map(AsRef::as_ref)
            .chain([shot.title.as_str(), shot.subtitle.as_str()])
            .collect();
        if privacy::private_frame(&visible) {
            return true;
        }
    }
    false
}

pub(super) fn seal(
    db: &Catalog,
    project: i64,
    revision: &Preview,
    dir: &FsPath,
    cache: &FsPath,
    fonts: &[Typeface],
) -> Result<()> {
    let (doc, frames) = current(db, project, revision).map_err(anyhow::Error::msg)?;
    let plan = doc
        .plan
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing plan"))?;
    let mut private_scene = false;
    if let Some(choice) = &doc.remotion {
        let design = &choice.design;
        if let Some(label) = design.label() {
            private_scene = private_overlay(plan, &[label], design.start..design.end);
        }
        // Later subtitle edits cannot redact speech already burned into the film.
        if design.burns_captions() {
            let cues = crate::captions::timeline(db, plan)?;
            let visible: Vec<_> = cues
                .iter()
                .filter(|c| c.start < design.end && design.start < c.end)
                .collect();
            private_scene |= privacy::private_cues(visible.iter().map(|c| c.text.as_str()))
                || visible.iter().any(|c| {
                    private_overlay(
                        plan,
                        &[&c.text],
                        c.start.max(design.start)..c.end.min(design.end),
                    )
                });
        }
    }
    if let Some(design) = &doc.opening {
        fs::write(dir.join("opening.json"), serde_json::to_vec(&design)?)?;
        for name in ["vertical.mp4", "landscape.mp4"] {
            let scene = design.timeline_scene(cache, fonts, name == "vertical.mp4")?;
            private_scene |=
                private_overlay(plan, &scene.labels, 0..crate::studio::graphics::LENGTH);
            let out = dir.join("opening.mp4");
            scene.overlay_span(&dir.join(name), &out, frames, None)?;
            fs::rename(out, dir.join(name))?;
        }
    }
    let seal = Seal {
        version_id: VERSION,
        timeline_version: Some(doc.version),
        opening_digest: doc
            .opening
            .as_ref()
            .map(crate::revision::digest)
            .transpose()?,
        project,
        version: revision.version,
        source: revision.source.clone(),
        edit: hash(&dir.join("edit.json"))?,
        vertical: hash(&dir.join("vertical.mp4"))?,
        landscape: hash(&dir.join("landscape.mp4"))?,
        private_scene,
    };
    fs::write(dir.join("kit.json"), serde_json::to_vec(&seal)?)?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Copy {
    titles: Vec<String>,
    description: String,
    tags: Vec<String>,
}

impl Copy {
    fn fields(&self) -> impl Iterator<Item = &str> {
        self.titles
            .iter()
            .chain([&self.description])
            .chain(&self.tags)
            .map(String::as_str)
    }

    fn check(&self) -> Check<()> {
        let valid = |v: &String| !v.trim().is_empty() && v.len() <= 256 && !v.contains('\n');
        if !(1..=5).contains(&self.titles.len())
            || !(1..=30).contains(&self.tags.len())
            || !self.titles.iter().chain(&self.tags).all(valid)
            || self.description.trim().is_empty()
            || self.description.len() > 4096
        {
            return Err("copy");
        }
        if privacy::private_lines(self.fields()) {
            return Err("privateCopy");
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    landscape: bool,
    frame: u32,
    copy: Copy,
    approval: Option<String>,
}

fn sources(app: &App, db: &Catalog, plan: &Plan, tmp: &FsPath) -> Result<()> {
    let cache = cache(app).map_err(|_| anyhow::anyhow!("missing cache"))?;
    plan.sound.stamps(cache)?;
    for id in plan
        .shots
        .iter()
        .map(|s| s.asset)
        .chain(plan.audio.iter().map(|s| s.asset))
    {
        let item = db.get(id)?;
        if item.kind == "photo" {
            ensure!(cinebase_catalog::is_jpeg(&item.path), "expected JPEG");
        } else {
            let meta = cache.join(format!("{id}.mp4")).symlink_metadata()?;
            ensure!(meta.is_file() && meta.len() > 0, "missing proxy");
        }
    }
    if plan.shots.iter().any(|shot| shot.jpeg_digest.is_some()) {
        photos::stage_stills(app, &db.studio_items()?, plan, tmp)
            .map_err(|_| anyhow::anyhow!("missing JPEG"))?;
    }
    Ok(())
}

fn inspect_text(seal: &Seal, plan: &Plan, tracks: &Tracks) -> Check<()> {
    if seal.private_scene
        || plan
            .shots
            .iter()
            .any(|shot| privacy::private_frame(&[shot.title.as_str(), shot.subtitle.as_str()]))
    {
        return Err("privateTitle");
    }
    for (cards, issue) in [(&tracks.pl, "privatePl"), (&tracks.en, "privateEn")] {
        if privacy::private_cues(cards.iter().map(|c| c.text.as_str())) {
            return Err(issue);
        }
    }
    Ok(())
}

struct Checked {
    mix_quality: crate::sound::quality::Quality,
    approval: String,
    warnings: Vec<Issue>,
    cover: Vec<u8>,
    tracks: Tracks,
    revision: String,
    seal: Seal,
}

fn check(app: &App, slug: &str, req: &Request, tmp: &FsPath) -> Check<Checked> {
    req.copy.check()?;
    let cache = cache(app).map_err(|_| "missing")?;
    let edit = cut_file(cache, slug, "edit.json").ok_or("missing")?;
    let record = edit.with_file_name("kit.json");
    if !slug.starts_with("timeline-") || !record.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("unlocked");
    }
    let seal: Seal =
        serde_json::from_slice(&fs::read(record).map_err(|_| "missing")?).map_err(|_| "damaged")?;
    if seal.version_id != VERSION {
        return Err("unlocked");
    }
    let db = Catalog::read_view(&app.path).map_err(|_| "missing")?;
    let (doc, frames) = current(&db, seal.project, &seal.preview())?;
    if req.frame >= frames {
        return Err("cover");
    }
    sources(app, &db, doc.plan.as_ref().ok_or("missing")?, tmp).map_err(|_| "missing")?;
    let bytes = fs::read(&edit).map_err(|_| "missing")?;
    if format!("{:x}", Sha256::digest(&bytes)) != seal.edit {
        return Err("damaged");
    }
    let plan: Plan = serde_json::from_slice(&bytes).map_err(|_| "damaged")?;
    let (tracks, revision, length) = tracks::saved(app, slug).map_err(|_| "captions")?;
    if length != frames {
        return Err("timing");
    }
    inspect_text(&seal, &plan, &tracks)?;
    let (file, expected) = if req.landscape {
        ("landscape.mp4", &seal.landscape)
    } else {
        ("vertical.mp4", &seal.vertical)
    };
    let movie = cut_file(cache, slug, file).ok_or("missing")?;
    let source = tmp.join("source.mp4");
    fs::copy(movie, &source).map_err(|_| "missing")?;
    if hash(&source).map_err(|_| "damaged")? != *expected {
        return Err("damaged");
    }
    let clean = tmp.join("film.mp4");
    let silent = media::clean(&source, &clean, frames, req.landscape)?;
    let mix_quality =
        crate::sound::quality::inspect(&clean, &plan, false, cache).map_err(|_| "soundTiming")?;
    let cover = media::cover(&clean, req.frame)?;
    let mut warnings = vec![];
    if req
        .copy
        .fields()
        .chain(
            plan.shots
                .iter()
                .flat_map(|s| [s.title.as_str(), s.subtitle.as_str()]),
        )
        .chain(tracks.pl.iter().chain(&tracks.en).map(|c| c.text.as_str()))
        .chain(
            doc.remotion
                .as_ref()
                .and_then(|choice| choice.design.label()),
        )
        .any(privacy::ambiguous)
    {
        warnings.push("checkText");
    }
    if silent && !mix_quality.intentional_silence {
        warnings.push("silent");
    }
    if tracks.pl.is_empty() {
        warnings.push("noPl");
    }
    if tracks.en.is_empty() {
        warnings.push("noEn");
    }
    if tracks.pl.iter().chain(&tracks.en).any(|c| {
        c.end - c.start < 15 || c.text.chars().count() * 30 > 20 * (c.end - c.start) as usize
    }) {
        warnings.push("fast");
    }
    if plan.shots.iter().any(|s| {
        s.finish.as_ref().is_some_and(|f| !f.warnings.is_empty())
            || (!req.landscape
                && !s.fit
                && s.pan
                    .iter()
                    .chain([&s.focus_x])
                    .any(|x| !(0.12..=0.88).contains(x)))
    }) {
        warnings.push("crop");
    }
    if doc.opening.is_some()
        || doc.remotion.is_some()
        || doc.route.is_some_and(|r| r.animation.is_some())
        || plan
            .shots
            .iter()
            .any(|s| s.reveal.as_ref().is_some_and(|r| r.exif))
    {
        warnings.push("graphics");
    }
    let approval = digest(&(
        slug,
        &seal,
        &revision,
        req.landscape,
        req.frame,
        &req.copy,
        &warnings,
        &mix_quality,
        Sha256::digest(&cover).as_slice(),
    ))
    .map_err(|_| "damaged")?;
    Ok(Checked {
        mix_quality,
        approval,
        warnings,
        cover,
        tracks,
        revision,
        seal,
    })
}

impl Seal {
    fn preview(&self) -> Preview {
        Preview {
            version: self.version,
            source: self.source.clone(),
        }
    }
}

fn archive(tmp: &FsPath, checked: &Checked, copy: &Copy) -> Result<fs::File> {
    let mut zip = ZipWriter::new(tempfile::tempfile_in(tmp)?);
    let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("film.mp4", opt)?;
    io::copy(&mut fs::File::open(tmp.join("film.mp4"))?, &mut zip)?;
    zip.start_file("cover.jpg", opt)?;
    zip.write_all(&checked.cover)?;
    zip.start_file("copy.json", opt)?;
    serde_json::to_writer_pretty(&mut zip, copy)?;
    for (name, cards) in [
        ("pl.srt", &checked.tracks.pl),
        ("en.srt", &checked.tracks.en),
    ] {
        if !cards.is_empty() {
            zip.start_file(name, opt)?;
            zip.write_all(subtitles(cards).as_bytes())?;
        }
    }
    let mut file = zip.finish()?;
    file.rewind()?;
    Ok(file)
}

fn respond(app: &App, slug: &str, req: Request) -> Web<Response> {
    let _guard = app
        .reviewing
        .try_lock()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let tmp = tempfile::tempdir().map_err(failed)?;
    let checked = match check(app, slug, &req, tmp.path()) {
        Ok(v) => v,
        Err(issue) => return Ok(Json(json!({"error":issue})).into_response()),
    };
    let Some(token) = req.approval else {
        return Ok(Json(json!({"approval":checked.approval,"warnings":checked.warnings,"mix_quality":checked.mix_quality,
            "cover":STANDARD.encode(&checked.cover),"pl":checked.tracks.pl.len(),"en":checked.tracks.en.len()})).into_response());
    };
    if token != checked.approval {
        return Err(StatusCode::CONFLICT);
    }
    let file = archive(tmp.path(), &checked, &req.copy).map_err(failed)?;
    let db = Catalog::read_view(&app.path).map_err(failed)?;
    current(&db, checked.seal.project, &checked.seal.preview())
        .map_err(|_| StatusCode::CONFLICT)?;
    if tracks::saved(app, slug)?.1 != checked.revision {
        return Err(StatusCode::CONFLICT);
    }
    let stream = ReaderStream::new(tokio::fs::File::from_std(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=cinebase.zip",
            ),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

async fn prepare(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(req): Json<Request>,
) -> Web<Response> {
    tokio::task::spawn_blocking(move || respond(&app, &slug, req))
        .await
        .map_err(failed)?
}
