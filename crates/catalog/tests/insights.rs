use cinebase_catalog::{Catalog, Cue, Moment, Query, Ranking, inventory};

fn window(start_ms: i64) -> Moment {
    Moment {
        start_ms,
        end_ms: start_ms + 1000,
        preview: vec![0],
        embedding: vec![1., 0.],
        labels: String::new(),
        transcript: String::new(),
    }
}
fn cue(start_ms: i64, end_ms: i64, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    }
}
#[test]
fn timed_search_rolls_back_and_reindex_invalidates() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(&dir.path().join("db")).unwrap();
    db.import("trip", &inventory("123\0a.mp4\0".as_bytes()).unwrap())
        .unwrap();
    let windows = [window(0), window(1000), window(2000)];
    db.replace_moments(1, "test", &windows).unwrap();
    assert!(db.needs_speech(1).unwrap());
    db.set_speech(1, &[cue(900, 1200, "pierwsza"), cue(1200, 2000, "noc")])
        .unwrap();
    assert!(!db.needs_speech(1).unwrap());
    assert!(
        db.set_speech(1, &[cue(1000, 2000, &"x".repeat(2050))])
            .is_err()
    );
    assert!(db.set_speech(1, &[cue(2000, 3001, "late")]).is_err());
    assert_eq!(db.speech(1).unwrap().len(), 2);
    db.classify(
        "test",
        &[("town", vec![0., 1.]), ("sea", vec![1., 0.])],
        |_| Ok(0.7),
    )
    .unwrap();
    assert_eq!(db.scenes(1).unwrap().len(), 3);
    let search = |text| {
        db.moments(&Query {
            text,
            collection: None,
            embedding: None,
            ranking: Ranking::Exact,
            limit: 10,
            offset: 0,
        })
        .unwrap()
    };
    assert_eq!(search("pierwsza").len(), 2);
    assert_eq!(search("noc")[0].start_ms, 1000);
    assert!(search("sea")[0].signals.contains(&"scene"));
    db.replace_moments(1, "test", &windows).unwrap();
    assert!(db.needs_speech(1).unwrap());
    assert!(db.scenes(1).unwrap().is_empty());
    assert!(db.speech(1).unwrap().is_empty());
    db.set_speech(1, &[]).unwrap();
    assert!(!db.needs_speech(1).unwrap());
}
