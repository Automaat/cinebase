use super::{Design, Document, Route};
use crate::{
    captions,
    edit::{FPS, Plan},
    revision::{self, Inputs, Revision, digest, optional},
    sound::SAMPLES,
    studio::{cut_file, graphics::LENGTH},
};
use anyhow::{Context, Result, ensure};
use cinebase_catalog::Catalog;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["project","cut","plan"])))]
pub struct EditPlan {
    cache: PathBuf,
    /// Studio project ID, paired with the saved timeline version
    #[arg(long, requires = "version")]
    project: Option<i64>,
    #[arg(long, requires = "project", conflicts_with_all = ["cut", "plan"])]
    version: Option<i64>,
    /// Private rendered bundle
    #[arg(long)]
    cut: Option<PathBuf>,
    /// Standalone version-one JSON
    #[arg(long)]
    plan: Option<PathBuf>,
    /// Original CLI music bed
    #[arg(long, requires = "cut", conflicts_with_all = ["project", "plan"])]
    music: Option<PathBuf>,
    /// Directory of ID.mp4 files for a cut rendered from masters
    #[arg(long, requires = "cut", conflicts_with_all = ["project", "plan"])]
    masters: Option<PathBuf>,
    /// Fail if the plan or inputs changed
    #[arg(long)]
    expect: Option<String>,
}

fn project(db: &Catalog, id: i64, version: i64) -> Result<Document> {
    let scope = db.timeline_scope(id)?;
    let raw = db
        .timeline_document(id, Some(version))?
        .context("missing timeline revision")?;
    let doc: Document = serde_json::from_str(&raw)?;
    ensure!(
        version > 0 && doc.version == version && doc.source == digest(&scope.sources)?,
        "stale timeline"
    );
    let plan = doc.plan.as_ref().context("missing video plan")?;
    for asset in plan
        .shots
        .iter()
        .map(|s| s.asset)
        .chain(plan.audio.iter().map(|a| a.asset))
    {
        let source = scope.sources.get(&asset).context("out of scope asset")?;
        ensure!(
            matches!(source.kind.as_str(), "video" | "photo")
                && doc.revisions.get(&asset) == Some(&source.revision),
            "stale project asset"
        );
    }
    Ok(doc)
}

pub(crate) fn kit_opening(db: &Catalog, dir: &Path) -> Result<bool> {
    Ok(super::kit::identity(db, dir)?.is_some_and(|(_, doc)| doc.opening.is_some()))
}

fn overlays(doc: &Document, frames: u32) -> Result<Vec<Value>> {
    let mut layers = vec![];
    if let Some(choice) = &doc.remotion {
        let design = &choice.design;
        design.validate(frames)?;
        layers.push(
            json!({"kind":"remotion","start":design.start,"end":design.end,
            "design":design,"revision":choice.fingerprint}),
        );
    }
    if let Some(design) = &doc.opening {
        layers.push(json!({"kind":"opening","start":0,"end":frames.min(LENGTH),"design":design.instruction(false)?}));
    }
    if let Some(route) = &doc.route {
        route.validate()?;
        if let Some(animation) = &route.animation
            && animation.at_frame < frames
        {
            layers.push(json!({"kind":"route","start":animation.at_frame,
                "end":frames.min(animation.at_frame + animation.frames),"revision":digest(route)?}));
        }
    }
    Ok(layers)
}

fn edit(path: &Path) -> Result<Plan> {
    optional(path)?.context("missing edit")
}

impl EditPlan {
    pub fn run(&self, db: &Catalog) -> Result<Value> {
        let mut doc = if let (Some(id), Some(version)) = (self.project, self.version) {
            project(db, id, version)?
        } else {
            Document::default()
        };
        let mut cut = self.cut.clone();
        let mut graphic = None;
        let plan = if let Some(dir) = cut.as_deref() {
            ensure!(dir.symlink_metadata()?.is_dir(), "expected cut directory");
            let plan = edit(&dir.join("edit.json"))?;
            if let Some(design) = optional::<Design>(&dir.join("graphics.json"))? {
                ensure!(!crate::remotion::present(dir)?, "unsupported composite");
                graphic = Some(design.instruction(true)?);
                let file = cut_file(&self.cache, design.source(), "edit.json")
                    .context("missing graphic source")?;
                let mut parent = edit(&file)?;
                parent.name.clone_from(&plan.name);
                ensure!(digest(&parent)? == digest(&plan)?, "stale graphic source");
                cut = Some(file.parent().context("missing graphic folder")?.to_owned());
            }
            plan
        } else if let Some(file) = &self.plan {
            if file.file_name().is_some_and(|s| s == "edit.json") {
                let dir = file.parent().context("missing edit directory")?;
                ensure!(
                    !revision::composited(db, dir)? && !dir.join("revision.json").try_exists()?,
                    "use --cut for rendered bundles"
                );
            }
            edit(file)?
        } else {
            doc.plan.take().context("missing timeline plan")?
        };
        let schedule = plan.schedule(db)?;
        let frames = schedule.frames;
        let mut studio = self
            .project
            .map(|id| json!({"project":id, "version":doc.version, "source":doc.source}));
        let mut layers = vec![];
        let (inputs, cards, hd) = if let Some(dir) = cut.as_deref() {
            if graphic.is_some() {
                ensure!(!dir.join("graphics.json").try_exists()?, "nested graphic");
            }
            if let Some((id, snapshot)) = super::kit::identity(db, dir)? {
                doc = snapshot;
                studio = Some(json!({"project":id,"version":doc.version,"source":doc.source}));
            } else {
                doc.opening = optional(&dir.join("opening.json"))?;
            }
            doc.route = optional::<Route>(&dir.join("route.json"))?;
            ensure!(
                doc.route.as_ref().is_none_or(|r| r.animation.is_some()),
                "missing route animation"
            );
            let original = edit(&dir.join("edit.json"))?;
            original.validate(db)?;
            let saved = Revision::load(dir, &original)?;
            if let Some(layer) = saved.as_ref().and_then(|r| r.remotion.as_ref()) {
                ensure!(
                    graphic.is_none() && doc.opening.is_none() && doc.route.is_none(),
                    "unsupported composite"
                );
                layer.design.validate(frames)?;
                layers.push(
                    json!({"kind":"remotion","start":layer.design.start,"end":layer.design.end,
                    "design":layer.design,"revision":digest(layer)?}),
                );
            }
            ensure!(
                saved
                    .as_ref()
                    .is_none_or(|r| r.masters == self.masters.is_some()),
                "check --masters"
            );
            let tmp = tempfile::tempdir()?;
            let bed = revision::bed(
                dir,
                &self.cache,
                tmp.path(),
                &original,
                frames,
                self.music.as_deref(),
            )?;
            let videos = self.masters.as_ref().unwrap_or(&self.cache);
            let inputs = Inputs::read(
                db,
                &self.cache,
                &original,
                |id| videos.join(format!("{id}.mp4")),
                bed.as_deref(),
            )?;
            ensure!(
                saved.as_ref().is_none_or(|r| r.inputs == inputs),
                "stale render inputs or music"
            );
            let cards = revision::cards(
                db,
                self.cut.as_ref().unwrap(),
                &original,
                saved.as_ref(),
                frames,
            )?;
            (inputs, cards, saved.is_some_and(|r| r.hd))
        } else {
            let cards = captions::timeline(db, &plan)?;
            captions::validate(&cards, frames)?;
            if let Some(choice) = &doc.remotion {
                let props = choice.design.props(
                    db,
                    &self.cache,
                    &plan,
                    &self.cache.join("finishes"),
                    &cards,
                )?;
                ensure!(
                    digest((&choice.design, props))? == choice.fingerprint,
                    "stale template"
                );
            }
            (Inputs::preview(db, &self.cache, &plan)?, cards, false)
        };
        let mut overlays = overlays(&doc, frames)?;
        overlays.append(&mut layers);
        if let Some(design) = graphic {
            overlays
                .push(json!({"kind":"graphic","start":0,"end":frames.min(LENGTH),"design":design}));
        }
        let [width, height] = crate::remotion::dimensions("vertical", hd);
        let mut value = json!({
            "version":2, "fps":FPS, "samples_per_frame":SAMPLES,
            "dimensions":{"vertical":[width,height],"landscape":[height,width]},
            "studio":studio,"inputs":inputs,"edit":plan,"schedule":schedule,
            "captions":cards,"overlays":overlays
        });
        let id = digest(&value)?;
        ensure!(
            self.expect.as_ref().is_none_or(|expected| expected == &id),
            "stale edit plan"
        );
        value["id"] = Value::String(id);
        Ok(value)
    }
}
