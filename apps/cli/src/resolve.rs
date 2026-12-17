use crate::{
    captions,
    edit::{FPS, Plan, Shot},
    finishing,
    render::{self, Bus},
    revision::{self, Inputs, Revision},
    timeline,
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, Metadata, probe};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
mod tests;

#[derive(clap::Args)]
pub struct Export {
    /// Existing rendered cut containing edit.json
    cut: PathBuf,
    cache: PathBuf,
    /// New private folder outside any web root
    output: PathBuf,
    /// Mounted originals, repeat for each video collection (NAME=ROOT)
    #[arg(long)]
    source: Vec<String>,
    /// Use the trip's corrected day and event bins
    #[arg(long)]
    trip: Option<i64>,
    /// Original --music bed for a CLI render (Studio tracks are detected)
    #[arg(long)]
    music: Option<PathBuf>,
    /// Trusted LUT directory for CLI renders
    #[arg(long)]
    luts: Option<PathBuf>,
}

#[derive(Serialize)]
struct Media {
    path: PathBuf,
    proxy: Option<PathBuf>,
    fps: Option<String>,
    timecode: Option<String>,
    duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    indexed_duration_ms: Option<u64>,
    day: Option<i64>,
    event: Option<i64>,
}

// Convert a camera clock to elapsed 30 fps timeline frames. Drop-frame
// timecode skips frame numbers, never media samples.
fn source_origin(timecode: &str, fps: &str) -> Result<f64> {
    let (num, den) = fps.split_once('/').context("invalid source rate")?;
    let (num, den) = (num.parse::<u32>()?, den.parse::<u32>()?);
    ensure!(num > 0 && den > 0, "invalid source rate");
    let rate = f64::from(num) / f64::from(den);
    let nominal = rate.round() as u64;
    ensure!(
        (timecode.len() == 11 || (nominal > 100 && timecode.len() == 12))
            && timecode.bytes().enumerate().all(|(i, b)| match i {
                2 | 5 => b == b':',
                8 => matches!(b, b':' | b';'),
                _ => b.is_ascii_digit(),
            }),
        "invalid camera timecode"
    );
    let hours = timecode[..2].parse::<u64>()?;
    let minutes = timecode[3..5].parse::<u64>()?;
    let seconds = timecode[6..8].parse::<u64>()?;
    let frame = timecode[9..].parse::<u64>()?;
    ensure!(
        hours < 24 && minutes < 60 && seconds < 60 && frame < nominal,
        "invalid camera timecode"
    );
    let minutes = hours * 60 + minutes;
    let mut frames = (minutes * 60 + seconds) * nominal + frame;
    if timecode.contains(';') {
        ensure!(
            matches!((num, den), (30000, 1001) | (60000, 1001)),
            "unsupported drop-frame rate"
        );
        let drop = nominal / 15;
        ensure!(
            minutes.is_multiple_of(10) || seconds != 0 || frame >= drop,
            "skipped drop-frame number"
        );
        frames -= (minutes - minutes / 10) * drop;
    }
    Ok(frames as f64 * f64::from(FPS) / rate)
}

fn checked_video(path: &Path, duration: u64) -> Result<Metadata> {
    ensure!(path.symlink_metadata()?.is_file(), "expected a video file");
    let info = probe(path, "video")?;
    ensure!(
        info.duration_ms
            .is_some_and(|ms| ms.abs_diff(duration) <= 70),
        "source timing mismatch"
    );
    let fps = info.fps.as_deref().context("unknown frame rate")?;
    ensure!(info.possible_vfr != Some(true), "variable frame rate");
    ensure!(
        !info.unreadable_timecode,
        "unreadable timecode track (tmcd)"
    );
    ensure!(!info.timecode_conflict, "conflicting timecode tags");
    if let Some(tc) = &info.timecode {
        source_origin(tc, fps)?;
    }
    Ok(info)
}

fn prepare_proxy(
    proxy: &Path,
    dir: &Path,
    id: i64,
    duration: u64,
    source: &Metadata,
) -> Result<PathBuf> {
    let cached = checked_video(proxy, duration)?;
    ensure!(cached.fps == source.fps, "proxy rate mismatch");
    if let (Some(a), Some(b)) = (source.frames, cached.frames) {
        ensure!(a == b, "proxy frame count mismatch");
    }
    if cached.timecode == source.timecode {
        return Ok(proxy.canonicalize()?);
    }
    let tc = source
        .timecode
        .as_deref()
        .context("proxy has timecode but original does not")?;
    let name = PathBuf::from(format!("proxy-{id}.mp4"));
    let output = dir.join(&name);
    // Drop old data tracks so the muxer writes one fresh tmcd from the camera clock.
    let result = render::ffmpeg()
        .args(["-n", "-copyts", "-protocol_whitelist", "file", "-i"])
        .arg(proxy)
        .args([
            "-map",
            "0:V:0",
            "-map",
            "0:a?",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-c",
            "copy",
            "-timecode",
            tc,
        ])
        .arg(&output)
        .output()?;
    ensure!(
        result.status.success(),
        "cannot stream-copy proxy with source timecode"
    );
    let copied = checked_video(&output, duration)?;
    ensure!(
        copied.timecode == source.timecode,
        "proxy timecode mismatch"
    );
    ensure!(
        copied.fps == cached.fps
            && copied.frames == cached.frames
            && copied.duration_ms == cached.duration_ms
            && copied.audio == cached.audio,
        "proxy timing or audio changed during stream copy"
    );
    Ok(name)
}

fn original(db: &Catalog, id: i64, root: &Path) -> Result<PathBuf> {
    let source = db
        .variants(id)?
        .into_iter()
        .find(|v| v.role == "original")
        .context("no catalogued original")?;
    let relative = Path::new(&source.path);
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "invalid relative path"
    );
    let mut path = root.to_owned();
    for part in relative {
        path.push(part);
        ensure!(!path.symlink_metadata()?.is_symlink(), "linked media path");
    }
    ensure!(
        path.metadata()?.len() == source.bytes as u64,
        "original size mismatch"
    );
    Ok(path)
}

fn still(db: &Catalog, cache: &Path, dir: &Path, shot: &Shot) -> Result<(PathBuf, Option<String>)> {
    let id = shot.asset;
    let full = shot.jpeg_digest.as_ref();
    let bytes = render::still_bytes(db, cache, shot)?;
    let label = shot
        .reveal
        .as_ref()
        .filter(|r| r.exif)
        .and_then(|_| cinebase_catalog::exposure_label(&bytes));
    let name = PathBuf::from(format!(
        "still-{id}-{}.png",
        if full.is_some() { "full" } else { "preview" }
    ));
    // Keep pixels and orientation, never copy camera metadata into the bundle.
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = image::ImageDecoder::orientation(&mut decoder)?;
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    image.save(dir.join(&name))?;
    Ok((name, label))
}

// A portable OTIO clip cannot describe the plan's piecewise speed curve.
// Bake timing alone, keeping the camera media in the same bin for reconform.
fn retimed(dir: &Path, index: usize, shot: &Shot, original: &Media) -> Result<Media> {
    let path = PathBuf::from(format!("retimed-{index}.mov"));
    let mut cmd = render::ffmpeg();
    render::input(&mut cmd, &original.path, shot.start_ms);
    let filter = format!(
        "setpts=PTS-STARTPTS,fps=30,tpad=stop_mode=clone:stop_duration=0.10{}",
        shot.retime_filter()
    );
    cmd.args([
        "-map",
        "0:V:0",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-an",
        "-vf",
        &filter,
        "-frames:v",
        &shot.play_frames().to_string(),
        "-c:v",
        "prores_ks",
        "-profile:v",
        "3",
        "-pix_fmt",
        "yuv422p10le",
        "-write_tmcd",
        "0",
    ])
    .arg(dir.join(&path));
    render::run(&mut cmd)?;
    render::check_frames(&dir.join(&path), shot.play_frames())?;
    Ok(Media {
        path,
        proxy: None,
        fps: Some("30/1".into()),
        timecode: None,
        duration_ms: None,
        indexed_duration_ms: None,
        day: original.day,
        event: original.event,
    })
}

fn digest(file: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn media_url(path: &Path) -> Result<String> {
    let mut url = if path.is_absolute() {
        String::from("file://")
    } else {
        String::new()
    };
    for byte in path.to_str().context("non-UTF8 media path")?.bytes() {
        if byte.is_ascii_alphanumeric() || b"/._~-".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(url)
}

impl Export {
    fn media(&self, db: &Catalog, dir: &Path, plan: &mut Plan) -> Result<BTreeMap<String, Media>> {
        let mut roots = BTreeMap::new();
        for arg in &self.source {
            let (name, root) = arg.split_once('=').context("use --source NAME=ROOT")?;
            ensure!(
                !root.is_empty() && roots.insert(name, fs::canonicalize(root)?).is_none(),
                "empty or duplicate source"
            );
        }
        let mut bins = BTreeMap::new();
        if let Some(trip) = self.trip {
            for event in db.trip_events(trip)?.events {
                for s in event.sources {
                    bins.insert(s.asset, (event.day, Some(event.id)));
                }
            }
        }
        let mut media = BTreeMap::new();
        for id in plan
            .shots
            .iter()
            .map(|s| s.asset)
            .chain(plan.audio.iter().map(|a| a.asset))
        {
            let item = db.get(id)?;
            if item.kind == "photo" || media.contains_key(&id.to_string()) {
                continue;
            }
            let root = roots
                .get(item.collection.as_str())
                .with_context(|| format!("missing --source for capture {id}"))?;
            let path =
                original(db, id, root).with_context(|| format!("original unavailable for {id}"))?;
            let duration = db.indexed_duration(id)? as u64;
            let info =
                checked_video(&path, duration).with_context(|| format!("check original {id}"))?;
            ensure!(
                !info.audio.is_empty() || !plan.audio.iter().any(|s| s.asset == id),
                "missing audio for {id}"
            );
            let proxy = self.cache.join(format!("{id}.mp4"));
            let proxy = if proxy.try_exists()? {
                Some(
                    prepare_proxy(&proxy, dir, id, duration, &info)
                        .with_context(|| format!("prepare proxy {id}"))?,
                )
            } else {
                None
            };
            let (day, event) = bins.get(&id).copied().unwrap_or_default();
            media.insert(
                id.to_string(),
                Media {
                    path,
                    proxy,
                    fps: info.fps,
                    timecode: info.timecode,
                    duration_ms: info.duration_ms,
                    indexed_duration_ms: Some(duration),
                    day,
                    event,
                },
            );
        }
        for shot in &mut plan.shots {
            if db.get(shot.asset)?.kind == "photo" {
                let (path, label) = still(db, &self.cache, dir, shot)?;
                if let Some(label) = label {
                    shot.subtitle = label;
                }
                let (day, event) = bins.get(&shot.asset).copied().unwrap_or_default();
                media.insert(
                    key(shot),
                    Media {
                        path,
                        proxy: None,
                        fps: None,
                        timecode: None,
                        duration_ms: None,
                        indexed_duration_ms: None,
                        day,
                        event,
                    },
                );
            }
        }
        Ok(media)
    }

    pub fn run(&self, db: &Catalog) -> Result<Value> {
        ensure!(!self.output.try_exists()?, "choose a new output directory");
        ensure!(
            !revision::composited(db, &self.cut)?,
            "composited graphics and routes require the original cut for editable export. Keep the composite MP4 as a reference"
        );
        let mut plan: Plan =
            revision::optional(&self.cut.join("edit.json"))?.context("missing edit")?;
        let revision = Revision::load(&self.cut, &plan)?;
        let schedule = plan.schedule(db)?;
        let total = schedule.frames;
        let parent = self
            .output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp = tempfile::tempdir_in(parent)?;
        let dir = tmp.path();
        #[cfg(unix)]
        fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        fs::write(dir.join(".gitignore"), "*\n")?;
        let mut media = self.media(db, dir, &mut plan)?;
        let stage = tempfile::tempdir_in(parent)?;
        let bed = revision::bed(
            &self.cut,
            &self.cache,
            stage.path(),
            &plan,
            total,
            self.music.as_deref(),
        )?;
        let verify = |media: &BTreeMap<String, Media>| -> Result<()> {
            if let Some(saved) = &revision {
                let inputs = Inputs::read(
                    db,
                    &self.cache,
                    &plan,
                    |id| {
                        if saved.masters {
                            media[&id.to_string()].path.clone()
                        } else {
                            self.cache.join(format!("{id}.mp4"))
                        }
                    },
                    bed.as_deref(),
                )?;
                ensure!(inputs == saved.inputs, "stale render inputs or music");
            }
            Ok(())
        };
        verify(&media)?;
        let mut tracks = Vec::new();
        let cleanup = crate::sound::cleanup::Profile::read(db, &self.cache, &plan)?;
        if let Some(saved) = &revision {
            ensure!(saved.inputs.cleanup == cleanup, "speech cleanup changed");
        }
        let stamps = plan.sound.stamps(&self.cache)?;
        for (bus, name) in [
            (Bus::Dialogue, "Dialogue"),
            (Bus::Ambience, "Ambience"),
            (Bus::Fx, "FX"),
            (Bus::Music, "Music"),
        ] {
            let file = format!("{name}.wav");
            render::mix_bus(
                &plan,
                crate::sound::cleanup::Speech {
                    cache: &self.cache,
                    profile: cleanup.as_ref(),
                },
                &dir.join(&file),
                &schedule,
                bus,
                bed.as_deref(),
                |id| media[&id.to_string()].path.clone(),
            )?;
            tracks.push(name);
        }
        ensure!(
            stamps == plan.sound.stamps(&self.cache)?,
            "sound changed during export"
        );
        let cards = revision::cards(db, &self.cut, &plan, revision.as_ref(), total)?;
        if !cards.is_empty() {
            fs::write(dir.join("speech.srt"), captions::subtitles(&cards))?;
        }
        let mut shots = Vec::new();
        for (index, shot) in plan.shots.iter().enumerate() {
            let at = schedule.cuts[index].start;
            let lut = tempfile::tempdir_in(parent)?;
            finishing::transform(shot, &self.cache, self.luts.as_deref(), lut.path())?;
            let cube = lut.path().join("transform.cube");
            let grade = if cube.is_file() {
                let file = format!("grade-{index}.cube");
                fs::rename(cube, dir.join(&file))?;
                Some(file)
            } else {
                None
            };
            let mut item = key(shot);
            if !shot.speed.is_empty() {
                let timed = retimed(dir, index, shot, &media[&item])?;
                item = format!("retimed-{index}");
                media.insert(item.clone(), timed);
            }
            shots.push(json!({"media":item,"at":at,"shot":shot,"lut":grade}));
        }
        let formats = crate::remotion::FORMATS;
        let overlay = revision.as_ref().and_then(|r| r.remotion.as_ref());
        for (name, size) in formats {
            let mut doc = offline(&plan, name, size, total, &media, &tracks, &shots)?;
            if let Some(layer) = overlay {
                layer.design.validate(total)?;
                layer.export(&self.cut, dir, name)?;
                doc["tracks"]["children"]
                    .as_array_mut()
                    .unwrap()
                    .insert(1, layer.design.track(name, true));
            }
            fs::write(
                dir.join(format!("{name}.otio")),
                serde_json::to_vec_pretty(&doc)?,
            )?;
        }
        let mut hashes = BTreeMap::new();
        for path in media
            .values()
            .flat_map(|m| std::iter::once(&m.path).chain(m.proxy.as_ref()))
            .filter(|p| p.is_absolute())
        {
            hashes.insert(path.clone(), digest(path)?);
        }
        for entry in fs::read_dir(dir)? {
            let file = entry?;
            hashes.insert(PathBuf::from(file.file_name()), digest(&file.path())?);
        }
        verify(&media)?;
        let mut manifest = json!({
            "version":1, "fps":FPS, "frames":total, "formats":BTreeMap::from(formats),
            "media":media, "shots":shots, "tracks":tracks, "sha256":hashes,
            "audio":plan.audio, "sound":plan.sound, "captions":!cards.is_empty()
        });
        if let Some(layer) = overlay {
            manifest["remotion"] = layer.design.placement();
        }
        fs::write(
            dir.join("handoff.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(dir.join("resolve.py"), include_str!("resolve/bridge.py"))?;
        ensure!(!self.output.try_exists()?, "output exists");
        fs::rename(dir, &self.output)?;
        Ok(json!({
            "frames":total, "fps":FPS, "shots":shots.len(), "stems":tracks,
            "music":bed.is_some(), "captions":cards.len(),
            "originals":media.values().filter(|m| m.path.is_absolute()).count(),
            "proxies":media.values().filter(|m| m.proxy.is_some()).count()
        }))
    }
}

fn key(shot: &Shot) -> String {
    if shot.jpeg_digest.is_some() {
        format!("{}-full", shot.asset)
    } else {
        shot.asset.to_string()
    }
}

fn offline(
    plan: &Plan,
    name: &str,
    size: [u32; 2],
    total: u32,
    media: &BTreeMap<String, Media>,
    tracks: &[&str],
    shots: &[Value],
) -> Result<Value> {
    let mut doc = timeline::timeline(plan, name, total);
    doc["metadata"]["size"] = json!(size);
    let children = doc["tracks"]["children"].as_array_mut().unwrap();
    children.truncate(1);
    let video = &mut children[0]["children"];
    for (i, s) in plan.shots.iter().enumerate() {
        let source = &media[shots[i]["media"]
            .as_str()
            .context("missing shot reference")?];
        let file = media_url(&source.path)?;
        let mut clip = timeline::clip(&file, s.play_frames(), json!({"cinebase":shots[i]}));
        let origin = match (&source.timecode, &source.fps) {
            (Some(tc), Some(rate)) => source_origin(tc, rate)?,
            _ => 0.,
        };
        if let Some(ms) = source.duration_ms {
            clip["source_range"]["start_time"]["value"] =
                json!(origin + s.start_ms as f64 * FPS as f64 / 1000.);
            let range = &mut clip["media_references"]["DEFAULT_MEDIA"]["available_range"];
            range["start_time"]["value"] = json!(origin);
            range["duration"]["value"] = json!(ms as f64 * FPS as f64 / 1000.);
        }
        let mut marker = timeline::range(1);
        marker["start_time"] = clip["source_range"]["start_time"].clone();
        clip["markers"] = json!([{
            "OTIO_SCHEMA":"Marker.2", "name":s.title, "color":"BLUE", "marked_range":marker,
            "metadata":{"subtitle":s.subtitle}, "comment":s.subtitle
        }]);
        video[i] = clip;
    }
    for name in tracks {
        let mut track = timeline::track(
            "Audio",
            vec![timeline::clip(&format!("{name}.wav"), total, json!({}))],
        );
        track["name"] = json!(name);
        children.push(track);
    }
    Ok(doc)
}
