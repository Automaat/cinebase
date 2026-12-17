use super::{
    Reason, Report,
    signal::{Analyzer, RATE},
};
use anyhow::{Result, ensure};
use std::{
    io::{BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_SECONDS: usize = 600;
const CONTAINERS: &str = "mov,matroska,webm,mxf,mpegts,avi";

// Bound both the decoder's output and the wait for stalled or malformed inputs.
fn run<T>(cmd: &mut Command, read: impl FnOnce(&mut dyn Read) -> Result<T>) -> Result<T> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        let watchdog = scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            let _ = rx.recv_timeout(Duration::from_secs(60));
            while Instant::now() < deadline {
                if let Ok(Some(status)) = child.try_wait() {
                    return Ok(status);
                }
                thread::sleep(Duration::from_millis(5));
            }
            let _ = child.kill();
            child.wait()
        });
        let result = read(&mut pipe);
        drop(pipe);
        let _ = tx.send(());
        ensure!(watchdog.join().unwrap()?.success(), "audio tool failed");
        result
    })
}

pub(super) fn analyze(path: &Path, mov: bool) -> Result<Report> {
    let input = |tool: &str| {
        let mut cmd = Command::new(tool);
        cmd.args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            CONTAINERS,
        ]);
        if mov {
            cmd.args(["-f", "mov"]);
        }
        cmd
    };
    let mut probe = input("ffprobe");
    probe
        .args([
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=channels",
            "-of",
            "default=nw=1:nk=1",
            "-i",
        ])
        .arg(path);
    let channels = run(&mut probe, |reader| {
        let mut value = String::new();
        reader.take(32).read_to_string(&mut value)?;
        Ok(value)
    })?;
    if channels.is_empty() {
        return Ok(Report::unknown(Reason::NoAudio));
    }
    let channels = channels.trim().parse::<usize>()?;
    ensure!((1..=8).contains(&channels), "unsupported channel count");
    let mut cmd = input("ffmpeg");
    cmd.args(["-nostdin", "-xerror", "-i"]).arg(path).args([
        "-map",
        "0:a:0",
        "-ac",
        &channels.to_string(),
        "-af",
        "aresample=16000:async=1:first_pts=0",
        "-t",
        "601",
        "-f",
        "f32le",
        "pipe:1",
    ]);
    run(&mut cmd, |reader| stream(reader, channels))
}

fn stream(reader: &mut dyn Read, channels: usize) -> Result<Report> {
    let mut analyzer = Analyzer::new();
    let mut windows = Vec::new();
    let bytes_per_sample = channels * 4;
    let mut buf = Vec::with_capacity(RATE * bytes_per_sample);
    let mut samples = Vec::with_capacity(RATE * channels);
    for second in 0..=MAX_SECONDS {
        buf.clear();
        reader
            .take((RATE * bytes_per_sample) as u64)
            .read_to_end(&mut buf)?;
        if buf.is_empty() {
            break;
        }
        ensure!(buf.len().is_multiple_of(bytes_per_sample), "partial sample");
        if second == MAX_SECONDS {
            return Ok(Report::summarize(windows, Some(Reason::Truncated)));
        }
        samples.clear();
        for bytes in buf.as_chunks::<4>().0 {
            let sample = f32::from_le_bytes(*bytes);
            ensure!(sample.abs() <= 16., "invalid PCM");
            samples.push(sample);
        }
        windows.push(analyzer.window(second as i64 * 1000, &samples, channels));
    }
    ensure!(!windows.is_empty(), "empty audio");
    Ok(Report::summarize(windows, None))
}

#[test]
fn caps_coverage_and_rejects_bad_pcm() {
    let report = stream(&mut std::io::repeat(0), 2).unwrap();
    assert_eq!(report.windows.len(), MAX_SECONDS);
    assert_eq!(report.summary.end_ms, 600_000);
    assert!(report.summary.assessment.uncertain);
    assert!(
        report
            .summary
            .assessment
            .reasons
            .contains(&Reason::Truncated)
    );
    for data in [&[][..], &[1, 2, 3], &[255; 8]] {
        assert!(stream(&mut &data[..], 2).is_err());
    }
}
