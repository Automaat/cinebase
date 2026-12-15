use ab_glyph::{Font, FontArc, FontVec, ScaleFont, point};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Source {
    name: String,
    path: PathBuf,
    #[serde(default)]
    face: u32,
}

#[derive(Serialize)]
pub struct Typeface {
    name: String,
    pub(crate) key: String,
    #[serde(skip)]
    pub(crate) font: FontArc,
}

pub fn load(path: &Path) -> Result<Vec<Typeface>> {
    let sources: Vec<Source> = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(!sources.is_empty(), "empty font list");
    sources
        .into_iter()
        .map(|s| {
            let bytes = fs::read(s.path)?;
            let key = format!("{:x}-{}", Sha256::digest(&bytes), s.face);
            let font = FontArc::new(FontVec::try_from_vec_and_index(bytes, s.face)?);
            ensure!(
                "ąćęłńóśźżĄĆĘŁŃÓŚŹŻ"
                    .chars()
                    .all(|c| font.glyph_id(c).0 != 0),
                "missing Polish glyphs in {}",
                s.name
            );
            Ok(Typeface {
                name: s.name,
                key,
                font,
            })
        })
        .collect()
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Backdrop {
    Plate,
    Shadow,
    Ink,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Style {
    font: String,
    size: u32,
    tracking: i32,
    margin: u32,
    position: u32,
    wrap: bool,
    backdrop: Backdrop,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    colors: Option<Colors>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Colors {
    text: [u8; 3],
    background: [u8; 3],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub version: u32,
    pub heading: String,
    title: Style,
    dialogue: Style,
}

impl Design {
    pub fn check_portrait(
        &self,
        fonts: &[Typeface],
        cards: &[crate::captions::Card],
    ) -> Result<()> {
        self.validate(fonts)?;
        if !self.heading.trim().is_empty() {
            self.title
                .layout(self.title.resolve(fonts)?, &normalize(&self.heading), 1080)?;
        }
        let font = self.dialogue.resolve(fonts)?;
        for card in cards {
            self.dialogue.layout(font, &normalize(&card.text), 1080)?;
        }
        Ok(())
    }

    pub fn cover(&self, fonts: &[Typeface], landscape: bool) -> Result<RgbaImage> {
        self.validate(fonts)?;
        let mut frame = if landscape {
            RgbaImage::new(1920, 1080)
        } else {
            RgbaImage::new(1080, 1920)
        };
        if !self.heading.trim().is_empty() {
            self.title.draw(&mut frame, fonts, &self.heading)?;
        }
        Ok(frame)
    }

    pub fn validate(&self, fonts: &[Typeface]) -> Result<()> {
        ensure!(
            self.version == 1
                && self.heading.chars().count() <= 64
                && !self.heading.contains(char::is_control),
            "invalid heading"
        );
        self.title.validate(true)?;
        self.dialogue.validate(false)?;
        for style in [&self.title, &self.dialogue] {
            style.resolve(fonts)?;
        }
        Ok(())
    }

    pub fn paint(
        &self,
        fonts: &[Typeface],
        opening: bool,
        text: Option<&str>,
    ) -> Result<RgbaImage> {
        let mut frame = RgbaImage::new(1080, 1920);
        if opening && !self.heading.trim().is_empty() {
            self.title.draw(&mut frame, fonts, &self.heading)?;
        }
        if let Some(text) = text {
            self.dialogue.draw(&mut frame, fonts, text)?;
        }
        Ok(frame)
    }
}

fn measure(font: &FontArc, text: &str, size: f32, spacing: f32) -> f32 {
    let scaled = font.as_scaled(size);
    let mut width = 0.;
    let mut previous = None;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(prev) = previous {
            width += scaled.kern(prev, id) + spacing * size;
        }
        width += scaled.h_advance(id);
        previous = Some(id);
    }
    width
}

fn wrap(text: &str, available: f32, width: impl Fn(&str) -> f32) -> Vec<&str> {
    if width(text) > available
        && let Some((i, _)) = text.match_indices(' ').min_by(|(a, _), (b, _)| {
            let cost = |i: usize| width(&text[..i]).max(width(&text[i + 1..]));
            cost(*a).total_cmp(&cost(*b))
        })
    {
        return vec![&text[..i], &text[i + 1..]];
    }
    vec![text]
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Layout<'a> {
    rows: Vec<&'a str>,
    size: f32,
    width: u32,
}

impl Style {
    fn validate(&self, title: bool) -> Result<()> {
        let positions = if title { 18..=44 } else { 60..=78 };
        let sizes = if title { 64..=160 } else { 48..=104 };
        ensure!(
            sizes.contains(&self.size)
                && (-2..=12).contains(&self.tracking)
                && (5..=22).contains(&self.margin)
                && positions.contains(&self.position),
            "invalid layout"
        );
        Ok(())
    }

    fn resolve<'a>(&self, fonts: &'a [Typeface]) -> Result<&'a FontArc> {
        fonts
            .iter()
            .find(|f| f.key == self.font)
            .map(|f| &f.font)
            .context("font version unavailable")
    }

    fn layout<'a>(&self, font: &FontArc, text: &'a str, frame_width: u32) -> Result<Layout<'a>> {
        ensure!(
            text.chars().all(|c| font.glyph_id(c).0 != 0),
            "missing glyph"
        );
        let size = if frame_width == 1920 {
            self.size.min(104)
        } else {
            self.size
        } as f32;
        let spacing = self.tracking as f32 / 100.;
        let limit = (frame_width - 2 * (frame_width * self.margin / 100 + 34)) as f32;
        let width = |s: &str| measure(font, s, size, spacing);
        let rows = if self.wrap {
            wrap(text, limit, width)
        } else {
            vec![text]
        };
        let widest = rows.iter().map(|s| width(s)).fold(1., f32::max);
        let size = size * (limit / widest).min(1.);
        ensure!(size >= 24., "text too wide for safe area");
        let width = (widest.min(limit).ceil() as u32 + 66).next_multiple_of(2);
        Ok(Layout { rows, size, width })
    }

    fn draw(&self, frame: &mut RgbaImage, fonts: &[Typeface], text: &str) -> Result<()> {
        let font = self.resolve(fonts)?;
        let normalized = normalize(text);
        let Layout { rows, size, width } = self.layout(font, &normalized, frame.width())?;
        let spacing = self.tracking as f32 / 100.;
        let scaled = font.as_scaled(size);
        let step = size * 0.94;
        let height = (rows.len() as f32 * step).ceil() as u32 + 42;
        let mut glyphs = RgbaImage::new(width, height);
        let base =
            (height as f32 - (rows.len() - 1) as f32 * step + scaled.ascent() + scaled.descent())
                / 2.;
        for (i, line) in rows.iter().enumerate() {
            let mut x = (width as f32 - measure(font, line, size, spacing)) * 0.5;
            let mut prev = None;
            for c in line.chars() {
                let mut glyph = scaled.scaled_glyph(c);
                if let Some(p) = prev {
                    x += scaled.kern(p, glyph.id) + spacing * size;
                }
                prev = Some(glyph.id);
                glyph.position = point(x, base + i as f32 * step);
                x += scaled.h_advance(glyph.id);
                if let Some(shape) = font.outline_glyph(glyph) {
                    let bounds = shape.px_bounds();
                    shape.draw(|dx, dy, v| {
                        let x = bounds.min.x as i32 + dx as i32;
                        let y = bounds.min.y as i32 + dy as i32;
                        if let Some(pixel) = glyphs.get_pixel_mut_checked(x as u32, y as u32) {
                            *pixel = Rgba([255, 251, 240, pixel[3].max((v * 255.) as u8)]);
                        }
                    });
                }
            }
        }
        let x = (frame.width() - width) / 2;
        let y = frame.height() * self.position / 100 - height / 2;
        let mut background = RgbaImage::new(width, height);
        match self.backdrop {
            Backdrop::Plate | Backdrop::Ink => {
                let radius = if matches!(self.backdrop, Backdrop::Plate) {
                    18
                } else {
                    4
                };
                let color = if matches!(self.backdrop, Backdrop::Plate) {
                    [10, 12, 16, 197]
                } else {
                    [255, 201, 96, 255]
                };
                for (u, v, p) in background.enumerate_pixels_mut() {
                    let dx = u.abs_diff(width / 2).saturating_sub(width / 2 - radius);
                    let dy = v.abs_diff(height / 2).saturating_sub(height / 2 - radius);
                    if dx * dx + dy * dy <= radius * radius {
                        *p = Rgba(color);
                    }
                }
                if matches!(self.backdrop, Backdrop::Ink) {
                    for p in glyphs.pixels_mut() {
                        *p = Rgba([19, 19, 21, p[3]]);
                    }
                }
            }
            Backdrop::Shadow => {
                for (p, g) in background.pixels_mut().zip(glyphs.pixels()) {
                    *p = Rgba([0, 0, 0, g[3]]);
                }
                let halo = imageops::blur(&background, 5.);
                for (p, b) in background.pixels_mut().zip(halo.pixels()) {
                    p[3] = b[3].saturating_mul(4);
                }
            }
        }
        if let Some(colors) = self.colors {
            for (p, g) in background.pixels_mut().zip(glyphs.pixels_mut()) {
                p.0[..3].copy_from_slice(&colors.background);
                g.0[..3].copy_from_slice(&colors.text);
            }
        }
        imageops::overlay(&mut background, &glyphs, 0, 0);
        imageops::overlay(frame, &background, x.into(), y.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn balance_words_and_keep_polish_characters() {
        assert_eq!(
            wrap("Dzień na łodzi", 9., |s| s.chars().count() as f32),
            ["Dzień", "na łodzi"]
        );
        assert_eq!(wrap("Łódź", 2., |s| s.len() as f32), ["Łódź"]);
    }
    #[test]
    fn font_versions_and_safe_edges() {
        let Some(path) = std::env::var_os("CINEBASE_TEST_FONT") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("typefaces.json");
        fs::write(
            &config,
            serde_json::to_vec(&serde_json::json!([{"name":"test","path":path.to_str().unwrap()}]))
                .unwrap(),
        )
        .unwrap();
        let fonts = load(&config).unwrap();
        assert!(
            serde_json::to_value(&fonts).unwrap()[0]
                .get("path")
                .is_none()
        );
        let title = Style {
            font: fonts[0].key.clone(),
            size: 160,
            tracking: 12,
            margin: 22,
            position: 44,
            wrap: true,
            backdrop: Backdrop::Ink,
            colors: None,
        };
        let dialogue = Style {
            size: 104,
            position: 60,
            backdrop: Backdrop::Plate,
            ..title.clone()
        };
        let mut design = Design {
            heading: "Długi tytuł znad morza".into(),
            title,
            dialogue,
            version: 1,
        };
        design.validate(&fonts).unwrap();
        let img = design
            .paint(&fonts, true, Some("Śnieg i wzburzona woda"))
            .unwrap();
        let mut seen = [false; 2];
        for (x, y, p) in img.enumerate_pixels().filter(|(_, _, p)| p[3] != 0) {
            assert!((237..843).contains(&x));
            seen[usize::from(y >= 1024)] = true;
            assert!(p[3] > 0);
        }
        assert_eq!(seen, [true, true]);
        design.title.colors = Some(Colors {
            text: [255, 0, 0],
            background: [0, 128, 0],
        });
        design.heading = "Zażółć gęślą jaźń".into();
        for (landscape, dims) in [(true, (1920, 1080)), (false, (1080, 1920))] {
            let cover = design.cover(&fonts, landscape).unwrap();
            assert_eq!(cover.dimensions(), dims);
            assert!(cover.pixels().any(|p| p.0 == [255, 0, 0, 255]));
            assert!(cover.pixels().any(|p| p.0 == [0, 128, 0, 255]));
            let margin = cover.width() * design.title.margin / 100;
            assert!(
                cover.enumerate_pixels().all(|(x, _, p)| {
                    p[3] == 0 || (margin..cover.width() - margin).contains(&x)
                })
            );
        }
        let plate = design.title.layout(&fonts[0].font, "Mazury", 1920).unwrap();
        let measured = measure(&fonts[0].font, "Mazury", plate.size, 0.12);
        assert_eq!(plate.size, 104.);
        assert!((66.0..68.0).contains(&(plate.width as f32 - measured)));
        let cards = [crate::captions::Card {
            start: 0,
            end: 30,
            text: "Łódź na wodzie ".repeat(12),
        }];
        crate::captions::validate(&cards, 30).unwrap();
        assert!(design.check_portrait(&fonts, &cards).is_err());
        assert!(design.paint(&fonts, false, Some(&cards[0].text)).is_err());
        design.heading = "W".repeat(64);
        assert!(design.cover(&fonts, false).is_err());
        design.heading.clear();
        design.title.font.push('x');
        assert!(design.validate(&fonts).is_err());
    }

    #[test]
    fn role_limits_keep_layers_separate() {
        let mut style = Style {
            font: String::new(),
            size: 90,
            tracking: 2,
            margin: 10,
            position: 23,
            wrap: true,
            backdrop: Backdrop::Shadow,
            colors: None,
        };
        assert!(style.validate(true).is_ok());
        assert!(style.validate(false).is_err());
        style.position = 70;
        assert!(style.validate(false).is_ok());
        style.margin = u32::MAX;
        assert!(style.validate(false).is_err());
    }
}
