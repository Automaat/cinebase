use super::{Kind, Spec, Status, Value, Web, json};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

const BAD: Status = Status::BAD_GATEWAY;
const MAX: u64 = 20 * 1024 * 1024;

pub(super) fn payload(spec: &Spec) -> (&'static str, Value) {
    match spec.kind {
        Kind::Music => (
            "https://api.elevenlabs.io/v1/music",
            json!({"model_id":"music_v2_5","prompt":spec.prompt,
                "music_length_ms":spec.duration_ms,"force_instrumental":true}),
        ),
        Kind::Effect => (
            "https://api.elevenlabs.io/v1/sound-generation",
            json!({"model_id":"eleven_text_to_sound_v3","text":spec.prompt,
                "duration_seconds":f64::from(spec.duration_ms)/1000.}),
        ),
    }
}

pub(super) fn check_ffmpeg() -> Web<()> {
    if !crate::render::ffmpeg()
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(Status::SERVICE_UNAVAILABLE);
    }
    Ok(())
}

pub(super) fn post(key: &str, url: &str, payload: Value) -> Web<Vec<u8>> {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .new_agent();
    let mut secret = ureq::http::HeaderValue::from_str(key).map_err(|_| BAD)?;
    secret.set_sensitive(true);
    let mut reply = agent
        .post(url)
        .header("xi-api-key", secret)
        .header("Content-Type", "application/json")
        .send(payload.to_string().as_bytes())
        .map_err(|_| BAD)?;
    if reply.status() != 200 {
        return Err(BAD);
    }
    reply
        .body_mut()
        .with_config()
        .limit(MAX)
        .read_to_vec()
        .map_err(|_| BAD)
}

pub(super) fn validate(file: &mut File, ms: u32) -> Web<()> {
    let mut header = [0; 44];
    file.read_exact(&mut header).map_err(|_| BAD)?;
    file.rewind().map_err(|_| BAD)?;
    let len = file.metadata().map_err(|_| BAD)?.len();
    let bytes = len.checked_sub(44).ok_or(BAD)?;
    let expected = u64::from(ms) * 192;
    if bytes.abs_diff(expected) > (expected / 5).min(192_000)
        || bytes % 4 != 0
        || &header[..4] != b"RIFF"
        || header[4..8] != ((len - 8) as u32).to_le_bytes()
        || &header[8..40]
            != b"WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data"
        || header[40..] != (bytes as u32).to_le_bytes()
    {
        return Err(BAD);
    }
    Ok(())
}

pub(super) fn decode(bytes: &[u8], ms: u32, output: &Path) -> Web<()> {
    if bytes.is_empty() || bytes.len() as u64 > MAX {
        return Err(BAD);
    }
    let dir = output.parent().ok_or(BAD)?;
    let mut input = tempfile::tempfile_in(dir).map_err(|_| BAD)?;
    input.write_all(bytes).map_err(|_| BAD)?;
    input.rewind().map_err(|_| BAD)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| BAD)?;
    let mut child = crate::render::ffmpeg()
        .args([
            "-y",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mp3",
            "-i",
            "pipe:0",
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-bitexact",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            "-t",
            &format!("{ms}ms"),
            "-f",
            "wav",
        ])
        .arg(tmp.path())
        .stdin(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BAD)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(BAD);
            }
        }
    }
    validate(tmp.as_file_mut(), ms)?;
    tmp.as_file().sync_all().map_err(|_| BAD)?;
    tmp.persist_noclobber(output).map_err(|_| BAD)?;
    File::open(dir).and_then(|d| d.sync_all()).map_err(|_| BAD)
}
