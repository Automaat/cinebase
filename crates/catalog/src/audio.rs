//! Offline estimates for the first audio track, keyed by source rendition.
mod decode;
mod signal;
#[cfg(test)]
mod tests;

use crate::{Catalog, Entry};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Wind,
    Noise,
    Hum,
    Clipping,
    Ambiguous,
    Silence,
    NoAudio,
    Unavailable,
    Changed,
    Truncated,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Speech {
    Likely,
    Absent,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Assessment {
    pub speech: Speech,
    pub clarity: Option<f32>,
    pub uncertain: bool,
    pub reasons: Vec<Reason>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Window {
    pub start_ms: i64,
    pub end_ms: i64,
    #[serde(flatten)]
    pub assessment: Assessment,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Report {
    pub version: u32,
    pub summary: Window,
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Excerpt {
    pub start_ms: i64,
    pub end_ms: i64,
    pub clarity: Option<f32>,
    pub reasons: Vec<Reason>,
    pub worst: Option<Window>,
}

impl Report {
    /// Analyze the encoded mix without attaching it to a catalog asset.
    pub fn movie(path: &Path) -> Result<Self> {
        ensure!(path.symlink_metadata()?.is_file(), "expected regular movie");
        decode::analyze(path, true)
    }

    /// Score an explicitly spoken interval only when every millisecond has reliable evidence.
    pub fn excerpt(&self, start_ms: i64, end_ms: i64) -> Excerpt {
        let mut result = Excerpt {
            start_ms,
            end_ms,
            clarity: None,
            reasons: Vec::new(),
            worst: None,
        };
        if self.windows.is_empty() {
            result.reasons.clone_from(&self.summary.assessment.reasons);
            return result;
        }
        let mut cursor = start_ms;
        let mut weighted = 0.0;
        let mut complete = self.version == VERSION && start_ms >= 0 && start_ms < end_ms;
        let first = self.windows.partition_point(|w| w.end_ms <= start_ms);
        for w in self.windows[first..]
            .iter()
            .take_while(|w| w.start_ms < end_ms)
        {
            let from = start_ms.max(w.start_ms);
            let to = end_ms.min(w.end_ms);
            let a = &w.assessment;
            for reason in &a.reasons {
                if !result.reasons.contains(reason) {
                    result.reasons.push(*reason);
                }
            }
            complete &= cursor == from && to > from && !a.uncertain && a.speech == Speech::Likely;
            cursor = to;
            let Some(score) = a.clarity.filter(|s| (0.0..=1.0).contains(s)) else {
                complete = false;
                continue;
            };
            weighted += f64::from(score) * (to - from) as f64;
            if score < 1.0
                && result
                    .worst
                    .as_ref()
                    .is_none_or(|old| a.clarity < old.assessment.clarity)
            {
                result.worst = Some(Window {
                    start_ms: from,
                    end_ms: to,
                    assessment: a.clone(),
                });
            }
        }
        if cursor < end_ms && self.summary.assessment.reasons.contains(&Reason::Truncated) {
            result.reasons.push(Reason::Truncated);
        }
        if complete && cursor == end_ms {
            result.clarity = Some((weighted / (end_ms - start_ms) as f64) as f32);
        }
        result
    }

    fn unknown(reason: Reason) -> Self {
        Self::summarize(Vec::new(), Some(reason))
    }

    fn summarize(windows: Vec<Window>, extra: Option<Reason>) -> Self {
        let mut reasons: Vec<_> = extra.into_iter().collect();
        let mut speech = if windows.is_empty() {
            Speech::Unknown
        } else {
            Speech::Absent
        };
        let mut uncertain = extra.is_some();
        let mut weights = 0;
        let mut sum = 0.;
        for w in &windows {
            let a = &w.assessment;
            for r in &a.reasons {
                if !reasons.contains(r) {
                    reasons.push(*r);
                }
            }
            uncertain |= a.uncertain;
            if a.speech == Speech::Likely || speech == Speech::Absent {
                speech = a.speech;
            }
            if let Some(score) = a.clarity {
                let ms = w.end_ms - w.start_ms;
                sum += score * ms as f32;
                weights += ms;
            }
        }
        Self {
            version: VERSION,
            summary: Window {
                start_ms: 0,
                end_ms: windows.last().map_or(0, |w| w.end_ms),
                assessment: Assessment {
                    reasons,
                    speech,
                    uncertain,
                    clarity: (weights > 0).then(|| sum / weights as f32),
                },
            },
            windows,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Measurement {
    identity: Option<String>,
    report: Report,
}

impl Measurement {
    pub(crate) fn save(&self, db: &Connection, file: i64) -> Result<()> {
        db.execute(
            "INSERT INTO audio_quality(file,version,identity,report) VALUES(?,?,?,?)
             ON CONFLICT(file) DO UPDATE SET version=excluded.version,
             identity=excluded.identity,report=excluded.report",
            params![
                file,
                VERSION,
                self.identity,
                serde_json::to_string(&self.report)?
            ],
        )?;
        Ok(())
    }
}

fn stamp(path: &Path, bytes: i64) -> Result<String, Reason> {
    let m = path.symlink_metadata().map_err(|_| Reason::Unavailable)?;
    if !m.is_file() || m.len() != bytes as u64 {
        return Err(Reason::Changed);
    }
    let time = m.modified().map_err(|_| Reason::Unavailable)?;
    use sha2::{Digest, Sha256};
    let name = Sha256::digest(path.as_os_str().as_encoded_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{name:x}:{bytes}:{time:?}:{}:{}:{}:{}",
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    Ok(format!("{name:x}:{bytes}:{time:?}"))
}

impl Catalog {
    /// Read only the selected rendition's snapshot. None means no current analysis.
    pub fn audio_quality(&self, id: i64) -> Result<Option<Report>> {
        if !self.0.table_exists(None, "audio_quality")? {
            return Ok(None);
        }
        let json: Option<String> = self
            .0
            .query_row(
                "SELECT report FROM audio_quality q JOIN links l ON q.file=l.target
             WHERE l.id=? AND q.version=?",
                params![id, VERSION],
                |r| r.get(0),
            )
            .optional()?;
        let report: Option<Report> = json.map(|s| serde_json::from_str(&s)).transpose()?;
        Ok(report.filter(|r| r.version == VERSION))
    }

    /// Analyze a private, checksum-verified MOV snapshot before inbox publication.
    pub fn arrival_audio(&self, path: &Path, digest: &str, has_audio: bool) -> Result<Measurement> {
        self.measure(path, format!("sha256:{digest}"), Some(has_audio), true)
    }

    fn measure(
        &self,
        path: &Path,
        key: String,
        has_audio: Option<bool>,
        mov: bool,
    ) -> Result<Measurement> {
        let cached: Option<String> = self
            .0
            .query_row(
                "SELECT report FROM audio_quality WHERE identity=? AND version=? LIMIT 1",
                params![key, VERSION],
                |r| r.get(0),
            )
            .optional()?;
        let report = if let Some(json) = cached {
            serde_json::from_str(&json)?
        } else if has_audio == Some(false) {
            Report::unknown(Reason::NoAudio)
        } else {
            decode::analyze(path, mov).unwrap_or_else(|_| Report::unknown(Reason::Unavailable))
        };
        let identity = (!report
            .summary
            .assessment
            .reasons
            .contains(&Reason::Unavailable))
        .then_some(key);
        Ok(Measurement { identity, report })
    }

    fn source_audio(&self, root: &Path, name: &str, bytes: i64) -> Result<Measurement> {
        let unknown = |reason| Measurement {
            identity: None,
            report: Report::unknown(reason),
        };
        let path = root.join(name);
        let Ok(resolved) = path.canonicalize() else {
            return Ok(unknown(Reason::Unavailable));
        };
        if resolved != path || !resolved.starts_with(root) {
            return Ok(unknown(Reason::Changed));
        }
        let key = match stamp(&path, bytes) {
            Ok(k) => k,
            Err(reason) => return Ok(unknown(reason)),
        };
        let audio = self.measure(&path, key.clone(), None, false)?;
        if stamp(&path, bytes).as_ref() != Ok(&key) {
            return Ok(unknown(Reason::Changed));
        }
        Ok(audio)
    }

    /// Prepare all local video renditions before the short catalog transaction.
    pub fn prepare_audio(&self, root: &Path, entries: &mut [Entry]) -> Result<()> {
        let root = root.canonicalize()?;
        for entry in entries.iter_mut().filter(|e| e.kind == "video") {
            entry.audio = Some(self.source_audio(&root, &entry.path, entry.bytes)?);
        }
        Ok(())
    }

    /// Backfill one selected recording without replacing moments or transcripts.
    pub fn analyze_audio(&mut self, root: &Path, id: i64) -> Result<Report> {
        let asset = self.get(id)?;
        ensure!(asset.kind == "video", "expected a video capture");
        let audio = match root.canonicalize() {
            Ok(root) => self.source_audio(&root, &asset.path, asset.bytes)?,
            Err(_) => Measurement {
                identity: None,
                report: Report::unknown(Reason::Unavailable),
            },
        };
        let tx = self.0.transaction()?;
        let file = tx
            .query_row(
                "SELECT l.target FROM links l JOIN captures c ON l.owner=c.id
             WHERE l.id=? AND c.path=? AND c.bytes=?",
                params![id, asset.path, asset.bytes],
                |r| r.get(0),
            )
            .context("capture changed during analysis")?;
        audio.save(&tx, file)?;
        tx.commit()?;
        Ok(audio.report)
    }
}
