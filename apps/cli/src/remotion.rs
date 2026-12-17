use crate::{edit::FPS, revision, timeline};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Seek,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    fn listen() -> Result<Self> {
        let stop = Self(Arc::new(AtomicBool::new(false)));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            // First signal unwinds the staged render. A second forces exit.
            signal_hook::flag::register_conditional_default(signal, stop.0.clone())?;
            signal_hook::flag::register(signal, stop.0.clone())?;
        }
        Ok(stop)
    }

    fn requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        // Restore default signal behavior for the rest of the CLI invocation.
        self.0.store(true, Ordering::SeqCst);
    }
}

fn stop_renderer(child: &mut Child) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
        // Remotion's TERM handler closes Chrome in its separate process group.
        let pid = Pid::from_child(child);
        let _ = kill_process_group(pid, Signal::TERM);
        let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if matches!(waitid(WaitId::Pid(pid), flags), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Keep the leader PID reserved until the remaining workers are gone.
        let _ = kill_process_group(pid, Signal::KILL);
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}

fn run_renderer(command: &mut Command, stop: &Interrupt, timeout: Duration) -> Result<()> {
    ensure!(!stop.requested(), "Remotion render interrupted");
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
        if stop.requested() || start.elapsed() >= timeout {
            stop_renderer(&mut child)?;
            ensure!(!stop.requested(), "Remotion render interrupted");
            anyhow::bail!("Remotion render timed out");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

mod templates;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Color {
    Amber,
    White,
}

#[derive(Serialize, Deserialize)]
pub struct Design {
    #[serde(flatten)]
    template: templates::Template,
    color: Color,
    pub start: u32,
    pub end: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub design: Design,
    pub fingerprint: String,
}

pub enum Input<'a> {
    File(&'a Path),
    Studio(Selection),
}

pub fn module() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("remotion")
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
        self.template.validate()
    }

    fn render(
        &self,
        props: &Value,
        path: &Path,
        [width, height]: [u32; 2],
        stop: &Interrupt,
    ) -> Result<()> {
        let frames = self.end - self.start;
        let mut request = json!({"width":width,"height":height,"fps":FPS,"frames":frames});
        request
            .as_object_mut()
            .unwrap()
            .extend(props.as_object().unwrap().clone());
        let mut input = tempfile::tempfile()?;
        serde_json::to_writer(&input, &request)?;
        input.rewind()?;
        let scratch = tempfile::tempdir()?;
        run_renderer(
            Command::new("node")
                .current_dir(module())
                .env("TMPDIR", scratch.path())
                .env_remove("NODE_OPTIONS")
                .args(["--max-old-space-size=1024", "render.ts"])
                .arg(path)
                .stdin(input)
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
            stop,
            Duration::from_secs(330),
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
            json!({"remotion":self.placement()}),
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

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[test]
fn timeout_allows_renderer_to_close_its_browser() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut command = Command::new("sh");
    command
        .current_dir(dir.path())
        .args(["-c", "trap 'touch closed; exit 0' TERM; sleep 20"]);
    let stop = Interrupt(Arc::new(AtomicBool::new(false)));
    let error = run_renderer(&mut command, &stop, Duration::from_secs(1)).unwrap_err();
    assert!(error.to_string().contains("timed out"));
    assert!(dir.path().join("closed").exists());
    Ok(())
}

impl Layer {
    pub fn prepare(
        design: Design,
        props: &Value,
        dir: &Path,
        hd: bool,
        studio: bool,
    ) -> Result<Self> {
        // A Studio job must not install process-wide CLI signal handlers.
        let stop = if studio {
            Interrupt(Arc::default())
        } else {
            Interrupt::listen()?
        };
        let mut hashes = BTreeMap::new();
        for (name, size) in FORMATS {
            for (resolve, canvas) in [(false, dimensions(name, hd)), (true, size)] {
                let file = filename(name, resolve);
                let path = dir.join(&file);
                design.render(props, &path, canvas, &stop)?;
                hashes.insert(file, revision::hash(&path)?);
            }
        }
        ensure!(!stop.requested(), "Remotion render interrupted");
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
