use super::super::tests::write;
use super::*;
use crate::{
    render::{ffmpeg, run},
    studio::{router, tests::test_studio},
};
use axum::{body::to_bytes, extract::ConnectInfo, http::Request as Http};
use cinebase_catalog::Project;
use serde_json::Value;
use std::io::{Cursor, Read};
use tower::ServiceExt;

fn film(path: &FsPath, sound: Option<&str>) -> Result<()> {
    let mut cmd = ffmpeg();
    cmd.args(["-f", "lavfi", "-i", "color=blue:s=720x1280:r=30:d=1"]);
    if let Some(input) = sound {
        cmd.args(["-f", "lavfi", "-i", input, "-c:a", "aac"]);
    }
    run(cmd
        .args([
            "-t",
            "1",
            "-c:v",
            "libx264",
            "-metadata",
            "title=/private/camera.mp4",
            "-metadata",
            "location=+12.345678+056.789123/",
            "-metadata:s:v:0",
            "handler_name=private-person",
        ])
        .arg(path))
}

#[test]
fn silent_or_missing_audio_and_damaged_outputs() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    for (i, sound) in [
        None,
        Some("anullsrc=r=48000"),
        Some("sine=frequency=440:sample_rate=48000"),
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir.path().join(format!("{i}.mp4"));
        film(&path, sound)?;
        let dest = dir.path().join(format!("clean{i}.mp4"));
        assert_eq!(media::clean(&path, &dest, 30, false), Ok(i != 2));
        assert_eq!(media::clean(&path, &dest, 31, false), Err("timing"));
        assert_eq!(media::clean(&path, &dest, 30, true), Err("format"));
        fs::OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_len(64)?;
        assert_eq!(media::clean(&path, &dest, 30, false), Err("damaged"));
    }
    Ok(())
}

#[test]
fn opening_checks_only_overlapping_shots() {
    for (opening, title, subtitle) in [
        (["52.23", "Port"], "21.01", ""),
        (["Port", "111 222"], "", "+48 555"),
    ] {
        let labels = opening.map(String::from);
        for (start, private) in [(0, true), (60, true), (120, false), (150, false)] {
            let mut shots = vec![];
            if start > 0 {
                shots.push(json!({"asset":1,"start_ms":0,"frames":start}));
            }
            shots.push(
                json!({"asset":1,"start_ms":0,"frames":90,"title":title,"subtitle":subtitle}),
            );
            let plan: Plan =
                serde_json::from_value(json!({"version":1,"name":"Travel","shots":shots})).unwrap();
            assert_eq!(
                private_overlay(&plan, &labels, 0..crate::studio::graphics::LENGTH),
                private,
                "{opening:?} at {start}"
            );
        }
    }
}

#[test]
fn locked_template_seals_private_text_before_kit_approval() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    let id = super::super::tests::setup(&mut db, "reel");
    let plan = json!({"version":1,"name":"Travel","shots":[{"asset":1,"start_ms":0,"frames":60}]});
    write(&db, id, json!({"plan":plan})).unwrap();
    write(&db, id, json!({"remotion":{"fingerprint":"fixture","design":{
        "composition":"LocationIntro","location":"ul. Testowa 4","color":"amber","start":30,"end":60
    }}})).unwrap();
    let saved = write(&db, id, json!({"locks":["editor","shots","audio"]})).unwrap();
    let revision: Preview =
        serde_json::from_value(json!({"version":saved["version"],"source":saved["source"]}))?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    fs::write(dir.join("edit.json"), plan.to_string())?;
    for name in ["vertical.mp4", "landscape.mp4"] {
        fs::write(dir.join(name), b"synthetic")?;
    }
    seal(&db, id, &revision, dir, dir, &[])?;
    let scene: Seal = serde_json::from_slice(&fs::read(dir.join("kit.json"))?)?;
    assert!(scene.private_scene);
    Ok(())
}

#[test]
fn private_template_text_includes_only_concurrent_shot_titles() {
    let plan: Plan = serde_json::from_value(json!({"version":1,"name":"Travel","shots":[
        {"asset":1,"start_ms":0,"frames":30,"title":"21.01"},
        {"asset":1,"start_ms":0,"frames":30}
    ]}))
    .unwrap();
    for mut design in [
        json!({"composition":"LocationIntro","location":"ul. Piotrkowska 104"}),
        json!({"composition":"BehindTheShot","shot":0,"note":"telefon 600 100 200"}),
        json!({"composition":"TravelRoute","route":"ul. Testowa 4"}),
    ] {
        design["start"] = json!(30);
        design["end"] = json!(60);
        design["color"] = json!("white");
        let design: crate::remotion::Design = serde_json::from_value(design).unwrap();
        assert!(private_overlay(
            &plan,
            &[design.label().unwrap()],
            design.start..design.end
        ));
    }
    assert!(private_overlay(&plan, &["52.23"], 29..31));
    assert!(!private_overlay(&plan, &["52.23"], 30..60));
}

async fn post(app: &App, body: &Value) -> (StatusCode, Vec<u8>) {
    let request = Http::post("/api/kits/timeline-test")
        .header("Host", "localhost:8787")
        .header("X-Cinebase", "1")
        .header("Content-Type", "application/json")
        .extension(ConnectInfo(
            "127.0.0.1:1024".parse::<std::net::SocketAddr>().unwrap(),
        ))
        .body(Body::from(body.to_string()))
        .unwrap();
    let result = router(app.clone()).oneshot(request).await.unwrap();
    assert_eq!(result.headers()["cache-control"], "private, no-store");
    let status = result.status();
    let bytes = to_bytes(result.into_body(), 1_000_000).await.unwrap();
    (status, bytes.to_vec())
}

#[tokio::test]
async fn only_approved_clean_files_leave_the_locked_render() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let (dir, app) = test_studio();
    let out = dir.path().join("edits/timeline-test");
    let proxy = dir.path().join("1.mp4");
    fs::remove_file(&proxy)?;
    film(&proxy, Some("anullsrc=r=48000"))?;
    let video = out.join("vertical.mp4");
    let id = {
        let mut db = app.db.lock().unwrap();
        let id = db.save_project(&Project {
            id: 0,
            version: 0,
            trip: 1,
            kind: "reel".into(),
            title: "Private".into(),
            goal: String::new(),
            source: "Manual".into(),
            assets: [1].into(),
            outputs: vec![],
            modified: 0,
        })?;
        let plan = json!({"version":1,"name":"/private/story","shots":[{"asset":1,"frames":30,"start_ms":0,"focus_x":0.01}]});
        write(&db, id, json!({"plan":plan})).unwrap();
        let file = dir.path().join("plan.json");
        fs::write(&file, plan.to_string())?;
        crate::render::Render {
            plan: file,
            cache: dir.path().to_owned(),
            output: out.clone(),
            masters: None,
            font: None,
            face: 0,
            music: None,
            luts: None,
            hd: false,
            finish: false,
        }
        .render(&db)?;
        let saved = write(&db, id, json!({"locks":["editor","shots","audio"]})).unwrap();
        let revision = Preview {
            version: saved["version"].as_i64().unwrap(),
            source: saved["source"].as_str().unwrap().into(),
        };
        for landscape in [false, true] {
            let file = if landscape {
                "landscape.mp4"
            } else {
                "vertical.mp4"
            };
            assert_eq!(
                media::clean(&out.join(file), &dir.path().join(file), 30, landscape),
                Ok(true)
            );
        }
        fs::copy(&proxy, &video)?;
        seal(&db, id, &revision, &out, dir.path(), &[])?;
        id
    };
    let tracks = out.join("tracks.json");
    let mut scene: Seal = serde_json::from_slice(&fs::read(out.join("kit.json"))?)?;
    let mut plan: Plan = serde_json::from_slice(&fs::read(out.join("edit.json"))?)?;
    let empty = Tracks {
        pl: vec![],
        en: vec![],
    };
    plan.shots[0].title = "52.23".into();
    plan.shots[0].subtitle = "21.01".into();
    assert_eq!(inspect_text(&scene, &plan, &empty), Err("privateTitle"));
    plan.shots[0].subtitle.clear();
    assert_eq!(inspect_text(&scene, &plan, &empty), Ok(()));
    scene.private_scene = true;
    assert_eq!(inspect_text(&scene, &plan, &empty), Err("privateTitle"));
    let mut cues = json!({"pl":[{"start":0,"end":25,"text":"Woda"}],"en":[{"start":0,"end":25,"text":"Water"}]});
    fs::write(&tracks, cues.to_string())?;
    let mut body = json!({"landscape":false,"frame":29,"copy":{"titles":["Wakacje 2025","2026"],"description":"Road trip along the coast · 14.06.2025 👨‍👩‍👧 ❤️‍🔥 · f/2.8 i 1/250 s · 10 9 8 7 6 5 4 3 2 1 0","tags":["morze"]}});
    let (status, bytes) = post(&app, &body).await;
    assert_eq!(status, StatusCode::OK);
    let report: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(report["warnings"], json!(["checkText", "crop"]), "{report}");
    assert_eq!(report["mix_quality"]["intentional_silence"], true);
    body["approval"] = report["approval"].clone();
    for location in [
        "52.2\u{034f}345, 21.0\u{034f}123",
        "+48 5\u{fe0f}55 1\u{fe0f}11 222",
        "52.23456, 20.99992",
        "GC22+22 Kraków",
        "Krakowskie Przedmieście 42",
        "00-238 Warszawa",
    ] {
        let mut changed = body.clone();
        changed["copy"]["description"] = json!(location);
        assert_eq!(
            serde_json::from_slice::<Value>(&post(&app, &changed).await.1)?,
            json!({"error":"privateCopy"})
        );
    }
    let (status, bytes) = post(&app, &body).await;
    assert_eq!(status, StatusCode::OK);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 5);
    for name in ["film.mp4", "cover.jpg", "copy.json", "pl.srt", "en.srt"] {
        let mut data = vec![];
        zip.by_name(name)?.read_to_end(&mut data)?;
        let text = String::from_utf8_lossy(&data);
        for private in [
            "/private",
            "private-person",
            "12.3456",
            "56.789",
            "timeline-test",
            "studio.sqlite",
        ] {
            assert!(!text.contains(private), "{name}: {private}");
        }
        match name {
            "cover.jpg" => assert_eq!(data, STANDARD.decode(report["cover"].as_str().unwrap())?),
            "copy.json" => assert_eq!(serde_json::from_slice::<Value>(&data)?, body["copy"]),
            "pl.srt" => assert!(text.contains("Woda")),
            "en.srt" => assert!(text.contains("Water")),
            _ => assert!(data.len() > 1000),
        }
    }
    body["frame"] = json!(0);
    assert_eq!(post(&app, &body).await.0, StatusCode::CONFLICT);
    body["frame"] = json!(29);
    cues["en"][0]["text"] = json!("Sea");
    fs::write(&tracks, cues.to_string())?;
    assert_eq!(post(&app, &body).await.0, StatusCode::CONFLICT);
    let check_error = |expected: &str, bytes: Vec<u8>| {
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"error":expected})
        )
    };
    cues["en"][0]["text"] = json!("52.3456 N");
    fs::write(&tracks, cues.to_string())?;
    check_error("privateEn", post(&app, &body).await.1);
    cues["en"][0]["end"] = json!(31);
    fs::write(&tracks, cues.to_string())?;
    check_error("captions", post(&app, &body).await.1);
    fs::remove_file(tracks)?;
    fs::write(video, b"damaged")?;
    check_error("damaged", post(&app, &body).await.1);
    fs::remove_file(dir.path().join("1.mp4"))?;
    check_error("missing", post(&app, &body).await.1);
    write(&app.db.lock().unwrap(), id, json!({"locks":[]})).unwrap();
    check_error("stale", post(&app, &body).await.1);
    Ok(())
}
