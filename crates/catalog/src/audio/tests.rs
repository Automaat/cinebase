use super::*;
use crate::{ManifestFile, inventory, scan};
use sha2::{Digest, Sha256};
use signal::{Analyzer, RATE};
use std::{fs, process::Command};

fn assess(mut signal: impl FnMut(f32) -> f32) -> Assessment {
    let samples: Vec<_> = (0..RATE)
        .map(|i| [signal(i as f32 / RATE as f32), 0.])
        .collect();
    Analyzer::new()
        .window(0, samples.as_flattened(), 2)
        .assessment
}

fn tone(t: f32, hz: f32) -> f32 {
    (std::f32::consts::TAU * hz * t).sin()
}

fn speech(t: f32) -> f32 {
    (0.15 + 0.10 * tone(t, 3.)) * (tone(t, 220.) + 0.7 * tone(t, 440.) + 0.4 * tone(t, 880.))
}

fn dialogue(scores: &[f32]) -> Report {
    let windows = scores
        .iter()
        .enumerate()
        .map(|(i, &score)| Window {
            start_ms: i as i64 * 1000,
            end_ms: (i as i64 + 1) * 1000,
            assessment: Assessment {
                speech: Speech::Likely,
                clarity: Some(score),
                uncertain: false,
                reasons: if score < 1.0 {
                    vec![Reason::Noise]
                } else {
                    vec![]
                },
            },
        })
        .collect();
    Report::summarize(windows, None)
}

#[test]
fn spoken_ranges_weight_only_the_overlap_and_require_coverage() {
    let mut report = dialogue(&[0.6, 1., 0.6]);
    let middle = report.excerpt(1000, 2000);
    assert_eq!(middle.clarity, Some(1.));
    assert!(middle.reasons.is_empty());
    let overlap = report.excerpt(750, 1500);
    let worst = overlap.worst.unwrap();
    assert_eq!((worst.start_ms, worst.end_ms), (750, 1000));
    assert_eq!(overlap.reasons, [Reason::Noise]);
    assert!((overlap.clarity.unwrap() - 0.866667).abs() < 0.00001);
    assert!(report.excerpt(500, 3001).clarity.is_none());
    report.windows[1].assessment.uncertain = true;
    assert!(report.excerpt(500, 1500).clarity.is_none());
    assert_eq!(report.excerpt(0, 1000).clarity, Some(0.6));
    report.windows[1].assessment.uncertain = false;
    report.windows[1].assessment.speech = Speech::Unknown;
    assert!(report.excerpt(500, 1500).clarity.is_none());
}

#[test]
fn culls_reconsider_only_equivalent_spoken_ranges_without_overwriting_choices() -> Result<()> {
    use crate::{CullDecision, CullFlag, Recommendation, Trip};
    let mut db = Catalog::open(":memory:".as_ref())?;
    db.import(
        "camera",
        &inventory(b"10\0a.mp4\x0010\0b.mp4\x0010\0c.mp4\0".as_slice())?,
    )?;
    let mut trip = Trip {
        id: 0,
        version: 0,
        name: "Test".into(),
        offset: 0,
        cover: None,
        collections: ["camera".to_owned()].into(),
    };
    trip.id = db.save_trip(&trip, None)?;
    trip.version = 1;
    let row = |asset, quote: &str| Recommendation {
        asset,
        moment: asset,
        scene: String::new(),
        start_ms: 1000,
        end_ms: 2000,
        score: 90 - asset as u8,
        flag: if asset == 1 {
            CullFlag::Best
        } else {
            CullFlag::Alternative
        },
        group: 1,
        reason: "visual".into(),
        speech: true,
        quote: quote.into(),
        highlight: asset == 1,
    };
    let words = "Time to board the boat.";
    let mut rows = [row(1, words), row(2, words), row(3, "We left the harbour.")];
    db.publish_culls(&trip, &rows)?;
    let leader = |db: &Catalog| -> Result<_> {
        Ok(db
            .culls(trip.id)?
            .into_iter()
            .find(|r| r.effective() == CullFlag::Best)
            .unwrap())
    };
    assert_eq!(leader(&db)?.info.asset, 1);
    let decide = |db: &Catalog, asset, decision| -> Result<()> {
        let version = db
            .culls(trip.id)?
            .into_iter()
            .find(|row| row.info.asset == asset)
            .unwrap()
            .version;
        db.decide_cull(&CullDecision {
            trip: trip.id,
            asset,
            version,
            decision,
        })
    };
    decide(&db, 1, Some(CullFlag::Best))?;
    for (asset, scores) in [(1, [1., 0.6, 1.]), (2, [0.6, 0.8, 0.6]), (3, [1., 1., 1.])] {
        Measurement {
            identity: Some(format!("synthetic-{asset}")),
            report: dialogue(&scores),
        }
        .save(&db.0, asset)?;
    }
    assert_eq!(leader(&db)?.info.asset, 1);
    decide(&db, 1, None)?;
    decide(&db, 1, Some(CullFlag::Reject))?;
    assert_eq!(leader(&db)?.info.asset, 2);
    assert!(leader(&db)?.info.highlight);
    decide(&db, 1, None)?;
    decide(&db, 2, Some(CullFlag::Best))?;
    let confirmed = db.culls(trip.id)?;
    assert_eq!(confirmed[0].effective(), CullFlag::Alternative);
    assert_eq!(confirmed[1].effective(), CullFlag::Best);
    assert!(confirmed[1].info.highlight && !confirmed[0].info.highlight);
    decide(&db, 2, None)?;
    let pick = leader(&db)?;
    assert_eq!(pick.info.asset, 2);
    assert!(pick.info.highlight && pick.info.reason.contains("1000–2000 ms"));
    assert_eq!(pick.audio.unwrap().clarity, Some(0.8));
    assert_eq!(db.culls(trip.id)?.len(), 3);
    db.decide_cull(&CullDecision {
        trip: trip.id,
        asset: 2,
        version: pick.version,
        decision: Some(CullFlag::Reject),
    })?;
    assert_eq!(leader(&db)?.info.asset, 1);
    let rejected = &db.culls(trip.id)?[1];
    assert_eq!(rejected.effective(), CullFlag::Reject);
    db.decide_cull(&CullDecision {
        trip: trip.id,
        asset: 2,
        version: rejected.version,
        decision: None,
    })?;
    assert_eq!(leader(&db)?.info.asset, 2);
    db.0.execute("UPDATE audio_quality SET version=0 WHERE file=2", [])?;
    assert_eq!(leader(&db)?.info.asset, 1);
    assert!(db.culls(trip.id)?[1].audio.is_none());
    db.0.execute("UPDATE audio_quality SET version=? WHERE file=2", [VERSION])?;
    rows[1].speech = false;
    db.publish_culls(&trip, &rows)?;
    assert_eq!(leader(&db)?.info.asset, 1);
    Ok(())
}

#[test]
fn leading_silence_is_not_voice_modulation() {
    let steady = assess(|t| {
        if t < 0.5 {
            0.
        } else {
            0.3 * (tone(t, 350.) + tone(t, 440.))
        }
    });
    assert_eq!(steady.speech, Speech::Unknown);
    assert_eq!(steady.clarity, None);
}

#[test]
fn silent_subframe_tail_preserves_absence_of_speech() {
    let mut analyzer = Analyzer::new();
    let windows = vec![
        analyzer.window(0, &vec![0.; RATE], 1),
        analyzer.window(1000, &vec![0.; RATE / 20], 1),
    ];
    let report = Report::summarize(windows, None);
    assert_eq!(report.summary.end_ms, 1050);
    assert_eq!(report.summary.assessment.speech, Speech::Absent);
    assert_eq!(report.summary.assessment.reasons, [Reason::Silence]);
}

#[test]
fn separates_speech_ambience_and_interference() {
    let clean = assess(speech);
    assert_eq!(clean.speech, Speech::Likely);
    assert_eq!(clean.clarity, Some(1.));
    assert!(!clean.uncertain);
    let room = assess(|t| 0.05 * tone(t, 650.));
    assert_eq!(room.speech, Speech::Unknown);
    assert!(room.uncertain && room.clarity.is_none());
    let silence = assess(|_| 0.);
    assert_eq!(silence.speech, Speech::Absent);
    assert_eq!(silence.reasons, [Reason::Silence]);
    assert!(silence.clarity.is_none());
    for hz in [50., 60., 100., 120.] {
        let hum = assess(|t| speech(t) + 0.18 * tone(t, hz));
        assert_eq!(hum.reasons, [Reason::Hum], "{hz} Hz");
        assert!(hum.clarity.unwrap() < 1.);
    }
    let wind = assess(|t| speech(t) + 0.25 * tone(t, 35.) + 0.13 * tone(t, 85.));
    assert!(wind.reasons.contains(&Reason::Wind));
    assert!(!wind.reasons.contains(&Reason::Hum));
    let clipped = assess(|t| (speech(t) * 6.).clamp(-1., 1.));
    assert!(clipped.reasons.contains(&Reason::Clipping));
    let mut seed = 41_u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as f32 / u32::MAX as f32 - 0.5) * 0.48
    };
    let steady = assess(|t| speech(t) + noise());
    assert!(steady.reasons.contains(&Reason::Noise));
    let transient = assess(|t| if t < 0.3 { noise() } else { speech(t) });
    assert!(!transient.reasons.contains(&Reason::Noise));
}

#[test]
fn legacy_catalog_and_unavailable_sources_stay_unknown() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("db");
    let mut db = Catalog::open(&path)?;
    db.import("trip", &inventory(&b"100\0a.mp4\0"[..])?)?;
    db.tag(1, "manual")?;
    db.0.execute_batch("DROP TABLE audio_quality")?;
    drop(db);
    assert!(Catalog::read_only(&path)?.audio_quality(1)?.is_none());
    let mut db = Catalog::open(&path)?;
    assert!(db.audio_quality(1)?.is_none());
    let report = db.analyze_audio(d.path(), 1)?;
    assert_eq!(report.summary.assessment.reasons, [Reason::Unavailable]);
    assert!(report.summary.assessment.uncertain);
    assert!(report.summary.assessment.clarity.is_none());
    fs::write(d.path().join("a.mp4"), b"partial")?;
    assert_eq!(
        db.analyze_audio(d.path(), 1)?.summary.assessment.reasons,
        [Reason::Changed]
    );
    assert_eq!(db.get(1)?.tags, "manual");
    Ok(())
}

#[test]
fn center_only_audio_survives_decoding() -> Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    for layout in ["4.0", "5.1"] {
        let path = dir.path().join(format!("{layout}.mov"));
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=black:s=32x32:d=1",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=50:duration=1",
                    "-af",
                    &format!("pan={layout}|c2=c0"),
                    "-c:v",
                    "mpeg4",
                    "-c:a",
                    "pcm_s16le",
                ])
                .arg(&path)
                .status()?
                .success()
        );
        let report = decode::analyze(&path, false)?;
        assert_eq!(report.summary.end_ms, 1000);
        assert!(report.summary.assessment.reasons.contains(&Reason::Hum));
        assert_ne!(report.windows[0].assessment.speech, Speech::Absent);
    }
    Ok(())
}

#[test]
fn prepared_recordings_reuse_only_current_renditions_and_versions() -> Result<()> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = Catalog::open(&root.join("db"))?;
    let movie = root.join("a.mov");
    let generate = |path: &Path, hz: u32| -> Result<()> {
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=black:s=32x32:r=10:d=2.5",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("aevalsrc=if(lt(t\\,1)\\,0\\,0.3*sin(2*PI*{hz}*t)):s=16000:d=2.5"),
                    "-c:v",
                    "mpeg4",
                    "-c:a",
                    "pcm_s16le",
                    "-f",
                    "mov",
                    "-y"
                ])
                .arg(path)
                .status()?
                .success()
        );
        Ok(())
    };
    generate(&movie, 50)?;
    let original = fs::read(&movie)?;
    let import = |db: &mut Catalog| -> Result<()> {
        let mut entries = scan(root)?;
        db.prepare_audio(root, &mut entries)?;
        db.import("trip", &entries)?;
        Ok(())
    };
    import(&mut db)?;
    let report = db.audio_quality(1)?.unwrap();
    assert_eq!(report.summary.end_ms, 2500);
    assert_eq!(report.windows.len(), 3);
    assert_eq!(report.windows[0].assessment.reasons, [Reason::Silence]);
    assert_eq!(report.windows[1].start_ms, 1000);
    assert!(report.windows[1].assessment.reasons.contains(&Reason::Hum));
    assert_eq!(report.windows[2].end_ms, 2500);
    db.tag(1, "keep")?;
    import(&mut db)?;
    assert_eq!(db.audio_quality(1)?.unwrap(), report);
    assert_eq!(db.counts(None)?.videos, 1);
    assert_eq!(fs::read(&movie)?, original);
    db.0.execute("UPDATE audio_quality SET version=0,report='{}'", [])?;
    assert!(db.audio_quality(1)?.is_none());
    assert_eq!(db.analyze_audio(root, 1)?, report);
    generate(&movie, 600)?;
    assert_eq!(fs::metadata(&movie)?.len(), original.len() as u64);
    import(&mut db)?;
    assert!(
        !db.audio_quality(1)?
            .unwrap()
            .summary
            .assessment
            .reasons
            .contains(&Reason::Hum)
    );
    assert_eq!(db.get(1)?.tags, "keep");
    let proxy = root.join("a.LRF");
    fs::write(&proxy, &original)?;
    let file = ManifestFile {
        path: "a.LRF".into(),
        bytes: original.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&original)),
    };
    let job = db.enqueue("trip", root, &[file])?;
    db.work(job.id)?;
    db.work(job.id)?;
    db.prefer(1, Some("a.LRF"))?;
    assert_eq!(db.audio_quality(1)?.unwrap(), report);
    db.prefer(1, None)?;
    assert_ne!(db.audio_quality(1)?.unwrap(), report);
    fs::remove_file(movie)?;
    assert!(db.analyze_audio(root, 1)?.summary.assessment.uncertain);
    assert!(db.audio_quality(1)?.unwrap().windows.is_empty());
    Ok(())
}
