use anyhow::{Result, ensure};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub(super) fn allowed(name: &str) -> bool {
    match name.split('/').collect::<Vec<_>>().as_slice() {
        ["cache", "director.json" | "typefaces.json"] | ["cache", "atlas", "routes.json"] => true,
        ["cache", "albums", id, "album.json"]
        | [
            "cache",
            "edits",
            id,
            "edit.json" | "choice.json" | "review.json" | "story.json" | "vlog.json"
            | "graphics.json" | "music.json" | "route.json" | "tracks.json",
        ]
        | ["cache", "edits", id, "captions", "cues.json"] => slug(id),
        ["cache", "edits", id, "styles", version, "style.json"] => slug(id) && slug(version),
        _ => false,
    }
}

fn directory(name: &str) -> bool {
    match name.split('/').collect::<Vec<_>>().as_slice() {
        ["cache", "edits" | "albums" | "atlas"] => true,
        ["cache", "edits" | "albums", id] | ["cache", "edits", id, "captions" | "styles"] => {
            slug(id)
        }
        ["cache", "edits", id, "styles", version] => slug(id) && slug(version),
        _ => false,
    }
}

fn private_fields(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().any(private_fields),
        Value::Object(map) => map.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase().replace(['_', '-'], "");
            [
                "token",
                "secret",
                "password",
                "credential",
                "apikey",
                "authorization",
                "privatekey",
                "cookie",
            ]
            .iter()
            .any(|word| key.contains(word))
                || private_fields(value)
        }),
        _ => false,
    }
}

fn validate(name: &str, bytes: &[u8]) -> Result<()> {
    if name == "cache/director.json" {
        // Config rejects unknown fields. LUT keys are user labels, not field names.
        let config: super::super::ideas::Config = serde_json::from_slice(bytes)?;
        ensure!(
            std::iter::once(&config.caption_font)
                .chain(config.luts.values())
                .all(|p| !p.to_string_lossy().contains("://")),
            "expected local font and LUT paths"
        );
        return Ok(());
    }
    let value: Value = serde_json::from_slice(bytes)?;
    ensure!(
        !private_fields(&value),
        "unexpected credential field in Studio metadata"
    );
    match name {
        "cache/typefaces.json" => {
            for font in value
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("expected font list"))?
            {
                ensure!(
                    font.as_object().is_some_and(|o| o
                        .keys()
                        .all(|k| matches!(k.as_str(), "name" | "path" | "face")))
                        && font["path"].as_str().is_some_and(|p| !p.contains("://")),
                    "invalid typeface settings"
                );
            }
        }
        "cache/atlas/routes.json" => {
            serde_json::from_value::<Vec<super::super::graphics::map::Route>>(value)?;
        }
        _ if name.ends_with("/edit.json") => {
            serde_json::from_value::<crate::edit::Plan>(value)?;
        }
        _ if name.ends_with("/route.json") => {
            super::super::routes::Route::from_bundle(bytes)?;
        }
        _ if name.ends_with("/cues.json") => {
            serde_json::from_value::<Vec<crate::captions::Card>>(value)?;
        }
        _ if name.ends_with("/tracks.json") => {
            serde_json::from_value::<super::super::styles::tracks::Tracks>(value)?;
        }
        _ if name.ends_with("/choice.json") => {
            serde_json::from_value::<Option<char>>(value)?;
        }
        _ => ensure!(value.is_object(), "invalid Studio project metadata"),
    }
    Ok(())
}

fn visit(path: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        let name = format!("{prefix}/{file}");
        if directory(&name) {
            ensure!(
                entry.file_type()?.is_dir(),
                "expected a real Studio directory"
            );
            visit(&entry.path(), &name, files)?;
        } else if allowed(&name) {
            ensure!(
                entry.file_type()?.is_file(),
                "expected a regular metadata file"
            );
            let bytes = fs::read(entry.path())?;
            validate(&name, &bytes)?;
            files.insert(name, bytes);
        }
    }
    Ok(())
}

pub(super) fn collect(cache: Option<&Path>) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    if let Some(cache) = cache {
        visit(cache, "cache", &mut files)?;
    }
    Ok(files)
}
