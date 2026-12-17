use super::*;
use crate::{
    render::{Bus, mix_bus},
    revision::Inputs,
    timing::Schedule,
};
use serde_json::json;

fn plan() -> Plan {
    serde_json::from_value(json!({
        "version":1,"name":"Voice",
        "shots":[{"asset":1,"start_ms":0,"frames":60,"speed":[
            {"source":30,"output":15},{"source":30,"output":45}]}],
        "audio":[
            {"asset":1,"start_ms":500,"at_frame":0,"frames":60,"speech":true},
            {"asset":2,"start_ms":0,"at_frame":0,"frames":60}
        ]
    }))
    .unwrap()
}

#[test]
fn legacy_bypass_missing_invalid_and_lock() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    let db = Catalog::open(&cache.join("db"))?;
    let mut edit = plan();
    assert!(serde_json::to_value(&edit)?.get("sound").is_none());
    assert!(Profile::read(&db, cache, &edit)?.is_none());
    edit.default_speech_cleanup();
    let missing = Profile::read(&db, cache, &edit)?.unwrap();
    assert_eq!(missing.state, State::MissingModel);
    assert_eq!(missing.events, [25, 0]);
    assert_eq!(missing.strength(Some(0)), 0);
    fs::write(cache.join("1.mp4"), b"proxy")?;
    let lock = Inputs::speech_lock(cache, &edit, Some(&missing))?;
    fs::create_dir(cache.join("models"))?;
    fs::write(cache.join(MODEL), b"corrupt")?;
    let invalid = Profile::read(&db, cache, &edit)?.unwrap();
    assert_eq!(invalid.state, State::InvalidModel);
    assert_ne!(lock, Inputs::speech_lock(cache, &edit, Some(&invalid))?);
    fs::write(cache.join("1.mp4"), b"other")?;
    assert_ne!(lock, Inputs::speech_lock(cache, &edit, Some(&missing))?);
    edit.sound.cleanup = Some(Mode::Off);
    assert!(Profile::read(&db, cache, &edit)?.is_none());
    edit.sound.cleanup = Some(Mode::Strength(101));
    assert!(edit.sound.validate(60, 60).is_err());
    Ok(())
}

#[test]
fn auto_uses_only_overlapping_windows() {
    let clean = json!({"start_ms":0,"end_ms":2500,"speech":"likely","uncertain":false,"clarity":1.0,"reasons":[]});
    let noisy = json!({"start_ms":2500,"end_ms":3500,"speech":"unknown","uncertain":true,"reasons":["wind"]});
    let report: Report = serde_json::from_value(json!({
        "version":2, "summary":noisy, "windows":[clean,noisy]
    }))
    .unwrap();
    let mut event = plan().audio.remove(0);
    assert_eq!(automatic(&event, Some(&report)), 0);
    event.start_ms += 1;
    assert_eq!(automatic(&event, Some(&report)), 75);
    assert_eq!(automatic(&event, None), 25);
}

#[test]
#[ignore = "requires pinned local model, Python runtime and FFmpeg"]
fn dpdfnet_synthetic_smoke() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    let db = Catalog::open(&cache.join("db"))?;
    fs::create_dir(cache.join("models"))?;
    fs::copy(env::var("CINEBASE_TEST_DPDFNET")?, cache.join(MODEL))?;
    let mut edit = plan();
    edit.sound.cleanup = Some(Mode::Strength(75));
    let profile = Profile::read(&db, cache, &edit)?.unwrap();
    assert_eq!(profile.state, State::Ready);
    let source = |asset| cache.join(format!("{asset}.wav"));
    for (id, signal) in [
        (
            1,
            r"aevalsrc=0.005*(random(0)-0.5)+between(t\,1.5\,2.2)*0.18*(1+0.6*cos(10*PI*t))*(sin(2*PI*(95*t+15*t*t))+sin(4*PI*(95*t+15*t*t))+sin(8*PI*(95*t+15*t*t))):s=48000:d=3",
        ),
        (2, "sine=f=812:r=48000:d=3"),
        (3, r"aevalsrc=eq(n\,800)*0.95:s=48000:d=1"),
    ] {
        run(ffmpeg().args(["-f", "lavfi", "-i", signal]).arg(source(id)))?;
    }
    let speech = Speech {
        cache,
        profile: Some(&profile),
    };
    // A dry impulse can mask latency in the processed signal.
    let mut wet_profile = Profile::read(&db, cache, &edit)?.unwrap();
    wet_profile.events[0] = 100;
    let click = Speech {
        cache,
        profile: Some(&wet_profile),
    }
    .prepare(Some(0), &source(3), 0, 1)?
    .unwrap();
    let bytes = fs::read(click.path())?;
    assert_eq!(bytes.len(), 1600 * 4);
    let peak = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b).abs())
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert_eq!(peak.0, 800);
    let mix = |bus, profile: Option<&Profile>| -> Result<Vec<u8>> {
        let out = cache.join(format!("{bus:?}-{}.wav", profile.is_some()));
        mix_bus(
            &edit,
            Speech { cache, profile },
            &out,
            &Schedule::new(&edit),
            bus,
            None,
            source,
        )?;
        let decoded = ffmpeg()
            .arg("-i")
            .arg(out)
            .args(["-ac", "1", "-f", "s16le", "pipe:1"])
            .output()?;
        ensure!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 96000 * 2);
        Ok(decoded.stdout)
    };
    assert_eq!(
        mix(Bus::Ambience, None)?,
        mix(Bus::Ambience, Some(&profile))?
    );
    let dry = mix(Bus::Dialogue, None)?;
    let wet = mix(Bus::Dialogue, Some(&profile))?;
    let noise = |audio: &[u8]| {
        audio[4800..42000]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| f64::from(i16::from_le_bytes(*pair)).powi(2))
            .sum::<f64>()
    };
    assert!(
        noise(&wet) < noise(&dry),
        "retimed noise floor did not decrease"
    );
    let cleaned = speech.prepare(Some(0), &source(1), 24000, 60)?.unwrap();
    let raw = fs::read(cleaned.path())?;
    let energy = |bytes: &[u8]| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b).powi(2))
            .sum::<f32>()
    };
    let original = ffmpeg()
        .arg("-i")
        .arg(source(1))
        .args(["-f", "f32le", "pipe:1"])
        .output()?;
    ensure!(original.status.success());
    assert!(energy(&raw[..4 * 48000]) < energy(&original.stdout[4 * 24000..4 * 72000]));
    for audio in [dry, wet] {
        let onset = audio
            .as_chunks::<2>()
            .0
            .iter()
            .position(|b| i16::from_le_bytes(*b).unsigned_abs() > 2000)
            .unwrap();
        assert!(onset.abs_diff(24000) < 100, "retimed onset {onset}");
    }
    Ok(())
}
