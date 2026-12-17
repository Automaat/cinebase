use super::*;
use serde_json::{Value, json};

fn available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok()
}

#[test]
fn reject_header_only_wav_before_looping() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("empty.wav");
    run(ffmpeg()
        .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0"])
        .arg(&file))?;
    assert!(file.metadata()?.len() >= 44);
    assert!(require_audio(&file, true).is_err());
    assert!(require_audio(&file, false).is_err());
    Ok(())
}

#[test]
fn rendered_flash_and_tone_stay_in_sync() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path();
    let source = cache.join("1.mp4");
    run(ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=black:s=160x90:r=30:d=3,drawbox=color=white:t=fill:enable='gte(t,1)'",
            "-f",
            "lavfi",
            "-i",
            r"aevalsrc=gte(t\,1)*0.4*sin(2*PI*440*t):s=48000:d=3",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
        ])
        .arg(&source))?;
    let original = fs::read(&source)?;
    let mut entries = cinebase_catalog::scan(cache)?;
    cinebase_catalog::probe_entries(cache, &mut entries)?;
    let mut db = Catalog::open(&cache.join("test.sqlite"))?;
    db.import("Test", &entries)?;
    db.replace_moments(
        1,
        "test",
        &[cinebase_catalog::Moment {
            start_ms: 0,
            end_ms: 3000,
            preview: vec![0],
            embedding: vec![1.],
            transcript: String::new(),
            labels: String::new(),
        }],
    )?;
    db.set_speech(
        1,
        &[cinebase_catalog::Cue {
            start_ms: 1000,
            end_ms: 2000,
            text: "Błysk".into(),
        }],
    )?;
    for (name, speed, frames, expected, end) in [
        ("native", json!([]), 90, 30, 60),
        (
            "curve",
            json!([{"source":30,"output":15},{"source":30,"output":45},{"source":30,"output":5}]),
            65,
            15,
            60,
        ),
        (
            "slow",
            json!([{"source":60,"output":120},{"source":30,"output":15}]),
            135,
            60,
            120,
        ),
    ] {
        let plan = cache.join("plan.json");
        fs::write(
            &plan,
            serde_json::to_vec(&json!({"version":1,"name":"Flash",
                "shots":[{"asset":1,"start_ms":0,"frames":90,"speed":speed}],
                "audio":[{"asset":1,"start_ms":0,"at_frame":0,"frames":90,"speech":true}],
                "sound":{"wind":true,"denoise":true,"isolate":true,"target_lufs":-18}
            }))?,
        )?;
        let output = cache.join(name);
        Render {
            plan,
            cache: cache.to_owned(),
            output: output.clone(),
            masters: None,
            font: None,
            face: 0,
            music: None,
            luts: None,
            finish: false,
            hd: false,
        }
        .render(&db)?;
        assert_eq!(fs::read(&source)?, original);
        let edit: Plan = serde_json::from_slice(&fs::read(output.join("edit.json"))?)?;
        let cards = crate::captions::timeline(&db, &edit)?;
        assert_eq!((cards[0].start, cards[0].end), (expected as u32, end));
        for layout in ["landscape", "vertical"] {
            let decode = |args: &[&str]| -> Result<Vec<u8>> {
                let out = ffmpeg()
                    .arg("-i")
                    .arg(output.join(format!("{layout}.mp4")))
                    .args(args)
                    .arg("pipe:1")
                    .output()?;
                ensure!(out.status.success(), "decoding rendered clip failed");
                Ok(out.stdout)
            };
            let video = decode(&[
                "-an",
                "-vf",
                "scale=1:1",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
            ])?;
            let audio = decode(&["-vn", "-ac", "1", "-ar", "48000", "-f", "s16le"])?;
            assert_eq!(video.len(), frames);
            let flash = video.iter().position(|v| *v > 128).unwrap();
            let tone = audio
                .as_chunks::<2>()
                .0
                .iter()
                .position(|s| i16::from_le_bytes(*s).unsigned_abs() > 1800)
                .unwrap();
            assert_eq!(flash, expected);
            assert!(tone.abs_diff(flash * 1600) < 480, "{name} tone at {tone}");
        }
    }
    Ok(())
}

#[test]
fn short_motion_and_ordered_jpegs_have_exact_cuts() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    run(ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=black:s=160x90:r=30:d=1,geq=lum='if(between(X,10*N-35,10*N+25),235,16)':cb=128:cr=128",
            "-c:v",
            "mpeg4",
        ])
        .arg(cache.join("1.mp4")))?;
    let mut entries = cinebase_catalog::scan(cache)?;
    cinebase_catalog::probe_entries(cache, &mut entries)?;
    let mut db = Catalog::open(&cache.join("test.sqlite"))?;
    db.import("Test", &entries)?;
    let moment = || cinebase_catalog::Moment {
        start_ms: 0,
        end_ms: 1000,
        preview: vec![0],
        embedding: vec![1.],
        transcript: String::new(),
        labels: String::new(),
    };
    db.replace_moments(1, "test", &[moment()])?;
    for (name, value) in [("a.jpg", 0), ("b.jpg", 255)] {
        let path = cache.join(name);
        image::GrayImage::from_pixel(100, 100, image::Luma([value])).save(&path)?;
        let bytes = fs::read(&path)?;
        db.publish_export(
            "Test",
            cinebase_catalog::Export {
                path: name,
                size: bytes.len() as u64,
                digest: name,
                metadata: Default::default(),
                image: &bytes,
                moment: cinebase_catalog::Moment {
                    end_ms: 1,
                    ..moment()
                },
                model: "fixture",
            },
        )?;
    }
    let plan = cache.join("plan.json");
    let mut shots = vec![
        json!({"asset":1,"start_ms":0,"frames":18,"speed":[{"source":6,"output":2},{"source":6,"output":4},{"source":6,"output":2}]}),
        json!({"asset":1,"start_ms":200,"frames":1,"speed":[{"source":1,"output":3}]}),
    ];
    for asset in [2, 3, 2, 3, 3, 2, 2, 3, 2, 3] {
        shots.push(json!({"asset":asset,"start_ms":0,"frames":1,"fit":true}));
    }
    shots[3]["reveal"] = json!({"viewfinder":true, "shutter":true});
    fs::write(
        &plan,
        serde_json::to_vec(&json!({"version":1,"name":"Motion","shots":shots}))?,
    )?;
    let output = cache.join("cut");
    Render {
        plan,
        cache: cache.into(),
        output: output.clone(),
        masters: None,
        font: None,
        face: 0,
        music: None,
        luts: None,
        finish: false,
        hd: false,
    }
    .render(&db)?;
    let mix = ffmpeg()
        .arg("-i")
        .arg(output.join("mix.wav"))
        .args(["-ac", "1", "-f", "s16le", "pipe:1"])
        .output()?;
    ensure!(mix.status.success(), "shutter decode failed");
    let onset = mix
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .position(|s| i16::from_le_bytes(*s).unsigned_abs() > 100)
        .context("missing shutter")?;
    assert!(onset.abs_diff(12 * 1600) < 240, "shutter at {onset}");
    for orientation in ["vertical", "landscape"] {
        let movie = output.join(format!("{orientation}.mp4"));
        let timestamps = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=pts,dts,duration:stream=time_base,avg_frame_rate",
                "-of",
                "json",
            ])
            .arg(&movie)
            .output()?;
        ensure!(timestamps.status.success(), "probe failed");
        let info: Value = serde_json::from_slice(&timestamps.stdout)?;
        assert_eq!(info["streams"][0]["time_base"], "1/30000");
        assert_eq!(info["streams"][0]["avg_frame_rate"], "30/1");
        let packets = info["packets"].as_array().unwrap();
        assert_eq!(packets.len(), 21);
        for (i, packet) in packets.iter().enumerate() {
            assert_eq!(packet["pts"], i * 1000);
            assert_eq!(packet["dts"], i * 1000);
            assert_eq!(packet["duration"], 1000);
        }
        let result = ffmpeg()
            .arg("-i")
            .arg(movie)
            .args([
                "-an",
                "-vf",
                "crop=32:32,scale=1:1",
                "-pix_fmt",
                "gray",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        ensure!(result.status.success(), "decode failed");
        assert_eq!(
            result
                .stdout
                .iter()
                .map(|b| u8::from(*b > 128))
                .collect::<Vec<_>>(),
            [
                0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 1
            ]
        );
        let otio: Value =
            serde_json::from_slice(&fs::read(output.join(format!("{orientation}.otio")))?)?;
        let clips = &otio["tracks"]["children"][0]["children"];
        assert_eq!(clips[0]["source_range"]["duration"]["value"], 8.);
        assert_eq!(clips[1]["source_range"]["duration"]["value"], 3.);
    }
    Ok(())
}

#[test]
fn long_jpeg_sequence_preserves_every_packet_timestamp() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let jpg = root.join("still.jpg");
    image::GrayImage::from_pixel(100, 100, image::Luma([128])).save(&jpg)?;
    run(ffmpeg()
        .arg("-i")
        .arg(jpg)
        .args([
            "-c:v",
            "libx264",
            "-bf",
            "0",
            "-r",
            "30",
            "-frames:v",
            "1",
            "-video_track_timescale",
            "30000",
        ])
        .arg(root.join("still.mp4")))?;
    let list: String = (0..150).map(|i| concat_entry("still.mp4", i, 1)).collect();
    fs::write(root.join("clips.txt"), list)?;
    let output = root.join("joined.mp4");
    run(ffmpeg()
        .args(["-f", "concat", "-safe", "1", "-i"])
        .arg(root.join("clips.txt"))
        .args(["-c:v", "copy"])
        .arg(&output))?;
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=pts,duration",
            "-of",
            "json",
        ])
        .arg(output)
        .output()?;
    ensure!(probe.status.success(), "probe failed");
    let info: Value = serde_json::from_slice(&probe.stdout)?;
    let packets = info["packets"].as_array().unwrap();
    assert_eq!(packets.len(), 150);
    for (i, p) in packets.iter().enumerate() {
        assert_eq!(p["pts"], i * 1000);
        assert_eq!(p["duration"], 1000);
    }
    Ok(())
}

fn fixture(path: &Path, signal: &str) -> Result<()> {
    run(ffmpeg()
        .args(["-f", "lavfi", "-i", signal, "-ar", "48000", "-f", "wav"])
        .arg(path))
}

fn mix(cache: &Path, audio: Value, sound: Value) -> Result<Vec<f32>> {
    let plan: Plan = serde_json::from_value(json!({"version":1,"name":"Test","shots":[
        {"asset":1,"start_ms":0,"frames":120}],"audio":audio,"sound":sound}))?;
    plan.sound.validate(120, 120)?;
    let dir = tempfile::tempdir_in(cache)?;
    Render {
        plan: PathBuf::new(),
        cache: cache.to_owned(),
        output: PathBuf::new(),
        masters: None,
        font: None,
        face: 0,
        music: None,
        luts: None,
        finish: false,
        hd: false,
    }
    .mix(
        &plan,
        dir.path(),
        &crate::timing::Schedule::new(&plan),
        None,
    )?;
    let output = ffmpeg()
        .arg("-i")
        .arg(dir.path().join("mix.wav"))
        .args(["-f", "f32le", "pipe:1"])
        .output()?;
    ensure!(output.status.success(), "decode failed");
    assert_eq!(output.stdout.len(), 4 * 48000 * 2 * 4);
    Ok(output
        .stdout
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(b[..4].try_into().unwrap()))
        .collect())
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn voice_trim_delay_and_gain_match_the_sample_clock() -> Result<()> {
    use crate::sound::voice;
    if !available() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let mut wav = voice::fixture(90);
    // Drop a loud first second, keep a quieter second and trim before the end.
    for (i, sample) in wav[44..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let level: i16 = if (48000..96000).contains(&i) {
            8192
        } else {
            16384
        };
        sample.copy_from_slice(&level.to_le_bytes());
    }
    let take = voice::store(tmp.path(), "demo", 0, &wav)?;
    let sound = json!({"voice":{"source":"demo","take":take.id,
        "at_frame":17,"start_frame":30,"frames":30,"gain_db":-6}});
    let samples = mix(tmp.path(), json!([]), sound)?;
    let begin = 17 * 1600;
    let end = begin + 48000;
    assert!(rms(&samples[..begin]) < 0.0001);
    assert!((rms(&samples[begin + 240..end - 240]) - 0.1253).abs() < 0.001);
    assert!(rms(&samples[end..]) < 0.0001);
    assert_eq!(voice::read(tmp.path(), "demo", &take.id)?, wav);
    Ok(())
}

#[test]
fn sound_library_only_accepts_bounded_local_wav_layers() -> Result<()> {
    let cache = tempfile::tempdir()?;
    let dir = cache.path().join("sounds");
    fs::create_dir(&dir)?;
    fs::write(dir.join("sea.WAV"), [])?;
    fs::create_dir(dir.join("folder.wav"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("sea.WAV"), dir.join("link.wav"))?;
    assert_eq!(crate::sound::library(cache.path()), ["sea.WAV"]);
    for (name, at, gain) in [
        ("../private.wav", 0, 0),
        ("link.wav", 0, 0),
        ("sea.WAV", 119, 0),
        ("sea.WAV", 0, 90),
    ] {
        let sound: crate::sound::Finish = serde_json::from_value(json!({"layers":[
            {"file":name,"at_frame":at,"frames":30,"gain_db":gain}]}))?;
        assert!(
            sound
                .validate(120, 120)
                .and_then(|_| sound.stamps(cache.path()))
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn cleanup_reduces_rumble_and_noise_without_moving_voice() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path();
    let path = cache.join("1.mp4");
    let source = json!([{"asset":1,"start_ms":0,"at_frame":30,"frames":90}]);
    for (signal, sound) in [
        ("sine=f=40:r=48000:d=3", json!({"wind":true})),
        (
            "anoisesrc=r=48000:d=3:a=0.01:seed=42",
            json!({"denoise":true}),
        ),
    ] {
        fixture(&path, signal)?;
        let before = mix(cache, source.clone(), json!({}))?;
        let after = mix(cache, source.clone(), sound)?;
        let ratio = rms(&after[72000..120000]) / rms(&before[72000..120000]);
        assert!(ratio < 0.4, "residual RMS {ratio}");
        fs::remove_file(&path)?;
    }
    // A voiced harmonic burst over a quiet background and a sample-aligned click.
    fixture(
        &path,
        r"aevalsrc=0.004*sin(2*PI*9000*t)+between(t\,1\,2)*(0.18*sin(2*PI*220*t)+0.12*sin(2*PI*660*t))+eq(n\,84000)*0.6:s=48000:d=3",
    )?;
    let mut speech = source;
    speech[0]["speech"] = json!(true);
    let dry = mix(cache, speech.clone(), json!({}))?;
    let wet = mix(
        cache,
        speech,
        json!({"wind":true,"denoise":true,"isolate":true,"target_lufs":-16}),
    )?;
    assert!(rms(&wet[..47000]) < 0.0001);
    assert!(rms(&wet[65000..85000]) < 0.25 * rms(&dry[65000..85000]));
    let voice = rms(&wet[105000..125000]);
    assert!((0.07..0.35).contains(&voice), "voice RMS {voice}");
    let onset = wet.iter().position(|s| s.abs() > 0.04).unwrap();
    assert!(onset.abs_diff(60 * 1600) < 480, "voice onset {onset}");
    assert!(wet.iter().all(|s| s.abs() < 0.85));
    Ok(())
}

#[test]
fn silence_loop_and_effect_obey_frame_boundaries_and_master_level() -> Result<()> {
    if !available() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path();
    let silent = mix(cache, json!([]), json!({"target_lufs":-16}))?;
    assert_eq!(rms(&silent), 0.);
    let dir = cache.join("sounds");
    fs::create_dir(&dir)?;
    fixture(&dir.join("tone.wav"), "sine=f=1000:r=48000:d=0.25")?;
    let layers = json!([
        {"file":"tone.wav","ambient":true,"at_frame":0,"frames":60,"gain_db":-10},
        {"file":"tone.wav","at_frame":90,"frames":30,"gain_db":6}
    ]);
    let mixdown = mix(cache, json!([]), json!({"layers":layers}))?;
    assert!(rms(&mixdown[48000..72000]) > 0.015);
    assert_eq!(rms(&mixdown[96000..144000]), 0.);
    assert!(rms(&mixdown[144500..155000]) > 0.12);
    assert_eq!(rms(&mixdown[156000..]), 0.);
    let target = |level| {
        mix(
            cache,
            json!([]),
            json!({"target_lufs":level,"layers":[
                {"file":"tone.wav","ambient":true,"at_frame":0,"frames":120,"gain_db":-6}
            ]}),
        )
    };
    let quiet = target(-23)?;
    let loud = target(-16)?;
    let delta = 20. * (rms(&loud) / rms(&quiet)).log10();
    assert!((6.5..7.5).contains(&delta), "level change {delta} dB");
    Ok(())
}
