use cinebase_catalog::{Catalog, Counts, inventory, scan};
use std::fs;

#[test]
fn scans_mixed_card_without_thumbnails_or_staging_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("M4ROOT/THMBNL")).unwrap();
    for path in [
        "still.ArW",
        "video.MP4",
        "M4ROOT/THMBNL/video.JPG",
        "video.xml",
        "movie.mov.part",
        ".hidden.jpg",
        "._still.ArW",
    ] {
        fs::write(root.join(path), [1, 2, 3]).unwrap();
    }
    fs::write(root.join("pending.jpg"), []).unwrap();
    let mut db = Catalog::open(&root.join("library.sqlite")).unwrap();
    let totals = db.import("trip", &scan(root).unwrap()).unwrap();
    assert_eq!(
        totals,
        Counts {
            photos: 1,
            videos: 1,
            bytes: 6
        }
    );
    assert_eq!(
        db.search("", None, Some("photo"), 20).unwrap()[0].path,
        "still.ArW"
    );
}

#[test]
fn rescanning_a_card_preserves_ids_and_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut db = Catalog::open(&path).unwrap();
    let entries = inventory(&b"10\0folder/DSC001.ARW\0"[..]).unwrap();
    db.import("one", &entries).unwrap();
    db.import("two", &entries).unwrap();
    let hit = &db.search("DSC", Some("one"), None, 10).unwrap()[0];
    db.tag(hit.id, "zachód słońca").unwrap();
    db.import("one", &inventory(&b"15\0folder/DSC001.ARW\0"[..]).unwrap())
        .unwrap();
    drop(db);
    let db = Catalog::open(&path).unwrap();
    assert_eq!(
        db.counts(None).unwrap(),
        Counts {
            photos: 2,
            videos: 0,
            bytes: 25
        }
    );
    let hits = db.search("zachod DSC", None, Some("photo"), 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, hit.id);
    db.tag(hit.id, "port").unwrap();
    assert!(db.search("zachod", None, None, 5).unwrap().is_empty());
    assert_eq!(db.search("port", None, None, 5).unwrap()[0].id, hit.id);
}

#[test]
fn invalid_inventories_are_rejected() {
    for data in [
        "42\0../escape.jpg\0",
        "10\0/abs.arw\0",
        "-1\0x.jpg\0",
        "1\0clip.mp4",
        "1\0",
        "12",
        "1\0a/../../b.mov\0",
    ] {
        assert!(inventory(data.as_bytes()).is_err(), "{data:?}");
    }
}

#[test]
fn literal_search_is_bounded_and_additive() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Catalog::open(&dir.path().join("test.db")).unwrap();
    let data = inventory("1\0a b\nc.jpg\0".as_bytes()).unwrap();
    db.import("trip", &data).unwrap();
    db.import("trip", &[]).unwrap();
    assert_eq!(
        db.search("a b", None, None, 1).unwrap()[0].path,
        "a b\nc.jpg"
    );
    assert!(db.search("a OR xyz", None, None, 1).unwrap().is_empty());
    assert!(db.search("", None, None, 201).is_err());
    assert!(db.tag(999, "oops").is_err());
    assert!(db.import(" ", &data).is_err());
}
