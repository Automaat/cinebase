use crate::edit::Shot;
use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use image::{Rgba, RgbaImage};

pub fn load(path: &std::path::Path, face: u32) -> anyhow::Result<FontArc> {
    let font = ab_glyph::FontVec::try_from_vec_and_index(std::fs::read(path)?, face)?;
    Ok(FontArc::new(font))
}

pub(crate) fn draw(
    img: &mut RgbaImage,
    font: &FontArc,
    text: &str,
    y: f32,
    size: f32,
    spacing: f32,
    opacity: u8,
) {
    if text.is_empty() {
        return;
    }
    let measure = |px: f32| {
        let scaled = font.as_scaled(PxScale::from(px));
        text.chars()
            .map(|c| scaled.h_advance(scaled.glyph_id(c)) + px * spacing)
            .sum::<f32>()
            - px * spacing
    };
    let w = img.width() as f32;
    let size = size * (w * 0.84 / measure(size)).min(1.);
    let scaled = font.as_scaled(PxScale::from(size));
    let mut x = (w - measure(size)) / 2.;
    for c in text.chars() {
        let mut glyph = scaled.scaled_glyph(c);
        glyph.position = point(x, y);
        x += scaled.h_advance(glyph.id) + size * spacing;
        if let Some(shape) = font.outline_glyph(glyph) {
            let bounds = shape.px_bounds();
            shape.draw(|dx, dy, v| {
                let px = bounds.min.x as i32 + dx as i32;
                let py = bounds.min.y as i32 + dy as i32;
                if let Some(pixel) = img.get_pixel_mut_checked(px as u32, py as u32) {
                    *pixel = Rgba([255, 251, 238, (v * f32::from(opacity)) as u8]);
                }
            });
        }
    }
}

pub fn overlay(font: &FontArc, shot: &Shot, width: u32, height: u32) -> RgbaImage {
    let mut image = RgbaImage::new(width, height);
    let mid = height as f32 * 0.48;
    let unit = width.min(height) as f32;
    draw(&mut image, font, &shot.title, mid, unit * 0.155, 0.07, 255);
    draw(
        &mut image,
        font,
        &shot.subtitle,
        if shot.reveal.as_ref().is_some_and(|r| r.exif) {
            height as f32 * 0.86
        } else {
            mid + unit * 0.075
        },
        unit * 0.038,
        0.18,
        232,
    );
    image
}
