use super::SAMPLES;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

const FRAME_BYTES: usize = SAMPLES as usize * 2;
const MAX_FRAMES: u32 = 18000;
pub const LIMIT: usize = 44 + MAX_FRAMES as usize * FRAME_BYTES;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Voice {
    pub source: String,
    pub take: String,
    pub start_frame: u32,
    pub at_frame: u32,
    pub frames: u32,
    pub gain_db: f32,
}

#[derive(Serialize)]
pub struct Take {
    pub id: String,
    at_frame: u32,
    frames: u32,
}

#[cfg(test)]
pub fn fixture(frames: u32) -> Vec<u8> {
    let size = frames * 2 * SAMPLES;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.resize(size as usize + 44, 0);
    wav
}

fn position(id: &str) -> Option<u32> {
    let (at, digest) = id.split_once('-')?;
    let at = at.parse::<u32>().ok()?;
    (at < MAX_FRAMES && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(at)
}

fn directory(cache: &Path, source: &str, create: bool) -> Result<PathBuf> {
    ensure!(
        !source.is_empty()
            && source.len() <= 255
            && source
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid cut"
    );
    let mut path = cache.to_owned();
    for name in ["voice", source] {
        path.push(name);
        if create && path.symlink_metadata().is_err() {
            match fs::create_dir(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
        }
        ensure!(path.symlink_metadata()?.is_dir(), "invalid voice directory");
    }
    Ok(path)
}

fn frames(size: usize) -> Result<u32> {
    ensure!(
        (44 + FRAME_BYTES..=LIMIT).contains(&size) && (size - 44).is_multiple_of(FRAME_BYTES),
        "invalid take length"
    );
    Ok(((size - 44) / FRAME_BYTES) as u32)
}

// Only Studio's canonical mono PCM is accepted. Never probe an uploaded container.
fn inspect(wav: &[u8]) -> Result<u32> {
    let count = frames(wav.len())?;
    ensure!(
        &wav[..4] == b"RIFF"
            && wav[4..8] == (wav.len() as u32 - 8).to_le_bytes()
            && &wav[8..36] == b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0"
            && &wav[36..40] == b"data"
            && wav[40..44] == (wav.len() as u32 - 44).to_le_bytes(),
        "invalid voice WAV"
    );
    Ok(count)
}

pub fn store(cache: &Path, source: &str, at_frame: u32, wav: &[u8]) -> Result<Take> {
    let frames = inspect(wav)?;
    ensure!(at_frame < MAX_FRAMES, "invalid position");
    let id = format!("{at_frame}-{:x}", Sha256::digest(wav));
    let dir = directory(cache, source, true)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(wav)?;
    if let Err(e) = tmp.persist_noclobber(dir.join(format!("{id}.wav"))) {
        ensure!(
            e.error.kind() == std::io::ErrorKind::AlreadyExists && read(cache, source, &id)? == wav,
            "cannot save voice"
        );
    }
    Ok(Take {
        id,
        at_frame,
        frames,
    })
}

pub fn list(cache: &Path, source: &str) -> Vec<Take> {
    let Ok(files) = directory(cache, source, false).and_then(|dir| Ok(fs::read_dir(dir)?)) else {
        return vec![];
    };
    let mut takes: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let id = name.strip_suffix(".wav")?;
            let at_frame = position(id)?;
            let meta = file.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((
                meta.modified().ok()?,
                Take {
                    id: id.into(),
                    at_frame,
                    frames: frames(meta.len() as usize).ok()?,
                },
            ))
        })
        .collect();
    takes.sort_by_key(|(time, _)| *time);
    takes.into_iter().map(|(_, take)| take).collect()
}

pub fn read(cache: &Path, source: &str, id: &str) -> Result<Vec<u8>> {
    ensure!(position(id).is_some(), "invalid take");
    let path = directory(cache, source, false)?.join(format!("{id}.wav"));
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT as u64,
        "invalid voice file"
    );
    let wav = fs::read(path)?;
    inspect(&wav)?;
    ensure!(
        id.ends_with(&format!("{:x}", Sha256::digest(&wav))),
        "voice changed"
    );
    Ok(wav)
}

impl Voice {
    pub fn validate(&self, total: u32) -> Result<()> {
        ensure!(
            position(&self.take).is_some()
                && (1..=total.min(MAX_FRAMES)).contains(&self.frames)
                && self.at_frame <= total - self.frames
                && self.start_frame <= MAX_FRAMES - self.frames
                && (-80.0..=6.0).contains(&self.gain_db),
            "invalid voice edit"
        );
        Ok(())
    }

    pub fn path(&self, cache: &Path) -> PathBuf {
        cache
            .join("voice")
            .join(&self.source)
            .join(format!("{}.wav", self.take))
    }

    pub fn stamp(&self, cache: &Path) -> Result<(u64, SystemTime)> {
        let wav = read(cache, &self.source, &self.take)?;
        ensure!(
            self.start_frame
                .checked_add(self.frames)
                .is_some_and(|end| end <= ((wav.len() - 44) / FRAME_BYTES) as u32),
            "voice outside take"
        );
        Ok((
            wav.len() as u64,
            self.path(cache).symlink_metadata()?.modified()?,
        ))
    }
}
