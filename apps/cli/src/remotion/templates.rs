use super::Design;
use crate::{captions::Card, edit::Plan, render};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use cinebase_catalog::{Catalog, exposure_label, is_jpeg};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Cursor, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(tag = "composition", deny_unknown_fields)]
pub(super) enum Template {
    Progress {},
    PhotoReveal {
        shot: usize,
    },
    BehindTheShot {
        shot: usize,
        note: String,
    },
    ExposureSettings {
        shot: usize,
    },
    TravelRoute {
        route: String,
    },
    ContactSheet {
        shots: Vec<usize>,
    },
    KineticCaptions {},
    BeforeAfter {
        before: usize,
        after: usize,
    },
    LocationIntro {
        location: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        serif: Option<bool>,
    },
}

impl Template {
    pub(super) fn validate(&self) -> Result<()> {
        let label = |s: &str, max| {
            !s.trim().is_empty() && s.chars().count() <= max && !s.contains(char::is_control)
        };
        ensure!(
            match self {
                Self::BehindTheShot { note, .. } => label(note, 120),
                Self::LocationIntro { location, .. } => label(location, 80),
                Self::TravelRoute { route } => label(route, 32),
                Self::ContactSheet { shots } =>
                    (2..=6).contains(&shots.len())
                        && shots
                            .iter()
                            .enumerate()
                            .all(|(i, s)| !shots[..i].contains(s)),
                Self::BeforeAfter { before, after } => before != after,
                _ => true,
            },
            "invalid photography template parameters"
        );
        Ok(())
    }
}

fn pixels(mut image: DynamicImage, edge: u32) -> Result<String> {
    if image.width().max(image.height()) > edge {
        image = image.thumbnail(edge, edge);
    }
    // Only re-encoded pixels cross into Chromium. Keep EXIF and embedded previews private.
    let mut bytes = vec![];
    JpegEncoder::new_with_quality(&mut bytes, 90).encode_image(&image.to_rgb8())?;
    Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)))
}

impl Design {
    pub fn label(&self) -> Option<&str> {
        match &self.template {
            Template::BehindTheShot { note, .. } => Some(note),
            Template::LocationIntro { location, .. } => Some(location),
            Template::TravelRoute { route } => Some(route),
            _ => None,
        }
    }

    pub fn burns_captions(&self) -> bool {
        matches!(self.template, Template::KineticCaptions {})
    }

    pub fn placement(&self) -> Value {
        let mut data = json!(self);
        data.as_object_mut()
            .unwrap()
            .retain(|k, _| matches!(k.as_str(), "composition" | "color" | "start" | "end"));
        data
    }

    pub fn props(
        &self,
        db: &Catalog,
        cache: &Path,
        plan: &Plan,
        stills: &Path,
        captions: &[Card],
    ) -> Result<Value> {
        let photo = |index: usize| -> Result<_> {
            let shot = plan.shots.get(index).context("unknown photo shot")?;
            let item = db.get(shot.asset)?;
            ensure!(
                item.kind == "photo" && is_jpeg(&item.path),
                "expected a JPEG shot"
            );
            let bytes = render::still_bytes_in(db, cache, stills, shot)?;
            let mut decoder =
                ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Jpeg).into_decoder()?;
            ensure!(decoder.total_bytes() <= 512 * 1024 * 1024, "JPEG too large");
            let orientation = decoder.orientation()?;
            let mut image = DynamicImage::from_decoder(decoder)?;
            image.apply_orientation(orientation);
            Ok((image, bytes))
        };
        let still = |i, edge| pixels(photo(i)?.0, edge);
        let mut data = self.placement();
        let fields = data.as_object_mut().unwrap();
        fields.remove("start");
        fields.remove("end");
        match &self.template {
            Template::Progress {} => (),
            Template::PhotoReveal { shot } => data["photo"] = json!(still(*shot, 2160)?),
            Template::BehindTheShot { shot, note } => {
                data["photo"] = json!(still(*shot, 1280)?);
                data["note"] = json!(note);
            }
            Template::ExposureSettings { shot } => {
                data["settings"] = json!(exposure_label(&photo(*shot)?.1));
            }
            Template::TravelRoute { route } => {
                data["path"] = json!(crate::studio::route_path(cache, route)?);
                data["route"] = json!(route);
            }
            Template::ContactSheet { shots } => {
                data["photos"] = json!(
                    shots
                        .iter()
                        .map(|&i| still(i, 960))
                        .collect::<Result<Vec<_>>>()?
                );
            }
            Template::KineticCaptions {} => {
                let cues: Vec<_> = captions
                    .iter()
                    .filter(|c| c.start < self.end && self.start < c.end)
                    .map(|c| {
                        json!({
                            "start": c.start.max(self.start) - self.start,
                            "end": c.end.min(self.end) - self.start,
                            "text": c.text
                        })
                    })
                    .collect();
                ensure!(!cues.is_empty(), "no captions in Remotion range");
                data["cues"] = json!(cues);
            }
            Template::BeforeAfter { before, after } => {
                data["before"] = json!(still(*before, 2160)?);
                data["after"] = json!(still(*after, 2160)?);
            }
            Template::LocationIntro { location, serif } => {
                data["location"] = json!(location);
                if let Some(value) = serif {
                    data["serif"] = json!(value);
                }
            }
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_progress_keeps_revision_digest() {
        let saved = r#"{"composition":"Progress","color":"amber","start":0,"end":12}"#;
        let design: Design = serde_json::from_str(saved).unwrap();
        assert_eq!(serde_json::to_string(&design).unwrap(), saved);
    }

    #[test]
    fn rejects_invalid_parameters() {
        for mut design in [
            json!({"composition":"Progress", "src":"x"}),
            json!({"composition":"PhotoReveal", "shot":"../photo.jpg"}),
            json!({"composition":"PhotoReveal", "shot":1, "url":"x"}),
            json!({"composition":"BehindTheShot", "shot":0, "note":"x".repeat(121)}),
            json!({"composition":"ExposureSettings", "shot":0, "iso":800}),
            json!({"composition":"TravelRoute", "route":""}),
            json!({"composition":"ContactSheet", "shots":[0,0]}),
            json!({"composition":"KineticCaptions", "cues":[]}),
            json!({"composition":"BeforeAfter", "before":1,"after":1}),
            json!({"composition":"LocationIntro", "location":"  "}),
        ] {
            design["color"] = json!("amber");
            design["start"] = json!(0);
            design["end"] = json!(1);
            if let Ok(parsed) = serde_json::from_value::<Design>(design.clone()) {
                assert!(parsed.validate(1).is_err(), "{design}");
            }
        }
    }
}
