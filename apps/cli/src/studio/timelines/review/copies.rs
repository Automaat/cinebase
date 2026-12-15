use super::graphics::{LENGTH, Scene};
use crate::{
    edit::{Look, Plan},
    render::{Render, check_frames, concat_entry, ffmpeg, run},
    studio::{ideas::Config, routes::Route},
    titles,
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

fn key(value: impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&("review-v3", value))?)
    ))
}

fn hash(path: &Path) -> Result<String> {
    ensure!(path.symlink_metadata()?.is_file(), "expected regular input");
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn inputs(db: &Catalog, cache: &Path, plan: &Plan) -> Result<BTreeMap<i64, String>> {
    let mut media = BTreeMap::new();
    for id in plan
        .shots
        .iter()
        .map(|s| s.asset)
        .chain(plan.audio.iter().map(|a| a.asset))
    {
        if media.contains_key(&id) {
            continue;
        }
        let photo = db.get(id)?.kind == "photo";
        let path = cache.join(format!("{id}.{}", if photo { "jpg" } else { "mp4" }));
        let fingerprint = if photo && (db.export_digest(id)?.is_some() || !path.try_exists()?) {
            format!(
                "{:x}",
                Sha256::digest(db.studio_image(id)?.context("missing photo")?)
            )
        } else {
            hash(&path)?
        };
        media.insert(id, fingerprint);
    }
    Ok(media)
}

fn sounds(cache: &Path, plan: &Plan) -> Result<Vec<String>> {
    if let Some(voice) = &plan.sound.voice {
        // The serialized take already includes its digest. Verify it even on cache hits.
        voice.stamp(cache)?;
    }
    plan.sound
        .layers
        .iter()
        .map(|l| hash(&cache.join("sounds").join(&l.file)))
        .collect()
}

fn directory(path: PathBuf) -> Result<PathBuf> {
    fs::create_dir_all(&path)?;
    ensure!(path.symlink_metadata()?.is_dir(), "invalid review cache");
    Ok(path)
}

fn cached(path: &Path) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    ensure!(path.symlink_metadata()?.is_file(), "invalid cached file");
    Ok(true)
}

pub(super) fn make(
    db: &Catalog,
    cache: &Path,
    plan: &Plan,
    scene: Option<&Scene>,
    route: Option<&Route>,
    portrait: bool,
    stills: &Path,
) -> Result<String> {
    let total = plan.validate(db)?;
    let dir = directory(cache.join("review"))?;
    let clips = directory(dir.join("segments"))?;
    let stage = tempfile::tempdir_in(&dir)?;
    let tmp = stage.path();
    let dimensions = if portrait { (360, 640) } else { (640, 360) };
    let config = cache.join("director.json");
    let cfg = config
        .try_exists()?
        .then(|| -> Result<Config> { Ok(serde_json::from_slice(&fs::read(config)?)?) })
        .transpose()?;
    let text = |shot: &crate::edit::Shot| {
        !shot.title.is_empty()
            || !shot.subtitle.is_empty()
            || shot.reveal.as_ref().is_some_and(|r| r.exif)
    };
    let font = if plan.shots.iter().any(text) {
        let c = cfg.as_ref().context("missing director settings")?;
        Some((
            hash(&c.caption_font)?,
            c.caption_face,
            titles::load(&c.caption_font, c.caption_face)?,
        ))
    } else {
        None
    };
    let mut render = Render {
        plan: PathBuf::new(),
        cache: cache.to_owned(),
        output: tmp.to_owned(),
        masters: None,
        font: None,
        face: 0,
        music: None,
        luts: None,
        hd: false,
        finish: false,
    };
    let media = inputs(db, cache, plan)?;
    let layers = sounds(cache, plan)?;
    let art = scene.map(Scene::fingerprint);
    let route = route.filter(|r| r.animation.is_some());
    if let Some(route) = route {
        route.validate()?;
    }
    let route_key = route.map(key).transpose()?;
    let mut offset = 0;
    let mut parts = Vec::new();
    let mut luts = BTreeMap::new();
    let mut shutters = vec![];
    for (i, shot) in plan.shots.iter().enumerate() {
        if shot.reveal.as_ref().is_some_and(|r| r.shutter) {
            shutters.push(offset);
        }
        if let Some(finish) = &shot.finish
            && let Look::Lut { name, sha256 } = &finish.settings.look
        {
            ensure!(
                hash(&cache.join("luts").join(format!("{name}.cube")))? == *sha256,
                "finishing LUT changed"
            );
        }
        if let Look::Lut { name, sha256 } = &shot.look
            && !luts.contains_key(&(shot.asset, name, sha256))
        {
            let collection = db.get(shot.asset)?.collection;
            let root = cfg
                .as_ref()
                .and_then(|c| c.luts.get(&collection))
                .and_then(|p| p.parent())
                .map(Path::to_owned)
                .unwrap_or_else(|| cache.join("luts"));
            ensure!(
                &hash(&root.join(format!("{name}.cube")))? == sha256,
                "LUT changed"
            );
            luts.insert((shot.asset, name, sha256), root);
        }
        let opening = art
            .as_ref()
            .filter(|_| offset < LENGTH)
            .map(|id| (id, offset, total.min(LENGTH)));
        let face = font.as_ref().filter(|_| text(shot)).map(|(h, i, _)| (h, i));
        let span = route.and_then(|r| r.review_span(offset, shot.play_frames(), total));
        let id = key((
            dimensions,
            shot,
            &media[&shot.asset],
            face,
            opening,
            span.as_ref().map(|s| (&route_key, s)),
            Render::viewfinder(plan, i),
        ))?;
        parts.push((id, offset, span));
        offset += shot.play_frames();
    }
    let audio_inputs = plan
        .audio
        .iter()
        .map(|a| &media[&a.asset])
        .collect::<Vec<_>>();
    let audio = key((
        &plan.audio,
        &plan.sound,
        crate::timing::Timing::new(plan),
        audio_inputs,
        &layers,
        total,
        shutters,
    ))?;
    let movie = key((&parts, &audio))?;
    let output = dir.join(format!("{movie}.mp4"));
    if cached(&output)? {
        return Ok(movie);
    }
    render.validate_sources(db, plan)?;
    let mut list = String::new();
    let mut pending = BTreeMap::new();
    for (i, (shot, (id, start, span))) in plan.shots.iter().zip(&parts).enumerate() {
        let file = format!("{id}.mp4");
        let target = clips.join(&file);
        let path = tmp.join(&file);
        list.push_str(&concat_entry(&file, *start, shot.play_frames()));
        if path.exists() {
            continue;
        }
        if cached(&target)? {
            fs::hard_link(target, path)?;
            continue;
        }
        if let Look::Lut { name, sha256 } = &shot.look {
            render.luts = Some(luts[&(shot.asset, name, sha256)].clone());
        }
        let opening = scene.filter(|_| *start < LENGTH);
        let base = tmp.join(format!("base-{i}.mp4"));
        let picture = if span.is_some() { &base } else { &path };
        let raw = tmp.join(format!("raw-{i}.mp4"));
        render.segment(
            db,
            shot,
            if opening.is_some() { &raw } else { picture },
            dimensions,
            &crate::render::Resources {
                font: font.as_ref().map(|(_, _, f)| f),
                stills,
                // Cached shots can later be spliced next to a single-frame cut.
                short_cuts: true,
            },
            Render::viewfinder(plan, i),
        )?;
        if let Some(scene) = opening {
            scene.overlay_span(&raw, picture, shot.play_frames(), Some((*start, total)))?;
        }
        if let (Some(route), Some(span)) = (route, span) {
            route.overlay_review(picture, &path, shot.play_frames(), span)?;
        }
        pending.insert(path, target);
    }
    let track = clips.join(format!("{audio}.m4a"));
    let sound = if cached(&track)? {
        track
    } else {
        render.mix(plan, tmp, total)?;
        let encoded = tmp.join("audio.m4a");
        run(ffmpeg()
            .arg("-i")
            .arg(tmp.join("mix.wav"))
            .args([
                "-map",
                "0:a:0",
                "-c:a",
                "aac",
                "-b:a",
                "96k",
                "-map_metadata",
                "-1",
            ])
            .arg(&encoded))?;
        pending.insert(encoded.clone(), track);
        encoded
    };
    let playlist = tmp.join("clips.txt");
    fs::write(&playlist, list)?;
    let preview = tmp.join("review.mp4");
    run(ffmpeg()
        .args(["-f", "concat", "-safe", "1", "-i"])
        .arg(playlist)
        .arg("-i")
        .arg(sound)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
        ])
        .arg(&preview))?;
    check_frames(&preview, total)?;
    ensure!(
        media == inputs(db, cache, plan)? && layers == sounds(cache, plan)?,
        "review inputs changed"
    );
    if let Some((fingerprint, _, _)) = font {
        ensure!(
            fingerprint == hash(&cfg.context("no config")?.caption_font)?,
            "font changed"
        );
    }
    for (from, to) in pending {
        fs::rename(from, to)?;
    }
    fs::rename(preview, output)?;
    Ok(movie)
}
