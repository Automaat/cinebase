use super::*;
use cinebase_catalog::{Export, Metadata, Moment, Project, Trip, inventory};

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

pub(super) fn photo(db: &mut Catalog, path: &str, digest: &str) -> i64 {
    db.publish_export(
        "local",
        Export {
            path,
            size: 100,
            digest,
            metadata: Metadata::default(),
            image: &[1],
            moment: moment(1),
            model: "fixture",
        },
    )
    .unwrap()
}

pub(super) fn setup(db: &mut Catalog, kind: &str) -> i64 {
    for (name, id) in [("local", 1), ("outside", 2)] {
        db.import(name, &inventory("100\0a.mp4\0".as_bytes()).unwrap())
            .unwrap();
        db.replace_moments(id, "fixture", &[moment(8000)]).unwrap();
    }
    let a = photo(db, "a.jpg", "one");
    let b = photo(db, "b.jpg", "two");
    let trip = db
        .save_trip(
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
    db.save_project(&Project {
        id: 0,
        version: 0,
        trip,
        kind: kind.into(),
        title: "Test".into(),
        goal: String::new(),
        source: "Manual".into(),
        assets: [1, a, b].into(),
        outputs: vec![],
        modified: 0,
    })
    .unwrap()
}

fn apply(db: &Catalog, id: i64, patch: Patch, cache: Option<&FsPath>) -> Web<Value> {
    let (scope, doc) = prepare(db, id, patch, cache)?;
    append(db, &scope, &doc)
}

fn patch_for(state: &Value, change: Value) -> Patch {
    serde_json::from_value(
        json!({"version":state["version"],"source":state["source"],"change":change}),
    )
    .unwrap()
}

pub(super) fn write(db: &Catalog, id: i64, change: Value) -> Web<Value> {
    apply(db, id, patch_for(&inspect(db, id, None)?, change), None)
}

#[test]
fn route_is_locked_versioned_and_restored_from_backup() {
    use crate::studio::backup;
    use clap::Parser;

    #[derive(Parser)]
    struct Backup {
        #[command(flatten)]
        create: backup::Create,
    }
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("live.sqlite");
    let mut db = Catalog::open(&path).unwrap();
    let id = setup(&mut db, "reel");
    let plan = json!({"version":1,"name":"Clip","shots":[{"asset":1,"start_ms":0,"frames":60,"speed":[{"source":60,"output":45}]}],"audio":[]});
    let prior = write(&db, id, json!({"plan":plan})).unwrap();
    let route = json!({"correction_s":10,"segments":[[
        {"utc_ms":10000,"x":0,"y":0,"elevation":5},
        {"utc_ms":30000,"x":2,"y":3,"elevation":15}
    ]],"animation":{"at_frame":0,"frames":60}});
    let mut bad = route.clone();
    bad["segments"][0][1]["utc_ms"] = json!(0);
    assert_eq!(
        write(&db, id, json!({"route":bad})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    let saved = write(&db, id, json!({"route":route})).unwrap();
    let (_, layer, frames) = selected_plan(
        &db,
        id,
        &Preview {
            version: saved["version"].as_i64().unwrap(),
            source: saved["source"].as_str().unwrap().into(),
        },
    )
    .unwrap();
    assert_eq!(frames, 45);
    assert_eq!(json!(layer), route);
    assert_eq!(saved["plan"], prior["plan"]);
    assert_eq!(saved["undo"], prior["version"]);
    assert!(animation(&db, Some(id)).unwrap().is_some());
    write(&db, id, json!({"locks":["shots"]})).unwrap();
    assert_eq!(
        write(&db, id, json!({"route":null})),
        Err(StatusCode::CONFLICT)
    );
    write(&db, id, json!({"locks":[]})).unwrap();
    let removed = write(&db, id, json!({"route":null})).unwrap();
    assert!(animation(&db, Some(id)).unwrap().is_none());
    write(&db, id, json!({"restore":removed["undo"]})).unwrap();
    let dest = temp.path().join("restore");
    let backup = Backup::try_parse_from([
        std::path::PathBuf::from("backup"),
        temp.path().join("backups"),
    ])
    .unwrap();
    let snapshot = backup.create.run(&path).unwrap();
    backup::restore(&snapshot, &dest).unwrap();
    let copy = Catalog::read_only(&dest.join("cinebase.sqlite")).unwrap();
    assert_eq!(inspect(&copy, id, None).unwrap()["draft"]["route"], route);
    assert!(inspect(&copy, id, Some(2)).unwrap()["draft"]["route"].is_null());
    photo(&mut db, "a.jpg", "new-export");
    let stale = inspect(&db, id, None).unwrap();
    assert_eq!(stale["stale"], true);
    assert_eq!(stale["draft"]["route"], route);
    assert_eq!(stale["draft"]["plan"], prior["plan"]);
    assert!(animation(&db, Some(id)).unwrap().is_none());
}

fn album(a: i64, b: i64) -> Value {
    json!({"edit":{"editor":{"kind":"album","caption":"Jezioro","slides":[
        {"asset":a,"focus":35,"fill":true},{"asset":b,"focus":50,"fill":false}
    ]}}})
}

#[test]
fn legacy_project_reopens_with_order_and_immutable_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Catalog::open(&path).unwrap();
    let id = setup(&mut db, "album");
    db.record_output(id, "album-original").unwrap();
    let before = inspect(&db, id, None).unwrap();
    assert_eq!(before["draft"]["editor"], Value::Null);
    assert_eq!(before["history"], json!([]));
    let first = write(&db, id, album(4, 3)).unwrap();
    assert_eq!(first["revisions"], json!({"3":"one","4":"two"}));
    drop(db);
    let db = Catalog::open(&path).unwrap();
    let reopened = inspect(&db, id, None).unwrap();
    assert_eq!(before["namespace"], reopened["namespace"]);
    assert_eq!(before["namespace"].as_str().unwrap().len(), 32);
    let other = Catalog::open(&dir.path().join("other")).unwrap();
    assert_ne!(before["namespace"], other.studio_namespace().unwrap());
    assert_eq!(reopened["draft"], first);
    assert_eq!(first["editor"]["slides"][0]["asset"], 4);
    assert_eq!(first["editor"]["slides"][0]["focus"], 35);
    assert_eq!(
        apply(&db, id, patch_for(&before, album(3, 4)), None),
        Err(StatusCode::CONFLICT)
    );
    let next = write(&db, id, album(3, 4)).unwrap();
    assert_ne!(first["editor"], next["editor"]);
    let undo = write(&db, id, json!({"restore":2})).unwrap();
    assert_eq!(undo["editor"], first["editor"]);
    assert_eq!(undo["version"], 4);
    assert_eq!(inspect(&db, id, Some(3)).unwrap()["draft"], next);
    assert_eq!(inspect(&db, id, Some(2)).unwrap()["draft"], first);
    assert_eq!(db.projects(1).unwrap()[0].outputs, ["album-original"]);
}

#[test]
fn changed_jpeg_invalidates_open_edits_and_restore_without_losing_versions() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "album");
    let first = write(&db, id, album(3, 4)).unwrap();
    let before = inspect(&db, id, None).unwrap();
    let scope = db.timeline_scope(id).unwrap();
    assert_eq!(photo(&mut db, "a.jpg", "new"), 3);
    assert!(db.append_timeline(&scope, "{}").is_err());
    assert_eq!(
        apply(&db, id, patch_for(&before, album(4, 3)), None),
        Err(StatusCode::CONFLICT)
    );
    assert_eq!(inspect(&db, id, None).unwrap()["stale"], true);
    assert_eq!(write(&db, id, json!("reset")).unwrap()["undo"], Value::Null);
    assert_eq!(
        write(&db, id, json!({"restore":2})),
        Err(StatusCode::CONFLICT)
    );
    assert_eq!(inspect(&db, id, Some(2)).unwrap()["draft"], first);
}

#[test]
fn opening_selection_tracks_shot_locks_history_and_output_ranges() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let plan = json!({"version":1,"name":"Clip","shots":[
        {"asset":1,"start_ms":0,"frames":60,"speed":[{"source":60,"output":30}]}]});
    let base = write(&db, id, json!({"plan":plan})).unwrap();
    let mut change = json!({"remotion":{"fingerprint":"test","design":{
        "composition":"LocationIntro","location":"Łódź","serif":true,"color":"white","start":1,"end":31
    }}});
    assert_eq!(
        write(&db, id, change.clone()),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    change["remotion"]["design"]["end"] = json!(30);
    let chosen = write(&db, id, change.clone()).unwrap();
    assert_eq!(chosen["undo"], base["version"]);
    write(&db, id, json!({"locks":["shots"]})).unwrap();
    assert_eq!(
        write(&db, id, json!({"remotion":null})),
        Err(StatusCode::CONFLICT)
    );
    write(&db, id, json!({"locks":[]})).unwrap();
    let undo = write(&db, id, json!({"restore":base["version"]})).unwrap();
    assert!(undo.get("remotion").is_none());
    let redo = write(&db, id, json!({"restore":chosen["version"]})).unwrap();
    assert_eq!(redo["remotion"], change["remotion"]);
    assert_eq!(redo["plan"], base["plan"]);
}

#[test]
fn agent_plan_validates_ranges_scope_and_locks() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let plan = json!({"version":1,"name":"Clip","shots":[
        {"asset":1,"start_ms":500,"frames":60,"focus_x":0.25,"title":"Woda","subtitle":"Dzień 1"},
        {"asset":3,"start_ms":0,"frames":30,"zoom_to":1.5}],
        "audio":[{"asset":1,"start_ms":500,"frames":60,"at_frame":0,"gain_db":-6.0}]});
    for (path, value) in [
        ("/shots/0/asset", 2),
        ("/audio/0/asset", 2),
        ("/shots/0/start_ms", 7999),
        ("/audio/0/frames", 100),
    ] {
        let mut bad = plan.clone();
        *bad.pointer_mut(path).unwrap() = json!(value);
        assert_eq!(
            write(&db, id, json!({"plan":bad})),
            Err(StatusCode::UNPROCESSABLE_ENTITY)
        );
    }
    let first = write(&db, id, json!({"plan":plan})).unwrap();
    assert_eq!(first["version"], 2);
    assert_eq!(first["plan"]["shots"][1]["zoom_to"], 1.5);
    assert_eq!(first["plan"]["audio"][0]["gain_db"], -6.0);
    write(&db, id, json!({"locks":["shots"]})).unwrap();
    let mut updated = plan.clone();
    updated["audio"][0]["gain_db"] = json!(-3);
    write(&db, id, json!({"plan":updated})).unwrap();
    updated["shots"][0]["title"] = json!("Las");
    assert_eq!(
        write(&db, id, json!({"plan":updated})),
        Err(StatusCode::CONFLICT)
    );
    assert_eq!(write(&db, id, json!("reset")), Err(StatusCode::CONFLICT));
    write(&db, id, json!({"locks":[]})).unwrap();
    write(&db, id, json!({"plan":updated})).unwrap();
    write(&db, id, json!({"locks":["audio"]})).unwrap();
    updated["sound"] = json!({"target_lufs":-16});
    assert_eq!(
        write(&db, id, json!({"plan":updated})),
        Err(StatusCode::CONFLICT)
    );
    write(&db, id, json!({"locks":[]})).unwrap();
    let finished = write(&db, id, json!({"plan":updated})).unwrap();
    assert_eq!(finished["plan"]["sound"]["target_lufs"], -16);
}

#[test]
fn locked_speech_detects_a_changed_model_or_proxy() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path();
    std::fs::write(root.join("1.mp4"), b"proxy").unwrap();
    let plan = json!({"version":1,"name":"Voice","shots":[
        {"asset":1,"start_ms":0,"frames":60}],
        "audio":[{"asset":1,"start_ms":0,"frames":60,"at_frame":0,"speech":true}],
        "sound":{"cleanup":"auto"}});
    write(&db, id, json!({"plan":plan})).unwrap();
    let current = inspect(&db, id, None).unwrap();
    let patch = patch_for(&current, json!({"locks":["audio"]}));
    let doc = apply(&db, id, patch, Some(root)).unwrap();
    let locked: Plan = serde_json::from_value(doc["plan"].clone()).unwrap();
    let inputs = || crate::revision::Inputs::preview(&db, root, &locked);
    assert!(inputs().is_ok());
    std::fs::create_dir(root.join("models")).unwrap();
    std::fs::write(root.join("models/dpdfnet2_48khz_hr.onnx"), b"invalid").unwrap();
    assert!(inputs().is_err());
    let unlocked = write(&db, id, json!({"locks":[]})).unwrap();
    let plan: Plan = serde_json::from_value(unlocked["plan"].clone()).unwrap();
    assert!(crate::revision::Inputs::preview(&db, root, &plan).is_ok());
    let restored = write(&db, id, json!({"restore":doc["version"]})).unwrap();
    assert_eq!(restored["locks"], json!([]));
    let plan: Plan = serde_json::from_value(restored["plan"].clone()).unwrap();
    assert!(plan.sound.cleanup_lock.is_none());
    std::fs::write(root.join("1.mp4"), b"replacement").unwrap();
    assert!(crate::revision::Inputs::preview(&db, root, &plan).is_ok());
}

#[test]
fn speed_curves_follow_source_bounds_locks_and_history() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let mut plan = json!({"version":1,"name":"Motion","shots":[
        {"asset":1,"start_ms":6000,"frames":60},
        {"asset":4,"start_ms":0,"frames":1,"fit":true},
        {"asset":3,"start_ms":0,"frames":1,"fit":true}],
        "audio":[{"asset":1,"start_ms":6500,"frames":45,"at_frame":15,"speech":true}],
        "sound":{"target_lufs":-18,"layers":[{"file":"effect.wav","gain_db":0,"at_frame":60,"frames":2}]}});
    let original = write(&db, id, json!({"plan":plan})).unwrap();
    for invalid in [
        json!([{"source":60,"output":0}]),
        json!([{"source":60,"output":1}]),
        json!([{"source":59,"output":90}]),
        json!([{"source":60,"output":481}]),
        json!([{"source":4294967295u32,"output":4294967295u32}]),
    ] {
        plan["shots"][0]["speed"] = invalid;
        assert_eq!(
            write(&db, id, json!({"plan":plan})),
            Err(StatusCode::UNPROCESSABLE_ENTITY)
        );
    }
    plan["shots"][0]["speed"] = json!([{"source":30,"output":15},{"source":30,"output":60}]);
    for lock in ["audio", "shots"] {
        write(&db, id, json!({"locks":[lock]})).unwrap();
        assert_eq!(
            write(&db, id, json!({"plan":plan})),
            Err(StatusCode::CONFLICT)
        );
    }
    write(&db, id, json!({"locks":[]})).unwrap();
    let saved = write(&db, id, json!({"plan":plan})).unwrap();
    let data = Preview {
        version: saved["version"].as_i64().unwrap(),
        source: saved["source"].as_str().unwrap().into(),
    };
    let (selected, _, _) = selected_plan(&db, id, &data).unwrap();
    assert_eq!(selected.validate(&db).unwrap(), 77);
    let time = crate::timing::Timing::new(&selected);
    assert_eq!(
        (
            time.frame(15),
            time.frame(30),
            time.frame(60),
            time.frame(61)
        ),
        (8, 15, 75, 76)
    );
    assert_eq!(time.timestamp(30.5), 16);
    assert_eq!(saved["plan"]["audio"], original["plan"]["audio"]);
    assert_eq!(saved["plan"]["sound"], original["plan"]["sound"]);
    let restored = write(&db, id, json!({"restore":saved["undo"]})).unwrap();
    assert_eq!(restored["plan"], original["plan"]);
    assert_eq!(
        selected_plan(&db, id, &data).err().unwrap(),
        StatusCode::CONFLICT
    );
    plan["shots"][1]["speed"] = json!([{"source":1,"output":2}]);
    assert_eq!(
        write(&db, id, json!({"plan":plan})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    plan["shots"][1].as_object_mut().unwrap().remove("speed");
    plan["shots"][0]["start_ms"] = json!(6100);
    assert_eq!(
        write(&db, id, json!({"plan":plan})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
}

#[test]
fn preview_identity_tracks_director_and_sound_changes() {
    use std::fs;
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path();
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    setup(&mut db, "reel");
    fs::write(root.join("1.mp4"), b"proxy").unwrap();
    fs::create_dir(root.join("sounds")).unwrap();
    let wav = root.join("sounds/effect.wav");
    fs::write(&wav, crate::sound::voice::fixture(30)).unwrap();
    let plan: Plan = serde_json::from_value(json!({"version":1,"name":"Motion",
        "shots":[{"asset":1,"start_ms":0,"frames":60}],
        "sound":{"layers":[{"file":"effect.wav","gain_db":0,"at_frame":0,"frames":30}]}
    }))
    .unwrap();
    let request = Preview {
        version: 2,
        source: "one".into(),
    };
    let slug = || {
        PreviewInputs::read(&db, root, &plan)
            .unwrap()
            .slug(1, &request, &plan)
            .unwrap()
    };
    let initial = slug();
    fs::write(root.join("director.json"), r#"{"caption_font":"a.ttf"}"#).unwrap();
    let a = slug();
    assert_ne!(a, initial);
    fs::write(root.join("director.json"), r#"{"caption_font":"b.ttf"}"#).unwrap();
    let b = slug();
    assert_ne!(b, a);
    assert_eq!(b, slug());
    fs::write(root.join("1.mp4"), b"other").unwrap();
    assert_ne!(slug(), b);
    fs::write(root.join("1.mp4"), b"proxy").unwrap();
    fs::write(&wav, crate::sound::voice::fixture(60)).unwrap();
    assert_ne!(slug(), b);
}

#[test]
fn narration_uses_playback_bounds_and_protects_the_locked_curve() {
    use crate::sound::voice;
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "reel");
    let cache = tempfile::tempdir().unwrap();
    let take = voice::store(cache.path(), "demo", 90, &voice::fixture(30)).unwrap();
    let mut plan = json!({"version":1,"name":"Voice","shots":[
        {"asset":1,"start_ms":0,"frames":60,"speed":[{"source":60,"output":120}]}],
        "sound":{"voice":{"source":"demo","take":take.id,"at_frame":90,"start_frame":0,"frames":30,"gain_db":0}}});
    let save = |plan: &Value| {
        apply(
            &db,
            id,
            patch_for(&inspect(&db, id, None).unwrap(), json!({"plan":plan})),
            Some(cache.path()),
        )
    };
    assert_eq!(
        write(&db, id, json!({"plan":plan})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    save(&plan).unwrap();
    write(&db, id, json!({"locks":["audio"]})).unwrap();
    plan["shots"][0]["speed"][0]["output"] = json!(150);
    assert_eq!(save(&plan), Err(StatusCode::CONFLICT));
    write(&db, id, json!({"locks":[]})).unwrap();
    plan["shots"][0]["speed"][0]["output"] = json!(119);
    assert_eq!(save(&plan), Err(StatusCode::UNPROCESSABLE_ENTITY));
}

#[test]
fn chapters_and_photo_sequence_round_trip() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "vlog");
    let mut vlog = json!({"kind":"vlog","scope":{"collection":"local","photos":"local","offset":120,"project":id},
        "seconds":180,"title":"Dziennik","track":null,"omit":[4],"titles":{"20000":"Jezioro"}});
    write(&db, id, json!({"edit":{"editor":vlog}})).unwrap();
    assert_eq!(inspect(&db, id, None).unwrap()["draft"]["editor"], vlog);
    vlog["omit"] = json!([2]);
    assert_eq!(
        write(&db, id, json!({"edit":{"editor":vlog}})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "photo");
    let photo = json!({"kind":"photo","hero":4,"name":"Test","collection":"local","offset":0,"correction":1,
        "clips":[{"asset":1,"start_ms":1000,"frames":60,"speech":true,"text":"Cześć","focus":75}]});
    assert_eq!(
        write(&db, id, json!({"edit":{"editor":photo}})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
    db.set_speech(
        1,
        &[cinebase_catalog::Cue {
            start_ms: 1000,
            end_ms: 3000,
            text: "Cześć, to jest pierwszy dzień podróży.".into(),
        }],
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let lut = cache.path().join("camera.cube");
    std::fs::write(&lut, "LUT_3D_SIZE 2\n").unwrap();
    let cfg = json!({"caption_font":"fixture","luts":{"local":lut}});
    std::fs::write(cache.path().join("director.json"), cfg.to_string()).unwrap();
    let current = inspect(&db, id, None).unwrap();
    let patch = patch_for(&current, json!({"edit":{"editor":photo}}));
    let doc = apply(&db, id, patch, Some(cache.path())).unwrap();
    assert_eq!(doc["plan"]["shots"][0]["look"]["lut"]["name"], "camera");
    assert_eq!(doc["plan"]["shots"][1]["look"], "native");
    assert_eq!(doc["editor"], photo);
    assert_eq!(doc["plan"]["shots"][0]["focus_x"], 0.75);
    assert_eq!(doc["plan"]["shots"][1]["asset"], 4);
    assert_eq!(doc["plan"]["audio"][0]["start_ms"], 1000);
    db.replace_moments(1, "fixture", &[moment(80000)]).unwrap();
    let mut long = photo;
    long["clips"] = json!(vec![
        json!({"asset":1,"start_ms":0,"frames":360,"speech":false,"text":"","focus":50});
        6
    ]);
    write(&db, id, json!("reset")).unwrap();
    assert_eq!(
        write(&db, id, json!({"edit":{"editor":long}})),
        Err(StatusCode::UNPROCESSABLE_ENTITY)
    );
}

#[test]
fn undo_skips_lock_changes_and_repeated_restores_move_backwards() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "album");
    let a = write(&db, id, album(3, 4)).unwrap();
    let b = write(&db, id, album(4, 3)).unwrap();
    write(&db, id, album(3, 4)).unwrap();
    write(&db, id, json!({"locks":["editor"]})).unwrap();
    let unlocked = write(&db, id, json!({"locks":[]})).unwrap();
    assert_eq!(unlocked["undo"], b["version"]);
    let undo = write(&db, id, json!({"restore":unlocked["undo"]})).unwrap();
    assert_eq!(undo["editor"], b["editor"]);
    assert_eq!(undo["undo"], a["version"]);
    let original = write(&db, id, json!({"restore":undo["undo"]})).unwrap();
    assert_eq!(original["editor"], a["editor"]);
    assert_eq!(original["undo"], Value::Null);
}

#[test]
fn detached_sources_allow_snapshot_reads_only() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let id = setup(&mut db, "album");
    let original = write(&db, id, album(3, 4)).unwrap();
    let mut trip = db.trips().unwrap().remove(0);
    trip.collections = ["outside".into()].into();
    db.save_trip(&trip, None).unwrap();
    let snapshot = inspect(&db, id, Some(2)).unwrap();
    assert_eq!(snapshot["draft"], original);
    assert_eq!(snapshot["stale"], true);
    assert!(snapshot["source"].is_null());
    assert_eq!(inspect(&db, id, None), Err(StatusCode::CONFLICT));
}
