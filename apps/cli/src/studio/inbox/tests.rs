use super::*;
use std::process::Command;

#[test]
fn single_worker_alongside_open_catalog() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("open.sqlite");
    let _db = Catalog::open(&path)?;
    let first = worker_lock(&path)?;
    assert!(worker_lock(&path).is_err());
    drop(first);
    worker_lock(&path)?;
    Ok(())
}

fn card() -> Result<(tempfile::TempDir, Catalog, Watcher)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?.join("card");
    fs::create_dir(&root)?;
    fs::write(root.join(".cinebase-inbox"), "trip\n")?;
    let mut db = Catalog::open(&dir.path().join("test.sqlite"))?;
    db.resume_inboxes(&[("trip", root.to_str().unwrap())])?;
    Ok((
        dir,
        db,
        Watcher::new(Inbox {
            collection: "trip".into(),
            root,
        }),
    ))
}

fn upload(root: &Path, path: &str, data: &[u8]) -> Result<()> {
    fs::write(root.join(path), data)?;
    fs::write(
        root.join(format!("{path}.sha256")),
        format!("{:x}\n", Sha256::digest(data)),
    )?;
    Ok(())
}

#[test]
fn stable_only_no_raw_or_symlinks_and_reject_partial_copy() -> Result<()> {
    let (dir, mut db, mut watcher) = card()?;
    let root = watcher.source.root.clone();
    upload(&root, "frame.ARW", b"raw")?;
    upload(&root, "frame.DNG", b"raw")?;
    upload(&root, "frame.jpg.part", b"partial")?;
    upload(&root, ".hidden.jpg", b"hidden")?;
    upload(dir.path(), "outside.jpg", b"private")?;
    std::os::unix::fs::symlink(dir.path().join("outside.jpg"), root.join("escape.jpg"))?;
    std::os::unix::fs::symlink(dir.path(), root.join("nested"))?;
    assert!(open_file(&root, "nested/outside.jpg").is_err());
    assert!(open_file(&root, "escape.jpg").is_err());
    fs::write(root.join("nohash.jpg"), b"incomplete")?;
    upload(&root, "take.mp4", b"complete")?;
    fs::write(root.join("take.mp4"), b"part")?;
    watcher.discover(&db)?;
    fs::write(root.join("take.mp4"), b"more bytes")?;
    watcher.discover(&db)?;
    assert!(db.inbox("trip")?.jobs.is_empty());
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert_eq!(db.inbox("trip")?.jobs.len(), 1);
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    let status = db.inbox("trip")?;
    let job = &status.jobs[0];
    assert_eq!(job.state, "failed");
    assert_eq!(job.stage, "verify");
    assert_eq!(db.counts(None)?.videos, 0);
    let response = serde_json::to_string(&status)?;
    assert!(!response.contains(&job.digest) && !response.contains(root.to_str().unwrap()));
    fs::write(root.join("take.mp4"), b"complete")?;
    assert!(db.control_arrival("trip", job.id, true)?);
    let mut restored = db.claim_arrival("trip")?.unwrap();
    assert_eq!(restored.id, job.id);
    db.retry_checksum(&mut restored, checksum(&root, "take.mp4")?)?;
    assert_eq!(snapshot(&root, &restored, &dir.path().join("copy"))?, 8);
    Ok(())
}

#[test]
fn outages_restart_backpressure_and_cancellation() -> Result<()> {
    let (dir, db, mut watcher) = card()?;
    let root = watcher.source.root.clone();
    for i in 0..40 {
        upload(&root, &format!("a{i}.mp4"), b"synthetic")?;
    }
    upload(&root, "z.LRF", b"pocket")?;
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert_eq!(
        db.inbox("trip")?.jobs.len(),
        cinebase_catalog::ingest::CAPACITY as usize
    );
    let job = db.claim_arrival("trip")?.unwrap();
    assert_eq!(job.path, "z.LRF");
    db.arrival_stage(job.id, "proxy")?;
    drop(db);
    let mut db = Catalog::open(&dir.path().join("test.sqlite"))?;
    assert!(db.resume_inboxes(&[("trip", "/wrong")]).is_err());
    db.resume_inboxes(&[("trip", root.to_str().unwrap())])?;
    let gone = dir.path().join("offline");
    fs::rename(&root, &gone)?;
    fs::create_dir(&root)?;
    assert!(!watcher.tick(&mut db, dir.path(), None, None)?);
    assert!(!db.inbox("trip")?.online);
    fs::write(root.join(".cinebase-inbox"), "another-collection")?;
    watcher.scanned = None;
    assert!(!watcher.tick(&mut db, dir.path(), None, None)?);
    fs::rename(&root, dir.path().join("wrong-volume"))?;
    fs::rename(&gone, &root)?;
    watcher.scanned = None;
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    let status = db.inbox("trip")?;
    assert!(status.online);
    assert!(
        status
            .jobs
            .iter()
            .any(|j| j.id == job.id && j.state == "failed")
    );
    assert!(db.control_arrival("trip", job.id, true)?);
    let running = db.claim_arrival("trip")?.unwrap();
    assert_eq!(job.id, running.id);
    assert!(db.control_arrival("trip", job.id, false)?);
    assert!(db.arrival_stage(job.id, "index").is_err());
    assert!(
        db.publish_arrival(&running, 6, Default::default(), None, None, |_| Ok(()))
            .is_err()
    );
    db.fail_arrival(job.id, false)?;
    watcher.discover(&db)?;
    assert!(!db.control_arrival("trip", job.id, true)?);
    assert_eq!(db.inbox("trip")?.jobs.len(), 33);
    assert!(
        db.inbox("trip")?
            .jobs
            .iter()
            .any(|j| j.id == job.id && j.state == "cancelled")
    );
    Ok(())
}

#[test]
fn synthetic_pocket_and_rendered_jpeg() -> Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    let (dir, mut db, mut watcher) = card()?;
    let root = watcher.source.root.clone();
    let video = dir.path().join("fixture.mp4");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=blue:s=320x240:r=25:d=1",
                "-metadata",
                "creation_time=2025-01-01T00:00:00Z",
                "-c:v",
                "mpeg4"
            ])
            .arg(&video)
            .status()?
            .success()
    );
    let bytes = fs::read(video)?;
    upload(&root, "DJI_01.LRF", &bytes)?;
    upload(&root, "DJI_01.MP4", &bytes)?;
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert!(watcher.tick(&mut db, dir.path(), None, Some(dir.path()))?);
    let items = db.studio_items()?;
    assert_eq!(items.len(), 1);
    let id = items[0].id;
    let moment = items[0].moment;
    assert_eq!(db.variants(id)?[0].status, "proxy_only");
    assert!(dir.path().join(format!("{id}.mp4")).is_file());
    assert!(!db.needs_speech(id)?);
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    assert_eq!(db.get(id)?.path, "DJI_01.MP4");
    assert_eq!(
        db.audio_quality(id)?.unwrap().summary.assessment.reasons,
        [cinebase_catalog::audio::Reason::NoAudio]
    );
    assert_eq!(db.studio_items()?[0].moment, moment);
    assert_eq!(db.variants(id)?[0].status, "verified");
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 85).encode(
        &[80; 16 * 16 * 3],
        16,
        16,
        jpeg_encoder::ColorType::Rgb,
    )?;
    upload(&root, "edit.jpg", &jpeg)?;
    upload(&root, "edit.ARW", &jpeg)?;
    fs::write(root.join("edit.jpg.sha256"), "0".repeat(64))?;
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    let failed = db
        .inbox("trip")?
        .jobs
        .into_iter()
        .find(|job| job.name == "edit.jpg")
        .unwrap();
    assert_eq!(failed.state, "failed");
    fs::write(
        root.join("edit.jpg.sha256"),
        format!("{:x}", Sha256::digest(&jpeg)),
    )?;
    assert!(db.control_arrival("trip", failed.id, true)?);
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    assert!(
        db.inbox("trip")?
            .jobs
            .iter()
            .any(|job| job.id == failed.id && job.state == "ready")
    );
    assert_eq!(db.studio_items()?.len(), 2);
    assert_eq!(db.inbox("trip")?.jobs.len(), 3);
    assert!(db.inbox("trip")?.jobs.iter().all(|j| j.state == "ready"));
    upload(&root, "DJI_02.MP4", &bytes)?;
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert!(watcher.tick(&mut db, dir.path(), None, Some(dir.path()))?);
    let original = db
        .studio_items()?
        .into_iter()
        .find(|i| i.path == "DJI_02.MP4")
        .unwrap();
    assert!(!db.needs_speech(original.id)?);
    upload(&root, "DJI_02.LRF", &bytes)?;
    watcher.discover(&db)?;
    watcher.discover(&db)?;
    assert!(watcher.tick(&mut db, dir.path(), None, None)?);
    assert_eq!(db.variants(original.id)?[0].status, "verified");
    assert!(!db.needs_speech(original.id)?);
    Ok(())
}

#[test]
fn rejected_roots_roll_back_and_unused_bindings_can_be_corrected() -> Result<()> {
    let (_dir, mut db, watcher) = card()?;
    let root = watcher.source.root.to_str().unwrap();
    db.queue_arrival("trip", "one.jpg", &"a".repeat(64))?;
    assert!(
        db.resume_inboxes(&[("other", "/new"), ("trip", "/wrong")])
            .is_err()
    );
    assert!(db.inbox("other").is_err());
    db.resume_inboxes(&[("other", "/typo")])?;
    db.resume_inboxes(&[("other", "/correct"), ("trip", root)])?;
    assert!(db.resume_inboxes(&[("trip", "/wrong")]).is_err());
    Ok(())
}

#[test]
fn restart_reclaims_only_registered_private_staging() -> Result<()> {
    let (dir, db, _watcher) = card()?;
    let cache = dir.path();
    let abandoned = cache.join(".tmp-inbox-owned");
    let unrelated = cache.join(".tmp-inbox-unrelated");
    fs::create_dir(&abandoned)?;
    fs::create_dir(&unrelated)?;
    for file in ["input.mov", "0.jpg", "0.mp4", "0.wav"] {
        fs::write(abandoned.join(file), b"private")?;
    }
    db.track_staging(cache.to_str().unwrap(), ".tmp-inbox-owned")?;
    drop(db);
    let db = Catalog::open(&cache.join("test.sqlite"))?;
    reclaim_staging(&db, cache)?;
    reclaim_staging(&db, cache)?;
    assert!(!abandoned.exists());
    assert!(unrelated.is_dir());
    Ok(())
}
