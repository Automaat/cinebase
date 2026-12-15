use super::*;
use cinebase_catalog::{CullDecision, Export, Metadata, Moment, Recommendation, Trip, inventory};
use serde_json::{Value, json};

fn moment(end_ms: i64) -> Moment {
    Moment {
        start_ms: 0,
        end_ms,
        transcript: String::new(),
        labels: String::new(),
        preview: vec![0],
        embedding: vec![1.],
    }
}

fn photo(db: &mut Catalog, path: &str, digest: &str) -> i64 {
    photo_at(db, path, digest, None)
}

fn photo_at(db: &mut Catalog, path: &str, digest: &str, captured: Option<String>) -> i64 {
    db.publish_export(
        "local",
        Export {
            path,
            size: 42,
            digest,
            metadata: Metadata {
                captured,
                ..Default::default()
            },
            image: &[1],
            moment: moment(1),
            model: "fixture",
        },
    )
    .unwrap()
}

fn setup(count: i64) -> Catalog {
    setup_at(count, |i| format!("2025-01-0{}T10:00:00Z", i / 2 + 1))
}

fn setup_at(count: i64, captured: impl Fn(i64) -> String) -> Catalog {
    let mut db = Catalog::open(std::path::Path::new(":memory:")).unwrap();
    let mut files = vec![];
    for i in 0..count {
        let mut file = inventory(format!("100\0{i}.mp4\0").as_bytes())
            .unwrap()
            .remove(0);
        file.metadata = Some(Metadata {
            camera: Some(format!("Camera {}", i % 2)),
            captured: Some(captured(i)),
            audio: if i % 2 == 0 {
                vec!["aac".into()]
            } else {
                vec![]
            },
            duration_ms: Some(8000),
            ..Default::default()
        });
        files.push(file);
    }
    db.import("local", &files).unwrap();
    for i in 1..=count {
        db.replace_moments(i, "fixture", &[moment(8000)]).unwrap();
    }
    db.save_trip(
        &Trip {
            id: 0,
            version: 0,
            name: "Test".into(),
            offset: 0,
            cover: None,
            collections: ["local".into()].into(),
        },
        None,
    )
    .unwrap();
    db
}

fn accept(slate: &Slate, format: Format) -> Approval {
    Approval {
        revision: slate.revision.clone(),
        format,
        approve: true,
    }
}

#[test]
fn photo_lead_in_plays_in_capture_order_before_the_reveal() {
    let mut db = setup_at(3, |i| {
        format!("2025-01-01T10:00:{:02}Z", [20, 40, 0][i as usize])
    });
    let hero = photo_at(
        &mut db,
        "end.jpg",
        &"a".repeat(64),
        Some("2025-01-01T10:01:00Z".into()),
    );
    let slate = generate(&db, 1).unwrap();
    let story = slate.stories.iter().find(|s| s.format == Photo).unwrap();
    let order = [3, 1, 2, hero];
    assert_eq!(
        story.beats.iter().map(|b| b.asset).collect::<Vec<_>>(),
        order
    );
    let id = create(&db, 1, accept(&slate, Photo)).unwrap();
    let doc: Value =
        serde_json::from_str(&db.timeline_document(id, Some(1)).unwrap().unwrap()).unwrap();
    let plan: Plan = serde_json::from_value(doc["plan"].clone()).unwrap();
    assert_eq!(
        plan.shots.iter().map(|s| s.asset).collect::<Vec<_>>(),
        order
    );
}

#[test]
fn photo_lead_in_ends_at_the_reveal_and_excludes_later_events() {
    let mut db = setup_at(3, |i| {
        format!(
            "2025-01-01T{}Z",
            ["10:00:00", "12:00:00", "10:00:19"][i as usize]
        )
    });
    photo_at(
        &mut db,
        "too-early.jpg",
        &"b".repeat(64),
        Some("2025-01-01T09:00:00Z".into()),
    );
    assert!(
        !generate(&db, 1)
            .unwrap()
            .stories
            .iter()
            .any(|s| s.format == Photo)
    );
    let hero = photo_at(
        &mut db,
        "end.jpg",
        &"a".repeat(64),
        Some("2025-01-01T10:00:20Z".into()),
    );
    let slate = generate(&db, 1).unwrap();
    let story = slate.stories.iter().find(|s| s.format == Photo).unwrap();
    assert_eq!(
        story.beats.iter().map(|b| b.asset).collect::<Vec<_>>(),
        [1, 3, hero]
    );
    assert_eq!(story.beats[1].frames, FPS);
    let id = create(&db, 1, accept(&slate, Photo)).unwrap();
    let doc: Value =
        serde_json::from_str(&db.timeline_document(id, Some(1)).unwrap().unwrap()).unwrap();
    assert_eq!(doc["editor"]["hero"], hero);
    assert_eq!(doc["editor"]["clips"].as_array().unwrap().len(), 2);
    assert_eq!(doc["plan"]["shots"][1]["frames"], FPS);
}

#[test]
fn seven_formats_preserve_the_evidence_order_and_camera_sound() {
    let mut db = setup(8);
    photo(&mut db, "a.jpg", &"a".repeat(64));
    photo(&mut db, "b.jpg", &"b".repeat(64));
    let first = generate(&db, 1).unwrap();
    assert_eq!(first.stories.len(), 7);
    assert_eq!(first.revision, generate(&db, 1).unwrap().revision);
    assert!(db.projects(1).unwrap().is_empty());
    let reel = &first.stories[0];
    assert_ne!(reel.beats[0].camera, reel.beats[1].camera);
    assert!(reel.gaps.values().all(|g| g.contains(&"quote")));
    for story in &first.stories {
        let mut db = setup(8);
        photo(&mut db, "a.jpg", &"a".repeat(64));
        photo(&mut db, "b.jpg", &"b".repeat(64));
        let id = create(&db, 1, accept(&first, story.format)).unwrap();
        let doc: Value =
            serde_json::from_str(&db.timeline_document(id, None).unwrap().unwrap()).unwrap();
        let ids: Vec<_> = story.beats.iter().map(|b| b.asset).collect();
        assert_eq!(ids.len(), db.timeline_scope(id).unwrap().sources.len());
        let shots = if story.format == Carousel {
            &doc["editor"]["slides"]
        } else {
            &doc["plan"]["shots"]
        };
        assert_eq!(
            shots
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["asset"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            ids
        );
        match story.format {
            Cinematic => {
                let plan: Plan = serde_json::from_value(doc["plan"].clone()).unwrap();
                plan.validate(&db).unwrap();
                assert!(!plan.audio.is_empty() && plan.audio.len() < ids.len());
                assert!(plan.audio.iter().all(|a| !a.speech && a.asset % 2 == 1));
            }
            Vlog => assert!(
                shots
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|s| s["title"] != "")
                    .count()
                    >= 2
            ),
            Photo => assert_eq!(
                shots.as_array().unwrap().last().unwrap()["jpeg_digest"]
                    .as_str()
                    .unwrap()
                    .len(),
                64
            ),
            _ => (),
        }
    }
}

#[test]
fn approval_is_exclusive_and_the_ledger_outlives_project_changes() {
    let mut db = setup(8);
    let first = generate(&db, 1).unwrap();
    let mut denied = accept(&first, Cinematic);
    denied.approve = false;
    assert!(create(&db, 1, denied).is_err());
    assert!(create(&db, 1, accept(&first, Carousel)).is_err());
    assert!(db.projects(1).unwrap().is_empty());
    let id = create(&db, 1, accept(&first, Cinematic)).unwrap();
    assert!(create(&db, 1, accept(&first, Cinematic)).is_err());
    let mut p = db.projects(1).unwrap().remove(0);
    let used = p.assets.clone();
    p.assets = [8].into();
    db.save_project(&p).unwrap();
    let next = generate(&db, 1).unwrap();
    assert_eq!(next.recent, vec![(id, used.iter().copied().collect())]);
    assert!(
        next.stories[0]
            .beats
            .iter()
            .all(|b| !used.contains(&b.asset))
    );
    assert_eq!(db.projects(1).unwrap().len(), 1);
}

#[test]
fn culling_rejects_bad_pictures_and_prioritizes_accepted_ranges() {
    let mut db = setup(4);
    let trip = db.trips().unwrap().remove(0);
    let rows: Vec<_> = [
        CullFlag::AudioOnly,
        CullFlag::Reject,
        CullFlag::Duplicate,
        CullFlag::Review,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, flag)| Recommendation {
        asset: i as i64 + 1,
        moment: i as i64 + 1,
        scene: String::new(),
        start_ms: 1250,
        end_ms: 2250,
        score: 1,
        flag,
        group: i as i64,
        reason: String::new(),
        speech: false,
        quote: String::new(),
        highlight: false,
    })
    .collect();
    db.publish_culls(&trip, &rows).unwrap();
    let before = generate(&db, 1).unwrap();
    db.decide_cull(&CullDecision {
        trip: 1,
        asset: 4,
        version: db.culls(1).unwrap()[3].version,
        decision: Some(CullFlag::Keeper),
    })
    .unwrap();
    assert!(create(&db, 1, accept(&before, Cinematic)).is_err());
    let slate = generate(&db, 1).unwrap();
    assert_eq!(slate.stories.len(), 1);
    let b = &slate.stories[0].beats[0];
    assert_eq!(
        (b.asset, b.start_ms, b.frames, b.accepted),
        (4, 1250, 30, true)
    );
    create(&db, 1, accept(&slate, Cinematic)).unwrap();
    assert!(generate(&db, 1).unwrap().stories[0].beats[0].recent);
}

#[test]
fn photo_only_trip_needs_two_jpegs_and_never_uses_raw_or_outside_sources() {
    let mut db = setup(1);
    db.import(
        "elsewhere",
        &inventory("100\0outside.mp4\0".as_bytes()).unwrap(),
    )
    .unwrap();
    db.replace_moments(2, "fixture", &[moment(8000)]).unwrap();
    let mut trip = db.trips().unwrap().remove(0);
    trip.collections = ["stills".into()].into();
    db.import(
        "stills",
        &inventory("100\0one.jpg\x00100\0two.jpg\x00100\0other.arw\0".as_bytes()).unwrap(),
    )
    .unwrap();
    db.save_trip(&trip, None).unwrap();
    db.replace_moments(3, "fixture", &[moment(1)]).unwrap();
    assert!(generate(&db, 1).unwrap().stories.is_empty());
    db.replace_moments(4, "fixture", &[moment(1)]).unwrap();
    let slate = generate(&db, 1).unwrap();
    assert_eq!(slate.stories.len(), 1);
    assert_eq!(slate.stories[0].format, Carousel);
    let id = create(&db, 1, accept(&slate, Carousel)).unwrap();
    assert_eq!(
        db.timeline_scope(id)
            .unwrap()
            .sources
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [3, 4]
    );
}

#[test]
fn changed_jpeg_invalidates_approval_and_invalid_plan_rolls_back() {
    let mut db = setup(1);
    photo(&mut db, "a.jpg", &"a".repeat(64));
    let first = generate(&db, 1).unwrap();
    photo(&mut db, "a.jpg", "invalid");
    assert!(create(&db, 1, accept(&first, Photo)).is_err());
    let next = generate(&db, 1).unwrap();
    assert!(create(&db, 1, accept(&next, Photo)).is_err());
    assert!(db.projects(1).unwrap().is_empty());
    assert!(db.recent_story_uses(1).unwrap().is_empty());
}

#[tokio::test]
async fn api_exposes_only_local_evidence_and_requires_explicit_fresh_approval() {
    use crate::studio::{router, tests::test_studio};
    use axum::{body::Body, extract::ConnectInfo, http::Request};
    use tower::ServiceExt;
    let (_dir, app) = test_studio();
    let router = router(app);
    let request = || {
        Request::builder()
            .uri("/api/slate/1")
            .extension(ConnectInfo(
                "127.0.0.1:5000".parse::<std::net::SocketAddr>().unwrap(),
            ))
            .header("Host", "127.0.0.1:8787")
    };
    let res = router
        .clone()
        .oneshot(request().body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-store");
    let slate: Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 8192).await.unwrap())
            .unwrap();
    for value in ["12.345678", "gps", "clip.mp4", "/private/"] {
        assert!(!slate.to_string().contains(value));
    }
    let mut data = json!({"revision":slate["revision"],"format":"cinematic","approve":false});
    for (marker, allow, code) in [
        ("1", false, 422),
        ("0", true, 403),
        ("1", true, 200),
        ("1", true, 409),
    ] {
        data["approve"] = json!(allow);
        let req = request()
            .method("POST")
            .header("Content-Type", "application/json")
            .header("X-Cinebase", marker)
            .body(Body::from(data.to_string()))
            .unwrap();
        let res = router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), code);
    }
}
