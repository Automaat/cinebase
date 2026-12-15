use super::{App, Web, cut_file, failed, photos};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use cinebase_catalog::Project;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) async fn list(State(app): State<App>, Path(trip): Path<i64>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let projects = app
            .db
            .lock()
            .map_err(failed)?
            .projects(trip)
            .map_err(failed)?;
        let albums = photos::albums(&app, None).map_err(failed)?;
        Ok(Json(json!({"projects":projects,"albums":albums})))
    })
    .await
    .map_err(failed)?
}

pub(super) async fn save(State(app): State<App>, Json(data): Json<Project>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let mut db = app.db.lock().map_err(failed)?;
        let id = db.save_project(&data).map_err(|_| StatusCode::CONFLICT)?;
        let p = db
            .projects(data.trip)
            .map_err(failed)?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(StatusCode::NOT_FOUND)?;
        Ok(Json(json!(p)))
    })
    .await
    .map_err(failed)?
}

pub(super) fn record(app: &App, project: Option<i64>, family: &str) -> Web<()> {
    if let Some(id) = project {
        app.db
            .lock()
            .map_err(failed)?
            .record_output(id, family)
            .map_err(failed)?;
    }
    Ok(())
}

fn family(slug: &str) -> &str {
    if let Some((root, letter)) = slug.rsplit_once('-')
        && matches!(letter, "a" | "b" | "c")
        && (root
            .strip_prefix("story-")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            || root
                .strip_prefix("idea-")
                .is_some_and(|s| s.parse::<i64>().is_ok()))
    {
        return root;
    }
    slug
}

// Only trust explicit parent references to available exports. Titles are not identifiers.
pub(super) fn group(cuts: &mut [Value], cache: &std::path::Path) {
    let parents = cuts
        .iter()
        .filter_map(|c| {
            let slug = c["slug"].as_str()?;
            let source = if slug.starts_with("graphics-") {
                let path = cut_file(cache, slug, "graphics.json")?;
                serde_json::from_slice::<Value>(&std::fs::read(path).ok()?).ok()?["source"]
                    .as_str()?
                    .to_owned()
            } else {
                c["music"]["source"].as_str()?.to_owned()
            };
            Some((slug.to_owned(), source))
        })
        .collect::<BTreeMap<_, _>>();
    let slugs = cuts
        .iter()
        .filter_map(|c| c["slug"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    for cut in cuts {
        let slug = cut["slug"].as_str().unwrap_or_default();
        let mut root = slug;
        let mut seen = BTreeSet::new();
        while let Some(parent) = parents.get(root).filter(|p| slugs.contains(*p)) {
            if !seen.insert(root) {
                root = slug;
                break;
            }
            root = parent;
        }
        let key = family(root).to_owned();
        cut["family"] = json!(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn variants_follow_parents_without_merging_unrelated_titles() {
        let mut cuts = [
            json!({"slug":"idea-4-a","name":"Travel"}),
            json!({"slug":"idea-4-b"}),
            json!({"slug":"music-mix","music":{"source":"idea-4-b"}}),
            json!({"slug":"other-a","name":"Travel"}),
            json!({"slug":"loop","music":{"source":"loop"}}),
        ];
        group(&mut cuts, std::path::Path::new("."));
        for c in &cuts[..3] {
            assert_eq!(c["family"], "idea-4");
        }
        assert_eq!(cuts[3]["family"], "other-a");
        assert_eq!(cuts[4]["family"], "loop");
    }
}
