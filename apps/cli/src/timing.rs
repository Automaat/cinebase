use crate::edit::{Plan, Shot};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// Durations between successive control points on the two 30 fps clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub source: u32,
    pub output: u32,
}

impl Shot {
    pub fn validate_speed(&self, photo: bool) -> Result<()> {
        if self.speed.is_empty() {
            return Ok(());
        }
        ensure!(
            !photo
                && self.speed.len() <= 16
                && self.speed.iter().all(|s| (1..=18000).contains(&s.source)
                    && (1..=18000).contains(&s.output)
                    && s.source <= 32 * s.output
                    && s.output <= 8 * s.source),
            "expected 1–16 video spans between 1/8 and 32×"
        );
        ensure!(
            self.speed.iter().map(|s| s.source).sum::<u32>() == self.frames,
            "speed curve must cover the selected source"
        );
        Ok(())
    }

    pub fn play_frames(&self) -> u32 {
        if self.speed.is_empty() {
            self.frames
        } else {
            self.speed
                .iter()
                .fold(0u32, |n, s| n.saturating_add(s.output))
        }
    }

    pub fn retime_filter(&self) -> String {
        if self.speed.is_empty() {
            return String::new();
        }
        // Round up so fps samples the source frame covering each output timestamp.
        let mut start = 0;
        let mut terms = vec![];
        for span in &self.speed {
            terms.push(format!(
                "clip(N-{start},0,{})*{}/{}",
                span.source, span.output, span.source
            ));
            start += span.source;
        }
        format!(
            ",trim=end_frame={},settb=1/30,setpts='ceil({})',fps=30,tpad=stop_mode=clone:stop=8,trim=end_frame={}",
            self.frames,
            terms.join("+"),
            self.play_frames()
        )
    }
}

#[derive(Default, Debug, PartialEq, Serialize)]
pub struct Timing(Vec<Span>);

#[derive(Debug, Serialize)]
pub struct Range {
    pub start: u32,
    pub end: u32,
}

/// Half-open output ranges, in the same order as the editable tracks.
#[derive(Debug, Serialize)]
pub struct Schedule {
    pub frames: u32,
    pub cuts: Vec<Range>,
    pub audio: Vec<Range>,
    pub layers: Vec<Range>,
    pub clock: Timing,
}

impl Schedule {
    pub fn new(plan: &Plan) -> Self {
        let clock = Timing::new(plan);
        let range = |at, frames| Range {
            start: clock.frame(at),
            end: clock.frame(at + frames),
        };
        let mut frames = 0;
        let cuts = plan
            .shots
            .iter()
            .map(|shot| {
                let start = frames;
                frames += shot.play_frames();
                Range { start, end: frames }
            })
            .collect();
        Self {
            frames,
            cuts,
            audio: plan
                .audio
                .iter()
                .map(|s| range(s.at_frame, s.frames))
                .collect(),
            layers: plan
                .sound
                .layers
                .iter()
                .map(|s| range(s.at_frame, s.frames))
                .collect(),
            clock,
        }
    }
}

impl Timing {
    pub fn new(plan: &Plan) -> Self {
        let mut spans: Vec<Span> = Vec::new();
        for shot in &plan.shots {
            let normal = Span {
                source: shot.frames,
                output: shot.frames,
            };
            let parts = if shot.speed.is_empty() {
                std::slice::from_ref(&normal)
            } else {
                &shot.speed
            };
            for &s in parts {
                if let Some(last) = spans.last_mut()
                    && last.source == last.output
                    && s.source == s.output
                {
                    last.source += s.source;
                    last.output += s.output;
                } else {
                    spans.push(s);
                }
            }
        }
        if spans.last().is_some_and(|s| s.source == s.output) {
            spans.pop();
        }
        Self(spans)
    }

    pub fn frame(&self, source: u32) -> u32 {
        self.timestamp(f64::from(source))
    }

    pub fn timestamp(&self, mut source: f64) -> u32 {
        let mut output = 0;
        for s in &self.0 {
            if source <= f64::from(s.source) {
                return output
                    + (source * f64::from(s.output) / f64::from(s.source)).round() as u32;
            }
            source -= f64::from(s.source);
            output += s.output;
        }
        output + source.round() as u32
    }

    /// Intersect a source-clock audio event with the curve, including J/L cuts.
    pub fn parts(&self, at: u32, frames: u32) -> Vec<Span> {
        let mut start = 0;
        let mut parts = vec![];
        for s in &self.0 {
            let a = at.max(start);
            start += s.source;
            let b = (at + frames).min(start);
            if a < b {
                parts.push(Span {
                    source: b - a,
                    output: self.frame(b) - self.frame(a),
                });
            }
        }
        let tail = (at + frames).saturating_sub(at.max(start));
        if tail > 0 {
            parts.push(Span {
                source: tail,
                output: tail,
            });
        }
        parts
    }
}
