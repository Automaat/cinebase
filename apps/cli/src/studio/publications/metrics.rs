use super::{BTreeMap, BTreeSet, Deserialize, INVALID, Publication, Serialize, Web};

#[derive(Default, Deserialize, Serialize, PartialEq)]
pub(super) struct Metrics {
    retention: Option<f64>,
    saves: Option<u32>,
    shares: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    id: String,
    retention: Option<f64>,
    saves: Option<u32>,
    shares: Option<u32>,
}

fn csv(data: &str) -> Web<Vec<Row>> {
    let mut lines = data.lines();
    if lines.next() != Some("id,retention,saves,shares") {
        return Err(INVALID);
    }
    lines
        .map(|line| {
            let fields: Vec<_> = line.split(',').collect();
            let [id, retention, saves, shares] = fields.as_slice() else {
                return Err(INVALID);
            };
            let number = |s: &str| {
                if s.is_empty() {
                    Ok(None)
                } else if s.bytes().all(|b| b.is_ascii_digit()) {
                    s.parse::<u32>().map(Some).map_err(|_| INVALID)
                } else {
                    Err(INVALID)
                }
            };
            Ok(Row {
                id: id.to_string(),
                retention: if retention.is_empty() {
                    None
                } else {
                    Some(retention.parse().map_err(|_| INVALID)?)
                },
                saves: number(saves)?,
                shares: number(shares)?,
            })
        })
        .collect()
}

pub(super) fn import(data: &str, calendar: &mut BTreeMap<String, Publication>) -> Web<()> {
    let data = data.trim_start_matches('\u{feff}');
    if data.len() > 128 * 1024 {
        return Err(INVALID);
    }
    let rows = if data.trim_start().starts_with('[') {
        // Serde also accepts positional arrays for structs. Require named objects.
        let objects: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(data).map_err(|_| INVALID)?;
        if objects.len() > 1000 {
            return Err(INVALID);
        }
        serde_json::from_str::<Vec<Row>>(data).map_err(|_| INVALID)?
    } else {
        csv(data)?
    };
    if rows.is_empty() || rows.len() > 1000 {
        return Err(INVALID);
    }
    let mut seen = BTreeSet::new();
    for row in &rows {
        if !seen.insert(&row.id)
            || !calendar.get(&row.id).is_some_and(|p| p.published)
            || row.retention.is_some_and(|r| !(0.0..=100.0).contains(&r))
            || (row.retention.is_none() && row.saves.is_none() && row.shares.is_none())
        {
            return Err(INVALID);
        }
    }
    for row in rows {
        let m = &mut calendar.get_mut(&row.id).ok_or(INVALID)?.metrics;
        m.retention = row.retention.or(m.retention);
        m.saves = row.saves.or(m.saves);
        m.shares = row.shares.or(m.shares);
    }
    Ok(())
}
