use crate::{
    edit::{FPS, Look, Plan, Shot},
    sound::SAMPLES,
    timeline, titles,
};
use ab_glyph::FontArc;
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, probe};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
#[group(id = "RenderOptions")]
pub struct Render {
    pub plan: PathBuf,
    /// Prepared ID.mp4 proxies and ID.jpg stills
    pub cache: PathBuf,
    /// New directory for previews and the editable bundle
    pub output: PathBuf,
    /// Use validated local ID.mp4 originals instead of proxies
    #[arg(long)]
    pub masters: Option<PathBuf>,
    #[arg(long)]
    pub font: Option<PathBuf>,
    /// Zero-based face in a font collection
    #[arg(long, default_value_t = 0)]
    pub face: u32,
    /// Optional local audio bed at mix level
    #[arg(long)]
    pub music: Option<PathBuf>,
    /// Trusted directory containing the plan's named .cube files
    #[arg(long)]
    pub luts: Option<PathBuf>,
    #[arg(long)]
    pub hd: bool,
    /// Apply current Studio source overrides to this plan
    #[arg(long)]
    pub finish: bool,
}

pub(crate) fn verified_lut(root: &Path, name: &str, hash: &str) -> Result<Vec<u8>> {
    let path = root.join(format!("{name}.cube"));
    ensure!(crate::edit::valid_name(name), "invalid LUT name");
    let data = fs::read(&path).with_context(|| format!("read LUT {name}"))?;
    ensure!(
        format!("{:x}", Sha256::digest(&data)) == hash,
        "LUT checksum mismatch for {name}"
    );
    Ok(data)
}

pub(crate) fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-xerror"]);
    cmd
}

pub(crate) fn input(cmd: &mut Command, path: &Path, start: i64) {
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-ss",
        &format!("{:.3}", start as f64 / 1000.),
        "-i",
    ])
    .arg(path);
}

// An empty stream never reaches atrim when FFmpeg loops the input indefinitely.
pub(crate) fn require_audio(path: &Path, wav: bool) -> Result<()> {
    let mut cmd = ffmpeg();
    if wav {
        cmd.args(["-f", "wav"]);
    }
    input(&mut cmd, path, 0);
    let sample = cmd
        .args([
            "-map",
            "0:a:0",
            "-frames:a",
            "1",
            "-ac",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .output()?;
    ensure!(
        sample.status.success() && !sample.stdout.is_empty(),
        "expected decodable audio samples"
    );
    Ok(())
}

pub(crate) fn run(cmd: &mut Command) -> Result<()> {
    let output = cmd.output()?;
    ensure!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn chapters(plan: &Plan) -> Option<String> {
    let mut at = 0;
    let mut markers = vec![];
    for s in &plan.shots {
        if !s.title.trim().is_empty() {
            markers.push((at, s.title.trim()))
        }
        at += s.play_frames();
    }
    if markers.len() < 2 || at < 60 * FPS {
        return None;
    }
    let mut meta = String::from(";FFMETADATA1\n");
    for (i, (start, name)) in markers.iter().enumerate() {
        let end = markers.get(i + 1).map_or(at, |m| m.0);
        let mut title = String::new();
        for c in name.chars() {
            if matches!(c, '\\' | '=' | ';' | '#') {
                title.push('\\')
            }
            title.push(if c.is_control() { ' ' } else { c });
        }
        meta.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/{FPS}\nSTART={start}\nEND={end}\ntitle={title}\n"
        ));
    }
    Some(meta)
}

pub(crate) struct Resources<'a> {
    pub(crate) overlay: Option<&'a crate::remotion::Design>,
    pub(crate) font: Option<&'a FontArc>,
    pub(crate) stills: &'a Path,
    pub(crate) short_cuts: bool,
}

// Concat stores whole microseconds. Round absolute cut points to avoid cumulative drift.
pub(crate) fn concat_entry(file: &str, at: u32, frames: u32) -> String {
    let micros = |frame| (u64::from(frame) * 1_000_000 + u64::from(FPS / 2)) / u64::from(FPS);
    let duration = micros(at + frames) - micros(at);
    format!(
        "file '{file}'\nduration {}.{:06}\n",
        duration / 1_000_000,
        duration % 1_000_000
    )
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Bus {
    Mix,
    Dialogue,
    Ambience,
    Fx,
    Music,
}

pub(crate) fn still_bytes(db: &Catalog, cache: &Path, shot: &Shot) -> Result<Vec<u8>> {
    still_bytes_in(db, cache, &cache.join("finishes"), shot)
}

pub(crate) fn still_bytes_in(
    db: &Catalog,
    cache: &Path,
    stills: &Path,
    shot: &Shot,
) -> Result<Vec<u8>> {
    let id = shot.asset;
    let cached = cache.join(format!("{id}.jpg"));
    if let Some(digest) = &shot.jpeg_digest {
        finished_jpeg(stills, id, digest)
            .with_context(|| format!("check the exact Lightroom JPEG at CACHE/finishes/{id}.jpg"))
    } else if cached.is_file() && db.export_digest(id)?.is_none() {
        ensure!(cached.symlink_metadata()?.is_file(), "linked still");
        Ok(fs::read(cached)?)
    } else {
        db.studio_image(id)?.context("missing indexed still")
    }
}

pub(crate) fn finished_jpeg(root: &Path, id: i64, digest: &str) -> Result<Vec<u8>> {
    let source = root.join(format!("{id}.jpg"));
    let meta = source.symlink_metadata()?;
    ensure!(
        root.symlink_metadata()?.is_dir() && meta.is_file() && meta.len() <= 128 * 1024 * 1024,
        "invalid JPEG source"
    );
    let bytes = fs::read(source)?;
    ensure!(
        bytes.starts_with(&[255, 216]) && format!("{:x}", Sha256::digest(&bytes)) == digest,
        "JPEG changed"
    );
    Ok(bytes)
}

impl Render {
    pub(crate) fn viewfinder(plan: &Plan, i: usize) -> bool {
        plan.shots
            .get(i + 1)
            .and_then(|next| next.reveal.as_ref())
            .is_some_and(|r| r.viewfinder)
    }

    fn source(&self, id: i64) -> PathBuf {
        self.masters
            .as_ref()
            .unwrap_or(&self.cache)
            .join(format!("{id}.mp4"))
    }

    pub(crate) fn validate_sources(&self, db: &Catalog, plan: &Plan) -> Result<()> {
        if let Some(bed) = &self.music {
            ensure!(
                bed.symlink_metadata()?.is_file(),
                "expected regular music file"
            );
        }
        let mut checked = std::collections::HashSet::new();
        for id in plan
            .shots
            .iter()
            .map(|s| s.asset)
            .chain(plan.audio.iter().map(|s| s.asset))
        {
            if !checked.insert(id) {
                continue;
            }
            let item = db.get(id)?;
            if item.kind == "photo" {
                continue;
            }
            let path = self.source(id);
            let metadata = path.symlink_metadata()?;
            ensure!(metadata.is_file(), "expected regular video input for {id}");
            if self.masters.is_some() {
                ensure!(
                    metadata.len() == item.bytes as u64,
                    "original size mismatch for {id}"
                );
            }
            let meta = probe(&path, "video")?;
            let duration = meta.duration_ms.context("no video duration")?;
            ensure!(
                duration.abs_diff(db.indexed_duration(id)? as u64) <= 70,
                "source timing mismatch for {id}"
            );
            if plan.audio.iter().any(|a| a.asset == id) {
                ensure!(
                    !meta.audio.is_empty(),
                    "no audio for {id}, remove its audio event"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn mix(
        &self,
        plan: &Plan,
        dir: &Path,
        schedule: &crate::timing::Schedule,
        profile: Option<&crate::sound::cleanup::Profile>,
    ) -> Result<()> {
        mix_bus(
            plan,
            crate::sound::cleanup::Speech {
                cache: &self.cache,
                profile,
            },
            &dir.join("mix.wav"),
            schedule,
            Bus::Mix,
            self.music.as_deref(),
            |id| self.source(id),
        )
    }
}

pub(crate) fn mix_bus(
    plan: &Plan,
    speech: crate::sound::cleanup::Speech<'_>,
    dest: &Path,
    schedule: &crate::timing::Schedule,
    bus: Bus,
    music: Option<&Path>,
    source: impl Fn(i64) -> PathBuf,
) -> Result<()> {
    let cache = speech.cache;
    let mut processed = Vec::new();
    let mut add_speech = |cmd: &mut Command, event, path: &Path, start, frames| -> Result<bool> {
        if let Some(file) = speech.prepare(event, path, start, frames)? {
            cmd.args(["-f", "f32le", "-ar", "48000", "-ac", "1"]);
            input(cmd, file.path(), 0);
            processed.push(file);
            return Ok(true);
        }
        Ok(false)
    };
    let includes = |kind| bus == Bus::Mix || bus == kind;
    let mut cmd = ffmpeg();
    let mut filters = Vec::new();
    let mut pads = String::new();
    let total = schedule.frames;
    for (index, (s, range)) in plan.audio.iter().zip(&schedule.audio).enumerate() {
        if !includes(if s.speech {
            Bus::Dialogue
        } else {
            Bus::Ambience
        }) {
            continue;
        }
        let i = filters.len();
        let path = source(s.asset);
        if !s.speech
            || !add_speech(
                &mut cmd,
                Some(index),
                &path,
                s.start_ms as u64 * 48,
                s.frames,
            )?
        {
            input(&mut cmd, &path, s.start_ms);
        }
        let at = range.start;
        let d = (range.end - at) as f64 / FPS as f64;
        let ramp = (d * 0.15).min(if s.speech { 0.03 } else { 0.24 });
        let cleanup = plan.sound.filters(s.speech);
        let delay = at * SAMPLES;
        let source_d = s.frames as f64 / FPS as f64;
        let speed = audio_speed(i, &schedule.clock.parts(s.at_frame, s.frames));
        filters.push(format!("[{i}:a:0]atrim=duration={source_d},asetpts=PTS-STARTPTS,{cleanup}aresample=48000,aformat=channel_layouts=stereo,{speed}volume={}dB,afade=t=in:d={ramp},afade=t=out:st={}:d={ramp},adelay={delay}S:all=1[a{i}]",s.gain_db,d-ramp));
        pads.push_str(&format!("[a{i}]"));
    }
    let seconds = total as f64 / FPS as f64;
    if let Some(path) = music.filter(|_| includes(Bus::Music)) {
        input(&mut cmd, path, 0);
        let start = (seconds - 1.2).max(0.);
        filters.push(format!("[{}:a:0]atrim=duration={seconds},asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,afade=t=out:st={start}:d={}[bed]",filters.len(),seconds-start));
        pads.push_str("[bed]");
    }
    let stamps = plan.sound.stamps(cache)?;
    for (layer, range) in plan.sound.layers.iter().zip(&schedule.layers) {
        if !includes(if layer.ambient {
            Bus::Ambience
        } else {
            Bus::Fx
        }) {
            continue;
        }
        let i = filters.len();
        let path = cache.join("sounds").join(&layer.file);
        require_audio(&path, true)?;
        if layer.ambient {
            cmd.args(["-stream_loop", "-1"]);
        }
        cmd.args(["-f", "wav"]);
        input(&mut cmd, &path, 0);
        let at = range.start;
        let samples = (range.end - at) * SAMPLES;
        let delay = at * SAMPLES;
        let fade = (samples / 4).min(if layer.ambient { 12000 } else { 240 });
        filters.push(format!("[{i}:a:0]aresample=48000,aformat=channel_layouts=stereo,atrim=end_sample={samples},asetpts=N/SR/TB,volume={}dB,afade=t=in:ns={fade},afade=t=out:ss={}:ns={fade},adelay={delay}S:all=1[a{i}]",layer.gain_db,samples-fade));
        pads.push_str(&format!("[a{i}]"));
    }
    if let Some(voice) = plan
        .sound
        .voice
        .as_ref()
        .filter(|_| includes(Bus::Dialogue))
    {
        let i = filters.len();
        let path = voice.path(cache);
        let mut start = voice.start_frame * SAMPLES;
        if add_speech(&mut cmd, None, &path, start.into(), voice.frames)? {
            start = 0;
        } else {
            cmd.args(["-f", "wav"]);
            input(&mut cmd, &path, 0);
        }
        let end = start + voice.frames * SAMPLES;
        let delay = voice.at_frame * SAMPLES;
        let gain = voice.gain_db;
        let fade_out = end - start - 240;
        filters.push(format!("[{i}:a:0]atrim=start_sample={start}:end_sample={end},asetpts=N/SR/TB,pan=stereo|c0=c0|c1=c0,volume={gain}dB,afade=t=in:ns=240,afade=t=out:ss={fade_out}:ns=240,adelay={delay}S:all=1[a{i}]"));
        pads.push_str(&format!("[a{i}]"));
    }
    for (shot, cut) in plan.shots.iter().zip(&schedule.cuts) {
        if includes(Bus::Fx) && shot.reveal.as_ref().is_some_and(|r| r.shutter) {
            let i = filters.len();
            let delay = cut.start * SAMPLES;
            filters.push(format!("anoisesrc=color=white:seed=59:r=48000:d=0.11,highpass=f=1800,volume='0.18*(exp(-95*t)+if(gte(t,0.055),exp(-110*(t-0.055)),0))':eval=frame,adelay={delay}S:all=1[click{i}]"));
            pads.push_str(&format!("[click{i}]"));
        }
    }
    let n = filters.len();
    if n == 0 {
        filters.push("anullsrc=r=48000:cl=stereo[mix]".into());
    } else {
        // Pin the sample clock before trimming. loudnorm negotiates 192 kHz upstream.
        filters.push(format!("{pads}amix=inputs={n}:normalize=0:duration=longest,alimiter=limit=0.94:level=false:latency=true,aformat=sample_rates=48000,apad[mix]"));
    }
    let samples = total * SAMPLES;
    let master = plan
        .sound
        .target_lufs
        .filter(|_| bus == Bus::Mix)
        .map_or_else(String::new, |target| {
            format!(
                ",loudnorm=I={target}:TP=-2:LRA=9,aresample=48000,apad,atrim=end_sample={samples}"
            )
        });
    filters.push(format!("[mix]atrim=end_sample={samples}{master}[out]"));
    cmd.args([
        "-filter_complex",
        &filters.join(";"),
        "-map",
        "[out]",
        "-ar",
        "48000",
        "-ac",
        "2",
        "-c:a",
        "pcm_s16le",
    ])
    .arg(dest);
    run(&mut cmd)?;
    ensure!(
        plan.sound.stamps(cache)? == stamps,
        "sound library changed during render"
    );
    Ok(())
}

impl Render {
    pub(crate) fn segment(
        &self,
        db: &Catalog,
        s: &Shot,
        out: &Path,
        dimensions: (u32, u32),
        resources: &Resources<'_>,
        viewfinder: bool,
    ) -> Result<()> {
        let (w, h) = dimensions;
        let photo = db.get(s.asset)?.kind == "photo";
        let mut cmd = ffmpeg();
        let scratch = tempfile::tempdir()?;
        let mut decorated = s.clone();
        if photo {
            let jpg = self.cache.join(format!("{}.jpg", s.asset));
            let path = if let Some(digest) = &s.jpeg_digest {
                let bytes = finished_jpeg(resources.stills, s.asset, digest)?;
                if s.reveal.as_ref().is_some_and(|r| r.exif)
                    && let Some(label) = cinebase_catalog::exposure_label(&bytes)
                {
                    decorated.subtitle = label;
                }
                let still = scratch.path().join("finish.jpg");
                fs::write(&still, bytes)?;
                still
            } else if jpg.is_file() && db.export_digest(s.asset)?.is_none() {
                jpg
            } else {
                let still = scratch.path().join("photo.jpg");
                fs::write(&still, db.studio_image(s.asset)?.context("missing photo")?)?;
                still
            };
            cmd.args(["-protocol_whitelist", "file", "-i"]).arg(path);
        } else {
            input(
                &mut cmd,
                &std::path::absolute(self.source(s.asset))?,
                s.start_ms,
            );
            crate::finishing::transform(s, &self.cache, self.luts.as_deref(), scratch.path())?;
            cmd.current_dir(scratch.path());
        }
        let mut chain = video_filter(s, w, h, photo);
        let duration = s.play_frames() as f64 / FPS as f64;
        if viewfinder {
            let start = (duration - 1.2).max(0.);
            for rect in [
                "iw*0.06:ih*0.06:iw*0.88:ih*0.88",
                "iw*0.46:ih*0.46:iw*0.08:ih*0.08",
            ] {
                chain.push_str(&format!(
                    ",drawbox={rect}:white@0.8:3:enable='gte(t,{start})'"
                ));
            }
        }
        if s.reveal.as_ref().is_some_and(|r| r.shutter) {
            chain.push_str(",fade=t=in:color=white:d=0.13");
        }
        let s = &decorated;
        if !s.title.is_empty() || !s.subtitle.is_empty() {
            let png = scratch.path().join("text.png");
            titles::overlay(
                resources.font.context("--font required for titles")?,
                s,
                w,
                h,
            )
            .save(&png)?;
            cmd.args(["-loop", "1", "-framerate", "30", "-i"]).arg(png);
            let fade = 0.32_f64.min(duration / 3.);
            chain.push_str(&format!("[base];[1:v]format=rgba,fade=t=in:alpha=1:d={fade},fade=t=out:alpha=1:st={}:d={fade}[text];[base][text]overlay=shortest=1",duration-fade));
        }
        if s.fade_out {
            let ramp = 0.65_f64.min(duration);
            chain.push_str(&format!(",fade=t=out:st={}:d={ramp}", duration - ramp));
        }
        // A one- or two-frame segment cannot carry x264's two-frame reorder delay.
        // Use the same decode clock across the entire stream-copy sequence.
        if resources.short_cuts {
            cmd.args(["-bf", "0"]);
        }
        cmd.args([
            "-filter_complex",
            &format!("[0:V:0]{chain},format=yuv420p[out]"),
            "-map",
            "[out]",
            "-an",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-write_tmcd",
            "0",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "17",
            "-r",
            "30",
            "-frames:v",
            &s.play_frames().to_string(),
            "-video_track_timescale",
            "30000",
            "-color_range",
            "tv",
            "-chroma_sample_location",
            "left",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ])
        .arg(std::path::absolute(out)?);
        run(&mut cmd)?;
        check_frames(out, s.play_frames())
    }

    fn sequence(
        &self,
        db: &Catalog,
        plan: &Plan,
        dir: &Path,
        name: &str,
        schedule: &crate::timing::Schedule,
        resources: &Resources<'_>,
    ) -> Result<()> {
        let total = schedule.frames;
        let dimensions = crate::remotion::dimensions(name, self.hd).into();
        let shots = dir.join(name);
        fs::create_dir(&shots)?;
        let mut list = String::new();
        for (i, s) in plan.shots.iter().enumerate() {
            let file = format!("{i:03}.mp4");
            let viewfinder = Self::viewfinder(plan, i);
            self.segment(db, s, &shots.join(&file), dimensions, resources, viewfinder)
                .with_context(|| format!("render {name} shot {i}, capture {}", s.asset))?;
            let cut = &schedule.cuts[i];
            list.push_str(&concat_entry(&file, cut.start, cut.end - cut.start));
        }
        fs::write(shots.join("clips.txt"), list)?;
        let mut cmd = ffmpeg();
        let dest = dir.join(format!("{name}.mp4"));
        cmd.args(["-f", "concat", "-safe", "1", "-i"])
            .arg(shots.join("clips.txt"))
            .arg("-i")
            .arg(dir.join("mix.wav"));
        let meta = chapters(plan);
        if let Some(meta) = &meta {
            let path = dir.join("chapters.ffmeta");
            fs::write(&path, meta)?;
            cmd.args(["-f", "ffmetadata", "-i"]).arg(path);
        }
        if let Some(design) = resources.overlay {
            design.composite(&mut cmd, dir, name, if meta.is_some() { 3 } else { 2 });
        } else {
            cmd.args(["-map", "0:v", "-c:v", "copy"]);
        }
        if meta.is_some() {
            cmd.args(["-map_chapters", "2"]);
        }
        cmd.args([
            "-map",
            "1:a",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
        ])
        .arg(&dest);
        run(&mut cmd)?;
        check_frames(&dest, total)?;
        let mut doc = timeline::timeline(plan, name, total);
        if let Some(design) = resources.overlay {
            doc["tracks"]["children"]
                .as_array_mut()
                .unwrap()
                .insert(1, design.track(name, false));
        }
        fs::write(
            dir.join(format!("{name}.otio")),
            serde_json::to_vec_pretty(&doc)?,
        )?;
        Ok(())
    }

    pub fn render(self, db: &Catalog) -> Result<serde_json::Value> {
        let stills = self.cache.join("finishes");
        self.render_with_stills(db, &stills)
    }

    pub fn render_with_stills(self, db: &Catalog, stills: &Path) -> Result<serde_json::Value> {
        self.render_bundle(db, stills, None)
    }

    pub fn render_with_overlay(self, db: &Catalog, path: &Path) -> Result<serde_json::Value> {
        let stills = self.cache.join("finishes");
        self.render_bundle(db, &stills, Some(crate::remotion::Input::File(path)))
    }

    pub(crate) fn render_bundle(
        self,
        db: &Catalog,
        stills: &Path,
        overlay: Option<crate::remotion::Input<'_>>,
    ) -> Result<serde_json::Value> {
        use crate::revision::{self, Inputs, Revision};
        let mut plan: Plan = revision::optional(&self.plan)?.context("missing edit plan")?;
        let schedule = plan.schedule(db)?;
        let total = schedule.frames;
        use crate::remotion::{Design, Input};
        let (design, fingerprint) = match overlay {
            None => (None, None),
            Some(Input::File(path)) => (Some(Design::read(path, total)?), None),
            Some(Input::Studio(choice)) => {
                choice.design.validate(total)?;
                (Some(choice.design), Some(choice.fingerprint))
            }
        };
        let mut saved_captions = None;
        if self.plan.file_name().is_some_and(|s| s == "edit.json") {
            let dir = self.plan.parent().context("missing bundle directory")?;
            ensure!(
                !revision::composited(db, dir)?,
                "render the original cut before compositing"
            );
            if let Some(saved) = Revision::load(dir, &plan)? {
                ensure!(
                    saved.remotion.is_none(),
                    "render the original plan before applying Remotion"
                );
                saved_captions = Some(revision::cards(db, dir, &plan, Some(&saved), total)?);
                let root = if saved.masters {
                    self.masters.as_ref().context("missing --masters")?
                } else {
                    &self.cache
                };
                let current = Inputs::read(
                    db,
                    &self.cache,
                    &plan,
                    |id| root.join(format!("{id}.mp4")),
                    self.music.as_deref(),
                )?;
                ensure!(saved.inputs == current, "stale render inputs or music");
            }
        }
        if self.finish {
            crate::finishing::attach(
                db,
                &self.cache,
                &mut plan,
                &crate::finishing::load(&self.cache)?,
            )?;
            plan.validate(db)?;
        }
        ensure!(
            !self.output.try_exists()?,
            "output exists, choose another revision"
        );
        self.validate_sources(db, &plan)?;
        crate::finishing::resolve(db, &mut plan, &self.cache, self.luts.as_deref())?;
        let font = self
            .font
            .as_ref()
            .map(|p| titles::load(p, self.face))
            .transpose()?;
        let parent = self
            .output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let tmp = tempfile::tempdir_in(parent)?;
        let inputs = || {
            Inputs::read(
                db,
                &self.cache,
                &plan,
                |id| self.source(id),
                self.music.as_deref(),
            )
        };
        let mut revision = Revision::new(db, &plan, inputs()?, self.masters.is_some(), self.hd)?;
        if let Some(cards) = saved_captions {
            revision.captions = cards;
        }
        if let Some(design) = design {
            let props = design.props(db, &self.cache, &plan, stills, &revision.captions)?;
            if let Some(expected) = &fingerprint {
                ensure!(
                    &revision::digest((&design, &props))? == expected,
                    "stale template"
                );
            }
            let layer = crate::remotion::Layer::prepare(
                design,
                &props,
                tmp.path(),
                self.hd,
                fingerprint.is_some(),
            )?;
            revision.attach(&plan, layer)?;
        }
        self.mix(
            &plan,
            tmp.path(),
            &schedule,
            revision.inputs.cleanup.as_ref(),
        )?;
        let resources = Resources {
            overlay: revision.remotion.as_ref().map(|layer| &layer.design),
            font: font.as_ref(),
            stills,
            short_cuts: plan.shots.iter().any(|shot| shot.play_frames() < 3),
        };
        for name in ["vertical", "landscape"] {
            self.sequence(db, &plan, tmp.path(), name, &schedule, &resources)?;
        }
        let comparison = revision
            .inputs
            .cleanup
            .as_ref()
            .is_some_and(|p| p.state == crate::sound::cleanup::State::Ready);
        if comparison {
            mix_bus(
                &plan,
                crate::sound::cleanup::Speech {
                    cache: &self.cache,
                    profile: None,
                },
                &tmp.path().join("bypass.wav"),
                &schedule,
                Bus::Mix,
                self.music.as_deref(),
                |id| self.source(id),
            )?;
        }
        let quality =
            crate::sound::quality::save(tmp.path(), &plan, &revision, comparison, &self.cache)?;
        ensure!(inputs()? == revision.inputs, "render inputs changed");
        revision.save(tmp.path())?;
        fs::write(
            tmp.path().join("edit.json"),
            serde_json::to_vec_pretty(&plan)?,
        )?;
        ensure!(!self.output.try_exists()?, "output exists");
        fs::rename(tmp.path(), &self.output)?;
        Ok(
            serde_json::json!({"frames":total,"fps":FPS,"shots":plan.shots.len(),"output":self.output,"speech_cleanup":revision.inputs.cleanup,"mix_quality":quality}),
        )
    }
}

fn audio_speed(i: usize, parts: &[crate::timing::Span]) -> String {
    if parts.iter().all(|s| s.source == s.output) {
        return String::new();
    }
    let mut start = 0;
    let mut inputs = String::new();
    let mut outputs = String::new();
    let mut filters = String::new();
    let mut count = 0;
    for s in parts {
        let end = start + s.source * SAMPLES;
        if s.output != 0 {
            let samples = s.output * SAMPLES;
            let rate = (48000 * s.source + s.output / 2) / s.output;
            inputs.push_str(&format!("[p{i}_{count}]"));
            outputs.push_str(&format!("[q{i}_{count}]"));
            filters.push_str(&format!(";[p{i}_{count}]atrim=start_sample={start}:end_sample={end},asetpts=N/SR/TB,asetrate={rate},aresample=48000,apad,atrim=end_sample={samples},asetpts=N/SR/TB[q{i}_{count}]"));
            count += 1;
        }
        start = end;
    }
    format!("asplit={count}{inputs}{filters};{outputs}concat=n={count}:v=0:a=1,")
}

pub(crate) fn check_frames(path: &Path, frames: u32) -> Result<()> {
    let m = probe(path, "video")?;
    ensure!(
        m.frames == Some(frames.into())
            && m.duration_ms
                .is_some_and(|d| d.abs_diff(u64::from(frames) * 1000 / u64::from(FPS)) <= 3),
        "unexpected frame count or duration for {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn video_filter(s: &Shot, w: u32, h: u32, photo: bool) -> String {
    if photo && s.fit {
        return format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x141518,setsar=1,zoompan=z=1:d={}:s={w}x{h}:fps=30,scale=out_range=tv,format=yuv420p",
            s.frames
        );
    }
    let curve = s
        .finish
        .as_ref()
        .filter(|_| w < h)
        .and_then(|f| f.curve.split_first());
    let (&focus, pan) = curve.unwrap_or((&s.focus_x, &s.pan));
    let mut left = focus;
    let mut x = left.to_string();
    for (i, right) in pan.iter().enumerate() {
        x.push_str(&format!(
            "+({})*clip(n*{}/{}-{i},0,1)",
            right - left,
            pan.len(),
            (s.frames - 1).max(1)
        ));
        left = *right;
    }
    let y = s.focus_y;
    let scale = if photo { 2 } else { 1 };
    let (a, b) = (w * scale, h * scale);
    let mut chain = format!(
        "scale={a}:{b}:force_original_aspect_ratio=increase:flags=lanczos,crop={a}:{b}:'clip(iw*({x})-ow/2,0,iw-ow)':'clip(ih*{y}-oh/2,0,ih-oh)',setsar=1"
    );
    if photo {
        chain.push_str(&format!(",zoompan=z='1+{}*on/{}':x='(iw-iw/zoom)*{x}':y='(ih-ih/zoom)*{y}':d={}:s={w}x{h}:fps=30,scale=out_range=tv,format=yuv420p",s.zoom_to-1.,(s.frames-1).max(1),s.frames));
    } else {
        if s.finish.as_ref().is_some_and(|f| f.settings.stabilize) {
            chain.insert_str(0, "deshake=edge=mirror,");
        }
        chain.insert_str(
            0,
            "setpts=PTS-STARTPTS,fps=30,tpad=stop_mode=clone:stop_duration=0.10,",
        );
    }
    chain.push_str(&s.retime_filter());
    let look = s.finish.as_ref().map_or(&s.look, |f| &f.settings.look);
    if *look == Look::LogPreview {
        chain.push_str(",eq=contrast=1.48:brightness=0.024:saturation=1.45:gamma=1.09");
    }
    if matches!(look, Look::Lut { .. }) {
        chain.push_str(",format=gbrp16le,lut3d=file=transform.cube:interp=tetrahedral");
    }
    if s.exposure != 0. {
        chain.push_str(&format!(",exposure=exposure={}", s.exposure));
    }
    if let Some([r, g, b]) = s
        .finish
        .as_ref()
        .and_then(|f| f.gains)
        .filter(|v| *v != [1.; 3])
    {
        chain.push_str(&format!(
            ",format=gbrp16le,colorchannelmixer=rr={r}:gg={g}:bb={b}"
        ));
    }
    chain
}
#[cfg(test)]
mod audio_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_bounds_and_metadata_escaping() {
        let plan: Plan =
            serde_json::from_value(serde_json::json!({"version":1,"name":"Travel","shots":[
                {"asset":1,"start_ms":0,"frames":60,"title":"Coast = north; #1"},
                {"asset":2,"start_ms":0,"frames":840},
                {"asset":3,"start_ms":0,"frames":900,"title":"Second\n[CHAPTER]"}
            ]}))
            .unwrap();
        let text = chapters(&plan).unwrap();
        assert_eq!(text.matches("\n[CHAPTER]\n").count(), 2);
        assert!(text.contains("START=0\nEND=900\ntitle=Coast \\= north\\; \\#1"));
        assert!(text.contains("START=900\nEND=1800\ntitle=Second [CHAPTER]"));
    }

    #[test]
    fn verify_transform_before_rendering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display.cube");
        fs::write(&path, "LUT_3D_SIZE 2\n").unwrap();
        let Look::Lut { name, sha256 } = Look::from_lut(&path).unwrap() else {
            panic!("missing LUT")
        };
        assert_eq!(name, "display");
        assert!(verified_lut(dir.path(), &name, &sha256).is_ok());
        fs::write(&path, "changed").unwrap();
        assert!(verified_lut(dir.path(), &name, &sha256).is_err());
    }
}
