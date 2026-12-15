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

impl Route {
    pub(in crate::studio) fn composite(&self, output: &Path, frames: u32) -> Result<()> {
        self.validate()?;
        let Some(anim) = &self.animation else {
            return Ok(());
        };
        if anim.at_frame >= frames {
            return Ok(());
        }
        let length = anim.frames.min(frames - anim.at_frame);
        let scene = Scene::new(self);
        let filter = format!(
            "[1:v]setpts=PTS+{}/({FPS}*TB)[art];[0:v][art]overlay=24:24:eof_action=pass:repeatlast=0[out]",
            anim.at_frame
        );
        for name in ["vertical.mp4", "landscape.mp4"] {
            let original = output.join(name);
            let dest = output.join("route.mp4");
            let mut child = ffmpeg()
                .args(["-protocol_whitelist", "file", "-i"])
                .arg(&original)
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
                .arg(&dest)
                .stdin(Stdio::piped())
                .spawn()?;
            let mut stream = child.stdin.take().unwrap();
            let write = (0..length).try_for_each(|i| {
                stream.write_all(scene.frame(i as f32 / (length - 1).max(1) as f32).as_raw())
            });
            drop(stream);
            let status = child.wait()?;
            write?;
            ensure!(status.success(), "route composite failed");
            check_frames(&dest, frames)?;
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
