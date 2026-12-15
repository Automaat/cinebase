use cinebase_catalog::{Catalog, Cue, Metadata, Moment, Trip, events::EventEdit, inventory};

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
