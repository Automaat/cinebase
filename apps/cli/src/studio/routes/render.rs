use super::{Point, Route};
use crate::{
    edit::FPS,
    render::{check_frames, ffmpeg},
    studio::graphics::map::{disc, distance},
};
use anyhow::{Result, ensure};
use image::{Rgba, RgbaImage};
use std::{fs, io::Write, path::Path, process::Stdio};

struct Scene {
    lines: Vec<Vec<([f32; 3], f32)>>,
}

impl Scene {
    fn new(route: &Route) -> Self {
        let points = || route.segments.iter().flatten();
        let bounds = |axis: fn(&Point) -> i32| {
            let lo = points().map(axis).min().unwrap() as f32;
            let hi = points().map(axis).max().unwrap() as f32;
            ((lo + hi) * 0.5, hi - lo)
        };
        let (cx, width) = bounds(|p| p.x);
        let (cy, depth) = bounds(|p| p.y);
        let scale = 414. / width.hypot(depth).max(1.);
        let min = points().filter_map(|p| p.elevation).min().unwrap_or(0);
        let max = points().filter_map(|p| p.elevation).max().unwrap_or(min);
        let duration = |line: &Vec<Point>| line.last().unwrap().utc_ms - line[0].utc_ms;
        let total = route.segments.iter().map(duration).sum::<i64>();
        let mut elapsed = 0;
        let lines = route
            .segments
            .iter()
            .map(|line| {
                let vertices = line
                    .iter()
                    .map(|p| {
                        let z =
                            (p.elevation.unwrap_or(min) - min) as f32 / (max - min).max(1) as f32;
                        let t = (elapsed + p.utc_ms - line[0].utc_ms) as f32 / total as f32;
                        (
                            [
                                (p.x as f32 - cx) * scale,
                                (p.y as f32 - cy) * scale,
                                z * 68.,
                            ],
                            t,
                        )
                    })
                    .collect();
                elapsed += duration(line);
                vertices
            })
            .collect();
        Self { lines }
    }

    fn frame(&self, progress: f32) -> RgbaImage {
        let mut image = RgbaImage::from_pixel(480, 288, Rgba([9, 29, 36, 215]));
        let (sin, cos) = (0.65 * (progress - 0.5)).sin_cos();
        let project = |[x, y, z]: [f32; 3]| {
            [
                240. + x * cos - y * sin,
                178. - 0.43 * (x * sin + y * cos) - z,
            ]
        };
        let mut head = None;
        for line in &self.lines {
            for pair in line.windows(2) {
                let [(a, t), (b, u)] = [pair[0], pair[1]];
                let (p, q) = (project(a), project(b));
                let steps = distance(p, q).ceil().max(1.) as u32;
                for i in 0..=steps {
                    let k = i as f32 / steps as f32;
                    let here = [p[0] + k * (q[0] - p[0]), p[1] + k * (q[1] - p[1])];
                    if t + k * (u - t) <= progress {
                        disc(&mut image, here, 2.4, [255, 190, 88]);
                        head = Some(here);
                    } else {
                        disc(&mut image, here, 1.3, [130, 168, 173]);
                    }
                }
            }
        }
        if let Some(p) = head {
            disc(&mut image, p, 7., [255, 250, 231]);
            disc(&mut image, p, 4., [255, 157, 48]);
        }
        image
    }
}

#[derive(serde::Serialize)]
pub(in crate::studio) struct Span {
    at: u32,
    first: u32,
    end: u32,
    length: u32,
}

impl Span {
    fn overlay(
        &self,
        scene: &Scene,
        original: &Path,
        dest: &Path,
        frames: u32,
        review: bool,
    ) -> Result<()> {
        let (scale, margin) = if review {
            ("scale=160:96,", 8)
        } else {
            ("", 24)
        };
        let filter = format!(
            "[1:v]{scale}setpts=PTS+{}/({FPS}*TB)[art];[0:v][art]overlay={margin}:{margin}:eof_action=pass:repeatlast=0[out]",
            self.at
        );
        let mut cmd = ffmpeg();
        cmd.args(["-protocol_whitelist", "file", "-i"])
            .arg(original)
            .args([
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-video_size",
                "480x288",
                "-framerate",
                &FPS.to_string(),
                "-i",
                "pipe:0",
                "-filter_complex",
                &filter,
                "-map",
                "[out]",
                "-map",
                if review { "0:a:0?" } else { "0:a:0" },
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
            ]);
        if review {
            cmd.args([
                "-bf",
                "0",
                "-video_track_timescale",
                "30000",
                "-map_metadata",
                "-1",
            ]);
        }
        let mut child = cmd.arg(dest).stdin(Stdio::piped()).spawn()?;
        let mut stream = child.stdin.take().unwrap();
        let write = (self.first..self.end).try_for_each(|i| {
            stream.write_all(
                scene
                    .frame(i as f32 / (self.length - 1).max(1) as f32)
                    .as_raw(),
            )
        });
        drop(stream);
        let status = child.wait()?;
        write?;
        ensure!(status.success(), "route composite failed");
        check_frames(dest, frames)
    }
}

impl Route {
    pub(in crate::studio) fn review_span(
        &self,
        start: u32,
        frames: u32,
        total: u32,
    ) -> Option<Span> {
        let animation = self.animation.as_ref()?;
        let length = animation
            .frames
            .min(total.saturating_sub(animation.at_frame));
        let first = start.saturating_sub(animation.at_frame);
        let end = length.min((start + frames).saturating_sub(animation.at_frame));
        (first < end).then_some(Span {
            at: animation.at_frame.saturating_sub(start),
            first,
            end,
            length,
        })
    }

    pub(in crate::studio) fn overlay_review(
        &self,
        input: &Path,
        out: &Path,
        frames: u32,
        span: &Span,
    ) -> Result<()> {
        span.overlay(&Scene::new(self), input, out, frames, true)
    }

    pub(in crate::studio) fn composite(&self, output: &Path, frames: u32) -> Result<()> {
        self.validate()?;
        let Some(span) = self.review_span(0, frames, frames) else {
            return Ok(());
        };
        let scene = Scene::new(self);
        for name in ["vertical.mp4", "landscape.mp4"] {
            let original = output.join(name);
            let dest = output.join("route.mp4");
            span.overlay(&scene, &original, &dest, frames, false)?;
            fs::rename(dest, original)?;
        }
        // Audio remixes rebuild the picture. Keep elapsed time only in the private bundle.
        let mut layer = self.clone();
        let start = layer.segments[0][0].utc_ms;
        layer.correction_s = 0;
        for point in layer.segments.iter_mut().flatten() {
            point.utc_ms -= start;
        }
        layer.validate()?;
        fs::write(output.join("route.json"), serde_json::to_vec(&layer)?)?;
        Ok(())
    }
}
