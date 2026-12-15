use super::{Target, jpeg, transform};
use crate::{
    edit::{Look, Plan, Shot},
    render::{ffmpeg, input, video_filter},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use image::RgbImage;
use std::path::Path;

fn sample(s: &Shot, cache: &Path, luts: Option<&Path>) -> Result<RgbImage> {
    let scratch = tempfile::tempdir()?;
    transform(s, cache, luts, scratch.path())?;
    let path = std::path::absolute(cache.join(format!("{}.mp4", s.asset)))?;
    ensure!(path.symlink_metadata()?.is_file(), "missing proxy");
    let mut cmd = ffmpeg();
    input(&mut cmd, &path, s.start_ms);
    let at = (s.play_frames() / 2).min(12);
    let filter = format!("{},select='eq(n,{at})'", video_filter(s, 180, 320, false));
    let out = cmd
        .current_dir(scratch.path())
        .args([
            "-map",
            "0:V:0",
            "-vf",
            &filter,
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;
    ensure!(out.status.success(), "cannot measure video");
    RgbImage::from_raw(180, 320, out.stdout).context("missing sample")
}

fn means(frame: &RgbImage) -> [f32; 3] {
    let mut sum = [0u64; 3];
    for pixel in frame.pixels() {
        for (total, v) in sum.iter_mut().zip(pixel.0) {
            *total += u64::from(v);
        }
    }
    sum.map(|v| v as f32 / (frame.width() * frame.height()) as f32)
}

fn usable_brightness([r, g, b]: [f32; 3]) -> Option<f32> {
    let value = 0.213 * r + 0.715 * g + 0.072 * b;
    (8.0..=247.0).contains(&value).then_some(value)
}

fn midpoint(source: [f32; 3], neighbor: [f32; 3]) -> Option<[f32; 3]> {
    // Averaging first can hide a clipped reference.
    usable_brightness(source)?;
    usable_brightness(neighbor)?;
    Some(std::array::from_fn(|i| (source[i] + neighbor[i]) * 0.5))
}

fn gains(source: [f32; 3], target: [f32; 3]) -> Option<[f32; 3]> {
    let (a, b) = (usable_brightness(source)?, usable_brightness(target)?);
    let exposure = (b / a).clamp(0.75, 1.33);
    Some(std::array::from_fn(|i| {
        let balance = ((target[i] + 12.) / (b + 12.)) / ((source[i] + 12.) / (a + 12.));
        exposure * balance.clamp(0.8, 1.25)
    }))
}

fn warnings(frame: &RgbImage, shot: &Shot) -> Vec<String> {
    let mut clipped = 0;
    let mut detail = 0u64;
    let gray = |x, y| {
        let [r, g, b] = frame.get_pixel(x, y).0;
        (i32::from(r) + 2 * i32::from(g) + i32::from(b)) / 4
    };
    for (x, y, p) in frame.enumerate_pixels() {
        if p.0.iter().any(|v| *v >= 253) || gray(x, y) <= 3 {
            clipped += 1
        }
        if x > 0 && y > 0 && x + 1 < frame.width() && y + 1 < frame.height() {
            let laplace =
                4 * gray(x, y) - gray(x - 1, y) - gray(x + 1, y) - gray(x, y - 1) - gray(x, y + 1);
            detail += laplace.unsigned_abs() as u64;
        }
    }
    let count = frame.width() * frame.height();
    let mut result = vec![];
    if clipped > count / 20 {
        result.push("clipping".into())
    }
    if detail < 2 * u64::from(count) {
        result.push("blur".into())
    }
    if let Some(f) = &shot.finish {
        if f.settings.portrait && f.curve.is_empty() && shot.pan.is_empty() {
            result.push("no_track".into());
        }
        let positions = if f.curve.is_empty() {
            &shot.pan
        } else {
            &f.curve
        };
        if std::iter::once(&shot.focus_x)
            .chain(positions)
            .any(|x| !(0.12..=0.88).contains(x))
        {
            result.push("framing".into());
        }
    }
    result
}

fn reference(
    db: &Catalog,
    shots: &[Shot],
    index: usize,
    target: &Target,
    source: [f32; 3],
    cache: &Path,
    luts: Option<&Path>,
) -> Result<Option<[f32; 3]>> {
    match target {
        Target::Off => Ok(None),
        Target::Jpeg { id, revision } => Ok(Some(means(&jpeg(db, *id, revision)?))),
        Target::Adjacent => {
            for j in [index.checked_sub(1), Some(index + 1)]
                .into_iter()
                .flatten()
            {
                if let Some(s) = shots.get(j)
                    && db.get(s.asset)?.kind == "video"
                {
                    let neighbor = means(&sample(s, cache, luts)?);
                    // A leading mutual pair shares a midpoint. Later shots follow the corrected frame.
                    if s.finish
                        .as_ref()
                        .is_some_and(|f| f.gains.is_none() && f.settings.target == Target::Adjacent)
                    {
                        return Ok(midpoint(source, neighbor));
                    }
                    return Ok(Some(neighbor));
                }
            }
            Ok(None)
        }
    }
}

fn check_motion(shots: &mut [Shot], filters: &str) {
    if !filters.split_whitespace().any(|word| word == "deshake") {
        for shot in shots {
            if let Some(f) = &mut shot.finish
                && f.gains.is_none()
                && f.settings.stabilize
            {
                f.settings.stabilize = false;
                f.warnings.push("no_stabilizer".into());
            }
        }
    }
}

pub fn resolve(db: &Catalog, plan: &mut Plan, cache: &Path, luts: Option<&Path>) -> Result<()> {
    if plan.shots.iter().any(|s| {
        s.finish
            .as_ref()
            .is_some_and(|f| f.gains.is_none() && f.settings.stabilize)
    }) {
        check_motion(
            &mut plan.shots,
            &String::from_utf8_lossy(&ffmpeg().args(["-filters"]).output()?.stdout),
        );
    }
    // Resolve fixed references first, then propagate matches in timeline order.
    let mut pending = plan
        .shots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let f = s.finish.as_ref()?;
            f.gains
                .is_none()
                .then_some((f.settings.target == Target::Adjacent, i))
        })
        .collect::<Vec<_>>();
    pending.sort_unstable();
    for (_, index) in pending {
        let s = &plan.shots[index];
        let f = s.finish.as_ref().unwrap();
        let mut shot = s.clone();
        let before = sample(s, cache, luts)?;
        let source = means(&before);
        let target = reference(
            db,
            &plan.shots,
            index,
            &f.settings.target,
            source,
            cache,
            luts,
        )?;
        let adjustment = target.and_then(|rgb| gains(source, rgb));
        let applied = adjustment.unwrap_or([1.; 3]);
        shot.finish.as_mut().unwrap().gains = Some(applied);
        let after = if applied == [1.; 3] {
            before
        } else {
            sample(&shot, cache, luts)?
        };
        let mut checks = warnings(&after, &shot);
        if f.settings.target != Target::Off && adjustment.is_none() {
            checks.push("no_match".into());
        }
        shot.finish.as_mut().unwrap().warnings.extend(checks);
        plan.shots[index] = shot;
    }
    Ok(())
}

pub fn compare(shot: &Shot, cache: &Path, luts: Option<&Path>) -> Result<[RgbImage; 2]> {
    let mut native = shot.clone();
    native.finish = None;
    native.look = Look::Native;
    native.exposure = 0.;
    Ok([sample(&native, cache, None)?, sample(shot, cache, luts)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutual_match_rejects_extreme_inputs_before_averaging() {
        for extreme in [0., 7., 248., 250., 255.] {
            assert_eq!(midpoint([100.; 3], [extreme; 3]), None);
            assert_eq!(midpoint([extreme; 3], [100.; 3]), None);
        }
        assert_eq!(midpoint([100.; 3], [120.; 3]), Some([110.; 3]));
    }

    #[test]
    fn missing_stabilizer_keeps_original_motion() {
        let mut shot:Shot=serde_json::from_value(serde_json::json!({
            "asset":1,"start_ms":0,"frames":30,
            "finish":{"curve":[],"settings":{"profile":"unknown","gamut":"unknown","look":"native","target":"off","stabilize":true,"portrait":false}}
        })).unwrap();
        check_motion(std::slice::from_mut(&mut shot), "scale crop");
        let finish = shot.finish.unwrap();
        assert!(!finish.settings.stabilize);
        assert_eq!(finish.warnings, ["no_stabilizer"]);
    }
    #[test]
    fn flag_clipping_and_soft_frames_and_bound_matching() {
        let s: Shot = serde_json::from_str(r#"{"asset":1,"frames":30,"start_ms":0}"#).unwrap();
        let frame = RgbImage::from_pixel(32, 32, image::Rgb([255; 3]));
        assert_eq!(warnings(&frame, &s), ["clipping", "blur"]);
        assert_eq!(gains([0.; 3], [100.; 3]), None);
        let g = gains([80., 95., 110.], [125.; 3]).unwrap();
        assert!(g[0] > g[1] && g[1] > g[2] && g[1] > 1.);
        assert!(
            gains([4., 80., 190.], [220., 210., 5.])
                .unwrap()
                .iter()
                .all(|v| (0.5..=2.).contains(v))
        );
    }
}
