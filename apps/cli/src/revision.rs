use crate::{
    captions::{self, Card},
    edit::Plan,
    finishing::Target,
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub fn composited(db: &Catalog, dir: &Path) -> Result<bool> {
    for name in ["graphics.json", "route.json", "opening.json"] {
        match dir.join(name).symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
            Ok(_) => return Ok(true),
        }
    }
    crate::studio::kit_opening(db, dir)
}

pub fn bed(
    cut: &Path,
    cache: &Path,
    dir: &Path,
    plan: &Plan,
    total: u32,
    music: Option<&Path>,
) -> Result<Option<PathBuf>> {
    if let Some(file) = music {
        ensure!(
            file.symlink_metadata()?.is_file(),
            "expected regular music file"
        );
        crate::render::require_audio(file, false)?;
        return Ok(Some(file.canonicalize()?));
    }
    for file in ["music.json", "vlog.json"] {
        if let Some(meta) = optional::<serde_json::Value>(&cut.join(file))? {
            let track = &meta["track"];
            ensure!(
                track.is_null() || track.is_string(),
                "invalid music metadata"
            );
            if let Some(name) = track.as_str().filter(|s| !s.is_empty()) {
                ensure!(
                    crate::studio::music_tracks(cache).iter().any(|t| t == name),
                    "missing Studio music"
                );
                let bed = dir.join("bed.wav");
                crate::studio::music_bed(&cache.join("music").join(name), &bed, plan, total)?;
                return Ok(Some(bed));
            }
            break;
        }
    }
    Ok(None)
}

pub fn hash(path: &Path) -> Result<String> {
    ensure!(path.symlink_metadata()?.is_file(), "expected regular input");
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

pub fn digest(value: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

pub fn optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match path.symlink_metadata() {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        meta => {
            ensure!(meta?.is_file(), "expected regular sidecar");
            Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: String,
    catalog: String,
    pub content: String,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    namespace: String,
    pub media: BTreeMap<i64, Source>,
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<crate::sound::cleanup::Profile>,
    pub music: Option<String>,
}

impl Inputs {
    pub fn read(
        db: &Catalog,
        cache: &Path,
        plan: &Plan,
        video: impl Fn(i64) -> PathBuf,
        music: Option<&Path>,
    ) -> Result<Self> {
        plan.sound.stamps(cache)?;
        let mut media = BTreeMap::new();
        let targets = plan
            .shots
            .iter()
            .filter_map(|s| s.finish.as_ref())
            .filter(|finish| finish.gains.is_none())
            .filter_map(|finish| match &finish.settings.target {
                Target::Jpeg { id, .. } => Some(*id),
                _ => None,
            });
        for id in plan
            .shots
            .iter()
            .map(|s| s.asset)
            .chain(plan.audio.iter().map(|a| a.asset))
            .chain(targets)
        {
            if media.contains_key(&id) {
                continue;
            }
            let item = db.get(id)?;
            let photo = item.kind == "photo";
            let revision = db.export_digest(id)?;
            let duration = if photo { 0 } else { db.indexed_duration(id)? };
            let catalog = digest((
                &item.collection,
                &item.path,
                item.bytes,
                duration,
                &revision,
            ))?;
            let content = if photo {
                let jpg = cache.join(format!("{id}.jpg"));
                if revision.is_some() || !jpg.try_exists()? {
                    format!(
                        "{:x}",
                        Sha256::digest(db.studio_image(id)?.context("missing photo")?)
                    )
                } else {
                    hash(&jpg)?
                }
            } else {
                hash(&video(id))?
            };
            media.insert(
                id,
                Source {
                    kind: item.kind,
                    catalog,
                    content,
                },
            );
        }
        let layers = plan
            .sound
            .layers
            .iter()
            .map(|l| hash(&cache.join("sounds").join(&l.file)))
            .collect::<Result<_>>()?;
        let cleanup = crate::sound::cleanup::Profile::read(db, cache, plan)?;
        if let Some(expected) = &plan.sound.cleanup_lock {
            ensure!(
                *expected == Self::speech_lock(cache, plan, cleanup.as_ref())?,
                "locked speech inputs changed, restore them or unlock audio"
            );
        }
        Ok(Self {
            cleanup,
            namespace: db.studio_namespace()?,
            media,
            layers,
            music: music.map(hash).transpose()?,
        })
    }

    pub fn speech_lock(
        cache: &Path,
        plan: &Plan,
        profile: Option<&crate::sound::cleanup::Profile>,
    ) -> Result<String> {
        let sources = plan
            .audio
            .iter()
            .filter(|a| a.speech)
            .map(|a| hash(&cache.join(format!("{}.mp4", a.asset))))
            .collect::<Result<Vec<_>>>()?;
        digest((profile, sources, &plan.sound.voice))
    }

    pub fn preview(db: &Catalog, cache: &Path, plan: &Plan) -> Result<Self> {
        Self::read(db, cache, plan, |id| cache.join(format!("{id}.mp4")), None)
    }
}

/// Keep version-one edit.json usable by the Studio editor and older clients.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    version: u32,
    edit: String,
    pub masters: bool,
    pub hd: bool,
    pub inputs: Inputs,
    pub captions: Vec<Card>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remotion: Option<crate::remotion::Layer>,
}

impl Revision {
    pub fn new(db: &Catalog, plan: &Plan, inputs: Inputs, masters: bool, hd: bool) -> Result<Self> {
        Ok(Self {
            version: 2,
            edit: digest(plan)?,
            masters,
            hd,
            inputs,
            remotion: None,
            captions: captions::timeline(db, plan)?,
        })
    }

    pub fn attach(&mut self, plan: &Plan, layer: crate::remotion::Layer) -> Result<()> {
        self.edit = digest((plan, &layer, self.hd))?;
        self.remotion = Some(layer);
        Ok(())
    }

    pub fn load(dir: &Path, plan: &Plan) -> Result<Option<Self>> {
        let saved: Option<Self> = optional(&dir.join("revision.json"))?;
        ensure!(
            saved.as_ref().is_some_and(|r| r.remotion.is_some()) || !crate::remotion::present(dir)?,
            "missing Remotion revision"
        );
        if let Some(rev) = &saved {
            let edit = if let Some(layer) = &rev.remotion {
                layer.verify(dir)?;
                digest((plan, layer, rev.hd))?
            } else {
                digest(plan)?
            };
            ensure!(
                rev.version == 2 && rev.edit == edit,
                "unsupported or stale cut revision"
            );
        }
        Ok(saved)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::write(dir.join("revision.json"), serde_json::to_vec(self)?)?;
        Ok(())
    }
}

pub fn cards(
    db: &Catalog,
    dir: &Path,
    plan: &Plan,
    revision: Option<&Revision>,
    total: u32,
) -> Result<Vec<Card>> {
    let sub = dir.join("captions");
    let reviewed = match sub.symlink_metadata() {
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        meta => {
            ensure!(meta?.is_dir(), "invalid captions directory");
            optional(&sub.join("cues.json"))?
        }
    };
    let cards = match (reviewed, revision) {
        (Some(cards), _) => cards,
        (_, Some(saved)) => saved.captions.clone(),
        _ => captions::timeline(db, plan)?,
    };
    captions::validate(&cards, total)?;
    Ok(cards)
}
