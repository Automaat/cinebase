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
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        CONTAINERS,
    ]);
    if mov {
        cmd.args(["-f", "mov"]);
    }
    cmd.arg("-i").arg(path).args([
        "-map",
        "0:a:0",
        "-af",
        "pan=stereo|c0=c0|c1=c1,aresample=16000:async=1:first_pts=0",
        "-t",
        "601",
        "-f",
        "f32le",
        "pipe:1",
    ]);
    match run(&mut cmd, stream) {
        Ok(report) => Ok(report),
        Err(e) if !mov => {
            let mut probe = Command::new("ffprobe");
            probe
                .args([
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-format_whitelist",
                    CONTAINERS,
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "stream=index",
                    "-of",
                    "csv=p=0",
                    "-i",
                ])
                .arg(path);
            if run(&mut probe, |r| Ok(r.read(&mut [0])? == 0))? {
                Ok(Report::unknown(Reason::NoAudio))
            } else {
                Err(e)
            }
        }
        Err(e) => Err(e),
    }
}

fn stream(reader: &mut dyn Read) -> Result<Report> {
    let mut analyzer = Analyzer::new();
    let mut windows = Vec::new();
    let mut buf = Vec::with_capacity(RATE * 8);
    let mut samples = Vec::with_capacity(RATE);
    for second in 0..=MAX_SECONDS {
        buf.clear();
        reader.take((RATE * 8) as u64).read_to_end(&mut buf)?;
        if buf.is_empty() {
            break;
        }
        ensure!(buf.len().is_multiple_of(8), "partial sample");
        if second == MAX_SECONDS {
            return Ok(Report::summarize(windows, Some(Reason::Truncated)));
        }
        samples.clear();
        for pair in buf.as_chunks::<8>().0 {
            let (left, right) = pair.split_at(4);
            let pair = [
                f32::from_le_bytes(left.try_into()?),
                f32::from_le_bytes(right.try_into()?),
            ];
            ensure!(pair.iter().all(|s| s.abs() <= 16.), "invalid PCM");
            samples.push(pair);
        }
        windows.push(analyzer.window(second as i64 * 1000, &samples));
    }
    ensure!(!windows.is_empty(), "empty audio");
    Ok(Report::summarize(windows, None))
}

#[test]
fn caps_coverage_and_rejects_bad_pcm() {
    let report = stream(&mut std::io::repeat(0)).unwrap();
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
        assert!(stream(&mut &data[..]).is_err());
    }
}
