use super::*;
use crate::{
    render::{ffmpeg, run},
    sound::voice,
};
use std::{fs, path::Path};

pub(in crate::studio) fn tone(hz: f32, frames: u32) -> Vec<u8> {
    let mut wav = voice::fixture(frames);
    for (i, sample) in wav[44..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let phase = std::f32::consts::TAU * hz * i as f32 / 48000.;
        sample.copy_from_slice(&((phase.sin() * 4000.) as i16).to_le_bytes());
    }
    wav
}

async fn remix(app: &App, request: Value) -> Result<String> {
    let job = music::score(State(app.clone()), Json(serde_json::from_value(request)?))
        .await
        .map_err(|s| anyhow::anyhow!("mix failed: {s}"))?
        .0;
    tokio::time::timeout(Duration::from_secs(60), async {
        while app.jobs.lock().unwrap().directing.is_some() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    ensure!(
        app.jobs.lock().unwrap().last_failure.is_none(),
        "render failed"
    );
    Ok(job["id"].as_str().unwrap().to_owned())
}

pub(in crate::studio) fn check_mix(path: &Path, voice_expected: bool) -> Result<()> {
    let audio = ffmpeg()
        .arg("-i")
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "48000", "-f", "f32le", "pipe:1"])
        .output()?;
    ensure!(audio.status.success());
    let samples = audio
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from_le_bytes(*p))
        .collect::<Vec<_>>();
    let level = |hz: f32| {
        let mut a = 0.;
        let mut b = 0.;
        for (i, s) in samples[19200..28800].iter().enumerate() {
            let (sin, cos) = (std::f32::consts::TAU * hz * i as f32 / 48000.).sin_cos();
            a += s * sin;
            b += s * cos;
        }
        a.hypot(b) / 4800.
    };
    let frame = ffmpeg()
        .arg("-i")
        .arg(path)
        .args([
            "-vf",
            "select=eq(n\\,15),crop=480:288:24:24",
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;
    ensure!(frame.status.success() && frame.stdout.len() == 480 * 288 * 3);
    let gold = frame
        .stdout
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 130 && p[2] < 130)
        .count();
    let (music, voice) = (level(400.), level(1000.));
    ensure!(
        music > 0.005 && (voice > 0.01) == voice_expected && gold > 100,
        "expected route at frame 15 with music and voice={voice_expected}, got gold pixels={gold} music={music} voice={voice}"
    );
    Ok(())
}

#[tokio::test]
async fn route_survives_music_and_voice_remixes() -> Result<()> {
    let Some(font) = std::env::var_os("CINEBASE_TEST_FONT") else {
        return Ok(());
    };
    let (dir, app) = test_studio();
    let cache = dir.path();
    let edit = cache.join("edits/demo");
    fs::create_dir_all(&edit)?;
    fs::create_dir(cache.join("music"))?;
    fs::write(cache.join("music/bed.wav"), tone(400., 60))?;
    fs::write(
        cache.join("director.json"),
        serde_json::to_vec(&json!({"caption_font":PathBuf::from(font)}))?,
    )?;
    fs::write(
        edit.join("edit.json"),
        serde_json::to_vec(&json!({
            "version":1,"name":"Demo","shots":[{"asset":1,"start_ms":0,"frames":30}],"audio":[]
        }))?,
    )?;
    let proxy = cache.join("1.mp4");
    run(ffmpeg()
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=white:size=640x360:r=30:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=1",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
        ])
        .arg(&proxy))?;
    for name in ["vertical.mp4", "landscape.mp4"] {
        fs::copy(&proxy, edit.join(name))?;
    }
    let route: routes::Route = serde_json::from_value(json!({"correction_s":10,"segments":[[
        {"utc_ms":10000,"x":0,"y":0,"elevation":5},{"utc_ms":20000,"x":2,"y":3,"elevation":15}
    ]],"animation":{"at_frame":0,"frames":30}}))?;
    route.composite(&edit, 30)?;
    let layer = fs::read(edit.join("route.json"))?;
    assert!(cut_file(cache, "demo", "route.json").is_none());
    let metadata: Value = serde_json::from_slice(&layer)?;
    assert_eq!(metadata["segments"][0][0]["utc_ms"], 0);
    assert_eq!(metadata["correction_s"], 0);
    let captions = edit.join("captions");
    fs::create_dir(&captions)?;
    let cards = [crate::captions::Card {
        start: 0,
        end: 30,
        text: "Łódź".into(),
    }];
    fs::write(captions.join("cues.json"), serde_json::to_vec(&cards)?)?;
    let srt = crate::captions::subtitles(&cards);
    fs::write(captions.join("speech.srt"), &srt)?;
    let music = remix(&app, json!({"source":"demo","track":"bed.wav"})).await?;
    let take = voice::store(cache, "demo", 6, &tone(1000., 18))?;
    let voiced = remix(
        &app,
        json!({"source":music,"sound":{"voice":{"source":"demo",
        "take":take.id,"at_frame":6,"start_frame":0,"frames":18,"gain_db":0}}}),
    )
    .await?;
    assert_eq!(
        fs::read(cache.join("edits").join(&voiced).join("route.json"))?,
        layer
    );
    for name in ["vertical.mp4", "landscape.mp4"] {
        check_mix(&cache.join("edits").join(&voiced).join(name), true)?;
        check_mix(&cache.join("edits").join(&music).join(name), false)?;
    }
    let captioned = cache.join("edits").join(&voiced).join("captions");
    assert_eq!(fs::read_to_string(captioned.join("speech.srt"))?, srt);
    check_mix(&captioned.join("vertical.mp4"), true)?;
    let original = fs::read(edit.join("vertical.mp4"))?;
    let prior = fs::read(cache.join("edits").join(&music).join("vertical.mp4"))?;
    fs::create_dir(cache.join("sounds"))?;
    fs::write(cache.join("sounds/ice.wav"), tone(1000., 30))?;
    fs::write(cache.join("music/alternate.wav"), tone(400., 90))?;
    let alternate = remix(
        &app,
        json!({"source":music,"track":"alternate.wav",
        "sound":{"layers":[{"file":"ice.wav","at_frame":0,"frames":30,"gain_db":-3}]}}),
    )
    .await?;
    let folder = cache.join("edits").join(&alternate);
    check_mix(&folder.join("vertical.mp4"), true)?;
    let info: Value = serde_json::from_slice(&fs::read(folder.join("music.json"))?)?;
    assert_eq!(info["track"], "alternate.wav");
    assert_eq!(info["source"], "demo");
    assert_eq!(fs::read(edit.join("vertical.mp4"))?, original);
    assert_eq!(
        fs::read(cache.join("edits").join(&music).join("vertical.mp4"))?,
        prior
    );
    Ok(())
}
