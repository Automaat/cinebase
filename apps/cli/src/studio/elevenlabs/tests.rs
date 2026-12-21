use super::*;
use crate::studio::{router, tests::test_studio};
use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::Request,
};
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::{PermissionsExt, symlink},
    sync::Arc,
};
use tower::ServiceExt;

fn order(kind: Kind, ms: u32, variant: u8) -> Order {
    let spec = Spec {
        kind,
        prompt: "Quiet water".into(),
        duration_ms: ms,
        variant,
    };
    Order {
        id: spec.id().unwrap(),
        spec,
        confirm_cost: true,
    }
}

fn configured() -> (tempfile::TempDir, tempfile::TempDir, App) {
    let (cache, mut app) = test_studio();
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path().join("fake");
    fs::write(&path, "synthetic-only\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    Arc::get_mut(&mut app).unwrap().options.elevenlabs_key_file = Some(path);
    (cache, dir, app)
}

async fn call(
    app: &App,
    path: &str,
    data: Option<Value>,
    remote: bool,
    origin: &str,
) -> (Status, Vec<u8>) {
    let (host, ip) = if remote {
        ("100.64.0.1:8787", "100.64.0.2:3411")
    } else {
        ("localhost:8787", "127.0.0.1:3411")
    };
    let mut request = Request::builder()
        .uri(format!("/api/elevenlabs{path}"))
        .header("host", host)
        .extension(ConnectInfo(ip.parse::<SocketAddr>().unwrap()));
    if !origin.is_empty() && origin != "missing" {
        request = request.header("origin", origin);
    }
    let body = if let Some(value) = data {
        request = request
            .method("POST")
            .header("content-type", "application/json");
        if origin != "missing" {
            request = request.header("x-cinebase", "1");
        }
        Body::from(value.to_string())
    } else {
        Body::empty()
    };
    let res = router(app.clone())
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    (
        res.status(),
        to_bytes(res.into_body(), 2_000_000).await.unwrap().to_vec(),
    )
}

#[tokio::test]
async fn local_only_and_no_cost_without_confirmation() {
    let (cache, _key, mut app) = configured();
    let music = order(Kind::Music, 600_000, 1);
    let data = serde_json::to_value(&music.spec).unwrap();
    for path in ["", "/prepare", "/generate", "/audio/bad"] {
        let post = matches!(path, "/prepare" | "/generate").then(|| data.clone());
        assert_eq!(
            call(&app, path, post.clone(), true, "").await.0,
            Status::FORBIDDEN
        );
        assert_eq!(
            call(&app, path, post, false, "https://other.invalid")
                .await
                .0,
            Status::FORBIDDEN
        );
    }
    assert_eq!(
        call(&app, "/prepare", Some(data.clone()), false, "missing")
            .await
            .0,
        Status::FORBIDDEN
    );
    let (status, body) = call(
        &app,
        "/prepare",
        Some(data.clone()),
        false,
        "http://localhost:8787",
    )
    .await;
    if transport::check_ffmpeg().is_ok() {
        assert_eq!(status, Status::OK);
        let result: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(result["id"], music.id);
        assert_eq!(result["state"], "confirmation_required");
    } else {
        assert_eq!(status, Status::SERVICE_UNAVAILABLE);
    }
    for invalid in [
        json!({"spec":data,"id":music.id,"confirm_cost":false}),
        json!({"spec":data,"id":"wrong","confirm_cost":true}),
        json!({"spec":data,"id":music.id,"confirm_cost":true,"secret_field":"synthetic-only"}),
    ] {
        assert_eq!(
            call(&app, "/generate", Some(invalid), false, "").await,
            (Status::BAD_REQUEST, vec![])
        );
    }
    assert!(!cache.path().join(".elevenlabs").exists());
    Arc::get_mut(&mut app).unwrap().options.elevenlabs_key_file = None;
    let (status, body) = call(&app, "", None, false, "").await;
    assert_eq!(status, Status::OK);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["reason"],
        "missing_key"
    );
    assert_eq!(
        call(&app, "/prepare", Some(data), false, "").await.0,
        Status::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn missing_ffmpeg_keeps_budget_and_variant_available() {
    if std::env::var_os("CINEBASE_TEST_NO_FFMPEG").is_none() {
        let empty = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("missing_ffmpeg_keeps_budget_and_variant_available")
            .env("CINEBASE_TEST_NO_FFMPEG", "1")
            .env("PATH", empty.path())
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }
    let (cache, _key, app) = configured();
    let request = order(Kind::Music, 3000, 1);
    let data = serde_json::to_value(&request.spec).unwrap();
    assert_eq!(
        call(&app, "/prepare", Some(data), false, "").await.0,
        Status::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        execute(&app.options, request, |_, _, _| panic!()),
        Err(Status::SERVICE_UNAVAILABLE)
    );
    let (status, body) = call(&app, "", None, false, "").await;
    assert_eq!(status, Status::OK);
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["enabled"], false);
    assert_eq!(result["reason"], "missing_ffmpeg");
    assert_eq!(result["remaining"], DAILY);
    assert_eq!(result["variants"], json!([]));
    assert!(
        Store::new(cache.path())
            .unwrap()
            .records()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejects_unsafe_secret_and_cache_paths() {
    let (cache, key, mut app) = configured();
    let opts = &mut Arc::get_mut(&mut app).unwrap().options;
    let path = key.path().join("fake");
    assert_eq!(storage::key(opts).unwrap(), "synthetic-only");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(storage::key(opts).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    let alias = key.path().join("link");
    symlink(&path, &alias).unwrap();
    opts.elevenlabs_key_file = Some(alias);
    assert!(storage::key(opts).is_err());
    opts.elevenlabs_key_file = Some(path);
    opts.cache = Some(key.path().into());
    assert!(storage::key(opts).is_err());
    opts.cache = Some(cache.path().into());
    symlink(key.path(), cache.path().join("music")).unwrap();
    assert!(execute(opts, order(Kind::Music, 3000, 1), |_, _, _| panic!()).is_err());
    assert_eq!(fs::read_dir(key.path()).unwrap().count(), 2);
}

#[test]
fn requests_have_exact_fields_and_limits() {
    let mut music = order(Kind::Music, 3000, 1);
    assert_eq!(
        transport::payload(&music.spec),
        (
            "https://api.elevenlabs.io/v1/music",
            json!({"prompt":"Quiet water","music_length_ms":3000,"model_id":"music_v2_5","force_instrumental":true})
        )
    );
    for ms in [2999, 600001] {
        music.spec.duration_ms = ms;
        assert!(music.spec.id().is_err());
    }
    let mut effect = order(Kind::Effect, 500, 2);
    assert_eq!(
        transport::payload(&effect.spec),
        (
            "https://api.elevenlabs.io/v1/sound-generation",
            json!({"text":"Quiet water","duration_seconds":0.5,"model_id":"eleven_text_to_sound_v3"})
        )
    );
    for ms in [499, 30001] {
        effect.spec.duration_ms = ms;
        assert!(effect.spec.id().is_err());
    }
    effect.spec.duration_ms = 30000;
    for prompt in ["  ".to_string(), "x".repeat(451), "a\0b".to_string()] {
        effect.spec.prompt = prompt;
        assert!(effect.spec.id().is_err());
    }
}

#[test]
fn failure_and_restart_do_not_recharge_or_bypass_budget() {
    let (cache, _key, app) = configured();
    let opts = &app.options;
    let first = || order(Kind::Music, 3000, 1);
    let lock = Store::new(cache.path()).unwrap().lock().unwrap();
    assert_eq!(
        execute(opts, first(), |_, _, _| panic!()),
        Err(Status::TOO_MANY_REQUESTS)
    );
    drop(lock);
    if transport::check_ffmpeg().is_err() {
        assert_eq!(
            execute(opts, first(), |_, _, _| panic!()),
            Err(Status::SERVICE_UNAVAILABLE)
        );
        return;
    }
    assert_eq!(
        execute(opts, first(), |_, _, _| Err(Status::BAD_GATEWAY)),
        Err(Status::BAD_GATEWAY)
    );
    assert_eq!(
        execute(opts, first(), |_, _, _| panic!()).unwrap()["state"],
        "reserved"
    );
    for variant in 2..=DAILY as u8 {
        assert_eq!(
            execute(opts, order(Kind::Effect, 500, variant), |_, _, _| Ok(
                vec![]
            )),
            Err(Status::BAD_GATEWAY)
        );
    }
    assert_eq!(
        execute(opts, order(Kind::Music, 3000, 99), |_, _, _| panic!()),
        Err(Status::TOO_MANY_REQUESTS)
    );
    let attempt = fs::read_to_string(
        cache
            .path()
            .join(".elevenlabs")
            .join(format!("{}.json", first().id)),
    )
    .unwrap();
    for text in ["Quiet water", "synthetic-only", "/"] {
        assert!(!attempt.contains(text));
    }
}

#[tokio::test]
async fn invalid_wav_does_not_hide_other_variants_or_refund_attempts() {
    let (cache, app) = test_studio();
    let store = Store::new(cache.path()).unwrap();
    let mut wav = b"RIFF".to_vec();
    wav.extend(96_036u32.to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data");
    wav.extend(96_000u32.to_le_bytes());
    wav.resize(96_044, 0);
    let request = |variant| order(Kind::Effect, 500, variant);
    let lock = store.lock().unwrap();
    for variant in [1, 2] {
        let item = Attempt {
            id: request(variant).id,
            kind: Kind::Effect,
            duration_ms: 500,
            variant,
            created: storage::now().unwrap(),
        };
        let path = store.reserve(&item).unwrap();
        fs::write(&path, &wav).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    drop(lock);
    let bad = request(1).id;
    let good = request(2).id;
    let path = cache
        .path()
        .join("sounds")
        .join(format!("eleven-{bad}.wav"));
    let list = || async {
        let (status, body) = call(&app, "", None, false, "").await;
        assert_eq!(status, Status::OK);
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    let initial = list().await;
    assert_eq!(initial["variants"].as_array().unwrap().len(), 2);
    for (mode, error) in [
        (0o644, Status::SERVICE_UNAVAILABLE),
        (0o600, Status::BAD_GATEWAY),
    ] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        if mode == 0o600 {
            fs::write(&path, b"broken").unwrap();
        }
        let state = list().await;
        assert_eq!(state["remaining"], initial["remaining"]);
        assert_eq!(state["unavailable"], 1);
        assert_eq!(state["variants"].as_array().unwrap().len(), 1);
        assert_eq!(state["variants"][0]["id"], good);
        assert_eq!(
            call(&app, &format!("/audio/{good}"), None, false, "").await,
            (Status::OK, wav.clone())
        );
        assert_eq!(
            call(&app, &format!("/audio/{bad}"), None, false, "")
                .await
                .0,
            error
        );
        assert_eq!(
            execute(&app.options, request(1), |_, _, _| panic!()),
            Err(error)
        );
    }
}

#[tokio::test]
async fn synthetic_mp3_round_trip_through_both_libraries() {
    if transport::check_ffmpeg().is_err() {
        return;
    }
    let (cache, _key, mut app) = configured();
    let tone = crate::render::ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=550:duration=4.5",
            "-c:a",
            "libmp3lame",
            "-f",
            "mp3",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(tone.status.success());
    for kind in [Kind::Effect, Kind::Music] {
        let result = execute(&app.options, order(kind, 3000, 1), |key, _, _| {
            assert_eq!(key, "synthetic-only");
            Ok(tone.stdout.clone())
        })
        .unwrap();
        assert_eq!(result["state"], "cached");
        let file = result["file"].as_str().unwrap();
        let library = match kind {
            Kind::Music => crate::studio::music::tracks(cache.path()),
            Kind::Effect => crate::sound::library(cache.path()),
        };
        assert_eq!(library, [file]);
        let (status, bytes) = call(
            &app,
            &format!("/audio/{}", result["id"].as_str().unwrap()),
            None,
            false,
            "",
        )
        .await;
        assert_eq!(status, Status::OK);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(bytes.len(), 44 + 3000 * 192);
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("range", "bytes=100-199".parse().unwrap());
        let response = audio(
            State(app.clone()),
            Path(result["id"].as_str().unwrap().to_owned()),
            headers,
        )
        .await
        .unwrap();
        assert_eq!(response.status(), Status::PARTIAL_CONTENT);
        assert_eq!(
            &to_bytes(response.into_body(), 100).await.unwrap()[..],
            &bytes[100..200]
        );
    }
    assert!(
        execute(&app.options, order(Kind::Effect, 7000, 3), |_, _, _| Ok(
            tone.stdout
        ))
        .is_err()
    );
    assert!(
        execute(&app.options, order(Kind::Music, 3000, 4), |_, _, _| Ok(
            b"invalid mp3".to_vec()
        ))
        .is_err()
    );
    assert_eq!(crate::sound::library(cache.path()).len(), 1);
    assert_eq!(crate::studio::music::tracks(cache.path()).len(), 1);
    Arc::get_mut(&mut app).unwrap().options.elevenlabs_key_file = None;
    assert_eq!(
        execute(
            &app.options,
            order(Kind::Music, 3000, 1),
            |_, _, _| panic!()
        )
        .unwrap()["state"],
        "cached"
    );
}
