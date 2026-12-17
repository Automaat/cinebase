use cinebase_catalog::{Catalog, Moment, inventory};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn stdio_search_is_bounded_and_offline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offline.db");
    let mut db = Catalog::open(&path).unwrap();
    let mut files =
        inventory(concat!("10\0first.jpg\0", "10\0second.mp4\0", "20\0large.jpg\0").as_bytes())
            .unwrap();
    files[0].metadata = Some(cinebase_catalog::Metadata {
        gps: Some([12.345678, 56.789123]),
        ..Default::default()
    });
    let measured = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=50:duration=2",
            "-c:a",
            "aac",
        ])
        .arg(dir.path().join("second.mp4"))
        .status()
        .is_ok_and(|s| s.success());
    if measured {
        let bytes = dir.path().join("second.mp4").metadata().unwrap().len();
        files[1] = inventory(format!("{bytes}\0second.mp4\0").as_bytes())
            .unwrap()
            .remove(0);
        db.prepare_audio(dir.path(), &mut files).unwrap();
    }
    db.import("trip", &files).unwrap();
    let trip = db
        .save_trip(
            &cinebase_catalog::Trip {
                id: 0,
                version: 0,
                name: "Coast".into(),
                offset: 0,
                cover: None,
                collections: ["trip".into()].into(),
            },
            None,
        )
        .unwrap();
    db.tag(3, &"x".repeat(65536)).unwrap();
    for id in 1..=2 {
        db.replace_moments(
            id,
            "model",
            &[Moment {
                start_ms: 0,
                end_ms: id,
                labels: "jasny".into(),
                transcript: String::new(),
                embedding: vec![id as f32, 1.],
                preview: vec![1, 2, 3],
            }],
        )
        .unwrap();
    }
    db.set_speech(
        2,
        &[cinebase_catalog::Cue {
            start_ms: 0,
            end_ms: 2,
            text: "hello".into(),
        }],
    )
    .unwrap();
    db.suggest_labels(trip, "model", |prompt| {
        Ok(if prompt.contains("puffin") {
            vec![1., 1.]
        } else {
            vec![-1., 0.]
        })
    })
    .unwrap();
    let index = db.trip_events(trip).unwrap();
    db.edit_event(
        trip,
        &index.revision,
        2,
        cinebase_catalog::events::EventEdit::Label {
            kind: cinebase_catalog::events::labels::LabelKind::Place,
            value: Some("góry".into()),
        },
    )
    .unwrap();
    drop(db);

    let mut child = Command::new(env!("CARGO_BIN_EXE_cinebase"))
        .arg("--db")
        .arg(path)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut request = |id: i32, method: &str, params: Value| {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = id.into();
        }
        writeln!(input, "{msg}").unwrap();
        if id == 0 {
            return Value::Null;
        }
        let response = lines.next().unwrap().unwrap();
        assert!(response.len() < 70000);
        serde_json::from_str::<Value>(&response).unwrap()
    };
    let init = request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"offline","version":"1"}}),
    );
    assert!(init["result"]["capabilities"]["tools"].is_object());
    request(0, "notifications/initialized", json!({}));
    let list = request(2, "tools/list", json!({}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 7);
    let mut call = |name: &str, arguments: Value| {
        let result = request(3, "tools/call", json!({"name":name,"arguments":arguments}));
        if result.get("error").is_some() || result["result"]["isError"] == true {
            return Value::Null;
        }
        if name == "context" {
            return result["result"]["content"][1].clone();
        }
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(call("cull_selects", json!({}))[0]["id"], trip);
    let first = call("trip_events", json!({"trip":trip,"limit":1}));
    assert_eq!(first["sources"].as_array().unwrap().len(), 1);
    assert_eq!(first["sources"][0]["asset"], 1);
    assert!(!first.to_string().contains("12.345678"));
    assert!(!first.to_string().contains("first.jpg"));
    assert!(!first.to_string().contains("maskonur"));
    assert!(first["sources"][0]["place"].is_null());
    assert_eq!(
        call("trip_events", json!({"trip":trip,"label":"maskonur"}))["sources"],
        json!([])
    );
    let matched = call("trip_events", json!({"trip":trip,"label":"GÓR","limit":1}));
    assert_eq!(matched["sources"][0]["asset"], 2);
    assert_eq!(matched["sources"][0]["labels"], json!(["góry"]));
    assert_eq!(
        call(
            "trip_events",
            json!({"trip":trip,"label":"góry","offset":1})
        )["sources"],
        json!([])
    );
    let second = call("trip_events", json!({"trip":trip,"limit":1,"offset":1}));
    assert_eq!(second["sources"][0]["quote"]["text"], "hello");
    assert!(call("insights", json!({"asset_id":1}))["audio"].is_null());
    if measured {
        let page = call("insights", json!({"asset_id":2,"limit":1,"offset":1}));
        assert_eq!(page["audio"]["windows"].as_array().unwrap().len(), 1);
        assert_eq!(page["audio"]["windows"][0]["start_ms"], 1000);
        assert!(page["audio"].get("identity").is_none());
        assert_eq!(second["sources"][0]["audio"]["end_ms"], 2);
        assert!(second["sources"][0]["audio"]["clarity"].is_null());
    }
    assert!(call("insights", json!({"asset_id":999})).is_null());
    assert!(call("insights", json!({"asset_id":2,"root":"/"})).is_null());
    for args in [
        json!({"trip":999}),
        json!({"trip":trip,"limit":11}),
        json!({"trip":trip,"offset":10001}),
        json!({"trip":trip,"gps":true}),
        json!({"trip":trip,"label":" "}),
        json!({"trip":trip,"label":"a".repeat(81)}),
    ] {
        assert!(call("trip_events", args).is_null());
    }
    assert!(call("cull_selects", json!({"trip":999})).is_null());
    assert_eq!(
        call("search", json!({"query":"","offset":1,"limit":1}))[0]["id"],
        2
    );
    assert_eq!(
        call("search_moments", json!({"query":"jasny","limit":1}))[0]["moment_id"],
        1
    );
    assert_eq!(call("context", json!({"moment_id":1}))["data"], "AQID");
    assert_eq!(call("similar", json!({"moment_id":1}))[0]["asset_id"], 2);
    assert_eq!(
        call("insights", json!({"asset_id":2}))["speech"][0]["text"],
        "hello"
    );
    assert!(call("insights", json!({"asset_id":2,"limit":100})).is_null());
    for args in [
        json!({"query":"","limit":11}),
        json!({"query":"","offset":10001}),
        json!({"query":"","path":"/"}),
        json!({"query":"large"}),
        json!({"query":"","kind":"invalid"}),
    ] {
        assert!(call("search", args).is_null());
    }
    assert!(call("context", json!({"moment_id":999})).is_null());
    assert!(call("tag", json!({"id":1,"tags":"bad"})).is_null());
    drop(input);
    assert!(child.wait().unwrap().success());
}
