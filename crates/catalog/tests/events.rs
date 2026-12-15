use cinebase_catalog::{
    Catalog, Cue, Metadata, Moment, Trip,
    events::{EventEdit, labels::LabelKind},
    inventory,
};

fn add(
    db: &mut Catalog,
    file: &str,
    collection: &str,
    camera: &str,
    time: &str,
    gps: Option<[f64; 2]>,
) -> i64 {
    let mut entries = inventory(format!("10\0{file}\0").as_bytes()).unwrap();
    entries[0].metadata = Some(Metadata {
        camera: Some(camera.into()),
        captured: Some(time.into()),
        gps,
        ..Default::default()
    });
    db.import(collection, &entries).unwrap();
    let id = db
        .page("", Some(collection), None, 100, 0)
        .unwrap()
        .iter()
        .find(|a| a.path == file)
        .unwrap()
        .id;
    let photo = !file.ends_with(".mp4");
    let span = |start_ms, end_ms| Moment {
        start_ms,
        end_ms,
        transcript: String::new(),
        labels: String::new(),
        preview: vec![0],
        embedding: if photo { vec![0., 1.] } else { vec![1., 0.] },
    };
    let spans = if photo {
        vec![span(0, 1)]
    } else {
        vec![span(0, 3000), span(3000, 6000)]
    };
    db.replace_moments(id, "model", &spans).unwrap();
    id
}

fn trip(db: &mut Catalog, collections: &[&str]) -> i64 {
    db.save_trip(
        &Trip {
            id: 0,
            version: 0,
            name: "Coast".into(),
            offset: 120,
            cover: None,
            collections: collections.iter().map(|s| s.to_string()).collect(),
        },
        None,
    )
    .unwrap()
}

#[test]
fn clock_correction_crosses_midnight_and_links_ranges_without_changing_originals() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let a = add(
        &mut db,
        "a.mp4",
        "card",
        "A",
        "2026-06-01T22:00:00.500Z",
        None,
    );
    let b = add(&mut db, "b.mp4", "card", "B", "2026-06-01 23:59:51", None);
    let c = add(
        &mut db,
        "c.jpg",
        "photographs",
        "B",
        "2026-06-02T00:00:03+02:00",
        Some([51.123456, 12.987654]),
    );
    let t = trip(&mut db, &["card", "photographs"]);
    db.set_speech(
        a,
        &[Cue {
            start_ms: 200,
            end_ms: 600,
            text: "At the pier".into(),
        }],
    )
    .unwrap();
    let before = db.trip_events(t).unwrap();
    assert_eq!(before.events.len(), 2);
    assert_eq!(before.events[0].day, Some(20605));
    assert!(
        db.edit_event(t, &before.revision, a, EventEdit::Merge)
            .is_err()
    );
    db.edit_event(t, &before.revision, b, EventEdit::Clock { seconds: 10 })
        .unwrap();
    assert!(
        db.edit_event(t, &before.revision, b, EventEdit::Clock { seconds: 20 })
            .is_err()
    );
    let after = db.trip_events(t).unwrap();
    assert_eq!(after.events.len(), 1);
    let event = &after.events[0];
    assert_eq!(event.id, a);
    assert_eq!(event.day, Some(20606));
    assert!(event.gaps.is_empty());
    assert_eq!(event.activity.as_deref(), Some("At the pier"));
    assert_eq!(event.place, Some(c));
    let sources = &event.sources;
    assert_eq!(sources[0].simultaneous, [b, c]);
    assert_eq!(sources[1].utc_ms.unwrap() - sources[0].utc_ms.unwrap(), 500);
    assert_eq!(sources[2].correction, 0);
    assert_eq!(sources[2].simultaneous.len(), 2);
    assert_eq!(sources[0].quote.as_ref().unwrap().start_ms, 200);
    assert_eq!(sources[0].broll.as_ref().unwrap().start_ms, 3000);
    assert!(!serde_json::to_string(&after).unwrap().contains("51.123456"));
    assert_eq!(
        db.studio_items()
            .unwrap()
            .iter()
            .find(|i| i.id == b)
            .unwrap()
            .captured
            .as_deref(),
        Some("2026-06-01 23:59:51")
    );
}

#[test]
fn missing_dates_are_never_synchronized_and_edits_are_trip_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let mut db = Catalog::open(&path).unwrap();
    let a = add(&mut db, "a.jpg", "one", "A", "", None);
    let b = add(&mut db, "b.jpg", "one", "A", "bad", None);
    let c = add(&mut db, "c.jpg", "two", "A", "", None);
    add(&mut db, "skip.png", "one", "A", "", None);
    let t = trip(&mut db, &["one"]);
    let other = trip(&mut db, &["two"]);
    let initial = db.trip_events(t).unwrap();
    assert_eq!(initial.events.len(), 2);
    assert!(
        initial
            .events
            .iter()
            .all(|e| e.day.is_none() && e.sources[0].simultaneous.is_empty())
    );
    assert!(
        db.edit_event(
            t,
            &initial.revision,
            c,
            EventEdit::Rename {
                name: "Leak".into()
            }
        )
        .is_err()
    );
    assert!(
        db.edit_event(
            t,
            &initial.revision,
            b,
            EventEdit::Clock { seconds: i32::MIN }
        )
        .is_err()
    );
    db.edit_event(t, &initial.revision, b, EventEdit::Merge)
        .unwrap();
    let current = db.trip_events(t).unwrap();
    assert_eq!(current.events.len(), 1);
    db.edit_event(
        t,
        &current.revision,
        a,
        EventEdit::Rename {
            name: "  Port  ".into(),
        },
    )
    .unwrap();
    let current = db.trip_events(t).unwrap();
    db.edit_event(t, &current.revision, b, EventEdit::Split)
        .unwrap();
    drop(db);
    let db = Catalog::read_only(&path).unwrap();
    let saved = db.trip_events(t).unwrap();
    assert_eq!(saved.events.len(), 2);
    assert_eq!(saved.events[0].name.as_deref(), Some("Port"));
    assert_eq!(saved.events[0].gaps, ["quote", "broll"]);
    let second = db.trip_events(other).unwrap();
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.events[0].id, c);
    assert_eq!(second.events[0].name, None);
    assert!(db.trip_events(999).is_err());
}

#[test]
fn activity_gps_and_time_gaps_create_day_groups() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let first = add(
        &mut db,
        "a.jpg",
        "one",
        "A",
        "2026-06-01 10:00:00",
        Some([0., 179.999]),
    );
    add(
        &mut db,
        "b.jpg",
        "one",
        "A",
        "2026-06-01 10:00:02",
        Some([0., -179.999]),
    );
    add(
        &mut db,
        "c.jpg",
        "one",
        "A",
        "2026-06-01 10:00:03",
        Some([5., 5.]),
    );
    add(&mut db, "d.mp4", "one", "A", "2026-06-01 10:06:00", None);
    add(&mut db, "e.mp4", "one", "A", "2026-06-01 11:06:00", None);
    let t = trip(&mut db, &["one"]);
    db.classify(
        "model",
        &[("walk", vec![1., 0.]), ("coast", vec![0., 1.])],
        |_| Ok(1.),
    )
    .unwrap();
    let index = db.trip_events(t).unwrap();
    assert_eq!(index.events.len(), 4);
    assert_eq!(index.events[0].sources.len(), 2);
    assert_eq!(index.events[0].place, Some(first));
    assert_eq!(index.events[2].activity.as_deref(), Some("walk"));
    assert_eq!(index.events[3].gaps, ["quote", "jpeg"]);
}

#[test]
fn offline_labels_require_review_and_protect_companion_angles_and_revisits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("labels.db");
    let mut db = Catalog::open(&path).unwrap();
    let gps = Some([63.123456, 16.654321]);
    let a = add(&mut db, "a.jpg", "card", "A", "2026-06-01 10:00:00", gps);
    add(&mut db, "b.mp4", "card", "B", "2026-06-01 10:00:01", gps);
    add(&mut db, "c.mp4", "card", "B", "2026-06-02 10:00:00", gps);
    add(&mut db, "skip.png", "card", "A", "", None);
    add(&mut db, "d.jpg", "other", "A", "", gps);
    let t = trip(&mut db, &["card"]);
    let other = trip(&mut db, &["other"]);
    let before = db.trip_events(t).unwrap();
    assert!(before.events[0].place.is_some());
    let encode = |prompt: &str| {
        Ok(if prompt.contains("puffin") || prompt.contains("beach") {
            vec![0., 1.]
        } else {
            vec![1., 0.]
        })
    };
    assert_eq!(db.suggest_labels(t, "model", encode).unwrap(), 2);
    let pending = db.trip_events(t).unwrap();
    let labels = &pending.events[0].sources[0].labels;
    assert_eq!(
        labels.species.as_ref().unwrap().value.as_deref(),
        Some("maskonur")
    );
    assert_eq!(labels.place.as_ref().unwrap().confidence, Some(1.));
    assert_eq!(labels.approved().count(), 0);
    assert!(pending.events.iter().all(|e| {
        e.place.is_none()
            && e.sources
                .iter()
                .all(|s| s.gps.is_none() && s.place.is_none())
    }));
    assert!(
        !serde_json::to_string(&pending)
            .unwrap()
            .contains("63.123456")
    );
    let elsewhere = db.trip_events(other).unwrap();
    assert!(elsewhere.events[0].sources[0].labels.species.is_none());
    assert!(elsewhere.events[0].place.is_some());
    let correct = || EventEdit::Label {
        kind: LabelKind::Species,
        value: Some("bielik".into()),
    };
    assert!(db.edit_event(t, &before.revision, a, correct()).is_err());
    assert!(
        db.edit_event(other, &elsewhere.revision, a, correct())
            .is_err()
    );
    for bad in ["63.123456,16.654321", "maskonur", ""] {
        assert!(
            db.edit_event(
                t,
                &pending.revision,
                a,
                EventEdit::Label {
                    kind: LabelKind::Place,
                    value: Some(bad.into())
                }
            )
            .is_err()
        );
    }
    db.edit_event(t, &pending.revision, a, correct()).unwrap();
    let reviewed = db.trip_events(t).unwrap();
    db.edit_event(
        t,
        &reviewed.revision,
        a,
        EventEdit::Label {
            kind: LabelKind::Place,
            value: None,
        },
    )
    .unwrap();
    assert_eq!(db.suggest_labels(t, "model", encode).unwrap(), 0);
    drop(db);
    let saved = Catalog::read_only(&path).unwrap().trip_events(t).unwrap();
    let labels = &saved.events[0].sources[0].labels;
    assert_eq!(labels.approved().collect::<Vec<_>>(), ["bielik"]);
    assert!(labels.place.as_ref().unwrap().value.is_none());
    assert!(saved.events[0].place.is_none());
}

#[test]
fn separating_collections_keeps_companions_private_without_copying_labels() {
    for remove in ["wild", "phone"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transfer.db");
        let mut db = Catalog::open(&path).unwrap();
        let video = add(&mut db, "a.mp4", "wild", "A", "2026-06-01 10:00:00", None);
        let photo = add(
            &mut db,
            "b.jpg",
            "phone",
            "B",
            "2026-06-01 10:00:02",
            Some([63., 16.]),
        );
        let control = add(
            &mut db,
            "c.jpg",
            "phone",
            "B",
            "2026-06-01 15:00:00",
            Some([45., 12.]),
        );
        let t = trip(&mut db, &["wild", "phone"]);
        let before = db.trip_events(t).unwrap();
        db.edit_event(
            t,
            &before.revision,
            video,
            EventEdit::Label {
                kind: LabelKind::Species,
                value: Some("niedźwiedź polarny".into()),
            },
        )
        .unwrap();
        let check = |db: &Catalog, trip| {
            let index = db.trip_events(trip).unwrap();
            let event = index
                .events
                .iter()
                .find(|e| e.sources.iter().any(|s| s.asset == photo))
                .unwrap();
            let companion = event.sources.iter().find(|s| s.asset == photo).unwrap();
            assert!(companion.gps.is_none() && companion.place.is_none() && event.place.is_none());
            assert!(companion.labels.species.is_none());
            assert!(index.events.iter().any(|e| e.place == Some(control)));
        };
        check(&db, t);
        let mut old = db.trips().unwrap().remove(0);
        old.collections.remove(remove);
        db.save_trip(&old, None).unwrap();
        if remove == "wild" {
            check(&db, t);
        }
        let other = trip(&mut db, &[remove]);
        drop(db);
        let db = Catalog::read_only(&path).unwrap();
        check(&db, if remove == "wild" { t } else { other });
    }
}

#[test]
fn wildlife_overlap_stays_private_across_splits_and_midnight() {
    for (start, photo, split) in [
        ("2026-06-01 10:00:00", "2026-06-01 10:00:02", true),
        ("2026-06-01 23:59:58", "2026-06-02 00:00:01", false),
    ] {
        let mut db = Catalog::open(":memory:".as_ref()).unwrap();
        let video = add(&mut db, "a.mp4", "card", "A", start, None);
        let peer = add(&mut db, "b.jpg", "card", "B", photo, Some([63., 16.]));
        let t = trip(&mut db, &["card"]);
        let before = db.trip_events(t).unwrap();
        db.edit_event(
            t,
            &before.revision,
            video,
            EventEdit::Label {
                kind: LabelKind::Species,
                value: Some("bielik".into()),
            },
        )
        .unwrap();
        if split {
            let current = db.trip_events(t).unwrap();
            db.edit_event(t, &current.revision, peer, EventEdit::Split)
                .unwrap();
        }
        let index = db.trip_events(t).unwrap();
        assert_eq!(index.events.len(), 2);
        let companion = &index.events[1].sources[0];
        assert_eq!(companion.simultaneous, [video]);
        assert!(companion.gps.is_none());
        assert!(companion.place.is_none());
        assert!(index.events[1].place.is_none());
    }
}

#[test]
fn wildlife_reindex_preserves_review_on_model_name_change() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let a = add(&mut db, "a.jpg", "card", "A", "", Some([63., 16.]));
    let t = trip(&mut db, &["card"]);
    let before = db.trip_events(t).unwrap();
    db.edit_event(
        t,
        &before.revision,
        a,
        EventEdit::Label {
            kind: LabelKind::Species,
            value: Some("bielik".into()),
        },
    )
    .unwrap();
    db.replace_moments(
        a,
        "model-v2",
        &[Moment {
            start_ms: 0,
            end_ms: 1,
            transcript: String::new(),
            labels: String::new(),
            preview: vec![0],
            embedding: vec![0., 1.],
        }],
    )
    .unwrap();
    let current = db.trip_events(t).unwrap();
    let source = &current.events[0].sources[0];
    assert_eq!(source.labels.approved().collect::<Vec<_>>(), ["bielik"]);
    assert!(source.gps.is_none());
    assert!(source.place.is_none());
}

#[test]
fn transferred_wildlife_keeps_its_privacy_across_cluster_edges() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let mut assets = Vec::new();
    for (i, lat) in [63., 63.0072, 63.0144, 63.1].into_iter().enumerate() {
        assets.push(add(
            &mut db,
            &format!("{i}.jpg"),
            "card",
            "A",
            "",
            Some([lat, 16.]),
        ));
    }
    let t = trip(&mut db, &["card"]);
    let before = db.trip_events(t).unwrap();
    assert_eq!(before.events[1].place, Some(assets[0]));
    assert_eq!(before.events[2].place, Some(assets[2]));
    db.edit_event(
        t,
        &before.revision,
        assets[1],
        EventEdit::Label {
            kind: LabelKind::Species,
            value: Some("bielik".into()),
        },
    )
    .unwrap();
    let mut old = db.trips().unwrap().remove(0);
    old.collections.clear();
    db.save_trip(&old, None).unwrap();
    let moved = trip(&mut db, &["card"]);
    let after = db.trip_events(moved).unwrap();
    assert!(after.events[1].sources[0].labels.species.is_none());
    for event in &after.events[..3] {
        assert!(event.place.is_none());
        assert!(event.sources[0].place.is_none());
        assert!(event.sources[0].gps.is_none());
    }
    assert_eq!(after.events[3].place, Some(assets[3]));
    assert!(after.events[3].sources[0].gps.is_some());
}

#[test]
fn unknown_for_missing_weak_tied_or_replaced_visual_evidence() {
    let mut db = Catalog::open(":memory:".as_ref()).unwrap();
    let a = add(&mut db, "a.jpg", "card", "A", "", None);
    let t = trip(&mut db, &["card"]);
    assert_eq!(
        db.suggest_labels(t, "other", |_| Ok(vec![0., 1.])).unwrap(),
        0
    );
    for score in [0.1, 0.99] {
        let next = if score < 0.2 { 0. } else { 0.985 };
        assert_eq!(
            db.suggest_labels(t, "model", |p| {
                let y: f32 = if p.contains("puffin") { score } else { next };
                Ok(vec![(1. - y * y).sqrt(), y])
            })
            .unwrap(),
            0
        );
    }
    let index = db.trip_events(t).unwrap();
    assert!(index.events[0].sources[0].labels.species.is_none());
    db.edit_event(
        t,
        &index.revision,
        a,
        EventEdit::Label {
            kind: LabelKind::Place,
            value: Some("las".into()),
        },
    )
    .unwrap();
    db.replace_moments(
        a,
        "model",
        &[Moment {
            start_ms: 0,
            end_ms: 1,
            transcript: String::new(),
            labels: String::new(),
            preview: vec![1],
            embedding: vec![1., 0.],
        }],
    )
    .unwrap();
    assert!(
        db.trip_events(t).unwrap().events[0].sources[0]
            .labels
            .place
            .is_none()
    );
}
