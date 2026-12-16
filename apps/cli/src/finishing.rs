use crate::{
    edit::{Look, Plan, Shot, valid_name},
    visuals::{signature, tracking},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::{Catalog, is_jpeg};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

mod measure;
pub(crate) use measure::{compare, resolve};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    #[default]
    Off,
    Adjacent,
    Jpeg {
        id: i64,
        revision: Option<String>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub profile: String,
    pub gamut: String,
    pub look: Look,
    pub target: Target,
    pub stabilize: bool,
    pub portrait: bool,
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        let prefix = match (self.profile.as_str(), self.gamut.as_str()) {
            ("unknown", "unknown") | ("rec709", "rec709") => None,
            ("slog3", "sgamut3") => Some("sony_sgamut3_"),
            ("slog3", "sgamut3cine") => Some("sony_cine_"),
            ("dlog", "dgamut") => Some("dji_dlog_"),
            ("dlog_m", "unknown") => Some("dji_dlogm_"),
            _ => anyhow::bail!("unsupported input profile and gamut"),
        };
        match &self.look {
            Look::Native => (),
            Look::Lut { name, sha256 } => ensure!(
                prefix.is_some_and(|p| name.starts_with(p))
                    && valid_name(name)
                    && sha256.len() == 64
                    && sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "LUT does not match the input profile"
            ),
            Look::LogPreview => anyhow::bail!("select a verified camera LUT or native color"),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub settings: Settings,
    pub curve: Vec<f32>,
    pub gains: Option<[f32; 3]>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl Finish {
    pub fn validate(&self, look: &Look) -> Result<()> {
        self.settings.validate()?;
        ensure!(
            *look == Look::Native,
            "source override replaces the shot look"
        );
        ensure!(
            self.curve.is_empty()
                || (self.settings.portrait
                    && (2..=33).contains(&self.curve.len())
                    && self.curve.iter().all(|x| (0.0..=1.0).contains(x))),
            "invalid portrait curve"
        );
        if let Some(gains) = self.gains {
            ensure!(
                gains.iter().all(|g| (0.5..=2.).contains(g)),
                "invalid RGB gains"
            );
            ensure!(
                self.settings.target != Target::Off || gains == [1.; 3],
                "matching disabled"
            );
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub source: String,
    pub settings: Settings,
}
pub type Overrides = BTreeMap<i64, Saved>;

pub fn load(cache: &Path) -> Result<Overrides> {
    let path = cache.join("finishing.json");
    if !path.try_exists()? {
        return Ok(Overrides::new());
    }
    ensure!(path.symlink_metadata()?.is_file(), "invalid finishing file");
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

pub fn attach(db: &Catalog, cache: &Path, plan: &mut Plan, overrides: &Overrides) -> Result<()> {
    if !plan.shots.iter().any(|s| overrides.contains_key(&s.asset)) {
        return Ok(());
    }
    let items = db.studio_items()?;
    let tracks = tracking::load(cache, &items);
    for shot in &mut plan.shots {
        let Some(saved) = overrides.get(&shot.asset) else {
            continue;
        };
        let item = items
            .iter()
            .find(|i| i.id == shot.asset && i.kind == "video")
            .context("missing source")?;
        let stale = signature(cache, item)? != saved.source;
        // A replacement proxy can already have a baked-in conversion.
        let settings = if stale {
            Settings {
                profile: "unknown".into(),
                gamut: "unknown".into(),
                ..Default::default()
            }
        } else {
            saved.settings.clone()
        };
        settings.validate()?;
        let curve = if settings.portrait && shot.pan.is_empty() {
            tracks
                .get(&shot.asset)
                .map(|t| t.curve(shot.start_ms, shot.frames))
                .unwrap_or_default()
        } else {
            vec![]
        };
        shot.look = Look::Native;
        shot.finish = Some(Finish {
            settings,
            curve,
            gains: None,
            warnings: if stale {
                vec!["stale_source".into()]
            } else {
                vec![]
            },
        });
    }
    Ok(())
}

pub fn jpeg(db: &Catalog, id: i64, revision: &Option<String>) -> Result<image::RgbImage> {
    ensure!(
        db.studio_items()?.iter().any(|i| i.id == id
            && i.kind == "photo"
            && is_jpeg(&i.path)
            && &i.revision == revision),
        "missing or changed rendered JPEG"
    );
    let bytes = db.studio_image(id)?.context("missing rendered JPEG")?;
    Ok(
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)?
            .thumbnail(180, 320)
            .to_rgb8(),
    )
}

pub fn transform(s: &Shot, cache: &Path, luts: Option<&Path>, scratch: &Path) -> Result<()> {
    let local = cache.join("luts");
    let (look, root) = match &s.finish {
        Some(f) => (&f.settings.look, Some(local.as_path())),
        None => (&s.look, luts),
    };
    if let Look::Lut { name, sha256 } = look {
        let root = root.context("--luts required by plan")?;
        if s.finish.is_some() {
            ensure!(
                root.symlink_metadata()?.is_dir()
                    && root
                        .join(format!("{name}.cube"))
                        .symlink_metadata()?
                        .is_file(),
                "invalid local LUT"
            );
        }
        let bytes = crate::render::verified_lut(root, name, sha256)?;
        fs::write(scratch.join("transform.cube"), bytes)?;
    }
    Ok(())
}
