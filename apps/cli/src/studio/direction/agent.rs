mod model;

use super::{
    App, Catalog, Config, Look, Web, cache, digest, failed,
    planner::{Brief, Pitch},
    schedule, slug, stories,
};
use crate::{
    edit::{FPS, Plan, Sound},
    studio::ideas::shot,
};
use anyhow::{Context, Result, bail, ensure};
use axum::{Json, extract::State, http::StatusCode};
use cinebase_catalog::timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

const LIMIT: u32 = 45 * FPS;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Input {
    brief: Brief,
    revision: String,
    goal: String,
    ending: Option<String>,
}

#[derive(Serialize)]
struct Quote {
    asset: i64,
    start_ms: i64,
    frames: u32,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<cinebase_catalog::audio::Excerpt>,
}

#[derive(Serialize)]
struct Insert {
    asset: i64,
    start_ms: i64,
    label: String,
}

#[derive(Serialize)]
struct Material {
    quotes: Vec<Quote>,
    inserts: Vec<Insert>,
    photo: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Beat {
    quote: usize,
    insert: usize,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    title: String,
    beats: Vec<Beat>,
    note: String,
}

pub(super) fn installed(cache: &Path) -> bool {
    let base = cache.join("agent");
    base.join("runtime/llama-completion").is_file() && base.join("model.gguf").is_file()
}

pub(super) fn repeated(a: &str, b: &str) -> bool {
    let words = |s: &str| {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let a = words(a);
    let b = words(b);
    a == b
        || a.windows(5).any(|x| b.windows(5).any(|y| x == y))
        || (a.len() >= 4 && b.len() >= 4 && a[..4] == b[..4])
}

fn material(db: &Catalog, pitches: &[Pitch], anchor: &Pitch, brief: &Brief) -> Result<Material> {
    ensure!(
        brief.focus <= 100 && brief.omit.len() <= anchor.lines.len(),
        "invalid selection"
    );
    let photo = if brief.photo {
        Some(anchor.photo.as_ref().context("missing photo")?.asset)
    } else {
        None
    };
    let mut inserts = vec![];
    let mut used = HashSet::new();
    for id in &brief.cutaways {
        ensure!(used.insert(*id), "duplicate insert");
        let c = anchor
            .cutaways
            .iter()
            .find(|c| c.asset == *id)
            .context("unknown insert")?;
        inserts.push(Insert {
            asset: c.asset,
            start_ms: c.start_ms,
            label: c.label.clone(),
        });
    }
    let times = db
        .studio_items()?
        .into_iter()
        .filter_map(|i| Some((i.id, timestamp(i.captured.as_deref()?, 0)?)))
        .collect::<HashMap<_, _>>();
    let at = times.get(&anchor.asset).context("missing time")? + brief.hook / 1000;
    let mut pool = vec![];
    for p in pitches {
        let Some(t) = times.get(&p.asset) else {
            continue;
        };
        for l in &p.lines {
            if p.asset == anchor.asset && brief.omit.contains(&l.start_ms) {
                continue;
            }
            let delta = at.abs_diff(t + l.start_ms / 1000);
            let required = p.asset == anchor.asset && l.start_ms == brief.hook;
            if (required || delta <= 5400) && l.text.len() <= 800 {
                pool.push((!required, p.preferred.is_some(), delta, l, p.reviewed));
            }
        }
    }
    ensure!(
        brief.omit.iter().collect::<HashSet<_>>().len() == brief.omit.len()
            && brief
                .omit
                .iter()
                .all(|t| anchor.lines.iter().any(|l| l.start_ms == *t)),
        "unknown omission"
    );
    pool.sort_by_key(|(optional, retake, gap, l, _)| {
        (*optional, *retake, *gap, l.asset, l.start_ms)
    });
    ensure!(pool.first().is_some_and(|x| !x.0), "missing quote");
    crate::propose::prefer_clearer(&mut pool[1..], |(_, _, _, line, reviewed)| {
        if *reviewed { None } else { line.measured() }
    });
    let mut quotes: Vec<Quote> = vec![];
    let mut counts = HashMap::<i64, usize>::new();
    let mut bytes = 0;
    for (_, _, _, line, _) in pool {
        let n = counts.entry(line.asset).or_default();
        if *n >= 6 || quotes.iter().any(|q| repeated(&q.text, &line.text)) {
            continue;
        }
        bytes += line.text.len();
        if bytes > 8500 || quotes.len() == 28 {
            break;
        }
        *n += 1;
        quotes.push(Quote {
            asset: line.asset,
            start_ms: line.start_ms,
            frames: line.frames,
            text: line.text.clone(),
            audio: line.audio.clone(),
        });
    }
    ensure!(
        quotes.iter().any(|l| l.asset != anchor.asset),
        "need another recording"
    );
    Ok(Material {
        quotes,
        inserts,
        photo,
    })
}

pub(super) fn endings(
    db: &Catalog,
    pitches: &[Pitch],
    anchor: &Pitch,
    brief: &Brief,
) -> Web<Value> {
    let Ok(data) = material(db, pitches, anchor, brief) else {
        return Ok(json!([]));
    };
    let mut values = vec![];
    for q in data.quotes.iter().skip(1) {
        values.push(json!({"id":digest(q)?,"asset":q.asset,"text":q.text,"audio":q.audio}));
    }
    Ok(Value::Array(values))
}

fn pin(d: &mut Decision, ending: usize) {
    let last = d
        .beats
        .iter()
        .position(|b| b.quote == ending)
        .map(|i| d.beats.remove(i))
        .unwrap_or(Beat {
            quote: ending,
            insert: 0,
        });
    d.beats.push(last);
}

impl Material {
    fn alternative(
        &self,
        draft: &Decision,
        end: Option<usize>,
        focus: u8,
        look: &Look,
    ) -> Option<(Decision, Plan)> {
        // Drop one optional line while retaining the main quote, ending and source diversity.
        for (i, b) in draft.beats.iter().enumerate().rev() {
            if b.quote == 1 || Some(b.quote) == end {
                continue;
            }
            let mut shorter = draft.clone();
            shorter.beats.remove(i);
            if let Ok(plan) = self.compile(&shorter, focus, look) {
                return Some((shorter, plan));
            }
        }
        let mut other = draft.clone();
        if other.beats.iter().any(|b| b.insert != 0) {
            for b in &mut other.beats {
                b.insert = 0;
            }
        } else if !self.inserts.is_empty() {
            other.beats[0].insert = 1;
        } else {
            return None;
        }
        self.compile(&other, focus, look)
            .ok()
            .map(|plan| (other, plan))
    }

    fn summary(&self, decision: &Decision, previous: Option<&Decision>) -> String {
        // Derive the public change log from source IDs. Model prose can misreport its own edit.
        let quotes = |d: &Decision| d.beats.iter().map(|b| b.quote).collect::<Vec<_>>();
        let current = quotes(decision);
        let Some(old) = previous else {
            let sources = current
                .iter()
                .map(|i| self.quotes[*i - 1].asset)
                .collect::<HashSet<_>>();
            return format!(
                "Nagrania źródłowe · {}. Pierwsza wypowiedź pochodzi z klipu #{}.",
                sources.len(),
                self.quotes[current[0] - 1].asset
            );
        };
        let original = quotes(old);
        let mut changes = vec![];
        for (verb, from, to) in [
            ("Usunięto", &original, &current),
            ("Dodano", &current, &original),
        ] {
            for id in from.iter().filter(|id| !to.contains(id)) {
                let text = &self.quotes[*id - 1].text;
                let excerpt = text.chars().take(78).collect::<String>();
                let end = if excerpt.len() < text.len() {
                    "…"
                } else {
                    ""
                };
                changes.push(format!("{verb} „{excerpt}{end}”"));
            }
        }
        if changes.is_empty() {
            changes.push(
                if original == current {
                    "Zmieniono przebitki."
                } else {
                    "Zmieniono kolejność wypowiedzi."
                }
                .into(),
            );
        }
        changes.join(" ")
    }

    fn prompt(&self, goal: &str, review: &Value) -> Value {
        let quotes = self
            .quotes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                json!({
                    "id":i+1,"recording":l.asset,"seconds":l.frames.div_ceil(FPS),"text":l.text,
                    "clarity":l.audio.as_ref().and_then(|a| a.clarity)
                })
            })
            .collect::<Vec<_>>();
        let inserts = self
            .inserts
            .iter()
            .enumerate()
            .map(|(i, c)| json!({"id":i+1,"scene":c.label}))
            .collect::<Vec<_>>();
        json!({"mode":if review.is_null(){"draft"}else{"revision"},"goal":goal,
            "speech_budget_seconds":45,"quotes":quotes,"inserts":inserts,"photo_finale":self.photo.is_some(),"review":review})
    }

    fn compile(&self, d: &Decision, focus: u8, look: &Look) -> Result<Plan> {
        ensure!(
            (2..=6).contains(&d.beats.len()) && d.beats.iter().any(|b| b.quote == 1),
            "include quote 1 in 2 to 6 beats"
        );
        ensure!(
            !d.title.trim().is_empty()
                && d.title.len() <= 175
                && !d.note.trim().is_empty()
                && d.note.len() <= 1280,
            "shorten or complete the title and note"
        );
        let mut plan = Plan {
            version: 1,
            name: d.title.clone(),
            audio: vec![],
            sound: Default::default(),
            shots: vec![],
        };
        let mut at = 0;
        let mut voices = HashSet::new();
        let mut used = HashSet::new();
        let mut inserts = HashSet::new();
        for beat in &d.beats {
            let l = self
                .quotes
                .get(beat.quote.wrapping_sub(1))
                .context("unknown quote")?;
            ensure!(used.insert(beat.quote), "use each quote only once");
            voices.insert(l.asset);
            plan.audio.push(Sound {
                asset: l.asset,
                start_ms: l.start_ms,
                frames: l.frames,
                at_frame: at,
                gain_db: 0.,
                speech: true,
            });
            at += l.frames;
            ensure!(at <= LIMIT, "reduce speech to at most 45 seconds");
            let mut sync = shot(l.asset, l.start_ms, l.frames, look.clone());
            if l.asset == self.quotes[0].asset {
                sync.focus_x = f32::from(focus) / 100.;
            }
            if beat.insert != 0 {
                ensure!(inserts.insert(beat.insert), "use each insert only once");
                let c = self
                    .inserts
                    .get(beat.insert - 1)
                    .context("unknown insert")?;
                let frames = (l.frames / 2).min(3 * FPS);
                plan.shots
                    .push(shot(c.asset, c.start_ms, frames, look.clone()));
                sync.start_ms += (i64::from(frames) * 1000 + 15) / i64::from(FPS);
                sync.frames -= frames;
            }
            plan.shots.push(sync);
        }
        ensure!(
            voices.len() >= 2,
            "choose quotes from two or more different recording numbers"
        );
        if let Some(photo) = self.photo {
            let mut still = shot(photo, 0, 3 * FPS, Look::Native);
            still.fit = true;
            plan.shots.push(still);
        }
        plan.shots.last_mut().unwrap().fade_out = true;
        plan.default_speech_cleanup();
        Ok(plan)
    }
}

struct Job {
    route: Option<crate::studio::routes::Route>,
    overrides: crate::finishing::Overrides,
    app: App,
    db: Catalog,
    cfg: Config,
    input: Input,
    material: Material,
    end_id: Option<usize>,
    id: String,
    look: Look,
}

impl Job {
    fn stage(&self, name: &'static str) {
        if let Ok(mut jobs) = self.app.jobs.lock() {
            jobs.stage = Some(name);
        }
    }

    fn decide(
        &self,
        cache: &Path,
        review: &Value,
        previous: Option<&Decision>,
    ) -> Result<(Decision, Plan, bool)> {
        let mut prompt = self.material.prompt(&self.input.goal, review);
        for (i, c) in self.material.inserts.iter().enumerate() {
            if let Some(view) = self.app.visuals.get(&c.asset) {
                prompt["inserts"][i]["visual"] = json!(view);
            }
        }
        if let Some(end) = self.end_id {
            prompt["required_last_quote"] = json!(end);
        }
        for attempt in 0..3 {
            let mut d = model::infer(
                &cache.join("agent"),
                &prompt,
                self.material.quotes.len(),
                self.material.inserts.len(),
                42 + attempt,
            )?;
            if let Some(end) = self.end_id {
                pin(&mut d, end);
            }
            let validation = self
                .material
                .compile(&d, self.input.brief.focus, &self.look);
            let problem = match validation {
                Err(e) => e.to_string(),
                Ok(_) if previous.is_some_and(|p| p.beats == d.beats) => {
                    "Change quote selection or an insert. This is the same cut.".into()
                }
                Ok(plan) => {
                    plan.validate(&self.db)?;
                    return Ok((d, plan, false));
                }
            };
            eprintln!(
                "Story {} pass {} attempt {} rejected: {problem}",
                self.id,
                if previous.is_some() { 2 } else { 1 },
                attempt + 1
            );
            prompt["repair"] = json!({"rejected":d.beats,"reason":problem});
        }
        if let Some(draft) = previous
            && let Some((decision, plan)) =
                self.material
                    .alternative(draft, self.end_id, self.input.brief.focus, &self.look)
        {
            plan.validate(&self.db)?;
            return Ok((decision, plan, true));
        }
        bail!("model did not produce a valid distinct cut")
    }

    fn run(self, cache: &Path) -> Result<()> {
        let root = cache.join("edits");
        fs::create_dir_all(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "invalid edits folder");
        let stage = tempfile::tempdir_in(&root)?;
        let mut previous = None;
        let mut review = Value::Null;
        let mut cuts = vec![];
        let mut outputs = vec![];
        for (key, label) in [('a', "Szkic AI"), ('b', "Po korekcie")] {
            self.stage(if key == 'a' { "writing" } else { "revising" });
            let (decision, mut plan, fallback) = self.decide(cache, &review, previous.as_ref())?;
            plan.name = format!(
                "{label} · {}",
                self.input.goal.trim().chars().take(42).collect::<String>()
            );
            let name = slug(&self.id, key);
            let output = stage.path().join(&name);
            ensure!(!root.join(&name).try_exists()?, "existing edit");
            self.stage(if key == 'a' {
                "rendering_draft"
            } else {
                "rendering_revision"
            });
            let tracked = if self.input.brief.auto_frame {
                crate::visuals::tracking::apply(&mut plan, &self.app.tracks, None)
            } else {
                0
            };
            crate::finishing::attach(&self.db, cache, &mut plan, &self.overrides)?;
            self.cfg.render(
                &self.db,
                &self.input.brief.scope.collection,
                &plan,
                cache,
                &output,
                self.route.as_ref(),
            )?;
            let mut checks = assess(&output, &plan)?;
            checks["tracked"] = json!(tracked);
            let text = decision
                .beats
                .iter()
                .map(|b| self.material.quotes[b.quote - 1].text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            checks["visual"] = crate::visuals::review(
                cache,
                &output,
                plan.shots.iter().map(|s| s.frames).sum(),
                &text,
            )
            .unwrap_or_else(|e| {
                eprintln!("Visual review unavailable: {e}");
                Value::Null
            });
            let timeline=decision.beats.iter().map(|b|{
                let line=&self.material.quotes[b.quote-1];
                json!({"quote":b.quote,"text":line.text,"insert":b.insert,"seconds":line.frames.div_ceil(FPS)})
            }).collect::<Vec<_>>();
            review = json!({"timeline":timeline,"measurements":checks});
            let quotes = decision
                .beats
                .iter()
                .map(|b| &self.material.quotes[b.quote - 1])
                .collect::<Vec<_>>();
            let shots = plan
                .shots
                .iter()
                .map(|s| json!({"asset":s.asset,"frames":s.frames,"start_ms":s.start_ms}))
                .collect::<Vec<_>>();
            let mut note = self.material.summary(&decision, previous.as_ref());
            if fallback {
                note.insert_str(
                    0,
                    "Wariant regułowy. Model nie zaproponował innej poprawnej wersji. ",
                );
            }
            cuts.push(json!({
                "key":key, "label":label, "slug":name, "note":note, "checks":checks, "fallback":fallback,
                "quotes":quotes, "shots":shots, "frames":plan.shots.iter().map(|s|s.frames).sum::<u32>()
            }));
            outputs.push((output, root.join(name)));
            previous = Some(decision);
        }
        let goal = self.input.goal.trim();
        let title = goal.split_inclusive(['.', '?', '!']).next().unwrap_or(goal);
        let result = json!({
            "id":self.id, "title":title, "brief":self.input.brief, "agent":true, "goal":goal, "cuts":cuts
        });
        fs::write(
            outputs[0].0.join("review.json"),
            serde_json::to_vec(&result)?,
        )?;
        let [(a, dest_a), (b, dest_b)]: [_; 2] = outputs.try_into().unwrap();
        fs::rename(&b, &dest_b)?;
        if let Err(e) = fs::rename(a, dest_a) {
            fs::rename(dest_b, b)?;
            return Err(e.into());
        }
        Ok(())
    }
}

fn assess(output: &Path, plan: &Plan) -> Result<Value> {
    let samples = crate::study::analyze(&output.join("vertical.mp4"))?;
    let mut at = 0;
    let mut warnings = vec![];
    for (n, s) in plan.shots.iter().enumerate() {
        let start = at;
        at += s.frames;
        let span = samples.iter().enumerate().filter(|(i, _)| {
            let frame = *i as u32 * FPS;
            frame >= start * 4 && frame < at * 4
        });
        let poor = span
            .filter(|(_, x)| x.detail < 0.9 || x.clipped > 0.5 || x.light < 0.06 || x.light > 0.94)
            .count();
        if poor >= 2 {
            warnings.push(json!({"shot":n+1,"asset":s.asset,"poor_samples":poor}));
        }
    }
    Ok(json!({"seconds":at as f32/FPS as f32,"samples":samples.len(),"warnings":warnings}))
}

fn prepare(app: App, input: Input) -> Web<Job> {
    let cache = cache(&app)?;
    if !installed(cache) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    if input.goal.trim().is_empty() || input.goal.len() > 700 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let db = Catalog::read_view(&app.path).map_err(failed)?;
    db.check_project_kind(input.brief.scope.project, "reel")
        .map_err(|_| StatusCode::CONFLICT)?;
    let pitches = stories(&app, &db, &input.brief.scope)?;
    let anchor = pitches
        .iter()
        .find(|p| p.asset == input.brief.asset)
        .ok_or(StatusCode::CONFLICT)?;
    if digest(anchor)? != input.revision {
        return Err(StatusCode::CONFLICT);
    }
    let material = material(&db, &pitches, anchor, &input.brief)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let cfg: Config =
        serde_json::from_slice(&fs::read(cache.join("director.json")).map_err(failed)?)
            .map_err(failed)?;
    let look = cfg
        .luts
        .get(&input.brief.scope.collection)
        .map(|p| Look::from_lut(p))
        .transpose()
        .map_err(failed)?
        .unwrap_or_default();
    let end_id = if let Some(token) = &input.ending {
        let mut found = None;
        for (i, q) in material.quotes.iter().enumerate().skip(1) {
            if digest(q)? == *token {
                found = Some(i + 1);
                break;
            }
        }
        Some(found.ok_or(StatusCode::CONFLICT)?)
    } else {
        None
    };
    let relevant = material
        .quotes
        .iter()
        .map(|q| q.asset)
        .chain(material.inserts.iter().map(|i| i.asset))
        .map(|asset| {
            (
                asset,
                app.visuals.get(&asset),
                if input.brief.auto_frame {
                    app.tracks.get(&asset)
                } else {
                    None
                },
            )
        })
        .collect::<Vec<_>>();
    let mut id = digest(&(
        "agent-v4",
        crate::sound::cleanup::identity(&db, cache, material.quotes.iter().map(|q| q.asset))
            .map_err(failed)?,
        &relevant,
        crate::visuals::model::installed(cache),
        &input.brief,
        &input.goal,
        &input.revision,
        &material,
        &look,
        &cfg.caption_font,
        cfg.caption_face,
    ))?;
    let overrides = crate::finishing::load(cache).map_err(failed)?;
    if !overrides.is_empty() {
        id = digest(&(id, &overrides))?;
    }
    if let Some(end) = end_id {
        id = digest(&(id, end))?;
    }
    let route = crate::studio::timelines::animation(&db, input.brief.scope.project)?;
    if let Some(layer) = &route {
        id = digest(&("route-v1", id, layer))?;
    }
    Ok(Job {
        route,
        overrides,
        end_id,
        app,
        db,
        cfg,
        input,
        material,
        id,
        look,
    })
}

pub(in crate::studio) async fn narrative(
    State(app): State<App>,
    Json(data): Json<Input>,
) -> Web<Json<Value>> {
    let project = data.brief.scope.project;
    let worker = app.clone();
    let job = tokio::task::spawn_blocking(move || prepare(worker, data))
        .await
        .map_err(failed)??;
    let family = format!("story-{}", job.id);
    let result = schedule(app.clone(), job.id.clone(), move |cache| job.run(cache))?;
    super::super::projects::record(&app, project, &family)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Material {
        Material {
            quotes: [
                (11, "Słońce nie zachodzi."),
                (12, "Zasypiam dopiero o północy."),
                (11, "To był długi dzień."),
            ]
            .into_iter()
            .map(|(asset, text)| Quote {
                audio: None,
                asset,
                start_ms: 500,
                frames: 180,
                text: text.into(),
            })
            .collect(),
            inserts: vec![Insert {
                asset: 40,
                start_ms: 3000,
                label: "sea".into(),
            }],
            photo: Some(50),
        }
    }

    fn draft(selection: &[(usize, usize)]) -> Decision {
        Decision {
            title: "Trip".into(),
            note: "Incorrect change.".into(),
            beats: selection
                .iter()
                .map(|&(quote, insert)| Beat { quote, insert })
                .collect(),
        }
    }

    #[test]
    fn exclude_retakes_and_keep_new_information() {
        assert!(repeated(
            "Cześć wszystkim, tu jestem ja.",
            "Cześć wszystkim! Tu jestem znowu."
        ));
        assert!(repeated(
            "To moje drugie podejście do tego vloga.",
            "Oto moje drugie podejście do tego vloga po latach."
        ));
        assert!(!repeated(
            "Wtedy była noc polarna.",
            "Teraz jest dzień polarny."
        ));
    }

    #[test]
    fn compile_only_known_quotes_and_inserts() {
        let m = example();
        let plan = m
            .compile(&draft(&[(1, 1), (2, 0)]), 39, &Look::LogPreview)
            .unwrap();
        assert_eq!(plan.audio[0].asset, 11);
        assert_eq!(plan.audio[1].at_frame, 180);
        assert_eq!(plan.audio[1].asset, 12);
        assert_eq!(plan.shots[0].asset, 40);
        assert_eq!(plan.shots[1].start_ms, 3500);
        assert_eq!(plan.shots[1].focus_x, 0.39);
        assert_eq!(plan.shots[2].focus_x, 0.5);
        assert!(plan.shots[3].fit && plan.shots[3].fade_out);
        assert_eq!(plan.shots[3].look, Look::Native);
        assert_eq!(plan.shots.iter().map(|s| s.frames).sum::<u32>(), 450);
    }

    #[test]
    fn reject_fabricated_repeated_or_single_source_plans() {
        let mut m = example();
        for bad in [
            [(1, 0), (0, 0)],
            [(1, 0), (99, 0)],
            [(1, 2), (2, 0)],
            [(1, 1), (2, 1)],
            [(1, 0), (3, 0)],
            [(2, 0), (3, 0)],
            [(1, 0), (1, 0)],
        ] {
            assert!(m.compile(&draft(&bad), 50, &Look::Native).is_err());
        }
        m.quotes[1].frames = LIMIT;
        assert!(
            m.compile(&draft(&[(1, 0), (2, 0)]), 50, &Look::Native)
                .is_err()
        );
        assert!(serde_json::from_str::<Beat>(r#"{"quote":1,"insert":0,"start_ms":300}"#).is_err());
    }

    #[test]
    fn pinned_payoff_is_last_even_when_the_model_omits_it() {
        let mut d = draft(&[(1, 0), (2, 1)]);
        pin(&mut d, 3);
        assert_eq!(d.beats.last().unwrap().quote, 3);
        pin(&mut d, 2);
        assert_eq!(d.beats.len(), 3);
        assert_eq!(d.beats.last().unwrap().insert, 1);
    }

    #[test]
    fn fallback_preserves_pinned_sources() {
        let m = example();
        let a = draft(&[(1, 0), (3, 0), (2, 0)]);
        let (b, plan) = m.alternative(&a, Some(2), 50, &Look::Native).unwrap();
        assert_eq!(b.beats.len(), 2);
        assert_eq!(plan.audio[1].asset, 12);
        let (c, _) = m.alternative(&b, Some(2), 50, &Look::Native).unwrap();
        assert_eq!(c.beats[0].insert, 1);
        assert_eq!(c.beats[1].quote, 2);
    }

    #[test]
    fn review_comes_from_actual_timelines() {
        let m = example();
        let a = draft(&[(1, 1), (2, 0), (3, 0)]);
        let b = draft(&[(1, 1), (2, 0)]);
        assert_eq!(m.summary(&b, Some(&a)), "Usunięto „To był długi dzień.”");
        assert_eq!(
            m.summary(&draft(&[(1, 0), (2, 0)]), Some(&b)),
            "Zmieniono przebitki."
        );
    }
}
