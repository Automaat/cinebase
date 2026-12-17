use super::*;
use crate::render::{ffmpeg, run};
use cinebase_catalog::Moment;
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
    assert!(source_origin("00:00:00;00", "24000/1001").is_err());
    assert!(source_origin("0:00:00:00", "24/1").is_err());
    assert!(source_origin("00:00:00:+1", "24/1").is_err());
    assert_eq!(source_origin("00:00:00:099", "120/1")?, 24.75);
    assert_eq!(
        source_origin("00:00:00:119", "120000/1001")?,
        119. * 30. / (120000. / 1001.)
    );
    assert!(source_origin("00:00:00:120", "120/1").is_err());
    assert!(source_origin("00:00:00:001", "24/1").is_err());
    assert!(source_origin("00:00:00:0001", "120/1").is_err());
    assert_eq!(source_origin("01:00:00:12", "24/1")?, 108015.);
    Ok(())
}

fn packets(path: &Path) -> Result<Value> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=codec_type,pts_time,duration_time,data_hash",
            "-show_data_hash",
            "sha256",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    ensure!(out.status.success(), "cannot inspect proxy packets");
    let mut data: Value = serde_json::from_slice(&out.stdout)?;
    let packets = data["packets"].as_array_mut().unwrap();
    packets.retain(|p| p["codec_type"] != "data");
    assert!(!packets.is_empty() && packets.iter().all(|p| p["data_hash"].is_string()));
    Ok(data)
}

#[test]
fn camera_proxy_timecodes() -> Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    for (fps, tc, sony) in [
        ("24000/1001", "10:11:12:13", true),
        ("30000/1001", "01:01:00;02", false),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let original = root.join("camera.mp4");
        let proxy = root.join("1.mp4");
        run(ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=s=160x90:r={fps}:d=1"),
                "-f",
                "lavfi",
                "-i",
                "sine=d=1",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-timecode",
                tc,
            ])
            .arg(&original))?;
        if sony {
            // Remove the video track's tmcd reference, leaving only the data tag.
            let mut bytes = fs::read(&original)?;
            let pos = bytes.windows(4).position(|w| w == b"tref").unwrap();
            bytes[pos..pos + 4].copy_from_slice(b"free");
            fs::write(&original, bytes)?;
        }
        run(ffmpeg()
            .arg("-i")
            .arg(&original)
            .args([
                "-map",
                "0:v",
                "-map",
                "0:a",
                "-map_metadata",
                "-1",
                "-write_tmcd",
                "0",
                "-vf",
                "scale=80:46",
                "-c:v",
                "mpeg4",
                "-c:a",
                "copy",
            ])
            .arg(&proxy))?;
        let before = (digest(&original)?, digest(&proxy)?);
        let source = checked_video(&original, 1001)?;
        assert_eq!(source.fps.as_deref(), Some(fps));
        assert_eq!(source.timecode.as_deref(), Some(tc));
        let untagged = checked_video(&proxy, 1001)?;
        assert!(untagged.timecode.is_none());
        assert_eq!(
            prepare_proxy(&proxy, root, 1, 1001, &untagged)?,
            proxy.canonicalize()?
        );
        let copy = root.join(prepare_proxy(&proxy, root, 1, 1001, &source)?);
        assert_eq!(copy, root.join("proxy-1.mp4"));
        assert_eq!(checked_video(&copy, 1001)?.timecode.as_deref(), Some(tc));
        assert_eq!(packets(&proxy)?, packets(&copy)?);
        assert_eq!(before, (digest(&original)?, digest(&proxy)?));
        assert_eq!(
            prepare_proxy(&copy, root, 2, 1001, &source)?,
            copy.canonicalize()?
        );
        assert!(prepare_proxy(&copy, root, 2, 1001, &untagged).is_err());
        let mut other = source;
        other.timecode = Some("00:00:10:01".into());
        let replaced = root.join(prepare_proxy(&copy, root, 2, 1001, &other)?);
        assert_eq!(checked_video(&replaced, 1001)?.timecode, other.timecode);
        assert_eq!(packets(&copy)?, packets(&replaced)?);
    }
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
    run(ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=red:s=90x160:r=30:d=2",
            "-c:v",
            "mpeg4",
        ])
        .arg(card.join("B.mp4")))?;
    let mut entries = cinebase_catalog::scan(&card)?;
    cinebase_catalog::probe_entries(&card, &mut entries)?;
    let mut db = Catalog::open(&root.join("test.sqlite"))?;
    db.import("trip", &entries)?;
    db.replace_moments(1, "test", &[moment(3000)])?;
    db.replace_moments(2, "test", &[moment(2060)])?;
    run(ffmpeg()
        .arg("-i")
        .arg(&source)
        .args([
            "-map",
            "0:v",
            "-map",
            "0:a",
            "-map_metadata",
            "-1",
            "-write_tmcd",
            "0",
            "-c",
            "copy",
        ])
        .arg(root.join("1.mp4")))?;
    let stage = root.join("finishes");
    fs::create_dir(&stage)?;
    let jpg = stage.join("3.jpg");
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
    assert_eq!(id, 3);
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
                     {"asset":3,"start_ms":0,"frames":30,"fit":true,"jpeg_digest":hash,"reveal":{"full":true,"shutter":true}},
                     {"asset":2,"start_ms":1050,"frames":30}],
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
    for file in ["graphics.json", "route.json", "opening.json"] {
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
            .contains("finishes/3.jpg")
    );
    assert!(!export.output.exists());
    fs::write(&jpg, &jpeg)?;
    let result = export.run(&db)?;
    assert_eq!(result["frames"], 120);
    let dir = &export.output;
    for name in ["vertical.otio", "landscape.otio", "mix.wav"] {
        assert_eq!(fs::read(cut.join(name))?, b"original");
    }
    assert!(export.run(&db).is_err());
    let json_file =
        |name: &str| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(dir.join(name))?)?) };
    let manifest = json_file("handoff.json")?;
    assert_eq!(manifest["media"]["1"]["proxy"], "proxy-1.mp4");
    assert_eq!(
        manifest["sha256"]["proxy-1.mp4"],
        digest(&dir.join("proxy-1.mp4"))?
    );
    assert_eq!(manifest["media"]["1"]["day"], 20089);
    assert_eq!(manifest["media"]["1"]["event"], 1);
    assert_eq!(manifest["media"]["2"]["duration_ms"], 2000);
    assert_eq!(manifest["media"]["2"]["indexed_duration_ms"], 2060);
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
        assert_eq!(tracks[0]["children"][2]["metadata"]["cinebase"]["at"], 90);
    }
    for (stem, at) in [("Dialogue", 15), ("Ambience", 30), ("Music", 0), ("FX", 60)] {
        let samples = ffmpeg()
            .arg("-i")
            .arg(dir.join(format!("{stem}.wav")))
            .args(["-ac", "1", "-f", "s16le", "pipe:1"])
            .output()?;
        assert_eq!(samples.stdout.len(), 120 * 1600 * 2);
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
    retimed_handoff(&db, &export, &source)?;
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

fn retimed_handoff(db: &Catalog, export: &Export, source: &Path) -> Result<()> {
    use crate::sound::voice;
    let root = &export.cache;
    let cut = root.join("speed");
    fs::create_dir(&cut)?;
    let mut doc: Value = serde_json::from_slice(&fs::read(export.cut.join("edit.json"))?)?;
    doc["shots"][0]["speed"] = json!([{"source":30,"output":60},{"source":30,"output":15}]);
    let mut wav = voice::fixture(6);
    for sample in wav[44..].as_chunks_mut::<2>().0 {
        sample.copy_from_slice(&4096i16.to_le_bytes());
    }
    let take = voice::store(root, "speed", 5, &wav)?;
    fs::create_dir(root.join("sounds"))?;
    fs::write(root.join("sounds/hit.wav"), wav)?;
    doc["sound"] = json!({
        "voice":{"source":"speed","take":take.id,"at_frame":5,"start_frame":0,"frames":6,"gain_db":0},
        "layers":[{"file":"hit.wav","at_frame":8,"frames":2,"gain_db":0}]
    });
    fs::write(cut.join("edit.json"), serde_json::to_vec(&doc)?)?;
    let output = root.join("speed-private");
    let timed = Export {
        cut,
        cache: root.to_owned(),
        output: output.clone(),
        source: export.source.clone(),
        trip: export.trip,
        music: export.music.clone(),
        luts: None,
    };
    let plan: Plan = serde_json::from_value(doc)?;
    let inputs = Inputs::read(
        db,
        root,
        &plan,
        |id| {
            if id == 1 {
                source.to_owned()
            } else {
                source.with_file_name("B.mp4")
            }
        },
        timed.music.as_deref(),
    )?;
    Revision::new(db, &plan, inputs, true, false)?.save(&timed.cut)?;
    let mut timed = timed;
    let bed = timed.music.take();
    assert!(
        timed
            .run(db)
            .unwrap_err()
            .to_string()
            .contains("stale render inputs")
    );
    assert!(!output.exists());
    timed.music = bed;
    assert_eq!(timed.run(db)?["frames"], 135);
    render::check_frames(&output.join("retimed-0.mov"), 75)?;
    let manifest: Value = serde_json::from_slice(&fs::read(output.join("handoff.json"))?)?;
    assert_eq!(manifest["shots"][1]["at"], 75);
    assert_eq!(manifest["shots"][2]["at"], 105);
    render::mix_bus(
        &plan,
        crate::sound::cleanup::Speech {
            cache: root,
            profile: None,
        },
        &root.join("mix.wav"),
        &plan.schedule(db)?,
        Bus::Mix,
        export.music.as_deref(),
        |_| source.to_owned(),
    )?;
    let samples = |path: PathBuf| -> Result<Vec<i16>> {
        let out = ffmpeg()
            .arg("-i")
            .arg(path)
            .args(["-ac", "1", "-f", "s16le", "pipe:1"])
            .output()?;
        assert_eq!(out.stdout.len(), 135 * 1600 * 2);
        Ok(out
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes(*bytes))
            .collect())
    };
    let mix = samples(root.join("mix.wav"))?;
    let mut sum = vec![0i32; mix.len()];
    for (name, first) in [("Dialogue", 5), ("Ambience", 60), ("FX", 16), ("Music", 0)] {
        let stem = samples(output.join(format!("{name}.wav")))?;
        let onset = |at: usize| {
            stem[at * 1600..]
                .iter()
                .position(|v| v.unsigned_abs() > 100)
                .unwrap()
                + at * 1600
        };
        assert!(onset(0).abs_diff(first * 1600) < 1600, "{name}");
        if name == "Dialogue" {
            assert!(onset(12).abs_diff(30 * 1600) < 1600);
        }
        if name == "FX" {
            // Half speed maps source frame 8 to playback frame 16, never 15.
            assert_eq!(onset(0) / 1600, 16);
            assert_eq!(onset(22) / 1600, 75);
        }
        for (total, sample) in sum.iter_mut().zip(stem) {
            *total += i32::from(sample);
        }
    }
    assert!(
        sum.iter()
            .zip(mix)
            .all(|(total, sample)| total.abs_diff(i32::from(sample)) < 100)
    );
    for name in ["vertical", "landscape"] {
        let timeline: Value =
            serde_json::from_slice(&fs::read(output.join(format!("{name}.otio")))?)?;
        let clip = &timeline["tracks"]["children"][0]["children"][0];
        assert_eq!(clip["source_range"]["duration"]["value"], 75.);
        assert_eq!(clip["source_range"]["start_time"]["value"], 0.);
        assert_eq!(
            clip["media_references"]["DEFAULT_MEDIA"]["target_url"],
            "retimed-0.mov"
        );
    }
    let result = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/resolve_bridge.py"
        ))
        .arg(output)
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}
