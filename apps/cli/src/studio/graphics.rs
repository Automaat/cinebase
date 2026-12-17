pub(super) mod map;
use super::{App, Web, cut_file, direction, failed, ideas::Config};
use crate::{
    captions::Captions,
    edit::{FPS, Plan},
    render::{check_frames, ffmpeg},
    titles,
    typography::Typeface,
};
use anyhow::{Context, Result, ensure};
use axum::{Json, extract::State, http::StatusCode};
use cinebase_catalog::Catalog;
use image::{Rgba, RgbaImage, imageops};
use map::Route;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, process::Stdio};
pub(super) const LENGTH: u32 = 4 * FPS;

fn label(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
fn routes(cache: &Path) -> Result<Vec<Route>> {
    let dir = cache.join("atlas");
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        || !["land.geojson", "routes.json"]
            .iter()
            .all(|f| dir.join(f).symlink_metadata().is_ok_and(|m| m.is_file()))
    {
        return Ok(vec![]);
    }
    let routes: Vec<Route> = serde_json::from_slice(&fs::read(dir.join("routes.json"))?)?;
    ensure!(
        routes
            .iter()
            .enumerate()
            .all(|(i, r)| r.valid() && routes[..i].iter().all(|v| v.name != r.name)),
        "invalid route list"
    );
    Ok(routes)
}

pub(crate) fn route_path(cache: &Path, name: &str) -> Result<Vec<map::Point>> {
    routes(cache)?
        .iter()
        .find(|r| r.name == name)
        .context("unknown atlas route")?
        .path()
}

pub(super) async fn options(State(app): State<App>) -> Web<Json<Value>> {
    let routes = routes(direction::cache(&app)?).map_err(failed)?;
    Ok(Json(
        json!({"fonts":app.fonts,"routes":routes.iter().map(|r|json!({"name":r.name,"origin":r.origin,"destination":r.destination})).collect::<Vec<_>>()}),
    ))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Design {
    #[serde(default)]
    source: String,
    title: String,
    kicker: String,
    font: String,
    route: Option<String>,
}
impl Design {
    pub(super) fn source(&self) -> &str {
        &self.source
    }

    pub(super) fn instruction(&self, standalone: bool) -> Result<Value> {
        let key = |s: &str| {
            !s.is_empty()
                && s.len() <= 255
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        };
        ensure!(
            self.valid()
                && key(&self.font)
                && self
                    .route
                    .as_deref()
                    .is_none_or(|s| label(s, 120) && !s.contains(['/', '\\']))
                && if standalone {
                    key(&self.source)
                } else {
                    self.source.is_empty()
                },
            "invalid graphic"
        );
        Ok(json!({"title":self.title,"kicker":self.kicker,"font":self.font,"route":self.route}))
    }

    pub(super) fn timeline_scene(
        &self,
        cache: &Path,
        fonts: &[Typeface],
        portrait: bool,
    ) -> Result<Scene> {
        ensure!(self.source.is_empty() && self.valid(), "invalid opening");
        let route = self
            .route
            .as_ref()
            .map(|name| {
                routes(cache)?
                    .into_iter()
                    .find(|r| &r.name == name)
                    .context("unknown route")
            })
            .transpose()?;
        Scene::new(cache, self, route.as_ref(), fonts, portrait)
    }

    fn valid(&self) -> bool {
        !self.source.starts_with("graphics-")
            && label(&self.title, 40)
            && (self.kicker.is_empty() || label(&self.kicker, 42))
    }
}

pub(super) struct Scene {
    pub(super) labels: Vec<String>,
    background: RgbaImage,
    heading: RgbaImage,
    points: Vec<map::Point>,
}
fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
impl Scene {
    #[cfg(test)]
    pub(super) fn sample() -> Self {
        Self {
            labels: vec![],
            background: RgbaImage::from_pixel(160, 150, Rgba([7, 20, 30, 255])),
            heading: RgbaImage::new(160, 150),
            points: vec![[15., 80.], [145., 80.]],
        }
    }

    pub(super) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.background.as_raw());
        hash.update(self.heading.as_raw());
        for value in self.points.iter().flatten() {
            hash.update(value.to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    fn new(
        cache: &Path,
        d: &Design,
        route: Option<&Route>,
        fonts: &[Typeface],
        portrait: bool,
    ) -> Result<Self> {
        let display = &fonts
            .iter()
            .find(|f| f.key == d.font)
            .context("font unavailable")?
            .font;
        let small = &fonts[0].font;
        let (w, h) = if portrait { (720, 1280) } else { (1280, 720) };
        let mut background = RgbaImage::from_pixel(
            w,
            h,
            Rgba([11, 37, 48, if route.is_some() { 255 } else { 100 }]),
        );
        let mut heading = RgbaImage::new(w, h);
        let y = if route.is_some() { 0.205 } else { 0.47 } * h as f32;
        let size = if portrait { 86. } else { 82. };
        titles::draw(&mut heading, display, &d.title, y, size, 0.012, 255);
        titles::draw(
            &mut heading,
            small,
            &d.kicker.to_uppercase(),
            y - size * 0.9,
            if portrait { 23. } else { 19. },
            0.18,
            244,
        );
        let mut points = vec![];
        let mut labels = vec![d.title.clone(), d.kicker.clone()];
        if let Some(route) = route {
            labels.extend([route.origin.clone(), route.destination.clone()]);
            points = map::paint(&mut background, route, &cache.join("atlas/land.geojson"))?;
            let first = points[0];
            let last = *points.last().unwrap();
            let first_above = first[1] < points[1][1];
            let last_above = last[1] < points[points.len() - 2][1];
            for (p, name, above) in [
                (first, &route.origin, first_above),
                (last, &route.destination, last_above),
            ] {
                let width = if portrait { 300 } else { 440 };
                let mut text = RgbaImage::new(width, 52);
                titles::draw(
                    &mut text,
                    small,
                    name,
                    35.,
                    if portrait { 33. } else { 29. },
                    0.,
                    255,
                );
                let x = (p[0] as i64 - i64::from(width) / 2).clamp(0, i64::from(w - width));
                let at = p[1] as i64 + if above { -64 } else { 10 };
                imageops::overlay(&mut background, &text, x, at);
            }
            titles::draw(
                &mut background,
                small,
                "TRASA ORIENTACYJNA",
                h as f32 * 0.855,
                19.,
                0.15,
                190,
            );
        }
        Ok(Self {
            labels,
            background,
            heading,
            points,
        })
    }
    fn frame(&self, n: u32, length: u32) -> RgbaImage {
        let mut img = self.background.clone();
        let t = n as f32 / (length - 1) as f32;
        let progress = ease((t - 0.09) / 0.67);
        if !self.points.is_empty() {
            map::trace(&mut img, &self.points, progress);
        }
        let lift = 1. - ease(t / 0.22);
        imageops::overlay(&mut img, &self.heading, 0, (lift * 25.) as i64);
        let cx = img.width() / 2;
        let radius = (55. * ease(t / 0.25)) as u32;
        let y = (img.height() as f32 * if self.points.is_empty() { 0.52 } else { 0.24 }) as u32;
        for x in cx - radius..cx + radius {
            for dy in 0..3 {
                img.put_pixel(x, y + dy, Rgba([252, 182, 85, 255]))
            }
        }
        let alpha = ease((1. - t) / 0.18);
        if alpha < 1. {
            for p in img.pixels_mut() {
                p.0[3] = (f32::from(p.0[3]) * alpha) as u8;
            }
        }
        img
    }

    fn overlay(&self, source: &Path, out: &Path, frames: u32) -> Result<()> {
        self.overlay_span(source, out, frames, None)
    }

    pub(super) fn overlay_span(
        &self,
        source: &Path,
        out: &Path,
        frames: u32,
        segment: Option<(u32, u32)>,
    ) -> Result<()> {
        let (start, total) = segment.unwrap_or((0, frames));
        let length = LENGTH.min(total);
        let size = format!("{}x{}", self.background.width(), self.background.height());
        let mut cmd = ffmpeg();
        cmd.args(["-protocol_whitelist","file","-i"]).arg(source)
        .args(["-f","rawvideo","-pix_fmt","rgba","-video_size",&size,"-framerate",&FPS.to_string(),"-i","pipe:0",
        "-filter_complex","[1:v][0:v]scale2ref[art][movie];[movie][art]overlay=eof_action=pass:repeatlast=0[out]",
        "-map","[out]","-map","0:a:0?","-c:a","copy","-c:v","libx264","-crf","17","-preset","veryfast","-movflags","+faststart","-video_track_timescale","30000"]);
        if segment.is_some() {
            cmd.args(["-bf", "0"]);
        }
        cmd.arg(out).stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        let mut stream = child.stdin.take().unwrap();
        let write = (start..length.min(start + frames))
            .try_for_each(|n| stream.write_all(self.frame(n, length.max(2)).as_raw()));
        drop(stream);
        let status = child.wait()?;
        write?;
        ensure!(status.success(), "composite failed");
        check_frames(out, frames)
    }
}

pub(super) async fn make(State(app): State<App>, Json(d): Json<Design>) -> Web<Json<Value>> {
    let cache = direction::cache(&app)?;
    if !d.valid() || !app.fonts.iter().any(|f| f.key == d.font) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let route = if let Some(name) = &d.route {
        Some(
            routes(cache)
                .map_err(failed)?
                .into_iter()
                .find(|r| &r.name == name)
                .ok_or(StatusCode::BAD_REQUEST)?,
        )
    } else {
        None
    };
    let file = cut_file(cache, &d.source, "edit.json").ok_or(StatusCode::NOT_FOUND)?;
    if crate::remotion::present(file.parent().ok_or(StatusCode::NOT_FOUND)?).map_err(failed)? {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut plan: Plan =
        serde_json::from_slice(&fs::read(file).map_err(failed)?).map_err(failed)?;
    let cfg = fs::read(cache.join("director.json")).map_err(failed)?;
    let slug = format!(
        "graphics-{}",
        direction::digest(&("atlas-v1", &d, &route, &plan, &app.fonts[0].key, &cfg))?
    );
    let worker = app.clone();
    direction::schedule(app, slug.clone(), move |cache| {
        let db = Catalog::read_view(&worker.path)?;
        let total = plan.validate(&db)?;
        ensure!(total >= FPS, "select at least one second");
        plan.name = format!(
            "{} · {}",
            if route.is_some() { "Mapa" } else { "Tytuł" },
            d.title
        );
        let root = cache.join("edits");
        let stage = tempfile::tempdir_in(&root)?;
        for name in ["vertical.mp4", "landscape.mp4"] {
            let input = cut_file(cache, &d.source, name).context("missing preview")?;
            Scene::new(
                cache,
                &d,
                route.as_ref(),
                &worker.fonts,
                name == "vertical.mp4",
            )?
            .overlay(&input, &stage.path().join(name), total)?;
        }
        fs::write(
            stage.path().join("edit.json"),
            serde_json::to_vec_pretty(&plan)?,
        )?;
        fs::write(
            stage.path().join("graphics.json"),
            serde_json::to_vec_pretty(&d)?,
        )?;
        if let Some(srt) = cut_file(cache, &d.source, "speech.srt") {
            let cues = srt.with_file_name("cues.json");
            ensure!(cues.symlink_metadata()?.is_file(), "invalid captions");
            let cfg: Config = serde_json::from_slice(&cfg)?;
            Captions {
                folder: stage.path().to_owned(),
                font: Some(cfg.caption_font),
                face: cfg.caption_face,
                cues: Some(cues),
            }
            .run(&db)?;
        }
        ensure!(!root.join(&slug).try_exists()?, "existing edit");
        fs::rename(stage.path(), root.join(&slug))?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_text_and_no_nested_composites() {
        let mut d = Design {
            source: "trip".into(),
            title: "Za kołem podbiegunowym".into(),
            kicker: String::new(),
            font: "book".into(),
            route: None,
        };
        assert!(d.valid());
        d.source = "graphics-preview".into();
        assert!(!d.valid());
        assert!(!label("line\nbreak", 42));
        assert!(!label(&"Ł".repeat(41), 40));
        assert!(!label("  ", 40));
    }
    #[test]
    fn movement_ends_on_a_transparent_frame() {
        let scene = Scene::sample();
        let early = scene.frame(1, LENGTH);
        let late = scene.frame(94, LENGTH);
        assert_ne!(early.get_pixel(80, 80), late.get_pixel(80, 80));
        assert!(scene.frame(LENGTH - 1, LENGTH).pixels().all(|p| p[3] == 0));
    }
}
