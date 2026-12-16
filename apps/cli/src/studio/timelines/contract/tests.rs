use super::*;
use crate::{
    Cli, Command,
    studio::timelines::tests::{photo, setup, write},
};
use clap::Parser;
use std::fs;

fn options(root: &Path, args: &[&str]) -> EditPlan {
    let Command::EditPlan(edit) = Cli::try_parse_from(
        ["cinebase", "edit-plan", root.to_str().unwrap()]
            .into_iter()
            .chain(args.iter().copied()),
    )
    .unwrap()
    .command
    else {
        panic!("expected edit-plan")
    };
    edit
}

#[test]
fn source_specific_options_are_never_ignored() {
    let parse = |args: &[&str]| {
        Cli::try_parse_from(
            ["cinebase", "edit-plan", "cache"]
                .into_iter()
                .chain(args.iter().copied()),
        )
    };
    for flag in ["--music", "--masters"] {
        assert!(parse(&["--plan", "plan.json", flag, "missing"]).is_err());
        assert!(parse(&[flag, "missing", "--project", "1", "--version", "2"]).is_err());
    }
    for flag in ["--plan", "--cut"] {
        assert!(parse(&[flag, "file", "--version", "2"]).is_err());
    }
    assert!(
        parse(&[
            "--cut",
            "bundle",
            "--music",
            "bed.wav",
            "--masters",
            "originals"
        ])
        .is_ok()
    );
}

fn legacy() -> Value {
    json!({"version":1,"name":"Flash",
        "shots":[{"asset":1,"start_ms":100,"frames":60,"focus_x":0.2,
                  "speed":[{"source":30,"output":15},{"source":30,"output":60}]},
                 {"asset":3,"start_ms":0,"frames":30,"zoom_to":1.25}],
        "audio":[{"asset":1,"start_ms":0,"at_frame":15,"frames":60,"speech":true}]})
}

#[test]
fn studio_snapshot_is_deterministic_private_and_version_bound() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    let id = setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("1.mp4"), b"proxy")?;
    let saved = write(&db, id, json!({"plan":legacy()})).unwrap();
    let route = json!({"correction_s":10,"segments":[[
        {"utc_ms":10000,"x":0,"y":0,"elevation":5},
        {"utc_ms":30000,"x":2,"y":3,"elevation":15}
    ]],"animation":{"at_frame":80,"frames":60}});
    let routed = write(&db, id, json!({"route":route})).unwrap();
    let mut cmd = options(
        root,
        &[
            "--project",
            &id.to_string(),
            "--version",
            &routed["version"].to_string(),
        ],
    );
    let result = cmd.run(&db)?;
    assert_eq!(result, cmd.run(&db)?);
    assert_eq!(result["version"], 2);
    assert_eq!(result["studio"]["version"], routed["version"]);
    assert_eq!(result["edit"], saved["plan"]);
    assert_eq!(result["inputs"]["media"]["3"]["kind"], "photo");
    assert_eq!(
        result["schedule"]["cuts"],
        json!([{"start":0,"end":75},{"start":75,"end":105}])
    );
    assert_eq!(result["schedule"]["audio"], json!([{"start":8,"end":90}]));
    assert_eq!(result["overlays"][0]["end"], 105);
    for private in [
        "utc_ms",
        "segments",
        "correction_s",
        "a.mp4",
        "a.jpg",
        "local",
        root.to_str().unwrap(),
    ] {
        assert!(!result.to_string().contains(private));
    }
    cmd.expect = Some(result["id"].as_str().unwrap().to_owned());
    fs::write(root.join("1.mp4"), b"other")?;
    assert!(cmd.run(&db).is_err());
    cmd.expect = None;
    cmd.version = saved["version"].as_i64();
    let previous = cmd.run(&db)?;
    assert_eq!(previous["overlays"], json!([]));
    photo(&mut db, "a.jpg", "replaced");
    assert!(cmd.run(&db).is_err());
    Ok(())
}

#[test]
fn legacy_cut_and_graphics_keep_reviewed_cues_and_reject_stale_inputs() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let base = root.join("edits/demo");
    let cut = root.join("edits/graphics-demo");
    fs::create_dir_all(&base)?;
    fs::create_dir_all(cut.join("captions"))?;
    fs::write(root.join("1.mp4"), b"proxy")?;
    fs::write(base.join("edit.json"), legacy().to_string())?;
    fs::write(cut.join("edit.json"), legacy().to_string())?;
    let design = json!({"source":"demo","font":"sample-0","title":"Intro","kicker":""});
    fs::write(cut.join("graphics.json"), design.to_string())?;
    let cues = json!([{"start":1,"end":12,"text":"Lake"}]);
    fs::write(cut.join("captions/cues.json"), cues.to_string())?;
    let cmd = options(root, &["--cut", cut.to_str().unwrap()]);
    let result = cmd.run(&db)?;
    assert_eq!(result["captions"], cues);
    assert_eq!(result["overlays"][0]["design"]["title"], "Intro");
    assert_eq!(result["overlays"][0]["end"], 105);
    assert!(!base.join("revision.json").exists());
    let plan = edit(&base.join("edit.json"))?;
    Revision::new(&db, &plan, Inputs::preview(&db, root, &plan)?, false, false)?.save(&base)?;
    assert_eq!(result, cmd.run(&db)?);
    fs::write(root.join("1.mp4"), b"other")?;
    assert!(cmd.run(&db).is_err());
    fs::write(root.join("1.mp4"), b"proxy")?;
    fs::write(base.join("revision.json"), r#"{"version":99}"#)?;
    assert!(cmd.run(&db).is_err());
    fs::remove_file(base.join("revision.json"))?;
    let mut bad = design;
    bad["source"] = json!("../demo");
    fs::write(cut.join("graphics.json"), bad.to_string())?;
    assert!(cmd.run(&db).is_err());
    Ok(())
}

#[test]
fn kits_use_saved_opening_and_legacy_project_clock() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    let id = setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("1.mp4"), b"proxy")?;
    fs::write(root.join("edit.json"), legacy().to_string())?;
    let saved = write(&db, id, json!({"plan":legacy()})).unwrap();
    let mut seal = json!({"version_id":3,"project":id,"version":3,"source":saved["source"],
        "edit":revision::hash(&root.join("edit.json"))?,"vertical":"v","landscape":"h","private_scene":false});
    let file = root.join("kit.json");
    fs::write(&file, seal.to_string())?;
    let cmd = options(root, &["--cut", root.to_str().unwrap()]);
    assert_eq!(cmd.run(&db)?["studio"]["version"], saved["version"]);
    seal["project"] = json!(999);
    seal["timeline_version"] = saved["version"].clone();
    fs::write(&file, seal.to_string())?;
    assert!(!revision::composited(&db, root)?);
    assert_eq!(cmd.run(&db)?["studio"]["project"], 999);
    seal["opening_digest"] = json!("lost");
    fs::write(&file, seal.to_string())?;
    assert!(cmd.run(&db).is_err());
    assert!(revision::composited(&db, root).is_err());
    Ok(())
}

#[test]
fn measured_gains_survive_a_changed_reference() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("1.mp4"), b"proxy")?;
    let file = root.join("plan.json");
    let cmd = options(root, &["--plan", file.to_str().unwrap()]);
    let mut value = legacy();
    value["shots"][0]["finish"] = json!({"settings":{"profile":"unknown","gamut":"unknown","look":"native","target":{"jpeg":{"id":4,"revision":"two"}},"stabilize":false,"portrait":false},"curve":[],"gains":[1,1,1]});
    fs::write(&file, value.to_string())?;
    let prior = cmd.run(&db)?;
    photo(&mut db, "b.jpg", "changed");
    assert_eq!(prior, cmd.run(&db)?);
    value["shots"][0]["finish"]["gains"] = Value::Null;
    fs::write(&file, value.to_string())?;
    assert!(cmd.run(&db).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn linked_media_fails_before_probe() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let plan: Plan = serde_json::from_value(legacy())?;
    let linked = root.join("1.mp4");
    fs::write(root.join("file"), b"fixture")?;
    std::os::unix::fs::symlink(root.join("file"), &linked)?;
    let mut render = crate::render::Render {
        plan: PathBuf::new(),
        cache: root.to_owned(),
        output: PathBuf::new(),
        masters: None,
        font: None,
        face: 0,
        music: None,
        luts: None,
        finish: false,
        hd: false,
    };
    for masters in [None, Some(root.to_owned())] {
        render.masters = masters;
        assert!(
            render
                .validate_sources(&db, &plan)
                .unwrap_err()
                .to_string()
                .contains("expected regular video input")
        );
    }
    render.music = Some(linked);
    assert!(
        render
            .validate_sources(&db, &plan)
            .unwrap_err()
            .to_string()
            .contains("expected regular music file")
    );
    assert!(revision::bed(root, root, root, &plan, 105, render.music.as_deref()).is_err());
    Ok(())
}

#[test]
fn reject_unsupported_effects_versions_ranges_and_links() -> Result<()> {
    let mut db = Catalog::open(":memory:".as_ref())?;
    setup(&mut db, "reel");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("1.mp4"), b"proxy")?;
    let file = root.join("plan.json");
    let cmd = options(root, &["--plan", file.to_str().unwrap()]);
    fs::write(&file, legacy().to_string())?;
    assert_eq!(cmd.run(&db)?["schedule"]["frames"], 105);
    for (field, value) in [
        ("/version", json!(3)),
        ("/shots/0/frames", json!(0)),
        ("/audio/0/at_frame", json!(u32::MAX)),
    ] {
        let mut bad = legacy();
        *bad.pointer_mut(field).unwrap() = value;
        fs::write(&file, bad.to_string())?;
        assert!(cmd.run(&db).is_err());
    }
    for effect in [
        json!({"transition":"unknown"}),
        json!({"path":"../source.mp4"}),
        json!({"look":{"lut":{"name":"../escape","sha256":"0".repeat(64)}}}),
    ] {
        let mut bad = legacy();
        bad["shots"][0]
            .as_object_mut()
            .unwrap()
            .extend(effect.as_object().unwrap().clone());
        fs::write(&file, bad.to_string())?;
        assert!(cmd.run(&db).is_err());
    }
    #[cfg(unix)]
    {
        fs::write(&file, legacy().to_string())?;
        fs::remove_file(root.join("1.mp4"))?;
        std::os::unix::fs::symlink(&file, root.join("1.mp4"))?;
        assert!(cmd.run(&db).is_err());
    }
    Ok(())
}
