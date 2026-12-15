use super::*;
use crate::render::ffmpeg;

fn gpx(times: &[u32]) -> Import {
    let points = times.iter().enumerate().map(|(i, t)| {
        format!(r#"<trkpt lat="12.345678" lon="{}"><time>2025-01-01T00:{:02}:{:02}Z</time><ele>{}</ele></trkpt>"#, 12.0+i as f64/100., t/60,t%60,101+i*5)
    }).collect::<String>();
    Import {
        xml: format!(
            r#"<gpx xmlns="http://www.topografix.com/GPX/1/1"><trk><name>Secret Lagoon</name><trkseg>{points}</trkseg></trk></gpx>"#
        ),
        correction_s: 0,
        trim_start_s: 0,
        trim_end_s: 0,
        hide_s: vec![],
    }
}

#[test]
fn trim_precedes_projection_and_simplification() -> Result<()> {
    let mut input = gpx(&[0, 60, 120, 180, 240, 300, 360, 420]);
    input.trim_start_s = 60;
    input.trim_end_s = 60;
    input.correction_s = -15;
    input.hide_s = vec![[180, 240]];
    let route = input.parse()?;
    assert_eq!(route.segments.len(), 2);
    let p = &route.segments[0][0];
    assert_eq!(
        (p.x, p.y, p.elevation, p.utc_ms),
        (0, 0, Some(105), 1735689645000)
    );
    assert_eq!(route.segments[1].last().unwrap().utc_ms, 1735689945000);
    let safe = serde_json::to_string(&route)?;
    for secret in [
        "Secret Lagoon",
        "12.345678",
        "trkpt",
        "1735689585000",
        "1735690005000",
    ] {
        assert!(!safe.contains(secret));
    }
    input.xml = input
        .xml
        .replace("lon=\"12\"", "lon=\"-140\"")
        .replace("lon=\"12.07\"", "lon=\"100\"");
    assert_eq!(safe, serde_json::to_string(&input.parse()?)?);
    input.trim_start_s = 400;
    assert!(input.parse().is_err());
    Ok(())
}

#[test]
fn preserves_gaps_even_when_no_sample_lands_inside_redaction() -> Result<()> {
    let mut input = gpx(&[0, 60, 120, 180, 481, 490, 500, 510]);
    input.hide_s = vec![[80, 90]];
    input.xml = input.xml.replace(
        "<trkpt lat=\"12.345678\" lon=\"12.06\"",
        "</trkseg><trkseg><trkpt lat=\"12.345678\" lon=\"12.06\"",
    );
    let r = input.parse()?;
    assert_eq!(
        r.segments.iter().map(Vec::len).collect::<Vec<_>>(),
        [2, 2, 2, 2]
    );
    let line = gpx(&(0..1100).collect::<Vec<_>>()).parse()?;
    assert_eq!(line.segments[0].len(), 2);
    assert_eq!(line.segments[0][1].elevation, Some(5595));
    Ok(())
}

#[test]
fn rejects_broken_unordered_and_unbounded_input() {
    let valid = gpx(&[0, 60]).xml;
    for xml in [
        "<gpx>".to_string(),
        "<gpx/>".into(),
        gpx(&[5, 4]).xml,
        gpx(&[1, 1]).xml,
        valid.replace("12.345678", "NaN"),
        valid.replace("12.345678", "91"),
        valid.replace("101", "inf"),
        valid.replace("Z</time>", "</time>"),
        format!("<!DOCTYPE gpx [<!ENTITY x 'test'>]>{valid}"),
    ] {
        assert!(Import { xml, ..gpx(&[]) }.parse().is_err());
    }
}

#[test]
fn watch_export_splits_missing_positions_and_wraps_seam() -> Result<()> {
    let mut xml = String::from("<TrainingCenterDatabase><Activities><Activity><Lap><Track>");
    for (i, lon) in ["179.99", "-179.99", "", "0", "0.1"].iter().enumerate() {
        xml.push_str(&format!(
            "<Trackpoint><Time>2025-01-01T02:00:0{i}+02:00</Time>"
        ));
        if !lon.is_empty() {
            xml.push_str(&format!("<Position><LatitudeDegrees>0</LatitudeDegrees><LongitudeDegrees>{lon}</LongitudeDegrees></Position>"));
        }
        xml.push_str("</Trackpoint>");
    }
    xml.push_str("</Track></Lap></Activity></Activities></TrainingCenterDatabase>");
    let r = Import { xml, ..gpx(&[]) }.parse()?;
    assert_eq!(r.segments.len(), 2);
    assert_eq!(r.segments[0][1].x, 22);
    assert_eq!(r.segments[0][0].utc_ms, 1735689600000);
    assert_eq!(r.segments[0][0].elevation, None);
    Ok(())
}

#[test]
fn indented_day_track_fits_xml_budget() -> Result<()> {
    use std::fmt::Write;
    let mut xml = String::from("<gpx><trk><trkseg>");
    for t in 0..70_000 {
        write!(
            xml,
            "\n  <trkpt lat=\"50\" lon=\"{}\">\n    <ele>100</ele>\n    <time>2025-01-01T{:02}:{:02}:{:02}Z</time>\n  </trkpt>",
            f64::from(t) / 100_000.,
            t / 3600,
            t / 60 % 60,
            t % 60
        )?;
    }
    xml.push_str("</trkseg></trk></gpx>");
    let route = Import { xml, ..gpx(&[]) }.parse()?;
    assert_eq!(route.segments[0].len(), 2);
    Ok(())
}

#[test]
fn endpoint_mask_survives_pauses_and_revisits() -> Result<()> {
    let mut input = gpx(&[0, 120, 130, 140, 150, 160, 170, 180, 300]);
    input.trim_start_s = 60;
    input.trim_end_s = 60;
    input.xml = input
        .xml
        .replace("lon=\"12.01\"", "lon=\"12\"")
        .replace("lon=\"12.04\"", "lon=\"12.0002\"")
        .replace("lon=\"12.07\"", "lon=\"12.08\"");
    let route = input.parse()?;
    let times = route
        .segments
        .iter()
        .flatten()
        .map(|p| p.utc_ms / 1000 - 1735689600)
        .collect::<Vec<_>>();
    assert_eq!(times, [130, 140, 160, 170]);
    assert_eq!(route.segments.len(), 2);
    Ok(())
}

#[test]
fn watch_trims_positioned_fixes_and_joins_auto_laps_within_activity() -> Result<()> {
    use std::fmt::Write;
    let mut xml = String::from("<TrainingCenterDatabase><Activities><Activity>");
    for lap in 0..300 {
        if lap == 150 {
            xml.push_str("</Activity><Activity>");
        }
        xml.push_str("<Lap><Track>");
        for t in (lap * 3)..(lap * 3 + 3) {
            write!(
                xml,
                "<Trackpoint><Time>2025-01-01T00:{:02}:{:02}Z</Time>",
                t / 60,
                t % 60
            )?;
            if (90..810).contains(&t) {
                write!(
                    xml,
                    "<Position><LatitudeDegrees>{}</LatitudeDegrees><LongitudeDegrees>0</LongitudeDegrees></Position>",
                    f64::from(t) / 1000.
                )?;
            }
            xml.push_str("</Trackpoint>");
        }
        xml.push_str("</Track></Lap>");
    }
    xml.push_str("</Activity></Activities></TrainingCenterDatabase>");
    let route = Import {
        xml,
        trim_start_s: 60,
        trim_end_s: 60,
        ..gpx(&[])
    }
    .parse()?;
    assert_eq!(route.segments.len(), 2);
    let times = route
        .segments
        .iter()
        .flatten()
        .map(|p| p.utc_ms / 1000 - 1735689600)
        .collect::<Vec<_>>();
    assert_eq!(times, [150, 449, 450, 749]);
    Ok(())
}

#[test]
fn animation_is_visible_only_inside_selected_frames() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let mut route = gpx(&[0, 30, 60]).parse()?;
    route.animation = Some(Animation {
        at_frame: 15,
        frames: 30,
    });
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("vertical.mp4");
    ensure!(
        ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                "color=white:size=640x360:r=30:d=2",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=d=2",
                "-c:v",
                "libx264",
                "-c:a",
                "aac"
            ])
            .arg(&path)
            .status()?
            .success()
    );
    std::fs::copy(&path, temp.path().join("landscape.mp4"))?;
    route.composite(temp.path(), 60)?;
    for name in ["vertical.mp4", "landscape.mp4"] {
        let output = ffmpeg()
            .arg("-i")
            .arg(temp.path().join(name))
            .args([
                "-vf",
                "crop=4:4:30:30,scale=1:1",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        ensure!(output.status.success());
        assert_eq!(output.stdout.len(), 60);
        for (frame, luma) in output.stdout.iter().enumerate() {
            assert_eq!(*luma < 150, (15..45).contains(&frame), "frame {frame}");
        }
    }
    Ok(())
}
