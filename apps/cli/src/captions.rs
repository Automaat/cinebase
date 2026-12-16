use crate::{
    edit::{FPS, Plan, Sound},
    render::{check_frames, ffmpeg, run},
    titles::draw,
};
use ab_glyph::FontArc;
use anyhow::{Result, ensure};
use cinebase_catalog::{Catalog, Cue};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
pub struct Captions {
    /// Existing render bundle with edit.json and vertical.mp4
    pub folder: PathBuf,
    #[arg(long)]
    pub font: Option<PathBuf>,
    /// Zero-based face in a font collection
    #[arg(long, default_value_t = 0)]
    pub face: u32,
    /// Reviewed frame ranges and text, as printed by this command
    #[arg(long)]
    pub cues: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub start: u32,
    pub end: u32,
    pub text: String,
}

fn lines(text: &str) -> Vec<&str> {
    let len = text.chars().count();
    if len > 22
        && let Some((i, _)) = text
            .match_indices(' ')
            .min_by_key(|(i, _)| (2 * text[..*i].chars().count()).abs_diff(len - 1))
    {
        return vec![&text[..i], &text[i + 1..]];
    }
    vec![text]
}

// Whisper supplies phrase boundaries. Estimate word times only inside each phrase.
fn project(sound: &Sound, cue: &Cue, cards: &mut Vec<Card>, timing: &crate::timing::Timing) {
    let words: Vec<_> = cue.text.split_whitespace().collect();
    let weights: Vec<_> = words.iter().map(|w| w.chars().count() + 1).collect();
    let total = weights.iter().sum::<usize>() as f64;
    let frame = |pos: usize| {
        let ms = (cue.start_ms - sound.start_ms) as f64
            + (cue.end_ms - cue.start_ms) as f64 * pos as f64 / total;
        timing.timestamp(
            f64::from(sound.at_frame)
                + (ms * FPS as f64 / 1000.).clamp(0., f64::from(sound.frames)),
        )
    };
    let mut pos = 0;
    let mut start = frame(0);
    let mut chunk = Vec::new();
    for (word, weight) in words.iter().zip(weights) {
        let a = frame(pos);
        pos += weight;
        let b = frame(pos);
        if a == b {
            continue;
        }
        chunk.push((*word, b));
    }
    if chunk.is_empty() {
        return;
    }
    let count = (chunk.iter().map(|e| e.0.chars().count() + 1).sum::<usize>())
        .div_ceil(40)
        .max((chunk.last().unwrap().1 - start).div_ceil(100) as usize);
    for group in chunk.chunks(chunk.len().div_ceil(count)) {
        let end = group.last().unwrap().1;
        let text = group.iter().map(|e| e.0).collect::<Vec<_>>().join(" ");
        cards.push(Card { start, end, text });
        start = end;
    }
}

pub(crate) fn timeline(db: &Catalog, plan: &Plan) -> Result<Vec<Card>> {
    let mut cards = Vec::new();
    let timing = crate::timing::Timing::new(plan);
    for sound in plan.audio.iter().filter(|s| s.speech) {
        for cue in db.speech(sound.asset)? {
            project(sound, &cue, &mut cards, &timing);
        }
    }
    cards.sort_by_key(|c| c.start);
    for i in 1..cards.len() {
        cards[i - 1].end = cards[i - 1].end.min(cards[i].start);
    }
    cards.retain(|c| c.end.saturating_sub(c.start) >= 6);
    Ok(cards)
}

fn stamp(frame: u32) -> String {
    let t = (frame * 1000 + FPS / 2) / FPS;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        t / 3600000,
        t / 60000 % 60,
        t / 1000 % 60,
        t % 1000
    )
}

fn strip(font: &FontArc, text: &str) -> RgbaImage {
    let mut overlay = RgbaImage::new(864, 192);
    let rows = lines(text);
    let half = if rows.len() == 1 { 53 } else { 90 };
    let mut type_layer = RgbaImage::new(864, 192);
    for (i, line) in rows.iter().enumerate() {
        let baseline = if rows.len() == 1 {
            119.
        } else {
            82. + i as f32 * 73.
        };
        draw(&mut type_layer, font, line, baseline, 86., 0., 255);
    }
    let extent = type_layer
        .enumerate_pixels()
        .filter(|(_, _, p)| p[3] > 0)
        .map(|(x, _, _)| x.abs_diff(432))
        .max()
        .unwrap_or(0);
    for (x, y, pixel) in overlay.enumerate_pixels_mut() {
        let dx = x.abs_diff(432).saturating_sub(extent + 18);
        let dy = y.abs_diff(96).saturating_sub(half - 18);
        if dx * dx + dy * dy <= 18 * 18 {
            *pixel = Rgba([9, 11, 16, 193]);
        }
    }
    image::imageops::overlay(&mut overlay, &type_layer, 0, 0);
    overlay
}

pub(crate) fn subtitles(cards: &[Card]) -> String {
    let mut srt = String::new();
    for (i, c) in cards.iter().enumerate() {
        srt.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            stamp(c.start),
            stamp(c.end),
            lines(&c.text).join("\n")
        ));
    }
    srt
}

fn burn(dir: &Path, vertical: &Path, font: &FontArc, cards: &[Card], frames: u32) -> Result<()> {
    fs::write(dir.join("speech.srt"), subtitles(cards))?;
    fs::write(dir.join("cues.json"), serde_json::to_vec_pretty(cards)?)?;
    composite(dir, vertical, cards, frames, Layout::Strip, |_, text| {
        Ok(text.map_or_else(|| RgbaImage::new(864, 192), |t| strip(font, t)))
    })
}

pub(crate) fn validate(cards: &[Card], frames: u32) -> Result<()> {
    let mut last = 0;
    for c in cards {
        ensure!(
            last <= c.start
                && c.start < c.end
                && c.end <= frames
                && !c.text.trim().is_empty()
                && c.text.len() <= 512
                && !c.text.contains(char::is_control),
            "invalid caption at frame {}",
            c.start
        );
        last = c.end;
    }

    Ok(())
}

pub(crate) enum Layout {
    Strip,
    Portrait { title_end: u32 },
}

pub(crate) fn composite(
    dir: &Path,
    vertical: &Path,
    cards: &[Card],
    frames: u32,
    layout: Layout,
    paint: impl Fn(u32, Option<&str>) -> Result<RgbaImage>,
) -> Result<()> {
    check_frames(vertical, frames)?;
    let size = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width",
            "-of",
            "csv=p=0",
        ])
        .arg(vertical)
        .output()?;
    let width = String::from_utf8(size.stdout)?.trim().parse::<u32>()?;
    ensure!(
        [720, 1080].contains(&width),
        "expected a Cinebase vertical render"
    );
    let images = tempfile::tempdir_in(dir)?;
    let mut list = String::new();
    let mut events = vec![0, frames];
    for c in cards {
        events.extend([c.start, c.end]);
    }
    if let Layout::Portrait { title_end } = layout
        && title_end < frames
    {
        events.push(title_end);
    }
    events.sort_unstable();
    events.dedup();
    for pair in events.windows(2) {
        let start = pair[0];
        let cue = cards
            .get(cards.partition_point(|c| c.end <= start))
            .filter(|c| c.start <= start);
        let img = paint(start, cue.map(|c| c.text.as_str()))?;
        img.save(images.path().join(format!("{start}.png")))?;
        list.push_str(&format!(
            "file '{start}.png'\noption framerate 30\nduration {:.8}\n",
            (pair[1] - start) as f64 / FPS as f64
        ));
    }
    let input = images.path().join("overlay.txt");
    fs::write(&input, list)?;

    let dest = dir.join("vertical.mp4");
    let (out_width, y) = match layout {
        Layout::Portrait { .. } => (width, "0"),
        Layout::Strip => (width * 4 / 5, "H*0.70-h/2"),
    };
    let mut cmd = ffmpeg();
    cmd.arg("-i")
        .arg(vertical)
        .args([
            "-f",
            "concat",
            "-safe",
            "0",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(input)
        .args([
            "-filter_complex",
            &format!("[1:v]scale={out_width}:-2,format=rgba[cc];[0:v][cc]overlay=x=(W-w)/2:y={y},trim=end_frame={frames}[out]"),
            "-map",
            "[out]",
            "-map",
            "0:a:0",
            "-c:a",
            "copy",
            "-c:v",
            "libx264",
            "-crf",
            "17",
            "-preset",
            "veryfast",
            "-movflags",
            "+faststart",
        ])
        .arg(&dest);
    run(&mut cmd)?;
    check_frames(&dest, frames)
}

impl Captions {
    pub fn run(&self, db: &Catalog) -> Result<Vec<Card>> {
        let plan: Plan = crate::revision::optional(&self.folder.join("edit.json"))?
            .ok_or_else(|| anyhow::anyhow!("missing edit"))?;
        let frames = plan.validate(db)?;
        let revision = crate::revision::Revision::load(&self.folder, &plan)?;
        let cards = if let Some(path) = &self.cues {
            serde_json::from_slice(&fs::read(path)?)?
        } else if let Some(rev) = revision {
            rev.captions
        } else {
            timeline(db, &plan)?
        };
        ensure!(!cards.is_empty(), "no speech cues for this edit");
        validate(&cards, frames)?;
        if let Some(path) = &self.font {
            let dest = self.folder.join("captions");
            ensure!(
                !dest.try_exists()?,
                "captions already exist, use a new revision"
            );
            let font = crate::titles::load(path, self.face)?;
            let tmp = tempfile::tempdir_in(&self.folder)?;
            burn(
                tmp.path(),
                &self.folder.join("vertical.mp4"),
                &font,
                &cards,
                frames,
            )?;
            fs::rename(tmp.path(), dest)?;
        }
        Ok(cards)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clip_to_voice_not_picture() {
        let sound = Sound {
            asset: 3,
            start_ms: 1000,
            at_frame: 90,
            frames: 60,
            gain_db: 0.,
            speech: true,
        };
        let mut cards = Vec::new();
        project(
            &sound,
            &Cue {
                start_ms: 0,
                end_ms: 4000,
                text: "raz dwa trzy pięć".into(),
            },
            &mut cards,
            &crate::timing::Timing::default(),
        );
        assert_eq!((cards[0].start, cards[0].end), (90, 150));
        assert_eq!(stamp(1810), "00:01:00,333");
        assert_eq!(lines("Światło na śniegu").len(), 1);
    }
}
