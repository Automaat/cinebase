use crate::{edit::FPS, revision, timeline};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn run_renderer(command: &mut Command) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let mut child = command
        .spawn()
        .context("Remotion requires local Node and mise run remotion-setup")?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "Remotion failed. Check Node and run mise run remotion-setup"
            );
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(330) {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                use rustix::process::{Pid, Signal, kill_process_group};
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
            }
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("Remotion render timed out");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Serialize, Deserialize)]
enum Composition {
    Progress,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Color {
    Amber,
    White,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    composition: Composition,
    color: Color,
    pub start: u32,
    pub end: u32,
}

pub fn dimensions(name: &str, hd: bool) -> [u32; 2] {
    let (w, h) = if hd { (1080, 1920) } else { (720, 1280) };
    if name == "vertical" { [w, h] } else { [h, w] }
}

pub const FORMATS: [(&str, [u32; 2]); 2] =
    [("vertical", [2160, 3840]), ("landscape", [3840, 2160])];

pub fn filename(name: &str, resolve: bool) -> String {
    let target = if resolve { "4k" } else { "preview" };
    format!("remotion-{name}-{target}.mov")
}

pub fn present(dir: &Path) -> Result<bool> {
    for (name, _) in FORMATS {
        for resolve in [false, true] {
            match dir.join(filename(name, resolve)).symlink_metadata() {
                Ok(_) => return Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(false)
}

impl Design {
    pub fn read(path: &Path, frames: u32) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 4096,
            "expected a small local overlay JSON"
        );
        let design: Self =
            serde_json::from_slice(&fs::read(path)?).context("invalid Remotion design")?;
        design.validate(frames)?;
        Ok(design)
    }

    pub fn validate(&self, frames: u32) -> Result<()> {
        ensure!(
            self.start < self.end && self.end <= frames && self.end - self.start <= 300,
            "Remotion needs 1–300 output frames within the cut"
        );
        Ok(())
    }

    fn render(&self, path: &Path, [width, height]: [u32; 2]) -> Result<()> {
        let frames = self.end - self.start;
        let props = json!({"composition":self.composition,"color":self.color,
            "width":width,"height":height,"fps":FPS,"frames":frames});
        let module = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("remotion");
        let scratch = tempfile::tempdir()?;
        run_renderer(
            Command::new("node")
                .current_dir(module)
                .env("TMPDIR", scratch.path())
                .env_remove("NODE_OPTIONS")
                .args(["--max-old-space-size=1024", "render.ts"])
                .arg(props.to_string())
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )?;
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,profile,pix_fmt,width,height,r_frame_rate,nb_frames",
                "-of",
                "json",
            ])
            .arg(path)
            .output()?;
        let info: Value = serde_json::from_slice(&probe.stdout)?;
        let stream = &info["streams"][0];
        ensure!(
            probe.status.success()
                && info["streams"].as_array().is_some_and(|s| s.len() == 1)
                && stream["codec_name"] == "prores"
                && stream["profile"] == "4444"
                && stream["pix_fmt"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("yuva444p"))
                && stream["width"] == width
                && stream["height"] == height
                && stream["r_frame_rate"] == format!("{FPS}/1")
                && stream["nb_frames"].as_str().and_then(|n| n.parse().ok()) == Some(frames),
            "invalid Remotion alpha video"
        );
        Ok(())
    }

    pub fn track(&self, name: &str, resolve: bool) -> Value {
        let mut clips = Vec::new();
        if self.start > 0 {
            clips.push(json!({"OTIO_SCHEMA":"Gap.1","source_range":timeline::range(self.start)}));
        }
        clips.push(timeline::clip(
            &filename(name, resolve),
            self.end - self.start,
            json!({"remotion":self}),
        ));
        let mut track = timeline::track("Video", clips);
        track["name"] = json!("Remotion");
        track
    }

    pub fn composite(&self, cmd: &mut Command, dir: &Path, name: &str, index: usize) {
        let start = self.start;
        let end = self.end;
        // Concat timestamps are rounded to microseconds. Align both inputs on frame numbers.
        let filter = format!(
            "[0:v]settb=1/{FPS},setpts=N[base];[{index}:v]settb=1/{FPS},setpts=N+{start}[alpha];\
             [base][alpha]overlay=eof_action=pass:repeatlast=0:enable='gte(n,{start})*lt(n,{end})'[out]"
        );
        cmd.arg("-i").arg(dir.join(filename(name, false))).args([
            "-filter_complex",
            &filter,
            "-map",
            "[out]",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub design: Design,
    hashes: BTreeMap<String, String>,
}

impl Layer {
    pub fn prepare(design: Design, dir: &Path, hd: bool) -> Result<Self> {
        let mut hashes = BTreeMap::new();
        for (name, size) in FORMATS {
            for (resolve, canvas) in [(false, dimensions(name, hd)), (true, size)] {
                let file = filename(name, resolve);
                let path = dir.join(&file);
                design.render(&path, canvas)?;
                hashes.insert(file, revision::hash(&path)?);
            }
        }
        Ok(Self { design, hashes })
    }

    pub fn verify(&self, dir: &Path) -> Result<()> {
        for (name, _) in FORMATS {
            for resolve in [false, true] {
                let file = filename(name, resolve);
                ensure!(
                    self.hashes.get(&file) == Some(&revision::hash(&dir.join(&file))?),
                    "stale Remotion layer"
                );
            }
        }
        Ok(())
    }

    pub fn export(&self, cut: &Path, dir: &Path, name: &str) -> Result<()> {
        let file = filename(name, true);
        let path = dir.join(&file);
        fs::copy(cut.join(&file), &path)?;
        ensure!(
            self.hashes.get(&file) == Some(&revision::hash(&path)?),
            "changed Remotion layer"
        );
        Ok(())
    }
}
