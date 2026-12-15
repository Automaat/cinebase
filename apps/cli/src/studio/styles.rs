use super::{App, Web, cut_file, failed};
use crate::{
    captions::{Card, composite, validate},
    edit::{FPS, Plan},
    typography::Design,
};
use anyhow::{Result, ensure};
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use image::{DynamicImage, ImageFormat};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::PathBuf};
use tower::ServiceExt;
use tower_http::services::ServeFile;

pub(super) mod tracks;

const INTRO: u32 = 3 * FPS;
struct Source {
    video: PathBuf,
    versions: PathBuf,
    cards: Vec<Card>,
    frames: u32,
    can_title: bool,
}

fn regular(path: &std::path::Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}

fn directory(path: &std::path::Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

impl Source {
    fn read(app: &App, slug: &str) -> Web<Self> {
        let missing = StatusCode::NOT_FOUND;
        let cache = app.options.cache.as_deref().ok_or(missing)?;
        let video = cut_file(cache, slug, "vertical.mp4").ok_or(missing)?;
        let plan = cut_file(cache, slug, "edit.json").ok_or(missing)?;
        let dir = video.parent().ok_or(missing)?;
        let captions = dir.join("captions");
        let cues = captions.join("cues.json");
        let plan: Plan =
            serde_json::from_slice(&fs::read(plan).map_err(failed)?).map_err(failed)?;
        let cards: Vec<Card> = if directory(&captions) && regular(&cues) {
            serde_json::from_slice(&fs::read(cues).map_err(failed)?).map_err(failed)?
        } else {
            vec![]
        };
        let mut frames = 0u32;
        let mut can_title = true;
        for shot in plan.shots {
            if frames < INTRO && (!shot.title.is_empty() || !shot.subtitle.is_empty()) {
                can_title = false;
            }
            frames = frames
                .checked_add(shot.play_frames())
                .ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
        }
        if frames == 0 || frames > 18000 {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        validate(&cards, frames).map_err(failed)?;
        let versions = dir.join("styles");
        Ok(Self {
            video,
            versions,
            cards,
            frames,
            can_title,
        })
    }

    fn check(&self, app: &App, design: &Design) -> Web<()> {
        if !self.can_title && !design.heading.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        design
            .validate(&app.fonts)
            .map_err(|_| StatusCode::BAD_REQUEST)
    }

    fn publish(&self, app: &App, design: &Design) -> Result<String> {
        let mut hash = Sha256::new();
        std::io::copy(&mut fs::File::open(&self.video)?, &mut hash)?;
        let video = format!("{:x}", hash.finalize());
        let cues = format!("{:x}", Sha256::digest(serde_json::to_vec(&self.cards)?));
        let manifest = serde_json::to_vec_pretty(
            &json!({"design":design,"video_sha256":video,"cues_sha256":cues}),
        )?;
        let id = format!("{:x}", Sha256::digest(&manifest));
        if !self.versions.try_exists()? {
            fs::create_dir(&self.versions)?;
        }
        ensure!(directory(&self.versions), "invalid style folder");
        if movie_path(&self.versions, &id).is_some() {
            return Ok(id);
        }
        let tmp = tempfile::tempdir_in(&self.versions)?;
        composite(
            tmp.path(),
            &self.video,
            &self.cards,
            self.frames,
            crate::captions::Layout::Portrait { title_end: INTRO },
            |frame, text| design.paint(&app.fonts, frame < INTRO, text),
        )?;
        fs::write(tmp.path().join("style.json"), manifest)?;
        fs::rename(tmp.path(), self.versions.join(&id))?;
        Ok(id)
    }
}

fn movie_path(root: &std::path::Path, id: &str) -> Option<PathBuf> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) || !directory(root) {
        return None;
    }
    let folder = root.join(id);
    let movie = folder.join("vertical.mp4");
    (directory(&folder) && regular(&movie) && regular(&folder.join("style.json"))).then_some(movie)
}

pub(super) async fn list(State(app): State<App>, Path(slug): Path<String>) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move||{
        let source=Source::read(&app,&slug)?;
        let mut versions=vec![];
        if directory(&source.versions){
            for entry in fs::read_dir(&source.versions).map_err(failed)?.flatten(){
                let Ok(id)=entry.file_name().into_string() else{continue};
                if movie_path(&source.versions,&id).is_none(){continue;}
                let raw=fs::read(entry.path().join("style.json")).map_err(failed)?;
                if format!("{:x}",Sha256::digest(&raw))!=id{continue;}
                let data:Value=serde_json::from_slice(&raw).map_err(failed)?;
                versions.push(json!({"id":id,"design":data["design"]}));
            }
        }
        Ok(Json(json!({"fonts":app.fonts,"cards":source.cards,"can_title":source.can_title,"versions":versions})))
    }).await.map_err(failed)?
}

#[derive(Deserialize)]
pub(super) struct Sample {
    design: Design,
    index: usize,
}

pub(super) async fn preview(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(sample): Json<Sample>,
) -> Web<Response> {
    tokio::task::spawn_blocking(move || {
        let source = Source::read(&app, &slug)?;
        source.check(&app, &sample.design)?;
        let text = if source.cards.is_empty() {
            "Światło nad Łodzią"
        } else {
            &source
                .cards
                .get(sample.index)
                .ok_or(StatusCode::BAD_REQUEST)?
                .text
        };
        let frame = sample
            .design
            .paint(&app.fonts, true, Some(text))
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(frame)
            .write_to(&mut png, ImageFormat::Png)
            .map_err(failed)?;
        Ok(([(header::CONTENT_TYPE, "image/png")], png.into_inner()).into_response())
    })
    .await
    .map_err(failed)?
}

pub(super) async fn export(
    State(app): State<App>,
    Path(slug): Path<String>,
    Json(design): Json<Design>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let _lock = app.styling.try_lock().map_err(|_| StatusCode::CONFLICT)?;
        let source = Source::read(&app, &slug)?;
        source.check(&app, &design)?;
        design
            .check_portrait(&app.fonts, &source.cards)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        let id = source.publish(&app, &design).map_err(failed)?;
        Ok(Json(json!({"id":id})))
    })
    .await
    .map_err(failed)?
}

pub(super) async fn movie(
    State(app): State<App>,
    Path((slug, id)): Path<(String, String)>,
    req: Request,
) -> Web<Response> {
    let path = app
        .options
        .cache
        .as_deref()
        .and_then(|c| cut_file(c, &slug, "vertical.mp4"))
        .and_then(|v| movie_path(&v.parent()?.join("styles"), &id))
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(failed)?
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_regular_versioned_files_are_public() {
        let dir = tempfile::tempdir().unwrap();
        let id = "e".repeat(64);
        let folder = dir.path().join(&id);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("vertical.mp4"), []).unwrap();
        assert!(movie_path(dir.path(), &id).is_none());
        fs::write(folder.join("style.json"), []).unwrap();
        assert!(movie_path(dir.path(), &id).is_some());
        assert!(movie_path(dir.path(), "../styles").is_none());
        #[cfg(unix)]
        {
            let alias = "b".repeat(64);
            std::os::unix::fs::symlink(&folder, dir.path().join(&alias)).unwrap();
            assert!(movie_path(dir.path(), &alias).is_none());
        }
    }
}
