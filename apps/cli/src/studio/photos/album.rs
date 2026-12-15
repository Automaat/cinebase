use super::*;
use image::{
    Rgb, RgbImage,
    imageops::{self, FilterType},
};
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Slide {
    photo: Photo,
    fill: bool,
    focus: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Album {
    cover: i64,
    slides: Vec<Slide>,
    caption: String,
}

fn compose(bytes: &[u8], slide: &Slide) -> Result<Vec<u8>> {
    let photo = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)?.into_rgb8();
    let (w, h) = (1080, 1350);
    let scale_x = w as f64 / photo.width() as f64;
    let scale_y = h as f64 / photo.height() as f64;
    let frame = if slide.fill {
        let scale = scale_x.max(scale_y);
        let a = ((w as f64 / scale).round() as u32).clamp(1, photo.width());
        let b = ((h as f64 / scale).round() as u32).clamp(1, photo.height());
        let region = imageops::crop_imm(
            &photo,
            (photo.width() - a) * slide.focus / 100,
            (photo.height() - b) * slide.focus / 100,
            a,
            b,
        );
        imageops::resize(&region.to_image(), w, h, FilterType::Lanczos3)
    } else {
        let scale = scale_x.min(scale_y);
        let a = ((photo.width() as f64 * scale).round() as u32).clamp(1, w);
        let b = ((photo.height() as f64 * scale).round() as u32).clamp(1, h);
        let mut frame = RgbImage::from_pixel(w, h, Rgb([245, 243, 238]));
        imageops::overlay(
            &mut frame,
            &imageops::resize(&photo, a, b, FilterType::Lanczos3),
            ((w - a) / 2).into(),
            ((h - b) / 2).into(),
        );
        frame
    };
    let mut jpeg = vec![];
    jpeg_encoder::Encoder::new(&mut jpeg, 94).encode(
        frame.as_raw(),
        w as u16,
        h as u16,
        jpeg_encoder::ColorType::Rgb,
    )?;
    Ok(jpeg)
}

fn pack(dir: &FsPath, album: &Album, images: &[Vec<u8>]) -> Result<()> {
    let mut zip = ZipWriter::new(fs::File::create_new(dir.join("carousel.zip"))?);
    let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (n, (slide, image)) in album.slides.iter().zip(images).enumerate() {
        let name = format!("{:02}.jpg", n + 1);
        let jpeg = compose(image, slide)?;
        fs::write(dir.join(&name), &jpeg)?;
        zip.start_file(name, opt)?;
        zip.write_all(&jpeg)?;
    }
    zip.start_file("caption.txt", opt)?;
    zip.write_all(album.caption.as_bytes())?;
    zip.finish()?;
    fs::write(dir.join("album.json"), serde_json::to_vec_pretty(album)?)?;
    Ok(())
}

fn publish(app: &App, album: &Album, project: Option<i64>) -> Web<Json<Value>> {
    let mut unique = HashSet::new();
    if !(2..=10).contains(&album.slides.len())
        || album.caption.chars().count() > 2200
        || album
            .slides
            .iter()
            .any(|s| s.focus > 100 || !unique.insert(s.photo.id))
        || album.slides[0].photo.id != album.cover
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let db = Catalog::read_view(&app.path).map_err(failed)?;
    db.check_project_kind(project, "album")
        .map_err(|_| StatusCode::CONFLICT)?;
    let items = db.project_items(project).map_err(failed)?;
    let mut images = vec![];
    let mut hash = Sha256::new();
    hash.update(b"carousel-v1");
    hash.update(serde_json::to_vec(album).map_err(failed)?);
    for slide in &album.slides {
        let item = slide.photo.verify(&items)?;
        let bytes = if item.revision.is_some() {
            db.studio_image(item.id)
                .map_err(failed)?
                .ok_or(StatusCode::CONFLICT)?
        } else {
            fs::read(app.cache(item.id, "jpg").ok_or(StatusCode::CONFLICT)?).map_err(failed)?
        };
        let digest = Sha256::digest(&bytes);
        hash.update(digest);
        images.push(bytes);
    }
    let id = format!("{:x}", hash.finalize());
    let root = app
        .options
        .cache
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
        .join("albums");
    fs::create_dir_all(&root).map_err(failed)?;
    if !directory(&root) {
        return Err(StatusCode::FORBIDDEN);
    }
    if file_path(&root, &id, "carousel.zip").is_none() {
        let stage = tempfile::tempdir_in(&root).map_err(failed)?;
        pack(stage.path(), album, &images).map_err(failed)?;
        fs::rename(stage.path(), root.join(&id)).map_err(failed)?;
    }
    Ok(Json(json!({"id":id,"album":album})))
}

pub(in crate::studio) async fn carousel(
    State(app): State<App>,
    Query(project): Query<ProjectRef>,
    Json(data): Json<Album>,
) -> Web<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let _guard = app
            .photography
            .try_lock()
            .map_err(|_| StatusCode::CONFLICT)?;
        let result = publish(&app, &data, project.project)?;
        super::super::projects::record(
            &app,
            project.project,
            &format!(
                "album-{}",
                result.0["id"]
                    .as_str()
                    .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?
            ),
        )?;
        Ok(result)
    })
    .await
    .map_err(failed)?
}

fn file_path(root: &FsPath, id: &str, name: &str) -> Option<PathBuf> {
    if id.len() != 64
        || !id.bytes().all(|c| c.is_ascii_hexdigit())
        || !directory(root)
        || !(name == "carousel.zip" || (1..=10).any(|n| name == format!("{n:02}.jpg")))
    {
        return None;
    }
    let folder = root.join(id);
    let path = folder.join(name);
    (directory(&folder) && path.symlink_metadata().ok()?.is_file()).then_some(path)
}

pub(in crate::studio) fn existing(app: &App, cover: Option<i64>) -> Result<Vec<Value>> {
    let mut list = vec![];
    let Some(root) = app
        .options
        .cache
        .as_ref()
        .map(|p| p.join("albums"))
        .filter(|p| directory(p))
    else {
        return Ok(list);
    };
    for entry in fs::read_dir(&root)?.flatten() {
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if file_path(&root, &id, "carousel.zip").is_none() {
            continue;
        }
        let path = entry.path().join("album.json");
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Ok(album) = serde_json::from_slice::<Album>(&fs::read(path)?) else {
            continue;
        };
        if cover.is_none_or(|id| album.cover == id) {
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |t| t.as_secs());
            list.push(json!({"id":id,"album":album,"modified":modified}));
        }
    }
    Ok(list)
}

pub(in crate::studio) async fn download(
    State(app): State<App>,
    Path((id, file)): Path<(String, String)>,
    req: Request,
) -> Web<Response> {
    let path = app
        .options
        .cache
        .as_ref()
        .and_then(|p| file_path(&p.join("albums"), &id, &file))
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
    fn private_zip_and_numbered_portrait_jpegs() {
        let base = tempfile::tempdir().unwrap();
        let id = "f".repeat(64);
        let folder = base.path().join(&id);
        fs::create_dir(&folder).unwrap();
        let mut jpeg = vec![];
        jpeg_encoder::Encoder::new(&mut jpeg, 94)
            .encode(&[10u8; 144], 12, 4, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let album = Album {
            cover: 7,
            caption: "Światło".into(),
            slides: [7, 8]
                .into_iter()
                .map(|id| Slide {
                    photo: Photo { id, revision: None },
                    fill: id == 8,
                    focus: 35,
                })
                .collect(),
        };
        pack(&folder, &album, &[jpeg.clone(), jpeg]).unwrap();
        let zip = fs::File::open(file_path(base.path(), &id, "carousel.zip").unwrap()).unwrap();
        let mut archive = zip::ZipArchive::new(zip).unwrap();
        assert_eq!(archive.len(), 3);
        assert!(archive.by_name("caption.txt").is_ok());
        for name in ["01.jpg", "02.jpg"] {
            let jpg = fs::read(folder.join(name)).unwrap();
            let picture = image::load_from_memory(&jpg).unwrap().into_rgb8();
            assert_eq!(picture.dimensions(), (1080, 1350));
            assert_eq!(picture.get_pixel(0, 0)[0] > 200, name == "01.jpg");
            assert!(archive.by_name(name).is_ok());
        }
        for blocked in ["album.json", "../01.jpg", "11.jpg", "00.jpg"] {
            assert!(file_path(base.path(), &id, blocked).is_none());
        }
        assert!(file_path(base.path(), "../x", "01.jpg").is_none());
    }
}
