use super::*;
use crate::{
    render::{Render, ffmpeg, run},
    sound::quality,
};
use anyhow::Result;
use axum::body::to_bytes;
use std::{env, fs};

async fn send(app: &App, uri: &str, token: &str, start: u32) -> (StatusCode, Vec<u8>) {
    let req = request("localhost:8787", "127.0.0.1:5000", uri)
        .method("POST")
        .header("X-Cinebase", token)
        .header("Content-Type", "application/json")
        .body(Body::from(json!({"start":start}).to_string()))
        .unwrap();
    let res = router(app.clone()).oneshot(req).await.unwrap();
    (
        res.status(),
        to_bytes(res.into_body(), 1_000_000).await.unwrap().to_vec(),
    )
}

fn render(app: &App, cache: &std::path::Path) -> Result<Value> {
    let file = cache.join("plan.json");
    fs::write(
        &file,
        json!({"version":1,"name":"Tone","shots":[{"asset":1,"start_ms":0,"frames":30}],
        "audio":[{"asset":1,"start_ms":0,"frames":30,"at_frame":0,"speech":true}],
        "sound":{"cleanup":{"strength":45}}})
        .to_string(),
    )?;
    run(ffmpeg()
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=160x90:r=30:d=1",
            "-f",
            "lavfi",
            "-i",
            r"aevalsrc=gte(t\,0.5)*0.4*sin(2*PI*440*t):s=48000:d=1",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
        ])
        .arg(cache.join("1.mp4")))?;
    Render {
        plan: file,
        cache: cache.into(),
        output: cache.join("edits/test"),
        masters: None,
        font: None,
        face: 0,
        music: None,
        luts: None,
        finish: false,
        hd: false,
    }
    .render(&app.db.lock().unwrap())
}

const URL: &str = "/api/sound/test/compare";

#[tokio::test]
async fn fallback_reports_encoded_silence_and_guards_local_media() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let (dir, app) = test_studio();
    let root = dir.path();
    let result = render(&app, root)?;
    assert_eq!(result["speech_cleanup"]["state"], "missing_model");
    let quality = &result["mix_quality"];
    assert!(quality["true_peak_dbtp"].is_number() && quality["integrated_lufs"].is_number());
    assert!(
        quality["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["reason"] == "silence"
                && w["start"] == 0
                && w["end"].as_u64().unwrap() >= 12),
        "{quality}"
    );
    assert_eq!(send(&app, URL, "0", 0).await.0, 403);
    assert_eq!(send(&app, URL, "1", 30).await.0, 400);
    assert_eq!(send(&app, URL, "1", 0).await.0, 409);
    assert_eq!(send(&app, "/api/sound/x%2Fy/compare", "1", 0).await.0, 404);
    for name in ["bypass.wav", "mix.wav", "mix-quality.json"] {
        assert!(cut_file(root, "test", name).is_none());
    }
    let get = || sound::options(State(app.clone()), Path("test".into()));
    let response = get().await.unwrap();
    assert_eq!(response["comparison"], false);
    assert_eq!(response["mix_quality"], *quality);
    let output = root.join("edits/test");
    fs::copy(root.join("1.mp4"), output.join("vertical.mp4"))?;
    assert!(get().await.unwrap()["mix_quality"].is_null());
    let file = output.join("edit.json");
    let mut plan: Value = serde_json::from_slice(&fs::read(&file)?)?;
    plan["sound"]["cleanup"] = json!("off");
    fs::write(file, plan.to_string())?;
    assert_eq!(get().await.unwrap_err(), StatusCode::CONFLICT);
    Ok(())
}

#[test]
fn warnings_follow_real_effect_duration_and_dialogue_overlap() -> Result<()> {
    use cinebase_catalog::audio::Reason;
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    fs::create_dir(cache.join("sounds"))?;
    let effect = cache.join("sounds/ping.wav");
    run(ffmpeg()
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=0.1"])
        .arg(&effect))?;
    let movie = cache.join("mix.mp4");
    run(ffmpeg()
        .arg("-i")
        .arg(effect)
        .args(["-af", "apad=whole_dur=2", "-c:a", "aac"])
        .arg(&movie))?;
    let mut plan: crate::edit::Plan = serde_json::from_value(json!({
        "version":1,"name":"Effect","shots":[{"asset":1,"start_ms":0,"frames":60}],
        "sound":{"layers":[{"file":"ping.wav","at_frame":0,"frames":60,"gain_db":0}]},
        "audio":[{"asset":1,"start_ms":0,"at_frame":29,"frames":30,"speech":true}]
    }))?;
    let check = |plan: &crate::edit::Plan| quality::inspect(&movie, plan, false, cache);
    let report = check(&plan)?;
    let ambiguous: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.reason == Reason::Ambiguous)
        .map(|w| (w.start, w.end))
        .collect();
    assert_eq!(ambiguous, [(30, 59)]);
    plan.audio.clear();
    assert!(
        !check(&plan)?
            .warnings
            .iter()
            .any(|w| w.reason == Reason::Silence)
    );
    plan.sound.layers[0].ambient = true;
    assert!(
        check(&plan)?
            .warnings
            .iter()
            .any(|w| w.reason == Reason::Silence)
    );
    Ok(())
}

#[test]
fn matched_excerpt_has_equal_levels_and_identical_sample_positions() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    for (name, gain) in [("mix.wav", 0.125), ("bypass.wav", 0.5)] {
        run(ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                &format!(r"aevalsrc=gte(t\,0.75)*{gain}*sin(2*PI*440*t):s=48000:d=2"),
                "-ac",
                "2",
            ])
            .arg(dir.path().join(name)))?;
    }
    let bytes = quality::excerpt(dir.path(), 15, 30)?;
    assert_eq!(bytes.len(), 48000 * 8);
    let (a, b) = bytes.split_at(48000 * 4);
    for samples in [a, b] {
        assert_eq!(
            samples.as_chunks::<4>().0.iter().position(|v| *v != [0; 4]),
            Some(12001)
        );
    }
    let rms = |samples: &[u8]| {
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f64::from(i16::from_le_bytes(*b)).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    assert!((rms(a) / rms(b) - 1.).abs() < 0.02);
    Ok(())
}

#[tokio::test]
#[ignore = "requires local model and isolated Python runtime"]
async fn synthetic_model_comparison() -> Result<()> {
    let (dir, app) = test_studio();
    let cache = dir.path();
    fs::create_dir(cache.join("models"))?;
    fs::copy(
        env::var("CINEBASE_TEST_DPDFNET")?,
        cache.join("models/dpdfnet2_48khz_hr.onnx"),
    )?;
    let result = render(&app, cache);
    if env::var_os("CINEBASE_TEST_BROKEN_INFERENCE").is_some() {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("speech inference failed")
        );
        assert!(!cache.join("edits/test").exists());
        return Ok(());
    }
    assert_eq!(result?["speech_cleanup"]["events"], json!([45]));
    let data = sound::options(State(app.clone()), Path("test".into()))
        .await
        .unwrap();
    assert_eq!(data["comparison"], true);
    let (status, bytes) = send(&app, URL, "1", 10).await;
    assert_eq!(status, 200);
    assert_eq!(bytes.len(), 20 * 1600 * 8);
    let (dry, wet) = bytes.split_at(bytes.len() / 2);
    assert_ne!(dry, wet);
    let bypass = cache.join("edits/test/bypass.wav");
    fs::remove_file(&bypass)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(cache.join("1.mp4"), &bypass)?;
    assert_eq!(send(&app, URL, "1", 0).await.0, 409);
    Ok(())
}
