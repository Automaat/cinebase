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
