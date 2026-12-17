use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn proxy_indexing_preserves_the_offline_originals_audio() -> anyhow::Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let original = tmp.path().join("clip.MP4");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=32x32:d=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=50:duration=2",
                "-c:v",
                "mpeg4",
            ])
            .arg(&original)
            .status()?
            .success()
    );
    fs::copy(&original, tmp.path().join("clip.LRF"))?;
    let run = |args: &[&str]| -> anyhow::Result<serde_json::Value> {
        let out = Command::new(env!("CARGO_BIN_EXE_cinebase"))
            .current_dir(tmp.path())
            .args(["--db", "test.sqlite"])
            .args(args)
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    run(&["scan", "trip", "."])?;
    let report = run(&["audio-quality", "1"])?;
    assert!(report["summary"]["end_ms"].as_i64().unwrap() >= 1900);
    fs::remove_file(original)?;
    run(&["analyze", ".", "1", "--proxy"])?;
    assert_eq!(run(&["audio-quality", "1"])?, report);
    Ok(())
}

#[test]
fn failed_import_keeps_previous_results_and_review_is_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let run = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cinebase"));
        cmd.current_dir(tmp.path()).args(["--db", "test.sqlite"]);
        cmd
    };
    fs::write(tmp.path().join("one.HIF"), [1]).unwrap();
    assert!(
        run()
            .args(["scan", "trip", "."])
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut child = run()
        .args(["import", "trip"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"42\0two.MOV\0incomplete")
        .unwrap();
    assert!(!child.wait().unwrap().success());
    let search = run().args(["search", "--kind", "photo"]).output().unwrap();
    let hits: serde_json::Value = serde_json::from_slice(&search.stdout).unwrap();
    assert_eq!(hits[0]["path"], "one.HIF");
    let stats = run().arg("stats").output().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stats.stdout).unwrap()["videos"],
        0
    );

    fs::remove_file(tmp.path().join("one.HIF")).unwrap();
    assert!(
        run()
            .args(["tag", "1", "<script>alert(1)</script>"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let args = ["review", "trip", ".", "sheet.html", "1"];
    let result = run().args(args).output().unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["unavailable"][0], 1);
    let html = fs::read_to_string(tmp.path().join("sheet.html")).unwrap();
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;"));
    assert!(!run().args(args).output().unwrap().status.success());
}

#[cfg(unix)]
#[test]
fn references_cannot_escape_the_review_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("media");
    fs::create_dir(&root).unwrap();
    let sample = root.join("one.jpg");
    fs::write(&sample, b"dummy").unwrap();
    let cmd = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cinebase"));
        c.current_dir(tmp.path()).args(["--db", "lib.db"]);
        c
    };
    assert!(
        cmd()
            .args(["scan", "a", "media"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let outside = tmp.path().join("outside.jpg");
    fs::rename(&sample, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &sample).unwrap();
    let r = cmd()
        .args(["review", "a", "media", "review.html", "1"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&r.stderr).contains("outside media root"));
}
