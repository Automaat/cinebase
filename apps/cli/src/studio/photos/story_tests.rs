use super::*;
use cinebase_catalog::{Export, Metadata, Moment, events::EventEdit, inventory};
use std::sync::Arc;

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

fn export(db: &mut Catalog, path: &str, jpeg: &[u8], time: Option<&str>) -> i64 {
    db.publish_export(
        "trip",
        Export {
            path,
            size: jpeg.len() as u64,
            digest: &format!("{:x}", Sha256::digest(jpeg)),
            metadata: Metadata {
                captured: time.map(String::from),
                camera: Some("Camera".into()),
                ..Default::default()
            },
            image: &[0],
            moment: moment(1),
            model: "test",
        },
    )
    .unwrap()
}

#[test]
fn clock_beats_visual_midpoint_and_equal_candidates_need_review() {
    let (dir, app) = crate::studio::tests::test_studio();
    let mut db = app.db.lock().unwrap();
    let mut files = inventory(concat!("10\0b.mp4\0", "10\0c.mp4\0").as_bytes()).unwrap();
    for file in &mut files {
        file.metadata = Some(Metadata {
            captured: Some("2025-01-01T10:00:00.250Z".into()),
            camera: Some("Film".into()),
            ..Default::default()
        });
    }
    db.import("trip", &files).unwrap();
    for id in [2, 3] {
        db.replace_moments(id, "test", &[moment(10_000)]).unwrap();
        fs::write(dir.path().join(format!("{id}.mp4")), []).unwrap();
    }
    let time = Some("2025-01-01 11:00:04");
    let photo = export(&mut db, "lake.jpg", b"one", time);
    let alternative = export(&mut db, "mono.jpg", b"two", time);
    let missing = export(&mut db, "sky.jpg", b"three", None);
    for (id, seconds) in [(photo, 4), (2, 1)] {
        let rev = db.trip_events(1).unwrap().revision;
        db.edit_event(1, &rev, id, EventEdit::Clock { seconds })
            .unwrap();
    }
    let items = db.studio_items().unwrap();
    let search = |id| {
        recommend(
            &db,
            &app,
            items.iter().find(|i| i.id == id).unwrap(),
            &items,
            &Search {
                project: None,
                trip: Some(1),
                collection: "trip".into(),
                offset: 60,
                correction: 0,
            },
        )
        .unwrap()
    };
    let result = search(photo);
    assert_eq!(result["alternatives"], json!([alternative]));
    assert_eq!(result["ambiguous"], true);
    assert_eq!(result["clips"][0]["match_ms"], 6750);
    assert_eq!(result["clips"][0]["start_ms"], 3784);
    assert_eq!(result["clips"][0]["exact"], true);
    assert_eq!(result["exif"], Value::Null);
    assert!(!result.to_string().contains("gps"));
    let fallback = search(missing);
    assert_eq!(fallback["has_time"], false);
    assert_eq!(fallback["clips"][0]["visual"], true);
    let short = fallback["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["asset"] == 1)
        .unwrap();
    assert_eq!(short["match_ms"], 500);
    assert_eq!(short["frames"], 30);
    assert_eq!(short["start_ms"], 0);
    assert_eq!(fallback["alternatives"], json!([]));
    db.replace_moments(2, "other-model", &[moment(10_000)])
        .unwrap();
    let items = db.studio_items().unwrap();
    let before = matching::suggest(
        &db,
        &app,
        items.iter().find(|p| p.id == photo).unwrap(),
        &items,
        &Search {
            project: None,
            trip: Some(1),
            collection: "trip".into(),
            offset: 60,
            correction: -1,
        },
    )
    .unwrap();
    let window = before["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["asset"] == 2)
        .unwrap();
    assert_eq!(window["match_ms"], 0);
    assert_eq!(window["start_ms"], 0);
    assert_eq!(window["frames"], 90);
}

fn synthetic_jpeg() -> Vec<u8> {
    let mut jpeg = vec![];
    jpeg_encoder::Encoder::new(&mut jpeg, 94)
        .encode(&[240; 48 * 32 * 3], 48, 32, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    // Little-endian TIFF with an Exif IFD containing only ISO 400.
    let exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0\x01\0\x27\x88\x03\0\x01\0\0\0\x90\x01\0\0\0\0\0\0";
    let header = [
        vec![255, 225],
        ((exif.len() + 2) as u16).to_be_bytes().to_vec(),
        exif.to_vec(),
    ]
    .concat();
    jpeg.splice(2..2, header);
    jpeg
}

async fn private_route(app: &App, hero: i64) -> i64 {
    use crate::studio::{direction, events, routes, timelines};
    use cinebase_catalog::events::labels::LabelKind;
    let scope = {
        let mut db = app.db.lock().unwrap();
        let before = db.trip_events(1).unwrap();
        assert!(
            before
                .events
                .iter()
                .flat_map(|e| &e.sources)
                .any(|s| s.gps.is_some())
        );
        db.edit_event(
            1,
            &before.revision,
            1,
            EventEdit::Label {
                kind: LabelKind::Species,
                value: Some("bielik".into()),
            },
        )
        .unwrap();
        let project = serde_json::from_value(json!({
            "trip":1,"kind":"photo","title":"Lake","goal":"","source":"Manual","assets":[1,hero]
        }))
        .unwrap();
        let id = db.save_project(&project).unwrap();
        db.timeline_scope(id).unwrap()
    };
    let points = [
        "12.345678",
        "12.350",
        "12.356",
        "12.345678",
        "12.363",
        "12.370",
        "12.390",
    ]
    .iter()
    .enumerate()
    .map(|(i, lat)| {
        format!(r#"<trkpt lat="{lat}" lon="56.789123"><time>2026-01-01T10:0{i}:00Z</time></trkpt>"#)
    })
    .collect::<String>();
    let import = serde_json::from_value(json!({
        "xml":format!("<gpx><trk><trkseg>{points}</trkseg></trk></gpx>"),
        "trim_start_s":60,"trim_end_s":60,"correction_s":0
    }))
    .unwrap();
    let mut route = json!(routes::preview(Json(import)).await.unwrap().0);
    assert_eq!(route["segments"].as_array().unwrap().len(), 2);
    route["animation"] = json!({"at_frame":0,"frames":60});
    let patch = serde_json::from_value(json!({
        "source":direction::digest(&scope.sources).unwrap(),"version":scope.version,
        "change":{"route":route}
    }))
    .unwrap();
    let draft = timelines::patch(State(app.clone()), Path(scope.project), Json(patch))
        .await
        .unwrap()
        .0;
    let index = json!(events::list(State(app.clone()), Path(1)).await.unwrap().0);
    assert_eq!(index["map"], json!([]));
    for data in [draft, index] {
        let text = data.to_string();
        assert!(!text.contains("12.345678") && !text.contains("56.789123"));
    }
    scope.project
}

#[test]
fn finish_uses_verified_export_and_keeps_source_out_of_bundle() {
    use crate::studio::tests::route_remix::{check_mix, tone};
    let (dir, mut app) = crate::studio::tests::test_studio();
    let opts = &mut Arc::get_mut(&mut app).unwrap().options;
    opts.collection = "trip".into();
    opts.exports = Some(dir.path().into());
    let jpeg = synthetic_jpeg();
    assert_eq!(
        cinebase_catalog::exposure_label(&jpeg).as_deref(),
        Some("ISO 400")
    );
    let mut db = app.db.lock().unwrap();
    let id = export(&mut db, "hero.jpg", &jpeg, None);
    let items = db.studio_items().unwrap();
    let photo = items.iter().find(|p| p.id == id).unwrap();
    let path = dir.path().join("hero.jpg");
    fs::write(&path, b"stale").unwrap();
    assert!(original(&app, photo).is_none());
    fs::write(&path, &jpeg).unwrap();
    assert_eq!(original(&app, photo), Some(jpeg.clone()));
    let font = std::env::var_os("CINEBASE_TEST_FONT")
        .map(PathBuf::from)
        .or_else(|| {
            [
                "/System/Library/Fonts/Supplemental/Arial.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        });
    if let Some(path) = &font {
        fs::write(
            dir.path().join("director.json"),
            json!({"caption_font":path}).to_string(),
        )
        .unwrap();
    }
    let story = Story {
        photo: Photo {
            id,
            revision: photo.revision.clone(),
        },
        name: "Lake".into(),
        collection: "trip".into(),
        clips: vec![Clip {
            asset: 1,
            start_ms: 0,
            frames: 30,
            speech: false,
            focus: 50,
        }],
        reveal: Some(Reveal {
            full: true,
            shutter: true,
            viewfinder: true,
            exif: font.is_some(),
        }),
    };
    let plan = story_plan(&db, &items, &story, Look::Native).unwrap();
    assert_eq!(plan.shots[1].jpeg_digest, photo.revision);
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        return;
    }
    let mut video = crate::render::ffmpeg();
    video
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=320x240:r=30:d=1",
            "-c:v",
            "libx264",
        ])
        .arg(dir.path().join("1.mp4"));
    crate::render::run(&mut video).unwrap();
    let video_source =
        crate::visuals::signature(dir.path(), items.iter().find(|i| i.id == 1).unwrap()).unwrap();
    fs::write(
        dir.path().join("finishing.json"),
        json!({"1":{
            "source":video_source,
            "settings":crate::finishing::Settings{
                profile:"rec709".into(),gamut:"rec709".into(),..Default::default()
            }
        }})
        .to_string(),
    )
    .unwrap();
    drop(db);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let project = runtime.block_on(private_route(&app, id));
    let db = Catalog::read_view(&app.path).unwrap();
    let result = render(&app, &db, &story, &items, Some(project)).unwrap();
    drop(db);
    let output = dir
        .path()
        .join("edits")
        .join(result.0["slug"].as_str().unwrap());
    for name in ["vertical", "landscape"] {
        crate::render::check_frames(&output.join(format!("{name}.mp4")), 150).unwrap();
    }
    let finished: Plan =
        serde_json::from_slice(&fs::read(output.join("edit.json")).unwrap()).unwrap();
    assert_eq!(
        finished.shots[0].finish.as_ref().unwrap().settings.profile,
        "rec709"
    );
    assert_eq!(finished.shots[1].jpeg_digest, photo.revision);
    if font.is_some() {
        fs::create_dir(dir.path().join("music")).unwrap();
        fs::write(dir.path().join("music/bed.wav"), tone(400., 180)).unwrap();
        runtime.block_on(async {
            let slug = result.0["slug"].as_str().unwrap();
            let voice =
                crate::sound::voice::store(dir.path(), slug, 0, &tone(1000.,30))
                    .unwrap();
            let request = json!({"source":slug,"track":"bed.wav", "sound":{"target_lufs":-18,"voice":{
                "source":slug,"take":voice.id,"start_frame":0,"at_frame":0,"frames":30,"gain_db":0
            }}});
            let Json(job) = crate::studio::music::score(
                State(app.clone()),
                Json(serde_json::from_value(request).unwrap()),
            )
            .await
            .unwrap();
            let remix = dir.path().join("edits").join(job["id"].as_str().unwrap());
            tokio::time::timeout(std::time::Duration::from_secs(60), async {
                while app.jobs.lock().unwrap().directing.is_some() {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            assert!(app.jobs.lock().unwrap().last_failure.is_none());
            for name in ["vertical.mp4","landscape.mp4"] {
                crate::render::check_frames(&remix.join(name), 150).unwrap();
                check_mix(&remix.join(name),true).unwrap();
            }
            assert_eq!(fs::read(output.join("route.json")).unwrap(), fs::read(remix.join("route.json")).unwrap());
            assert!(!remix.join(format!("{id}.jpg")).exists());
        });
    }
    assert_eq!(fs::read(path).unwrap(), jpeg);
    assert!(!output.join(format!("{id}.jpg")).exists());
    assert!(
        !fs::read_to_string(output.join("edit.json"))
            .unwrap()
            .contains("hero.jpg")
    );
}
