use cinebase_catalog::{Catalog, ManifestFile, Metadata, Moment, Query, Ranking, inventory, probe};
use sha2::{Digest, Sha256};
use std::fs;

fn catalog() -> Catalog {
    Catalog::open(":memory:".as_ref()).unwrap()
}

fn video(path: &str, second: u8) -> cinebase_catalog::Entry {
    let mut entry = inventory(format!("100\0{path}\0").as_bytes())
        .unwrap()
        .remove(0);
    entry.metadata = Some(Metadata {
        captured: Some(format!("2025-01-02T03:04:{second:02}Z")),
        fps: Some("30000/1001".into()),
        frames: Some(90),
        duration_ms: Some(3003),
        audio: vec!["48000/2/stereo".into()],
        possible_vfr: Some(false),
        ..Default::default()
    });
    entry
}

#[test]
fn relink_in_either_order_keeps_capture_and_marks() {
    for pair in [["a.LRF", "a.mp4"], ["a.mp4", "a.LRF"]] {
        let mut db = catalog();
        db.import("trip", &[video(pair[0], 1)]).unwrap();
        db.tag(1, "ice").unwrap();
        db.replace_moments(1, "test", &[moment(0, "ice")]).unwrap();
        db.import("trip", &[video(pair[1], 2)]).unwrap();
        assert_eq!(db.counts(None).unwrap().videos, 1);
        assert_eq!(db.search("ice", None, None, 5).unwrap()[0].id, 1);
        assert_eq!(db.get(2).unwrap().path, "a.mp4");
        assert_eq!(db.context(1).unwrap().0[0].asset_id, 1);
        let variants = db.variants(1).unwrap();
        assert_eq!(variants.len(), 2);
        assert!(variants.iter().all(|v| v.status == "verified"));
        db.import("trip", &[video("card2/a.mp4", 1)]).unwrap();
        db.import("other", &[video("a.LRF", 1)]).unwrap();
        assert_eq!(db.counts(None).unwrap().videos, 3);
    }
}

#[test]
fn conflicting_metadata_and_ambiguous_stems_stay_separate() {
    for i in 0..5 {
        let mut db = catalog();
        let mut proxy = video("a.LRF", 1);
        let m = proxy.metadata.as_mut().unwrap();
        match i {
            0 => m.frames = Some(89),
            1 => m.fps = Some("24000/1001".into()),
            2 => m.duration_ms = Some(3000),
            3 => m.audio.clear(),
            _ => m.captured = Some("2025-01-02T03:04:04Z".into()),
        }
        db.import("trip", &[proxy, video("a.mp4", 1)]).unwrap();
        assert_eq!(db.counts(None).unwrap().videos, 2);
        assert_eq!(db.variants(1).unwrap()[0].status, "mismatch");
        db.import("trip", &[video("a.mov", 1)]).unwrap();
        assert_eq!(db.counts(None).unwrap().videos, 3);
        assert_eq!(db.variants(1).unwrap()[0].status, "ambiguous");
    }
}

#[test]
fn photo_override_and_sidecars_survive_rescan() {
    let mut db = catalog();
    let files = inventory("1\0p.jpg\0".as_bytes()).unwrap();
    db.import("trip", &files).unwrap();
    db.prefer(1, Some("p.jpg")).unwrap();
    let more = inventory(
        concat!(
            "2\0p.arw\0",
            "3\0p.xmp\0",
            "4\0p-edit.jpg\0",
            "5\0single.jpg\0"
        )
        .as_bytes(),
    )
    .unwrap();
    db.import("trip", &more).unwrap();
    assert_eq!(db.counts(None).unwrap().photos, 3);
    assert_eq!(db.get(1).unwrap().path, "p.jpg");
    assert!(db.variants(1).unwrap()[0].manual);
    assert!(db.prefer(1, Some("p.xmp")).is_err());
    assert!(db.prefer(1, Some("single.jpg")).is_err());
    db.prefer(1, None).unwrap();
    assert_eq!(db.get(1).unwrap().path, "p.arw");
    assert_eq!(db.variants(1).unwrap().len(), 3);
    let tmp = tempfile::tempdir().unwrap();
    let sidecar = tmp.path().join("C001M01.XML");
    fs::write(&sidecar,r#"<Root><Item name="CaptureGammaEquation" value="s-log3"/><Item name="CaptureColorPrimaries" value="wide"/></Root>"#).unwrap();
    let meta = probe(&sidecar, "sidecar").unwrap();
    assert_eq!(meta.profile_confidence.as_deref(), Some("declared"));
    assert_eq!(meta.gamut.as_deref(), Some("wide"));
    let entries = inventory(concat!("2\0C001.mp4\0", "3\0C001M01.XML\0").as_bytes()).unwrap();
    db.import("movie", &entries).unwrap();
    let id = db.search("C001", None, None, 5).unwrap()[0].id;
    assert_eq!(db.variants(id).unwrap().len(), 2);
}

fn manifest(path: &str) -> ManifestFile {
    ManifestFile {
        path: path.into(),
        bytes: 4,
        sha256: format!("{:x}", Sha256::digest(b"okay")),
    }
}

#[test]
fn truncated_and_corrupt_files_never_publish_a_partial_batch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("catalog.db");
    let mut db = Catalog::open(&path).unwrap();
    assert!(db.enqueue("trip", root, &[manifest("../a.jpg")]).is_err());
    assert!(
        db.enqueue("trip", root, &[manifest("a.jpg"), manifest("a.jpg")])
            .is_err()
    );
    let job = db
        .enqueue("trip", root, &[manifest("a.jpg"), manifest("b.jpg")])
        .unwrap();
    fs::write(root.join("a.jpg"), b"okay").unwrap();
    for data in ["ok", "oops"] {
        fs::write(root.join("b.jpg"), data).unwrap();
        assert!(db.work(job.id).is_err());
        assert_eq!(db.job(job.id).unwrap().state, "retry");
        assert_eq!(db.counts(None).unwrap().photos, 0);
    }
    drop(db);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE jobs SET state='checking'", [])
        .unwrap();
    let mut db = Catalog::open(&path).unwrap();
    fs::write(root.join("b.jpg"), b"okay").unwrap();
    assert_eq!(db.work(job.id).unwrap().state, "ready");
    assert_eq!(db.work(job.id).unwrap().state, "ready");
    assert_eq!(db.counts(None).unwrap().photos, 2);
    assert_eq!(fs::read(root.join("a.jpg")).unwrap(), b"okay");
    assert!(Catalog::read_only(&path).unwrap().tag(1, "x").is_err());
}

fn moment(start: i64, text: &str) -> Moment {
    Moment {
        start_ms: start,
        end_ms: start + 1,
        transcript: text.into(),
        labels: "jasny".into(),
        preview: vec![1, 2],
        embedding: vec![1., -1.],
    }
}

#[test]
fn distinct_spans_page_and_retain_context_offline() {
    let mut db = catalog();
    db.import("trip", &[video("a.mp4", 1)]).unwrap();
    db.replace_moments(
        1,
        "test",
        &[moment(0, "łódź"), moment(1, "port"), moment(2, "port")],
    )
    .unwrap();
    let q = Query {
        text: "PORT",
        collection: Some("trip"),
        embedding: Some(("test", &[1., -1.])),
        ranking: Ranking::Exact,
        limit: 1,
        offset: 0,
    };
    let hit = &db.moments(&q).unwrap()[0];
    assert_eq!(hit.signals, ["transcript", "cosine"]);
    assert_eq!(hit.start_ms, 1);
    assert_eq!(db.context(hit.moment_id).unwrap().0.len(), 3);
    assert_eq!(
        db.moments(&Query { offset: 1, ..q }).unwrap()[0].start_ms,
        0
    );
    assert!(db.moments(&Query { offset: 2, ..q }).unwrap().is_empty());
    assert_eq!(
        db.moments(&Query {
            ranking: Ranking::Approximate,
            ..q
        })
        .unwrap()[0]
            .signals[1],
        "sign_agreement"
    );
    assert!(
        db.moments(&Query {
            embedding: Some(("test", &[f32::NAN])),
            ..q
        })
        .is_err()
    );
    assert!(
        db.replace_moments(1, "test", &[moment(1, "new"), moment(1, "bad")])
            .is_err()
    );
    assert_eq!(db.context(hit.moment_id).unwrap().0[1].transcript, "port");
    assert_eq!(db.similar(1, 1, 0).unwrap()[0].start_ms, 1);
}

#[test]
fn legacy_variant_tags_can_be_found_then_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    let db = Catalog::open(&path).unwrap();
    drop(db);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "INSERT INTO assets(collection,path,kind,bytes,tags)
        VALUES('card','shot.jpg','photo',10,'port'),('card','shot.arw','photo',20,'boat');",
    )
    .unwrap();
    drop(old);
    let db = Catalog::open(&path).unwrap();
    assert_eq!(db.get(2).unwrap().id, 1);
    assert_eq!(db.search("boat port", None, None, 5).unwrap().len(), 1);
    db.tag(2, "new").unwrap();
    assert!(db.search("boat", None, None, 5).unwrap().is_empty());
    assert_eq!(db.get(1).unwrap().tags, "new");
    let copy = dir.path().join("snapshot.db");
    Catalog::read_only(&path).unwrap().snapshot(&copy).unwrap();
    assert!(db.snapshot(&copy).is_err());
    assert_eq!(
        Catalog::read_only(&copy).unwrap().get(1).unwrap().tags,
        "new"
    );
}
