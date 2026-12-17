use anyhow::{Result, ensure};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub type Point = [f32; 2];

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub name: String,
    pub origin: String,
    pub destination: String,
    pub points: Vec<Point>,
}
impl Route {
    pub(super) fn path(&self) -> Result<Vec<Point>> {
        let projection = Projection::new(self, 1000., 500.)?;
        Ok(self.points.iter().map(|&p| projection.project(p)).collect())
    }

    pub fn valid(&self) -> bool {
        (2..=512).contains(&self.points.len())
            && [&self.name, &self.origin, &self.destination]
                .iter()
                .all(|s| super::label(s, 32))
            && self
                .points
                .iter()
                .all(|[x, y]| (-180.0..=180.).contains(x) && (-85.0..=85.).contains(y))
            && self.points.windows(2).all(|p| p[0] != p[1])
    }
}
#[derive(Deserialize)]
struct Land {
    features: Vec<Feature>,
}
#[derive(Deserialize)]
struct Feature {
    geometry: Geometry,
}
#[derive(Deserialize)]
#[serde(tag = "type", content = "coordinates")]
enum Geometry {
    Polygon(Vec<Vec<Point>>),
    MultiPolygon(Vec<Vec<Vec<Point>>>),
}

struct Projection {
    center: Point,
    offset: Point,
    scale: Point,
}
impl Projection {
    fn new(route: &Route, w: f32, h: f32) -> Result<Self> {
        ensure!(route.valid(), "invalid route");
        let (mut lo, mut hi) = (route.points[0], route.points[0]);
        for p in &route.points {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let center = [(hi[0] + lo[0]) * 0.5, (hi[1] + lo[1]) * 0.5];
        let cos = center[1].to_radians().cos();
        let dx = hi[0] - lo[0];
        let dy = hi[1] - lo[1];
        ensure!(
            dx <= 120. && dy <= 65. && dx * cos + dy > 0.001,
            "use a regional route"
        );
        let k = (w * 0.56 / (dx * cos)).min(h * 0.25 / dy);
        Ok(Self {
            center,
            offset: [w * 0.5, h * 0.46],
            scale: [cos * k, -k],
        })
    }
    fn project(&self, [x, y]: Point) -> Point {
        [
            (x - self.center[0]) * self.scale[0] + self.offset[0],
            (y - self.center[1]) * self.scale[1] + self.offset[1],
        ]
    }

    fn fill(&self, img: &mut RgbaImage, polygon: &[Vec<Point>]) {
        let mut rows = Vec::<Vec<f32>>::new();
        let h = img.height() as usize;
        for ring in polygon {
            for edge in ring.windows(2) {
                let [x, y] = self.project(edge[0]);
                let [x2, y2] = self.project(edge[1]);
                let start = y.min(y2).ceil() as usize;
                let end = h.min(y.max(y2).ceil() as usize);
                if start >= end {
                    continue;
                }
                if rows.is_empty() {
                    rows.resize_with(h, Vec::new)
                }
                for (i, row) in rows[start..end].iter_mut().enumerate() {
                    row.push(x + (x2 - x) * ((i + start) as f32 - y) / (y2 - y));
                }
            }
        }
        for (y, row) in rows.iter_mut().enumerate() {
            row.sort_by(f32::total_cmp);
            for [left, right] in row.as_chunks::<2>().0 {
                for x in (left.ceil() as u32)..img.width().min(right.ceil() as u32) {
                    img.put_pixel(x, y as u32, Rgba([58, 98, 104, 255]));
                }
            }
        }
    }
}

pub fn paint(img: &mut RgbaImage, route: &Route, file: &Path) -> Result<Vec<Point>> {
    let w = img.width() as f32;
    let h = img.height() as f32;
    let view = Projection::new(route, w, h)?;
    let land: Land = serde_json::from_slice(&std::fs::read(file)?)?;
    for f in land.features {
        match f.geometry {
            Geometry::Polygon(p) => view.fill(img, &p),
            Geometry::MultiPolygon(ps) => {
                for p in ps {
                    view.fill(img, &p)
                }
            }
        }
    }
    for (x, y, p) in img.enumerate_pixels_mut() {
        let dx = x as f32 / w - 0.5;
        let dy = y as f32 / h - 0.46;
        let light = (1.08 - 1.6 * dx * dx - 3.5 * dy * dy).max(0.24);
        let grid = if x % 72 == 0 || y % 72 == 0 { 10. } else { 0. };
        for v in &mut p.0[..3] {
            *v = (*v as f32 * light + grid) as u8;
        }
    }
    Ok(route.points.iter().map(|p| view.project(*p)).collect())
}

pub fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub fn disc(img: &mut RgbaImage, center: Point, r: f32, color: [u8; 3]) {
    let [cx, cy] = center;
    for y in (cy - r - 1.) as u32..img.height().min((cy + r + 2.) as u32) {
        for x in (cx - r - 1.) as u32..img.width().min((cx + r + 2.) as u32) {
            let t = (r + 0.5 - distance([x as f32, y as f32], center)).clamp(0., 1.);
            if t == 0. {
                continue;
            }
            let pixel = img.get_pixel_mut(x, y);
            for (p, c) in pixel.0[..3].iter_mut().zip(color) {
                *p = (f32::from(*p) * (1. - t) + f32::from(c) * t) as u8;
            }
            pixel.0[3] = 255;
        }
    }
}
pub fn trace(img: &mut RgbaImage, path: &[Point], progress: f32) {
    let length = path.windows(2).map(|p| distance(p[0], p[1])).sum::<f32>();
    let mut at = 0.;
    let mut head = path[0];
    let gold = [255, 190, 88];
    for pair in path.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let len = distance(a, b);
        let n = len.ceil() as u32;
        for step in 0..n {
            let t = step as f32 / n as f32;
            let d = at + t * len;
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            if d <= progress * length {
                head = p;
                disc(img, p, 2.7, gold)
            } else if (d as u32) % 14 < 6 {
                disc(img, p, 1.3, [184, 206, 201])
            }
        }
        at += len;
    }
    for p in [path[0], path[path.len() - 1]] {
        disc(img, p, 9., [255, 249, 230]);
        disc(img, p, 5., [12, 34, 41]);
    }
    disc(img, head, 7., gold);
    disc(img, head, 3., [255, 249, 230]);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regional_projection_preserves_north_and_rejects_wrap() {
        let mut route = Route {
            name: "Bay".into(),
            origin: "Port".into(),
            destination: "Cape".into(),
            points: vec![[11., 72.], [11., 73.]],
        };
        let p = Projection::new(&route, 720., 1280.).unwrap();
        assert!(p.project([11., 73.])[1] < p.project([11., 72.])[1]);
        route.points = vec![[179., 45.], [-178., 46.]];
        assert!(Projection::new(&route, 720., 1280.).is_err());
        route.points = vec![[10., 45.], [10., 45.]];
        assert!(!route.valid());
    }
    #[test]
    fn clip_land_and_preserve_holes() {
        let p = Projection {
            offset: [0.; 2],
            center: [0.; 2],
            scale: [1.; 2],
        };
        let mut img = RgbaImage::new(8, 8);
        p.fill(
            &mut img,
            &[
                vec![[-10., 1.], [10., 1.], [10., 6.], [-10., 6.], [-10., 1.]],
                vec![[2., 2.], [5., 2.], [5., 4.], [2., 4.], [2., 2.]],
            ],
        );
        assert_eq!(img.get_pixel(0, 3)[3], 255);
        assert_eq!(img.get_pixel(3, 3)[3], 0);
        assert_eq!(img.get_pixel(3, 7)[3], 0);
    }
}
