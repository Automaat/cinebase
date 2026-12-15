use super::*;
use cinebase_catalog::{Export, Metadata, Moment, Trip};
use serde_json::{Value, json};

fn setup() -> Catalog {
    let mut db = Catalog::open(std::path::Path::new(":memory:")).unwrap();
    for collection in ["one", "two"] {
        db.save_trip(
            &Trip {
                id: 0,
                version: 0,
                name: collection.into(),
                offset: 0,
                cover: None,
                collections: [collection.into()].into(),
            },
            Some(collection),
        )
        .unwrap();
    }
    db
}

fn reference() -> Value {
    json!({"op":"add","authorized":false,"reference":{
        "title":"Test","url":"https://example.org/ref?t=1","asset":null,
        "opening":"scene","hook":"Moving water","seconds":[2,6,3]
    }})
}

fn write(db: &mut Catalog, revision: i64, change: Value) -> Web<i64> {
    let edit = serde_json::from_value(json!({"revision":revision,"change":change})).unwrap();
    save(db, 1, edit)
}

#[test]
fn journal_is_scoped_and_rejects_stale_or_invalid_changes() {
    let mut db = setup();
    assert_eq!(write(&mut db, 0, reference()), Ok(1));
    assert_eq!(write(&mut db, 0, reference()), Err(StatusCode::CONFLICT));
    assert_eq!(
        db.save_publication_journal(1, 0, "{}", None).unwrap(),
        JournalWrite::Conflict
    );
    assert_eq!(read(&db, 2).unwrap().0, 0);
    for url in [
        "",
        "http://example.org",
        "https://user:token@example.org",
        "https:///x",
        "https://.bad",
        "file:///tmp/x",
    ] {
        let mut change = reference();
        change["reference"]["url"] = json!(url);
        assert_eq!(write(&mut db, 1, change), Err(INVALID));
    }
    for day in ["2026-02-29", "2027-13-01", "2027-01-01T10:00:00"] {
        assert_eq!(
            write(
                &mut db,
                1,
                json!({"op":"plan","day":day,"reference":1,"title":"Test"})
            ),
            Err(INVALID)
        );
    }
    assert_eq!(view(&db, 1).unwrap().journal.references.len(), 1);
}

#[test]
fn authorized_attachments_are_trip_local_and_never_suggested_as_new_footage() {
    let mut db = setup();
    let mut change = reference();
    for collection in ["two", "one"] {
        let id = db
            .publish_export(
                collection,
                Export {
                    path: "test.jpg",
                    size: 42,
                    digest: &"a".repeat(64),
                    metadata: Metadata::default(),
                    image: &[1],
                    model: "fixture",
                    moment: Moment {
                        start_ms: 0,
                        end_ms: 1,
                        transcript: String::new(),
                        labels: String::new(),
                        preview: vec![0],
                        embedding: vec![1.],
                    },
                },
            )
            .unwrap();
        change["reference"]["asset"] = json!(id);
        change["reference"]["url"] = json!("");
        change["authorized"] = json!(false);
        assert_eq!(write(&mut db, 0, change.clone()), Err(INVALID));
        change["authorized"] = json!(true);
        if collection == "two" {
            assert_eq!(write(&mut db, 0, change.clone()), Err(INVALID));
            assert_eq!(read(&db, 1).unwrap().0, 0);
        } else {
            assert_eq!(view(&db, 1).unwrap().candidates[0].asset, id);
            assert_eq!(write(&mut db, 0, change.clone()), Ok(1));
        }
    }
    assert!(view(&db, 1).unwrap().candidates.is_empty());
}

#[test]
fn offline_calendar_accepts_sparse_patches_and_rejects_whole_bad_batches() {
    let mut db = setup();
    write(&mut db, 0, reference()).unwrap();
    let day = "2024-02-29";
    write(
        &mut db,
        1,
        json!({"op":"plan","day":day,"reference":1,"title":"Test"}),
    )
    .unwrap();
    let import = |data: &str| json!({"op":"import","data":data});
    let csv = import("\u{feff}id,retention,saves,shares\r\n1-2,52.5,0,\r\n");
    assert_eq!(write(&mut db, 2, csv.clone()), Err(INVALID));
    assert_eq!(
        write(&mut db, 2, json!({"op":"remove","reference":1})),
        Err(INVALID)
    );
    write(
        &mut db,
        2,
        json!({"op":"schedule","id":"1-2","day":day,"published":true}),
    )
    .unwrap();
    write(&mut db, 3, csv).unwrap();
    assert_eq!(
        write(
            &mut db,
            4,
            json!({"op":"schedule","id":"1-2","day":day,"published":false}),
        ),
        Err(INVALID)
    );
    assert!(read(&db, 1).unwrap().1.calendar["1-2"].published);
    let metrics = |db: &Catalog| json!(read(db, 1).unwrap().1.calendar["1-2"].metrics);
    assert_eq!(
        metrics(&db),
        json!({"retention":52.5,"saves":0,"shares":null})
    );
    write(
        &mut db,
        4,
        import(r#"[{"id":"1-2","shares":7,"retention":null}]"#),
    )
    .unwrap();
    for bad in [
        "id,retention,saves,shares\n1-2,10,,\n2-2,70,,",
        "id,retention,saves,shares\n1-2,NaN,,",
        "id,retention,saves,shares\n1-2,10,,\n1-2,,0,",
        "id,retention,saves,shares\n1-2,,1.5,",
        "id,saves,shares,retention\n1-2,,1,",
        "id,retention,saves,shares\n1-2,30,1",
        "[]",
        "{}",
        r#"[["1-2",0,1,2]]"#,
        r#"[{"id":"1-2","retention":101}]"#,
        r#"[{"id":"1-2","saves":-1}]"#,
        r#"[{"id":"1-2","shares":1,"shares":2}]"#,
        r#"[{"id":"1-2","shares":"3"}]"#,
        r#"[{"id":"1-2","saves":1,"unknown":0}]"#,
        r#"[{"id":"1-2","saves":null}]"#,
    ] {
        assert_eq!(write(&mut db, 5, import(bad)), Err(INVALID), "{bad}");
    }
    assert_eq!(metrics(&db), json!({"retention":52.5,"saves":0,"shares":7}));
    assert_eq!(write(&mut db, 5, json!({"op":"delete","id":"1-2"})), Ok(6));
    assert_eq!(
        write(&mut db, 6, json!({"op":"remove","reference":1})),
        Ok(7)
    );
}
