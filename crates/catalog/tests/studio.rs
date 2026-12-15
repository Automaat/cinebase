use cinebase_catalog::{Catalog, Export, Metadata, Moment, Pick, Query, Ranking, inventory};

fn export(digest: &str, size: u64) -> Export<'_> {
    Export {
        path: "frame.JPG",
        size,
        digest,
        metadata: Metadata {
            camera: Some("Camera".into()),
            gps: Some([10., 20.]),
            ..Default::default()
        },
        image: digest.as_bytes(),
        moment: Moment {
            start_ms: 0,
            end_ms: 1,
            transcript: String::new(),
            labels: "słońce".into(),
            preview: vec![0],
            embedding: vec![1., 0.],
        },
        model: "test",
    }
}

#[test]
fn reexport_preserves_edits_and_refreshes_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Catalog::open(&path).unwrap();
    let id = db.publish_export("lr", export("first", 10)).unwrap();
    let original = db.studio_items().unwrap()[0].moment;
    db.tag(id, "port").unwrap();
    let p = Pick {
        board: "recap".into(),
        asset: id,
        start_ms: 0,
        end_ms: 1,
    };
    db.pick(&p, true).unwrap();
    for (digest, size) in [("second", 10), ("third", 30)] {
        assert_eq!(id, db.publish_export("lr", export(digest, size)).unwrap());
        assert_eq!(db.studio_image(id).unwrap().unwrap(), digest.as_bytes());
        assert!(
            db.export_current("lr", "frame.JPG", digest, "test")
                .unwrap()
        );
        let items = db.studio_items().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].moment, original);
        assert_eq!(items[0].tags, "port");
        assert!(!serde_json::to_string(&items).unwrap().contains("gps"));
    }
    let mut bad = export("bad", 50);
    bad.moment.embedding.clear();
    assert!(db.publish_export("lr", bad).is_err());
    assert_eq!(db.get(id).unwrap().bytes, 30);
    drop(db);
    let db = Catalog::open(&path).unwrap();
    db.pick(&p, true).unwrap();
    assert_eq!(db.picks().unwrap().len(), 1);
    db.pick(&p, false).unwrap();
    assert!(db.picks().unwrap().is_empty());
    assert!(db.pick(&Pick { end_ms: 2, ..p }, true).is_err());
}

#[test]
fn raw_inventory_is_not_a_studio_photo() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    db.import("camera", &inventory("100\0frame.ARW\0".as_bytes()).unwrap())
        .unwrap();
    db.replace_moments(1, "test", &[export("old", 100).moment])
        .unwrap();
    assert!(db.studio_items().unwrap().is_empty());
    assert!(db.thumbnail(1).is_err());
    assert!(db.studio_image(1).unwrap().is_none());
    db.publish_export("lr", export("new", 10)).unwrap();
    let q = Query {
        text: "słońce",
        collection: None,
        embedding: None,
        ranking: Ranking::Exact,
        limit: 10,
        offset: 0,
    };
    assert_eq!(db.moments(&q).unwrap().len(), 1);
    assert_eq!(
        db.studio_search(&q, Some("export")).unwrap()[0].signals,
        ["labels", "lightroom"]
    );
    assert!(db.studio_search(&q, Some("video")).unwrap().is_empty());
}

#[test]
fn ideas_require_local_video_and_exported_stills() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("studio.sqlite");
    let mut db = Catalog::open(&path).unwrap();
    db.import("trip", &inventory("100\0clip.mp4\0".as_bytes()).unwrap())
        .unwrap();
    db.replace_moments(1, "test", &[export("clip", 100).moment])
        .unwrap();
    let mut brief = cinebase_catalog::Inspiration {
        title: "Rejs".into(),
        topic: "rejs, morze".into(),
        visual: "sea".into(),
        collection: "trip".into(),
        photo_required: true,
        photo: Some(1),
        source: String::new(),
    };
    assert!(db.add_idea(&brief).is_err());
    let photo = db.publish_export("lr", export("jpeg", 10)).unwrap();
    brief.photo = Some(photo);
    brief.source = "file:///private".into();
    assert!(db.add_idea(&brief).is_err());
    brief.source = "https://example.org/inspiration".into();
    let id = db.add_idea(&brief).unwrap();
    db.idea_feedback(id, "B").unwrap();
    assert!(db.idea_feedback(id + 1, "C").is_err());
    drop(db);
    let list = Catalog::read_only(&path).unwrap().ideas().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].brief.photo, Some(photo));
    assert_eq!(list[0].feedback, "B");
}

#[test]
fn trips_keep_exclusive_sources_and_reject_stale_edits_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Catalog::open(&path).unwrap();
    let photo = db.publish_export("camera", export("first", 10)).unwrap();
    let mut trip = cinebase_catalog::Trip {
        id: 0,
        version: 0,
        name: "North".into(),
        offset: 120,
        cover: Some(photo),
        collections: ["camera".into(), "watch".into()].into(),
    };
    assert!(db.save_trip(&trip, None).is_err());
    let id = db.save_trip(&trip, Some("watch")).unwrap();
    trip.name = "South".into();
    assert!(db.save_trip(&trip, Some("watch")).is_err());
    drop(db);
    let mut db = Catalog::open(&path).unwrap();
    let saved = db.trips().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "North");
    assert_eq!(saved[0].id, id);
    let later = db.publish_export("watch", export("next", 11)).unwrap();
    assert!(
        db.studio_items()
            .unwrap()
            .iter()
            .all(|i| saved[0].includes(i))
    );
    trip.id = id;
    trip.version = saved[0].version;
    trip.collections.remove("camera");
    assert!(db.save_trip(&trip, None).is_err());
    assert_eq!(db.trips().unwrap()[0].collections, saved[0].collections);
    trip.cover = Some(later);
    db.save_trip(&trip, None).unwrap();
    assert!(db.save_trip(&saved[0], None).is_err());
    assert_eq!(db.trips().unwrap()[0].name, "South");
    trip.id = 0;
    trip.version = 0;
    trip.collections.clear();
    trip.cover = None;
    trip.name = "Next".into();
    trip.id = db.save_trip(&trip, None).unwrap();
    trip.version = 1;
    trip.collections.insert("camera".into());
    db.save_trip(&trip, None).unwrap();
    assert_eq!(db.studio_items().unwrap().len(), 2);
    assert_eq!(db.get(photo).unwrap().bytes, 10);
}

#[test]
fn trip_days_use_local_time_and_scope_results_before_pagination() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let mut utc = export("first", 10);
    utc.metadata.captured = Some("2026-06-01T22:30:00Z".into());
    let mut wall = export("second", 11);
    wall.metadata.captured = Some("2026-06-02 00:30:00".into());
    db.publish_export("one", utc).unwrap();
    db.publish_export("two", wall).unwrap();
    let unknown = db.publish_export("three", export("third", 12)).unwrap();
    let trip = cinebase_catalog::Trip {
        id: 0,
        version: 0,
        name: "Coast".into(),
        offset: 120,
        cover: None,
        collections: ["one".into(), "two".into(), "three".into()].into(),
    };
    for item in db.studio_items().unwrap() {
        assert_eq!(trip.day(&item), (item.id != unknown).then_some(20606));
    }
    let q = Query {
        text: "słońce",
        collection: None,
        embedding: None,
        ranking: Ranking::Exact,
        limit: 1,
        offset: 0,
    };
    let first = db.studio_search(&q, None).unwrap()[0].asset_id;
    let other = db
        .studio_items()
        .unwrap()
        .into_iter()
        .find(|i| i.id != first)
        .unwrap()
        .id;
    let hits = db.studio_search_within(&q, None, &[other].into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].asset_id, other);
    assert!(
        db.studio_search_within(&q, None, &Default::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn projects_keep_an_explicit_selection_and_version_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Catalog::open(&path).unwrap();
    let a = db.publish_export("lr", export("first", 10)).unwrap();
    let b = db.publish_export("camera", export("second", 20)).unwrap();
    let other = db.publish_export("elsewhere", export("third", 30)).unwrap();
    let mut trip = cinebase_catalog::Trip {
        id: 0,
        version: 0,
        name: "North".into(),
        offset: 120,
        cover: None,
        collections: ["camera".into(), "lr".into()].into(),
    };
    trip.id = db.save_trip(&trip, None).unwrap();
    trip.version = 1;
    let mut draft = cinebase_catalog::Project {
        id: 0,
        version: 0,
        trip: trip.id,
        kind: "album".into(),
        title: "Lakes".into(),
        goal: "Two views".into(),
        source: "Manual".into(),
        assets: [a, other].into(),
        modified: 0,
        outputs: vec![],
    };
    assert!(db.save_project(&draft).is_err());
    draft.assets.remove(&other);
    assert!(db.save_project(&draft).is_err());
    draft.assets.insert(b);
    let id = db.save_project(&draft).unwrap();
    db.check_project_kind(Some(id), "album").unwrap();
    assert!(db.check_project_kind(Some(id), "photo").is_err());
    db.record_output(id, "album-1").unwrap();
    db.record_output(id, "album-1").unwrap();
    db.record_output(id, "album-2").unwrap();
    drop(db);
    let mut db = Catalog::open(&path).unwrap();
    let mut saved = db.projects(trip.id).unwrap().pop().unwrap();
    assert_eq!(saved.outputs, ["album-1", "album-2"]);
    assert_eq!(saved.assets, draft.assets);
    saved.title = "Lake trip".into();
    assert_eq!(id, db.save_project(&saved).unwrap());
    assert!(db.save_project(&saved).is_err());
    trip.collections.insert("elsewhere".into());
    db.save_trip(&trip, None).unwrap();
    assert_eq!(db.project_items(Some(id)).unwrap().len(), 2);
    assert_eq!(db.project_items(None).unwrap().len(), 3);
    trip.version += 1;
    trip.collections.remove("lr");
    db.save_trip(&trip, None).unwrap();
    assert!(db.project_items(Some(id)).is_err());
    assert_eq!(db.projects(trip.id).unwrap()[0].title, "Lake trip");
}

#[test]
fn lightroom_trip_binding_and_revisions() {
    use cinebase_catalog::{LightroomLink, Trip};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("studio.sqlite");
    let mut db = Catalog::open(&path).unwrap();
    let id = db
        .save_trip(
            &Trip {
                id: 0,
                version: 0,
                name: "North".into(),
                offset: 0,
                cover: None,
                collections: Default::default(),
            },
            None,
        )
        .unwrap();
    let mut link = LightroomLink {
        trip: id,
        version: 0,
        album: "North / Day".into(),
        catalog: "a".repeat(64),
        minutes: 1,
        stars: 3,
        quality: 95,
        attempt: None,
        success: None,
        report: None,
    };
    assert!(db.save_lightroom_link(&link).is_err());
    link.minutes = 5;
    db.save_lightroom_link(&link).unwrap();
    assert!(db.save_lightroom_link(&link).is_err());
    let mut trip = db.trips().unwrap().pop().unwrap();
    assert!(trip.collections.contains(&link.source()));
    db.save_trip(&trip, None).unwrap();
    trip.version += 1;
    trip.collections.clear();
    assert!(db.save_trip(&trip, None).is_err());
    db.mark_lightroom_photo(id, "a", "1").unwrap();
    assert!(!db.lightroom_current(id + 1, "a", "1").unwrap());
    link.version = 1;
    db.finish_lightroom(&link, true, "ok").unwrap();
    db.finish_lightroom(&link, false, "failed").unwrap();
    drop(db);
    let mut db = Catalog::open(&path).unwrap();
    assert!(db.lightroom_current(id, "a", "1").unwrap());
    db.mark_lightroom_photo(id, "a", "2").unwrap();
    assert!(!db.lightroom_current(id, "a", "1").unwrap());
    let saved = db.lightroom_links().unwrap().pop().unwrap();
    assert!(saved.success.is_some());
    assert_eq!(saved.report.as_deref(), Some("failed"));
    link.minutes = 0;
    db.save_lightroom_link(&link).unwrap();
    assert!(db.save_lightroom_link(&link).is_err());
    db.finish_lightroom(&link, true, "late").unwrap();
    assert!(db.lightroom_links().unwrap()[0].report.is_none());
}
