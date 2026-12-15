use super::*;
use crate::render::{ffmpeg, run};
use cinebase_catalog::{Metadata, Moment};
use std::process::Command;

fn moment(end_ms: i64) -> Moment {
    Moment {
        start_ms: 0,
        end_ms,
        preview: vec![0],
        embedding: vec![1.],
        transcript: String::new(),
        labels: String::new(),
    }
}

#[test]
fn drop_frame_clock_skips_numbers_only() -> Result<()> {
    let origin = source_origin("00:10:00;00", "30000/1001")?;
    assert!((origin - 17982. * 1.001).abs() < 0.0001);
    assert!(source_origin("00:01:00;00", "30000/1001").is_err());
    assert!(source_origin("00:00:00:30", "30/1").is_err());
    assert_eq!(source_origin("01:00:00:12", "24/1")?, 108015.);
    Ok(())
}

#[test]
fn isolated_handoff() -> Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let card = root.join("card");
    fs::create_dir(&card)?;
    let source = card.join("A #1.mp4");
    run(ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=160x90:r=30:d=3",
            "-f",
            "lavfi",
            "-i",
            r"aevalsrc=gte(t\,1)*0.4*sin(2*PI*440*t):s=48000:d=3",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-metadata",
            "creation_time=2025-01-01T10:00:00Z",
            "-timecode",
            "10:00:00:00",
        ])
        .arg(&source))?;
    let mut entries = cinebase_catalog::scan(&card)?;
    cinebase_catalog::probe_entries(&card, &mut entries)?;
    let mut db = Catalog::open(&root.join("test.sqlite"))?;
    db.import("trip", &entries)?;
    db.replace_moments(1, "test", &[moment(3000)])?;
    fs::copy(&source, root.join("1.mp4"))?;
    let stage = root.join("finishes");
    fs::create_dir(&stage)?;
    let jpg = stage.join("2.jpg");
    image::RgbImage::new(48, 24).save(&jpg)?;
    let jpeg = fs::read(&jpg)?;
    let hash = digest(&jpg)?;
    let id = db.publish_export(
        "trip",
        cinebase_catalog::Export {
            path: "photo.jpg",
            size: jpeg.len() as u64,
            digest: &hash,
            metadata: Metadata {
                gps: Some([10.1234, 20.5678]),
                ..Default::default()
            },
            image: &jpeg,
            moment: moment(1),
            model: "test",
        },
    )?;
    assert_eq!(id, 2);
    let trip = db.save_trip(
        &serde_json::from_value(json!({"name":"Test","offset":0,"collections":["trip"]}))?,
        None,
    )?;
    let cut = root.join("cut");
    fs::create_dir_all(cut.join("captions"))?;
    fs::write(
        cut.join("captions/cues.json"),
        br#"[{"start":10,"end":35,"text":"Test"}]"#,
    )?;
    fs::write(
        cut.join("edit.json"),
        serde_json::to_vec(&json!({
            "version":1,"name":"Flash",
            "shots":[{"asset":1,"start_ms":500,"frames":60,"exposure":1,"focus_x":0.8,"title":"Sky"},
                     {"asset":2,"start_ms":0,"frames":30,"fit":true,"jpeg_digest":hash,"reveal":{"full":true,"shutter":true}}],
            "audio":[{"asset":1,"start_ms":500,"at_frame":0,"frames":60,"speech":true},
                     {"asset":1,"start_ms":1000,"at_frame":30,"frames":30}]
        }))?,
    )?;
    for name in ["vertical.otio", "landscape.otio", "mix.wav"] {
        fs::write(cut.join(name), "original")?;
    }
    let music = root.join("bed.wav");
    run(ffmpeg()
        .args(["-f", "lavfi", "-i", "sine=frequency=250:d=3"])
        .arg(&music))?;
    let mut export = Export {
        cut: cut.clone(),
        cache: root.to_owned(),
        output: root.join("private"),
        source: vec![format!("trip={}", card.display())],
        trip: Some(trip),
        music: Some(music),
        luts: None,
    };
    for file in ["graphics.json", "route.json"] {
        fs::write(cut.join(file), r#"{"source":"music-x"}"#)?;
        assert!(
            export
                .run(&db)
                .unwrap_err()
                .to_string()
                .contains("original cut")
        );
        assert!(!export.output.exists());
        fs::remove_file(cut.join(file))?;
    }
    fs::write(&jpg, b"changed")?;
    assert!(
        export
            .run(&db)
            .unwrap_err()
            .to_string()
            .contains("finishes/2.jpg")
    );
    assert!(!export.output.exists());
    fs::write(&jpg, &jpeg)?;
    let result = export.run(&db)?;
    assert_eq!(result["frames"], 90);
    let dir = &export.output;
    for name in ["vertical.otio", "landscape.otio", "mix.wav"] {
        assert_eq!(fs::read(cut.join(name))?, b"original");
    }
    assert!(export.run(&db).is_err());
    let json_file =
        |name: &str| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(dir.join(name))?)?) };
    let manifest = json_file("handoff.json")?;
    assert_eq!(manifest["media"]["1"]["day"], 20089);
    assert_eq!(manifest["media"]["1"]["event"], 1);
    assert!(!manifest.to_string().contains("10.1234"));
    assert!(fs::read_to_string(dir.join("speech.srt"))?.contains("00:00:00,333 --> 00:00:01,167"));
    for (name, width) in [("vertical", 2160), ("landscape", 3840)] {
        let doc = json_file(&format!("{name}.otio"))?;
        assert_eq!(doc["metadata"]["size"][0], width);
        let tracks = doc["tracks"]["children"].as_array().unwrap();
        assert_eq!(tracks.len(), 5);
        let clip = &tracks[0]["children"][0];
        assert_eq!(manifest["media"]["1"]["timecode"], "10:00:00:00");
        assert_eq!(clip["source_range"]["start_time"]["value"], 1080015.);
        assert_eq!(
            clip["markers"][0]["marked_range"]["start_time"]["value"],
            1080015.
        );
        let reference = &clip["media_references"]["DEFAULT_MEDIA"];
        assert_eq!(
            reference["available_range"]["start_time"]["value"],
            1080000.
        );
        assert_eq!(reference["available_range"]["duration"]["value"], 90.);
        assert!(
            reference["target_url"]
                .as_str()
                .unwrap()
                .ends_with("A%20%231.mp4")
        );
        assert_eq!(tracks[0]["children"][1]["metadata"]["cinebase"]["at"], 60);
    }
    for (stem, at) in [("Dialogue", 15), ("Ambience", 30), ("Music", 0), ("FX", 60)] {
        let samples = ffmpeg()
            .arg("-i")
            .arg(dir.join(format!("{stem}.wav")))
            .args(["-ac", "1", "-f", "s16le", "pipe:1"])
            .output()?;
        assert_eq!(samples.stdout.len(), 90 * 1600 * 2);
        let first = samples
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .position(|v| i16::from_le_bytes(*v).unsigned_abs() > 100)
            .context("silent stem")?;
        assert!(first.abs_diff(at * 1600) < 1600, "{stem} at {first}");
    }
    let test = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/resolve_bridge.py"
        ))
        .arg(dir)
        .output()?;
    ensure!(
        test.status.success(),
        "{}",
        String::from_utf8_lossy(&test.stderr)
    );
    fs::remove_file(&source)?;
    assert!(
        !Command::new("python3")
            .arg(dir.join("resolve.py"))
            .output()?
            .status
            .success()
    );
    export.output = root.join("missing");
    assert!(export.run(&db).is_err());
    assert!(!export.output.exists());
    Ok(())
}
