use super::*;
use crate::studio::tests::test_studio;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::Arc,
};

fn at(hour: u8) -> ZonedDateTime {
    format!("2026-03-29T{hour:02}:00[Europe/Warsaw]")
        .parse()
        .unwrap()
}

#[test]
fn rejects_remote_endpoints_and_observes_quiet_boundaries() {
    for invalid in [
        "0/x",
        "80/",
        "80/foo/bar",
        "80/a?x",
        "80/@host",
        "host:80/topic",
    ] {
        assert!(invalid.parse::<Relay>().is_err());
    }
    for invalid in ["8-8", "24-07", "22-25", "-1-07", "daily"] {
        assert!(invalid.parse::<Quiet>().is_err());
    }
    let afternoon = "13-16".parse::<Quiet>().unwrap();
    assert!(afternoon.contains(13));
    assert!(!afternoon.contains(16));
    let overnight = "22-07".parse::<Quiet>().unwrap();
    assert!(overnight.contains(22) && overnight.contains(0));
    assert!(!overnight.contains(7));
}

#[test]
fn daily_delivery_retries_and_resumes_without_private_data() -> Result<()> {
    let (_dir, mut app) = test_studio();
    let db = Catalog::open(&app.path)?;
    assert!(matches!(tick(&app, &db, &at(12))?, Delivery::Disabled));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let target = format!("{}/test", listener.local_addr()?.port());
    Arc::get_mut(&mut app)
        .unwrap()
        .options
        .notifications
        .push_ntfy = Some(target.parse().unwrap());
    assert!(matches!(tick(&app, &db, &at(12))?, Delivery::Waiting));
    db.inbox_health("card", false)?;
    assert!(matches!(tick(&app, &db, &at(6))?, Delivery::Quiet));
    let send = |db: &Catalog, time: &ZonedDateTime, status: &str| {
        std::thread::scope(|scope| {
            let response = scope.spawn(|| {
                let start = std::time::Instant::now();
                let mut client = loop {
                    if let Ok((stream, _)) = listener.accept() {
                        break stream;
                    }
                    assert!(start.elapsed() < Duration::from_secs(5), "missing push");
                    std::thread::sleep(Duration::from_millis(5));
                };
                client.set_nonblocking(false).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&client);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut headers).unwrap() > 0);
                }
                assert!(headers.starts_with("POST /test HTTP/1.1\r\n"));
                assert!(
                    headers
                        .to_lowercase()
                        .contains(&format!("content-length: {}\r\n", MESSAGE.len()))
                );
                let mut body = vec![0; MESSAGE.len()];
                reader.read_exact(&mut body).unwrap();
                assert_eq!(body, MESSAGE.as_bytes());
                for secret in ["Coast", "take.mp4", "card", "/private", "12.345678"] {
                    assert!(!headers.contains(secret) && !MESSAGE.contains(secret));
                }
                write!(
                    client,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            });
            let result = tick(&app, db, time);
            response.join().unwrap();
            result
        })
    };
    assert!(send(&db, &at(7), "503 Unavailable").is_err());
    send(&db, &at(8), "200 OK")?;
    drop(db);
    let reopened = Catalog::open(&app.path)?;
    assert!(matches!(tick(&app, &reopened, &at(9))?, Delivery::Sent));
    reopened.inbox_health("card", true)?;
    send(&reopened, &at(10), "200 OK")?;
    send(&reopened, &at(10).tomorrow()?, "200 OK")?;
    Ok(())
}

#[tokio::test]
async fn inbox_keeps_coverage_and_jobs_when_disconnected() -> Result<()> {
    let (_dir, app) = test_studio();
    let db = Catalog::open(&app.path)?;
    db.inbox_health("card", false)?;
    let job = db.claim_arrival("card")?.unwrap();
    db.fail_arrival(job.id, false)?;
    let result = list(State(app.clone())).await.unwrap().0;
    assert_eq!(result["delivery"], "disabled");
    assert_eq!(result["groups"][0]["events"], 1);
    assert_eq!(result["groups"][0]["jpeg"], 0);
    assert_eq!(result["groups"][0]["broll"], 1);
    assert_eq!(result["backup"]["ageSeconds"], Value::Null);
    let imports = &result["groups"][1]["sources"][0]["imports"];
    assert_eq!(imports["failed"], 1);
    assert_eq!(imports["online"], false);
    for secret in [
        "take.mp4",
        "12.345678",
        "/private",
        "hidden-path",
        "inactive",
    ] {
        assert!(!result.to_string().contains(secret));
    }
    db.inbox_health("card", true)?;
    db.control_arrival("card", job.id, true)?;
    let resumed = list(State(app)).await.unwrap().0;
    let imports = &resumed["groups"][1]["sources"][0]["imports"];
    assert_eq!(imports["failed"], 0);
    assert_eq!(imports["online"], true);
    Ok(())
}
