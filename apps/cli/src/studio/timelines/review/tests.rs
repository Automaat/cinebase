use super::super::{
    inspect,
    tests::{setup, write},
};
use super::*;
use crate::{
    edit::Plan,
    render::{ffmpeg, run},
};
use anyhow::Result;
use std::fs;

fn plan() -> Value {
    json!({"version":1,"name":"Clip","shots":[
        {"asset":1,"start_ms":0,"frames":15},
        {"asset":1,"start_ms":2000,"frames":30}
    ]})
}

#[test]
fn notes_are_scoped_to_immutable_frames_and_never_appear_in_a_plan() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Catalog::open(&path).unwrap();
    let id = setup(&mut db, "reel");
    write(&db, id, json!({"plan":plan()})).unwrap();
    let note = |frame, text: &str| {
        Some(Note {
            frame,
            text: text.into(),
        })
    };
    for (frame, text) in [
        (45, "too late"),
        (0, " "),
        (1, "a\0b"),
        (5, &"a".repeat(501)),
    ] {
        assert_eq!(
            annotations(&db, id, 2, note(frame, text)).unwrap_err(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        annotations(&db, id + 1, 2, note(1, "wrong project")).unwrap_err(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        annotations(&db, id, 2, note(44, "last")).unwrap().0,
        json!([[44, "last"]])
    );
    write(&db, id, json!({"locks":["shots"]})).unwrap();
    assert_eq!(
        annotations(&db, id, 2, note(1, "private")).unwrap().0,
        json!([[1, "private"], [44, "last"]])
    );
    assert_eq!(db.project_version(id).unwrap(), 3);
    drop(db);
    let db = Catalog::open(&path).unwrap();
    assert_eq!(annotations(&db, id, 3, None).unwrap().0, json!([]));
    assert_eq!(annotations(&db, id, 2, None).unwrap().0[0][1], "private");
    assert!(
        !inspect(&db, id, Some(2))
            .unwrap()
            .to_string()
            .contains("private")
    );
}

#[test]
fn notes_follow_playback_frames_of_the_original_revision() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "vlog");
    let mut value = plan();
    let note = |frame| {
        Some(Note {
            frame,
            text: "last".into(),
        })
    };
    for (version, output) in [(2, 60), (3, 5)] {
        value["shots"][0]["speed"] = json!([{"source":15,"output":output}]);
        write(&db, id, json!({"plan":value})).unwrap();
        let last = output + 29;
        assert_eq!(
            annotations(&db, id, version, note(last)).unwrap().0,
            json!([[last, "last"]])
        );
        assert_eq!(
            annotations(&db, id, version, note(last + 1)).unwrap_err(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        annotations(&db, id, 2, None).unwrap().0,
        json!([[89, "last"]])
    );
}

#[test]
fn preview_keeps_history_and_rechecks_locks_and_the_original_version() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let first = write(&db, id, json!({"plan":plan()})).unwrap();
    let opening = json!({"font":"test","title":"Rejs","kicker":"","route":"Test"});
    let second = write(&db, id, json!({"opening":opening})).unwrap();
    let mut change = plan();
    change["shots"][0]["title"] = json!("Port");
    let patch = || {
        serde_json::from_value(
            json!({"version":3,"source":first["source"],"change":{"plan":change}}),
        )
        .unwrap()
    };
    let (_, preview) = prepare(&db, id, patch(), None).unwrap();
    assert_eq!(json!(preview)["opening"], second["opening"]);
    assert_eq!(db.timeline_history(id).unwrap().len(), 2);
    write(&db, id, json!({"locks":["shots"]})).unwrap();
    assert!(matches!(
        prepare(&db, id, patch(), None),
        Err(StatusCode::CONFLICT)
    ));
    assert_eq!(
        write(&db, id, json!({"opening":null})),
        Err(StatusCode::CONFLICT)
    );
    write(&db, id, json!({"locks":[]})).unwrap();
    let updated = write(&db, id, json!({"plan":change})).unwrap();
    assert_eq!(updated["opening"], second["opening"]);
    let undo = write(&db, id, json!({"restore":updated["undo"]})).unwrap();
    assert_eq!(undo["plan"], first["plan"]);
    assert_eq!(undo["opening"], second["opening"]);
    let restored = write(&db, id, json!({"restore":2})).unwrap();
    assert!(restored.get("opening").is_none());
}

#[test]
fn annotated_versions_survive_the_recent_history_limit() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    write(&db, id, json!({"plan":plan()})).unwrap();
    for frame in [0, 5] {
        db.add_timeline_note(id, 2, frame, "private").unwrap();
    }
    for _ in 0..31 {
        write(&db, id, json!({"locks":[]})).unwrap();
    }
    let state = inspect(&db, id, None).unwrap();
    assert_eq!(state["history"].as_array().unwrap().len(), 30);
    assert_eq!(state["history"][29][0], 4);
    assert_eq!(state["annotated"].as_array().unwrap().len(), 1);
    assert_eq!(state["annotated"][0][0], 2);
    assert!(!state.to_string().contains("private"));
    assert!(db.annotated_versions(id + 1).unwrap().is_empty());
}

#[test]
fn finish_references_must_match_a_project_photo_revision() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let mut value = plan();
    value["shots"][0]["finish"] = json!({"settings":{"profile":"unknown","gamut":"unknown","look":"native","target":{"jpeg":{"id":3,"revision":"one"}},"stabilize":false,"portrait":false},"curve":[],"gains":[1,1,1]});
    let draft = write(&db, id, json!({"plan":value})).unwrap();
    assert_eq!(draft["revisions"]["3"], "one");
    for (asset, revision) in [(2, "one"), (3, "old")] {
        value["shots"][0]["finish"]["settings"]["target"]["jpeg"] =
            json!({"id":asset,"revision":revision});
        assert_eq!(
            write(&db, id, json!({"plan":value})),
            Err(StatusCode::UNPROCESSABLE_ENTITY)
        );
    }
}

#[test]
fn photo_reveal_invalidates_previous_picture_and_shutter_mix() -> Result<()> {
    use sha2::{Digest, Sha256};
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "photo");
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let jpg = root.join("3.jpg");
    image::RgbImage::new(240, 320).save(&jpg)?;
    let digest = format!("{:x}", Sha256::digest(fs::read(&jpg)?));
    assert_eq!(super::super::tests::photo(&mut db, "a.jpg", &digest), 3);
    let shot = json!({"asset":3,"frames":15,"start_ms":0,"fit":true,"jpeg_digest":digest,"reveal":{"full":true}});
    let mut plan: Plan =
        serde_json::from_value(json!({"name":"Reveal","version":1,"shots":[shot,shot]}))?;
    let make = |plan: &Plan| copies::make(&db, root, plan, None, None, true, root);
    let count = || fs::read_dir(root.join("review/segments")).unwrap().count();
    let a = make(&plan)?;
    assert_eq!(count(), 2);
    plan.shots[1].reveal.as_mut().unwrap().viewfinder = true;
    let b = make(&plan)?;
    assert_ne!(a, b);
    assert_eq!(count(), 4);
    plan.shots[1].reveal.as_mut().unwrap().shutter = true;
    assert_ne!(b, make(&plan)?);
    assert_eq!(count(), 6);
    Ok(())
}

#[test]
fn history_and_preview_track_cleanup_even_on_bypass() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let mut db = Catalog::open(":memory:".as_ref())?;
    let id = setup(&mut db, "reel");
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    run(ffmpeg()
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=red:s=160x90:r=30:d=8",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=8",
        ])
        .arg(cache.join("1.mp4")))?;
    let mut p = plan();
    p["audio"] = json!([{"asset":1,"start_ms":0,"at_frame":0,"frames":30,"speech":true}]);
    let make = |p: &Value| {
        copies::make(
            &db,
            cache,
            &serde_json::from_value(p.clone())?,
            None,
            None,
            true,
            cache,
        )
    };
    let mut previews = std::collections::HashSet::new();
    let mut original = None;
    for mode in [json!("off"), json!("auto"), json!({"strength":45})] {
        p["sound"] = json!({"cleanup":mode});
        let draft = write(&db, id, json!({"plan":p})).unwrap();
        original.get_or_insert(draft["version"].clone());
        assert_eq!(draft["plan"]["sound"]["cleanup"], mode);
        assert!(previews.insert(make(&draft["plan"])?));
    }
    let restored = write(&db, id, json!({"restore":original})).unwrap();
    assert_eq!(restored["plan"]["sound"]["cleanup"], "off");
    assert!(previews.contains(&make(&restored["plan"])?));
    Ok(())
}

#[test]
fn review_reuses_unchanged_segments_and_invalidates_replaced_media() -> Result<()> {
    if ffmpeg().arg("-version").output().is_err() {
        return Ok(());
    }
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "reel");
    let dir = tempfile::tempdir()?;
    let cache = dir.path();
    let make = |plan: &Plan| copies::make(&db, cache, plan, None, None, true, cache);
    let source = |color: &str| {
        run(ffmpeg()
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("color={color}:s=160x90:r=30:d=8"),
                "-metadata",
                "title=source-only",
                "-c:v",
                "libx264",
            ])
            .arg(cache.join("1.mp4")))
    };
    let root = cache.join("review");
    let count = || fs::read_dir(root.join("segments")).unwrap().count();
    let mut plan: Plan = serde_json::from_value(plan())?;
    source("red")?;
    let a = make(&plan)?;
    assert_eq!(count(), 3);
    let original = fs::read(root.join(format!("{a}.mp4")))?;
    assert!(!original.windows(11).any(|s| s == b"source-only"));
    assert_eq!(make(&plan)?, a);
    plan.shots[0].frames += 3;
    plan.shots[1].frames -= 3;
    let b = make(&plan)?;
    assert_ne!(a, b);
    assert_eq!(count(), 5);
    plan.shots[1].start_ms = 3000;
    let c = make(&plan)?;
    assert_ne!(b, c);
    assert_eq!(count(), 6);
    source("blue")?;
    assert_ne!(make(&plan)?, c);
    assert_eq!(count(), 8);
    let scene = graphics::Scene::sample();
    let with_opening = copies::make(&db, cache, &plan, Some(&scene), None, true, cache)?;
    assert_eq!(count(), 10);
    assert_eq!(
        copies::make(&db, cache, &plan, Some(&scene), None, true, cache)?,
        with_opening
    );
    plan.shots[1].start_ms = 2000;
    assert_ne!(
        copies::make(&db, cache, &plan, Some(&scene), None, true, cache)?,
        with_opening
    );
    assert_eq!(count(), 11);
    // A one-frame lead followed by a retimed shot. The route starts on the second shot.
    plan.shots[0].frames = 1;
    plan.shots[1].speed = vec![crate::timing::Span {
        source: 27,
        output: 45,
    }];
    let landscape = |route| copies::make(&db, cache, &plan, Some(&scene), route, false, cache);
    let plain = landscape(None)?;
    let before = count();
    let route = serde_json::from_value(json!({"correction_s":0,"segments":[[
        {"utc_ms":0,"x":0,"y":0},{"utc_ms":5000,"x":20,"y":30}
    ]],"animation":{"at_frame":1,"frames":30}}))?;
    let animated = landscape(Some(&route))?;
    assert_ne!(animated, plain);
    assert_eq!(count(), before + 1);
    crate::render::check_frames(&root.join(format!("{animated}.mp4")), 46)?;
    assert!(!root.join("route.json").exists());
    assert_eq!(fs::read(root.join(format!("{a}.mp4")))?, original);
    Ok(())
}
