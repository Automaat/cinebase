use super::*;
use clap::Parser;
use std::sync::Mutex;

fn fixture() -> (tempfile::TempDir, PathBuf, Create) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("live.sqlite");
    Catalog::open(&db).unwrap();
    let cache = dir.path().join("cache");
    fs::create_dir_all(cache.join("edits/cut/captions")).unwrap();
    let job = Create {
        directory: dir.path().join("backups"),
        cache: Some(cache),
        keep: NonZeroUsize::new(1).unwrap(),
    };
    (dir, db, job)
}

#[test]
fn completed_backup_releases_lock_even_with_a_duplicated_descriptor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let acquire = || FileLock::acquire(File::open(dir.path()).unwrap());
    let lock = acquire()?;
    let duplicate = lock.0.try_clone()?;
    assert!(acquire().is_err());
    drop(lock);
    let _next = acquire()?;
    drop(duplicate);
    Ok(())
}

#[test]
fn studio_labels_and_relative_paths_round_trip_without_credentials() -> Result<()> {
    let (dir, path, job) = fixture();
    let cache = job.cache.as_ref().unwrap();
    let config = br#"{"caption_font":"fonts/a.ttf","luts":{"Secret Lagoon":"luts/a.cube"}}"#;
    let fonts = br#"[{"name":"A","path":"fonts/a.ttf"}]"#;
    fs::write(cache.join("director.json"), config)?;
    fs::write(cache.join("typefaces.json"), fonts)?;
    let archive = job.run(&path)?;
    let dest = dir.path().join("restore");
    restore(&archive, &dest)?;
    assert_eq!(fs::read(dest.join("cache/director.json"))?, config);
    assert_eq!(fs::read(dest.join("cache/typefaces.json"))?, fonts);
    fs::write(
        cache.join("director.json"),
        br#"{"caption_font":"https://user:pass@example.invalid/a.ttf"}"#,
    )?;
    assert!(job.run(&path).is_err());
    assert!(archive.is_file());
    Ok(())
}

#[test]
fn snapshot_is_pinned_before_another_connection_commits() -> Result<()> {
    let (dir, path, _) = fixture();
    let mut writer = Catalog::open(&path)?;
    let view = Catalog::read_view(&path)?;
    let trip = serde_json::from_value(json!({"name":"New trip","offset":0,"collections":[]}))?;
    writer.save_trip(&trip, None)?;
    let copy = dir.path().join("snapshot.sqlite");
    view.snapshot(&copy)?;
    assert!(Catalog::read_only(&copy)?.trips()?.is_empty());
    assert_eq!(writer.trips()?.len(), 1);
    Ok(())
}

#[test]
fn live_wal_and_project_metadata_round_trip_privately() -> Result<()> {
    let (dir, path, job) = fixture();
    let cache = job.cache.as_ref().unwrap();
    let mut db = Catalog::open(&path)?;
    let trip = serde_json::from_value(json!({"name":"Port","offset":0,"collections":[]}))?;
    db.save_trip(&trip, None)?;
    assert!(dir.path().join("live.sqlite-wal").metadata()?.len() > 32);
    let config = br#"{"caption_font":"/fonts/test.ttf"}"#;
    let edit = br#"{"version":1,"name":"Port","shots":[]}"#;
    let route = serde_json::to_vec(&json!({"correction_s":0,"segments":[[
        {"utc_ms":0,"x":0,"y":0},{"utc_ms":5000,"x":1,"y":2}
    ]],"animation":{"at_frame":0,"frames":60}}))?;
    fs::write(cache.join("edits/cut/route.json"), &route)?;
    fs::write(cache.join("director.json"), config)?;
    fs::write(cache.join("edits/cut/edit.json"), edit)?;
    fs::write(cache.join("edits/cut/choice.json"), br#""a""#)?;
    fs::write(cache.join("edits/cut/captions/cues.json"), b"[]")?;
    let tracks =
        r#"{"pl":[{"start":0,"end":30,"text":"Łódź"}],"en":[{"start":0,"end":30,"text":"Boat"}]}"#;
    fs::write(cache.join("edits/cut/tracks.json"), tracks)?;
    for name in [
        ".env",
        "credentials.json",
        "edits/cut/vertical.mp4",
        "raw.ARW",
        "1.jpg",
    ] {
        fs::write(cache.join(name), "synthetic-private-data")?;
    }
    let archive = job.run(&path)?;
    assert!(
        !fs::read(&archive)?
            .windows(22)
            .any(|s| s == b"synthetic-private-data")
    );
    let mut changed = db.trips()?.remove(0);
    changed.name = "Later".into();
    db.save_trip(&changed, None)?;
    let dest = dir.path().join("recovered");
    restore(&archive, &dest)?;
    let copy = dest.join(DATABASE);
    assert_eq!(Catalog::read_only(&copy)?.trips()?[0].name, "Port");
    assert_eq!(db.trips()?[0].name, "Later");
    assert_eq!(fs::read(dest.join("cache/director.json"))?, config);
    assert_eq!(fs::read(dest.join("cache/edits/cut/edit.json"))?, edit);
    assert_eq!(fs::read(dest.join("cache/edits/cut/route.json"))?, route);
    assert_eq!(
        fs::read(dest.join("cache/edits/cut/choice.json"))?,
        br#""a""#
    );
    assert!(dest.join("cache/edits/cut/captions/cues.json").is_file());
    assert_eq!(
        fs::read_to_string(dest.join("cache/edits/cut/tracks.json"))?,
        tracks
    );
    assert!(!dest.join("cache/edits/cut/vertical.mp4").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [
            &archive,
            &dest,
            &copy,
            &dest.join("cache/edits/cut"),
            &dest.join("cache/edits/cut/route.json"),
            &dest.join("cache/edits/cut/tracks.json"),
            &dest.join("cache/director.json"),
        ] {
            assert_eq!(path.metadata()?.permissions().mode() & 0o077, 0);
        }
    }
    for (name, data) in [
        ("route.json", route.as_slice()),
        ("tracks.json", tracks.as_bytes()),
    ] {
        assert!(!metadata::allowed(&format!("cache/edits/../{name}")));
        assert!(!metadata::allowed(&format!(
            "cache/edits/cut/captions/{name}"
        )));
        let file = cache.join("edits/cut").join(name);
        let mut invalid: serde_json::Value = serde_json::from_slice(data)?;
        invalid["lat"] = json!(12.345678);
        fs::write(&file, serde_json::to_vec(&invalid)?)?;
        assert!(job.run(&path).is_err());
        assert!(archive.is_file());
        fs::write(file, data)?;
    }
    Ok(())
}

#[test]
fn restore_rejects_live_existing_and_damaged_destinations() -> Result<()> {
    let (dir, path, job) = fixture();
    let live = Catalog::open(&path)?;
    let archive = job.run(&path)?;
    let before = fs::read(&path)?;
    for destination in [dir.path(), path.as_path(), job.cache.as_deref().unwrap()] {
        assert!(restore(&archive, destination).is_err());
    }
    let dest = dir.path().join("new");
    let mut bytes = fs::read(&archive)?;
    let offset = bytes
        .windows(15)
        .position(|s| s == b"SQLite format 3")
        .unwrap();
    bytes[offset] ^= 1;
    fs::write(&archive, &bytes)?;
    assert!(restore(&archive, &dest).is_err());
    fs::write(&archive, &bytes[..100])?;
    assert!(restore(&archive, &dest).is_err());
    assert!(!dest.exists());
    assert_eq!(before, fs::read(&path)?);
    assert!(live.trips()?.is_empty());
    assert!(!metadata::allowed("cache/edits/../edit.json"));
    assert!(!metadata::allowed("/cache/director.json"));
    Ok(())
}

#[test]
#[cfg(unix)]
fn backup_unlocks_while_a_child_still_holds_a_duplicate() -> Result<()> {
    let root = tempfile::tempdir()?;
    let acquire = || FileLock::acquire(File::open(root.path()).unwrap());
    let guard = acquire()?;
    let inherited = guard.0.try_clone()?;
    assert!(acquire().is_err());
    drop(guard);
    let next = acquire()?;
    drop(inherited);
    assert!(acquire().is_err());
    drop(next);
    Ok(())
}

#[test]
fn clock_rollback_preserves_the_interval_and_reports_real_history() -> Result<()> {
    let (_dir, path, mut job) = fixture();
    job.keep = NonZeroUsize::new(7).unwrap();
    let current = job.run(&path)?;
    let mut manifest = Manifest::read(&mut ZipArchive::new(File::open(&current)?)?)?;
    let last = manifest.timestamp();
    manifest.created_ns += 3 * 86400 * 1_000_000_000;
    let future = Create::publish(&job.directory, &path, job.cache.as_deref(), manifest)?;
    let status = Mutex::new(Status::default());
    for _ in 0..6 {
        let (archive, timestamp) = job.update(&path, Some((86400, &status)))?;
        assert_eq!(archive, current);
        assert_eq!(timestamp, last);
        assert_eq!(status.lock().unwrap().report()["lastSuccess"], last);
    }
    assert_eq!(fs::read_dir(&job.directory)?.count(), 2);
    fs::remove_file(current)?;
    let (fresh, _) = job.update(&path, Some((86400, &status)))?;
    assert_ne!(fresh, future.canonicalize()?);
    assert!(fresh.is_file());
    assert_eq!(job.update(&path, Some((86400, &status)))?.0, fresh);
    Ok(())
}

#[test]
fn scheduling_retention_and_failed_publication_are_scoped() -> Result<()> {
    let (dir, path, job) = fixture();
    let status = Mutex::new(Status::default());
    let first = job.update(&path, Some((3600, &status)))?.0;
    let resumed = job.update(&path, Some((3600, &status)))?.0;
    assert_eq!(first, resumed);
    let report = status.lock().unwrap().report();
    assert!(report["ageSeconds"].is_number() && report["lastSuccess"].is_number());
    assert!(!report.to_string().contains("live.sqlite"));
    let other = dir.path().join("other.sqlite");
    Catalog::open(&other)?;
    let unrelated = job.run(&other)?;
    let unknown = job.directory.join("unknown.cinebase.zip");
    fs::write(&unknown, "keep")?;
    let config = job.cache.as_ref().unwrap().join("director.json");
    fs::write(
        &config,
        br#"{"caption_font":"/test.ttf","api_key":"secret"}"#,
    )?;
    assert!(job.run(&path).is_err());
    assert!(first.is_file());
    fs::remove_file(config)?;
    let next = job.run(&path)?;
    assert!(next.is_file() && !first.exists());
    assert!(unrelated.is_file() && unknown.is_file());
    let missing = dir.path().join("missing.sqlite");
    assert!(job.run(&missing).is_err());
    assert!(!missing.exists());
    Ok(())
}

#[test]
fn schedule_is_opt_in_and_cannot_disable_retention_safety() {
    assert!(crate::Cli::try_parse_from(["cinebase", "studio"]).is_ok());
    assert!(crate::Cli::try_parse_from(["cinebase", "studio", "--backup-dir", "folder"]).is_ok());
    assert!(crate::Cli::try_parse_from(["cinebase", "backup", "folder", "--keep", "0"]).is_err());
    assert!(
        crate::Cli::try_parse_from([
            "cinebase",
            "studio",
            "--backup-dir",
            "folder",
            "--backup-hours",
            "0"
        ])
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_and_public_storage() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (dir, path, job) = fixture();
    let archive = job.run(&path)?;
    let link = dir.path().join("link");
    symlink(dir.path(), &link)?;
    assert!(restore(&archive, &link).is_err());
    symlink(&path, job.cache.as_ref().unwrap().join("director.json"))?;
    assert!(job.run(&path).is_err());
    fs::remove_file(job.cache.as_ref().unwrap().join("director.json"))?;
    fs::set_permissions(&job.directory, fs::Permissions::from_mode(0o755))?;
    assert!(job.run(&path).is_err());
    assert!(archive.is_file());
    Ok(())
}
