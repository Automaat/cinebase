use super::*;
use image::{
    GrayImage,
    imageops::{FilterType, resize},
};

fn preview(db: &Catalog, moment: i64) -> Option<GrayImage> {
    let image = image::load_from_memory(&db.thumbnail(moment).ok()?).ok()?;
    Some(image.thumbnail(160, 160).into_luma8())
}

// Indexed frames are stretched to a square. Preserve the proxy's geometry at the cut.
fn proxy_frame(path: &FsPath, ms: i64) -> Option<GrayImage> {
    let mut cmd = crate::render::ffmpeg();
    crate::render::input(&mut cmd, path, ms);
    let output = cmd
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=160:160:force_original_aspect_ratio=decrease,format=gray",
            "-c:v",
            "png",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(image::load_from_memory(&output.stdout).ok()?.into_luma8())
}

// Compare the layout of light and dark regions, ignoring global exposure changes.
fn focus(photo: &GrayImage, frame: &GrayImage) -> u32 {
    let width = (frame.height() * 9 / 16).clamp(1, frame.width());
    let height = (frame.width() * 16 / 9).clamp(1, frame.height());
    let target = resize(photo, 9, 16, FilterType::Triangle);
    let mut best = (i64::MAX, 50);
    for step in 0..=32 {
        let x = (frame.width() - width) * step / 32;
        let region =
            image::imageops::crop_imm(frame, x, (frame.height() - height) / 2, width, height);
        let sample = resize(&region.to_image(), 9, 16, FilterType::Triangle);
        let mut sum = 0;
        let mut squares = 0;
        for (a, b) in sample.iter().zip(target.iter()) {
            let d = i64::from(*a) - i64::from(*b);
            sum += d;
            squares += d * d;
        }
        let center = (100 * x + 50 * width + frame.width() / 2) / frame.width();
        let error = 144 * squares - sum * sum + i64::from(center.abs_diff(50));
        if error < best.0 {
            best = (error, center);
        }
    }
    best.1
}

#[test]
fn composition_follows_a_subject_left_of_center() {
    let target = GrayImage::from_fn(9, 16, |x, y| {
        image::Luma([if x < 4 && y > 3 { 200 } else { 0 }])
    });
    let mut frame = GrayImage::new(25, 16);
    image::imageops::overlay(&mut frame, &target, 0, 0);
    assert_eq!(focus(&target, &frame), 18);
    assert_eq!(focus(&target, &GrayImage::new(25, 16)), 50);
}

#[test]
fn square_index_targets_match_real_portrait_windows_at_the_right_edge() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy.mp4");
    let mut cmd = crate::render::ffmpeg();
    cmd.args(["-f", "lavfi", "-i",
        "color=c=0x204080:size=1280x720:rate=30:duration=1,drawbox=x=880:y=150:w=300:h=450:c=yellow:t=fill",
        "-c:v", "libx264", "-pix_fmt","yuv420p"]).arg(&path);
    crate::render::run(&mut cmd).unwrap();
    let frame = proxy_frame(&path, 500).unwrap();
    assert_eq!(frame.dimensions(), (160, 90));
    for (x, expected) in [(826, 80), (874, 84)] {
        let crop = GrayImage::from_fn(406, 720, |i, j| {
            image::Luma([
                if (880..1180).contains(&(x + i)) && (150..600).contains(&j) {
                    226
                } else {
                    60
                },
            ])
        });
        let square = resize(&crop, 224, 224, FilterType::Triangle);
        assert!(focus(&square, &frame).abs_diff(expected) <= 2);
    }
}

pub(super) fn suggest(
    db: &Catalog,
    app: &App,
    photo: &StudioItem,
    items: &[StudioItem],
    p: &Search,
) -> Result<Value> {
    let trip = match p.project {
        Some(id) => Some(db.timeline_scope(id)?.trip),
        None => p.trip,
    };
    let mut aligned = HashMap::new();
    if let Some(id) = trip {
        for source in db
            .trip_events(id)?
            .events
            .into_iter()
            .flat_map(|e| e.sources)
        {
            aligned.insert(source.asset, (source.utc_ms, source.correction));
        }
    }
    let correction = aligned.get(&photo.id).map_or(0, |v| v.1);
    let time = photo
        .captured
        .as_deref()
        .and_then(|s| timestamp_ms(s, p.offset))
        .map(|ms| ms + 1000 * i64::from(correction) + 60_000 * i64::from(p.correction));
    let visual = db.similar_media(photo.moment, 50, 0, Some(&p.collection), Some("video"))?;
    let mut clips = vec![];
    for item in items
        .iter()
        .filter(|i| i.collection == p.collection && i.kind == "video" && i.duration >= 1000)
    {
        let start = aligned
            .get(&item.id)
            .map_or_else(|| timestamp_ms(item.captured.as_deref()?, 0), |v| v.0);
        let position = time.zip(start).map(|(t, s)| t - s);
        let gap = position.map(|pos| (-pos).max(0) + (item.duration - pos).min(0));
        let exact = position.filter(|pos| (0..item.duration).contains(pos));
        let hit = visual.iter().find(|h| {
            h.asset_id == item.id
                && h.score > 0.
                && exact.is_none_or(|pos| (h.start_ms..h.end_ms).contains(&pos))
        });
        if (!gap.is_some_and(|g| g.abs() <= 1_800_000) && hit.is_none())
            || app.cache(item.id, "mp4").is_none()
        {
            continue;
        }
        let proximity = gap.map_or(0., |g| 1. / (1. + g.unsigned_abs() as f32 / 180_000.));
        let score = proximity + hit.map_or(0., |h| h.score) + if exact.is_some() { 2. } else { 0. };
        let center = exact
            .or_else(|| hit.map(|h| (h.start_ms + h.end_ms) / 2))
            .or(position)
            .unwrap_or_default()
            .clamp(0, item.duration - 1);
        clips.push((score, item, gap, hit.is_some(), center, exact.is_some()));
    }
    clips.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    let ambiguous = clips.len() > 1 && clips[0].0 - clips[1].0 <= 0.08;
    let target = preview(db, photo.moment);
    let mut candidates = vec![];
    for (_, item, gap, visual, center, exact) in clips.into_iter().take(12) {
        let moment = db.closest_moment(item.id, center)?;
        // Keep enough context to review a match near the first frame.
        let end = if exact {
            (center + 34).max(1000)
        } else {
            (center + 1500).max(3000)
        }
        .min(item.duration);
        let frames = (end * i64::from(FPS) / 1000).min(90);
        let start = end - (frames * 1000 + 15) / 30;
        let focus = target
            .as_ref()
            .and_then(|photo| {
                let path = app.cache(item.id, "mp4")?;
                let last = start + (frames - 1) * 1000 / i64::from(FPS);
                Some(focus(
                    photo,
                    &proxy_frame(&path, last.min(item.duration - 70))?,
                ))
            })
            .unwrap_or(50);
        let mut lines = phrases(item.id, &db.speech(item.id)?, &[]);
        lines.retain(|l| l.frames <= 12 * FPS);
        lines.sort_by_key(|l| l.start_ms.abs_diff(center));
        lines.truncate(6);
        candidates.push(json!({"asset":item.id,"gap":gap.map(|g| g as f64/1000.),"visual":visual,"moment":moment,"match_ms":center,"exact":exact,"start_ms":start,"frames":frames,"focus":focus,"lines":lines}));
    }
    let alternatives: Vec<_> = items
        .iter()
        .filter(|i| {
            i.id != photo.id
                && is_photo(i)
                && i.revision.is_some()
                && photo.revision.is_some()
                && i.captured.is_some()
                && i.captured == photo.captured
                && i.camera == photo.camera
        })
        .map(|i| i.id)
        .collect();
    Ok(
        json!({"clips":candidates,"ambiguous":ambiguous,"alternatives":alternatives,"has_time":time.is_some(),"clock_seconds":correction}),
    )
}
