use super::*;
use crate::studio::{router, tests::test_studio};
use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::Request,
};
use tower::ServiceExt;

async fn call(app: &App, body: Option<Value>, expected: u16) -> Value {
    let builder = Request::builder()
        .uri("/api/styles/v1/tracks")
        .extension(ConnectInfo(
            "127.0.0.1:5000".parse::<std::net::SocketAddr>().unwrap(),
        ))
        .header("Host", "127.0.0.1:8787");
    let request = match body {
        Some(value) => builder
            .method("POST")
            .header("Content-Type", "application/json")
            .header("X-Cinebase", "1")
            .body(Body::from(value.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap();
    let response = router(app.clone()).oneshot(request).await.unwrap();
    assert_eq!(response.status(), expected);
    if expected != 200 {
        return Value::Null;
    }
    serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap()
}

#[tokio::test]
async fn caption_bounds_follow_playback_after_retiming() {
    let (dir, app) = test_studio();
    let folder = dir.path().join("edits/v1");
    fs::create_dir_all(folder.join("captions")).unwrap();
    fs::write(folder.join("vertical.mp4"), []).unwrap();
    let plan = json!({"version":1,"name":"Clip","shots":[
        {"asset":1,"start_ms":0,"frames":60,"speed":[{"source":30,"output":15},{"source":30,"output":60}]}
    ]});
    fs::write(folder.join("edit.json"), plan.to_string()).unwrap();
    fs::write(
        folder.join("captions/cues.json"),
        r#"[{"start":45,"end":75,"text":"Koniec"}]"#,
    )
    .unwrap();
    assert_eq!(call(&app, None, 200).await["frames"], 75);
}

#[tokio::test]
async fn preserve_originals_and_reject_stale_or_invalid_tracks() {
    let (dir, app) = test_studio();
    let folder = dir.path().join("edits/v1");
    fs::create_dir_all(folder.join("captions")).unwrap();
    fs::write(folder.join("vertical.mp4"), []).unwrap();
    let plan = json!({"version":1,"name":"Test","shots":[{"asset":1,"start_ms":0,"frames":60}]});
    fs::write(folder.join("edit.json"), plan.to_string()).unwrap();
    let blank = call(&app, None, 200).await;
    assert_eq!(blank["tracks"], json!({"pl":[],"en":[]}));
    assert_eq!(blank["translator"], false);
    let cues = json!([{"start":1,"end":31,"text":"Łódź"}]);
    let path = folder.join("captions/cues.json");
    fs::write(&path, cues.to_string()).unwrap();
    let before = call(&app, None, 200).await;
    assert_eq!(before["tracks"]["pl"], cues);
    let request = |language: &str, cards: Value, action: Value| {
        Some(json!({"language":language,"cards":cards,"action":action}))
    };
    call(&app, request("pl", cues.clone(), json!("translate")), 503).await;
    let save = json!({"save":{"revision":before["revision"]}});
    let english = json!([{"start":0,"end":60,"text":"Boat"}]);
    let saved = call(&app, request("en", english.clone(), save.clone()), 200).await;
    call(&app, request("pl", json!([]), save.clone()), 409).await;
    call(&app, request("de", english.clone(), save), 422).await;
    let polish = json!([{"start":1,"end":31,"text":"Łódź na wodzie"}]);
    call(
        &app,
        request(
            "pl",
            polish.clone(),
            json!({"save":{"revision":saved["revision"]}}),
        ),
        200,
    )
    .await;
    for invalid in [
        json!([{"start":10,"end":10,"text":"a"}]),
        json!([{"start":10,"end":61,"text":"a"}]),
        json!([{"start":0,"end":20,"text":"a"},{"start":19,"end":21,"text":"b"}]),
        json!([{"start":0,"end":30,"text":"a".repeat(513)}]),
    ] {
        call(&app, request("en", invalid, json!("srt")), 422).await;
    }
    let after = call(&app, None, 200).await;
    assert_eq!(after["tracks"], json!({"pl":polish,"en":english}));
    let subtitles = call(&app, request("pl", polish, json!("srt")), 200).await;
    assert_eq!(
        subtitles["srt"],
        "1\n00:00:00,033 --> 00:00:01,033\nŁódź na wodzie\n\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), cues.to_string());
    assert_eq!(
        fs::read_to_string(folder.join("edit.json")).unwrap(),
        plan.to_string()
    );
    #[cfg(unix)]
    {
        let linked = folder.join("tracks.json");
        fs::rename(&linked, folder.join("private.json")).unwrap();
        std::os::unix::fs::symlink("private.json", linked).unwrap();
        call(&app, None, 409).await;
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn offline_provider_only_replaces_text_and_must_match_card_count() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let provider = dir.path().join("local");
    fs::write(
        &provider,
        r#"#!/bin/sh
case "$(cat)" in
  *'"from":"pl"'*) printf '["Lakes"]' ;;
  *) printf '[]' ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&provider, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cards = [Card {
        start: 7,
        end: 36,
        text: "Jeziora".into(),
    }];
    translate(Some(&provider), Language::Pl, &mut cards, 60).unwrap();
    assert_eq!(
        (cards[0].start, cards[0].end, cards[0].text.as_str()),
        (7, 36, "Lakes")
    );
    assert_eq!(
        translate(Some(&provider), Language::En, &mut cards, 60),
        Err(StatusCode::BAD_GATEWAY)
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn translator_limits_stop_wrapper_children() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    for (name, output, timeout) in [
        (
            "oversize",
            "head -c 2000000 /dev/zero",
            Duration::from_secs(8),
        ),
        ("timeout", ":", Duration::from_millis(300)),
    ] {
        let provider = dir.path().join(name);
        fs::write(
            &provider,
            format!(
                r#"#!/bin/sh
( touch "$0.started"; {output}; sleep 1; touch "$0.late" ) &
wait
"#
            ),
        )
        .unwrap();
        fs::set_permissions(&provider, fs::Permissions::from_mode(0o700)).unwrap();
        let result = run_provider(&provider, tempfile::tempfile().unwrap(), timeout);
        assert_eq!(result, Err(StatusCode::BAD_GATEWAY));
        assert!(provider.with_extension("started").exists());
    }
    std::thread::sleep(Duration::from_millis(1200));
    for name in ["oversize", "timeout"] {
        assert!(!dir.path().join(name).with_extension("late").exists());
    }
}
