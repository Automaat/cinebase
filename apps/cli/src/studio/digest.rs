use super::{App, Catalog, Json, State, Value, Web, failed, json};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::digest::Imports;
use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, str::FromStr, time::Duration};

#[cfg(test)]
mod tests;

#[derive(Default, clap::Args)]
pub(super) struct Notifications {
    /// Opt in to a local ntfy listener on 127.0.0.1 (PORT/TOPIC)
    #[arg(long)]
    push_ntfy: Option<Relay>,
    /// Silence push between these Studio host hours (default 22-07)
    #[arg(long, requires = "push_ntfy")]
    quiet_hours: Option<Quiet>,
}

#[derive(Clone)]
struct Relay(String);

impl FromStr for Relay {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = "expected PORT/TOPIC for a private loopback ntfy listener";
        let (port, topic) = value.split_once('/').ok_or(invalid)?;
        let port = port.parse::<std::num::NonZeroU16>().map_err(|_| invalid)?;
        if !(1..=64).contains(&topic.len())
            || !topic
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(invalid);
        }
        Ok(Self(format!("http://127.0.0.1:{port}/{topic}")))
    }
}

#[derive(Clone, Copy)]
struct Quiet(i8, i8);

impl FromStr for Quiet {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = "expected two distinct hours from 00 to 23, e.g. 22-07";
        let (a, b) = value.split_once('-').ok_or(invalid)?;
        let hour = |s: &str| {
            s.parse::<i8>()
                .ok()
                .filter(|h| (0..24).contains(h))
                .ok_or(invalid)
        };
        let range = Self(hour(a)?, hour(b)?);
        if range.0 == range.1 {
            return Err(invalid);
        }
        Ok(range)
    }
}

impl Quiet {
    fn contains(self, hour: i8) -> bool {
        if self.0 < self.1 {
            (self.0..self.1).contains(&hour)
        } else {
            hour >= self.0 || hour < self.1
        }
    }
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Delivery {
    #[default]
    Disabled,
    Waiting,
    Quiet,
    Sent,
    Failed,
    Unsaved,
    Unavailable,
}

fn day(db: &Catalog, now: &ZonedDateTime) -> Result<BTreeMap<String, Imports>> {
    db.import_totals(
        now.start_of_day()?.timestamp().as_second(),
        now.end_of_day()?.timestamp().as_second(),
    )
}

fn active(app: &App, collection: &str) -> bool {
    app.options
        .inbox
        .iter()
        .any(|source| source.collection == collection)
}

fn summary(app: &App, db: &Catalog, now: &ZonedDateTime) -> Result<Value> {
    let mut totals = day(db, now)?;
    let mut groups = Vec::new();
    for trip in db.trips()? {
        let index = db.trip_events(trip.id)?;
        let covered = |kind| {
            index
                .events
                .iter()
                .filter(|e| !e.gaps.contains(&kind))
                .count()
        };
        let mut sources = Vec::new();
        for name in &trip.collections {
            let item = totals.remove(name);
            let empty = !index
                .events
                .iter()
                .any(|e| e.sources.iter().any(|s| &s.collection == name));
            sources.push(
                json!({"name": name, "active":active(app,name), "empty":empty, "imports":item}),
            );
        }
        groups.push(json!({
            "trip":trip.id, "name":trip.name, "sources":sources,
            "events":index.events.len(), "quote":covered("quote"), "broll":covered("broll"), "jpeg":covered("jpeg")
        }));
    }
    let loose: Vec<_> = totals
        .into_iter()
        .filter(|(name, item)| {
            active(app, name)
                || item.retries > 0
                || item.manifests > 0
                || item.failed > 0
                || item.ready > 0
        })
        .map(|(name, item)| json!({"name":name, "active":active(app,&name), "imports":item}))
        .collect();
    if !loose.is_empty() {
        groups.push(json!({"name":"Nieprzypisane źródła", "sources":loose}));
    }
    let backup = app
        .backup
        .lock()
        .map_err(|_| anyhow::anyhow!("backup unavailable"))?
        .report();
    let delivery = *app
        .delivery
        .lock()
        .map_err(|_| anyhow::anyhow!("delivery unavailable"))?;
    Ok(
        json!({"date":now.date().to_string(), "groups":groups, "backup":backup, "delivery":delivery}),
    )
}

pub(super) async fn list(State(app): State<App>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let db = Catalog::read_view(&app.path).map_err(failed)?;
        summary(&app, &db, &ZonedDateTime::now())
            .map(Json)
            .map_err(failed)
    })
    .await
    .map_err(failed)?
}

const MESSAGE: &str = "Otwórz Studio, aby sprawdzić podsumowanie.";

impl Relay {
    fn send(&self) -> Result<()> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let response = agent.post(&self.0).send(MESSAGE)?;
        ensure!(response.status().is_success(), "push rejected");
        Ok(())
    }
}

#[derive(Default)]
struct PendingReceipt(Option<(String, String)>);

impl PendingReceipt {
    fn flush(&mut self, db: &Catalog) -> bool {
        if let Some((destination, fingerprint)) = &self.0
            && db.record_notification(destination, fingerprint).is_err()
        {
            eprintln!("Studio push: delivered, cannot save receipt to catalog");
            return false;
        }
        self.0 = None;
        true
    }
}

fn tick(
    app: &App,
    db: &Catalog,
    now: &ZonedDateTime,
    pending: &mut PendingReceipt,
) -> Result<Delivery> {
    let config = &app.options.notifications;
    let Some(relay) = &config.push_ntfy else {
        return Ok(Delivery::Disabled);
    };
    if !pending.flush(db) {
        return Ok(Delivery::Unsaved);
    }
    if config
        .quiet_hours
        .unwrap_or(Quiet(22, 7))
        .contains(now.hour())
    {
        return Ok(Delivery::Quiet);
    }
    let imports = day(db, now)?;
    let backup = app
        .backup
        .lock()
        .map_err(|_| anyhow::anyhow!("backup unavailable"))?
        .notification_state();
    // Wait for the first health check instead of publishing restart transients.
    if app
        .options
        .inbox
        .iter()
        .any(|s| imports.get(&s.collection).and_then(|i| i.online).is_none())
        || (app.options.backups.backup_dir.is_some() && backup.is_none())
    {
        return Ok(Delivery::Waiting);
    }
    let (failed, last) = backup.unwrap_or_default();
    let snapshot = (now.date().to_string(), imports, failed, last);
    let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&snapshot)?));
    let destination = format!("{:x}", Sha256::digest(&relay.0));
    if db.notification_receipt(&destination)?.as_ref() != Some(&fingerprint) {
        if relay.send().is_err() {
            // Transport errors can include the private topic in the URL.
            eprintln!("Studio push: local relay did not confirm delivery");
            return Ok(Delivery::Failed);
        }
        pending.0 = Some((destination, fingerprint));
        if !pending.flush(db) {
            return Ok(Delivery::Unsaved);
        }
    }
    Ok(Delivery::Sent)
}

pub(super) fn start(app: &App) -> Result<()> {
    if app.options.notifications.push_ntfy.is_none() {
        return Ok(());
    }
    let mut path = app.path.canonicalize()?.into_os_string();
    path.push(".notifications.lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    lock.try_lock()
        .context("another Studio notifier owns this catalog")?;
    let db = Catalog::open(&app.path)?;
    let worker = app.clone();
    *app.delivery.lock().unwrap() = Delivery::Waiting;
    std::thread::Builder::new()
        .name("notifications".into())
        .spawn(move || {
            let _lock = lock;
            let mut pending = PendingReceipt::default();
            loop {
                let result = TimeZone::try_system()
                    .map_err(anyhow::Error::from)
                    .and_then(|tz| {
                        tick(
                            &worker,
                            &db,
                            &ZonedDateTime::new(Timestamp::now(), tz),
                            &mut pending,
                        )
                    });
                *worker.delivery.lock().unwrap() = result.unwrap_or_else(|_| {
                    eprintln!("Studio push: cannot read local time or catalog state");
                    Delivery::Unavailable
                });
                std::thread::sleep(Duration::from_secs(60));
            }
        })?;
    Ok(())
}
