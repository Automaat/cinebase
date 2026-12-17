use super::super::ideas::shot;
use crate::{
    edit::{FPS, Look, Plan, Sound},
    propose::{Line, prefer_clearer, spoken_lines},
};
use anyhow::{Result, ensure};
use cinebase_catalog::{Catalog, Cue, CullFlag, Scene, StudioItem, is_jpeg, timestamp};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Scope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<i64>,
    pub collection: String,
    #[serde(default)]
    pub photos: String,
    #[serde(default)]
    pub offset: i32,
}

impl Scope {
    pub fn valid(&self) -> bool {
        !self.collection.trim().is_empty()
            && self.collection.len() <= 256
            && self.photos.len() <= 256
            && (-840..=840).contains(&self.offset)
    }
}

#[derive(Serialize)]
pub(super) struct Pitch {
    #[serde(skip)]
    pub reviewed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred: Option<i64>,
    pub asset: i64,
    pub hook: i64,
    pub lines: Vec<Line>,
    pub cutaways: Vec<Insert>,
    pub photo: Option<Finale>,
}

#[derive(Serialize)]
pub(super) struct Insert {
    pub(super) asset: i64,
    pub(super) moment: i64,
    pub(super) start_ms: i64,
    pub(super) label: String,
    pub(super) gap: i64,
}

#[derive(Serialize)]
pub(super) struct Finale {
    pub(super) asset: i64,
    pub(super) revision: Option<String>,
    pub(super) gap: i64,
}

fn strength(line: &Line) -> usize {
    let words = line.text.split_whitespace().count();
    let question = line.text.contains('?');
    let number = line.text.chars().any(|c| c.is_ascii_digit());
    usize::from(question) * 4
        + usize::from(number) * 3
        + usize::from((4 * FPS..=11 * FPS).contains(&line.frames)) * 2
        + usize::from((7..=24).contains(&words))
}

fn quotes(
    asset: i64,
    cues: &[Cue],
    report: Option<&cinebase_catalog::audio::Report>,
    reviewed: bool,
) -> Vec<Line> {
    let mut seen = HashSet::new();
    let mut lines = spoken_lines(asset, cues, &[], report);
    if !reviewed {
        prefer_clearer(&mut lines, Line::measured);
    }
    lines.retain(|l| {
        let text = l.text.trim().to_lowercase();
        let words = text
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>();
        let unique = words.iter().collect::<HashSet<_>>().len();
        text.ends_with(['.', '?', '!'])
            && !text.ends_with("...")
            && !text.ends_with('…')
            && unique * 2 > words.len()
            && seen.insert(text)
    });
    lines.sort_by_key(|l| l.start_ms);
    lines
}

fn time(i: &StudioItem, offset: i32) -> Option<i64> {
    timestamp(i.captured.as_deref()?, offset)
}

struct Footage<'a> {
    item: &'a StudioItem,
    at: i64,
    scene: Scene,
}

fn inserts(pool: &[Footage<'_>], at: i64) -> Vec<Insert> {
    let mut ranked = pool
        .iter()
        .filter(|x| x.at.abs_diff(at) <= 2700)
        .collect::<Vec<_>>();
    let mut labels = HashSet::new();
    // Prefer a change of subject before showing another angle of the same scene.
    let mut picks = vec![];
    while !ranked.is_empty() && picks.len() < 6 {
        let (n, _) = ranked
            .iter()
            .enumerate()
            .min_by_key(|(_, x)| {
                (
                    labels.contains(&x.scene.label),
                    x.at.abs_diff(at) / 300,
                    std::cmp::Reverse((x.scene.quality * 1000.) as u32),
                    x.item.id,
                )
            })
            .unwrap();
        let x = ranked.remove(n);
        labels.insert(x.scene.label.clone());
        picks.push(Insert {
            asset: x.item.id,
            moment: x.scene.moment,
            start_ms: x.scene.start_ms.min(x.item.duration - 3000),
            label: x.scene.label.clone(),
            gap: x.at - at,
        });
    }
    picks
}

pub(super) fn scan(
    db: &Catalog,
    scope: &Scope,
    study: &crate::study::Report,
    visuals: &crate::visuals::Index,
    playable: impl Fn(i64) -> bool,
) -> Result<Vec<Pitch>> {
    let items = db.project_items(scope.project)?;
    let mut picks = std::collections::HashMap::new();
    if let Some(trip) = db
        .trips()?
        .iter()
        .find(|t| t.collections.contains(&scope.collection))
    {
        for c in db.culls(trip.id)? {
            picks.insert(c.info.asset, c);
        }
    }
    let mut tracks = vec![];
    let mut pool = vec![];
    let mut photos = vec![];
    for item in &items {
        if item.kind == "photo"
            && item.collection == scope.photos
            && is_jpeg(&item.path)
            && let Some(at) = time(item, scope.offset)
        {
            photos.push((item, at));
        }
        if item.collection != scope.collection || item.kind != "video" || !playable(item.id) {
            continue;
        }
        let pick = picks.get(&item.id);
        let flag = pick.map(|c| c.effective());
        if matches!(
            flag,
            Some(CullFlag::Reject | CullFlag::AudioOnly | CullFlag::Duplicate)
        ) {
            continue;
        }
        let cues = db.speech(item.id)?;
        if !cues.is_empty() {
            let reviewed = pick.is_some_and(|c| c.decision.is_some() || c.preferred.is_some());
            let lines = quotes(
                item.id,
                &cues,
                db.audio_quality(item.id)?.as_ref(),
                reviewed,
            );
            if !lines.is_empty() {
                tracks.push((item, lines, reviewed));
            }
        } else if flag != Some(CullFlag::Alternative)
            && item.duration >= 3000
            && let Some(at) = time(item, 0)
            && let Some(scene) = db
                .scenes(item.id)?
                .into_iter()
                .filter(|s| s.label != "portret")
                .filter_map(|mut scene| {
                    if let Some(cap) = study.get(&item.id)
                        && cap.path == item.path
                        && cap.collection == item.collection
                        && cap.duration == item.duration
                    {
                        let start = scene.start_ms.min(item.duration - 3000);
                        scene.quality += crate::direct::insert_quality(&cap.samples, start)? * 0.35;
                    }
                    if let Some(view) = visuals.get(&item.id) {
                        if view.quality < 2 && !pick.is_some_and(|c| c.decision.is_some()) {
                            return None;
                        }
                        scene.quality += f32::from(view.score) / 300.;
                    }
                    if let Some(c) = pick {
                        if c.info.moment == scene.moment {
                            scene.quality += 0.35;
                        }
                        if matches!(c.effective(), CullFlag::Best | CullFlag::Highlight) {
                            scene.quality += 0.25;
                        }
                    }
                    Some(scene)
                })
                .max_by(|a, b| a.quality.total_cmp(&b.quality))
        {
            pool.push(Footage {
                item,
                at: at + scene.start_ms / 1000,
                scene,
            });
        }
    }
    let mut stories = vec![];
    for (item, lines, reviewed) in tracks {
        let pick = picks.get(&item.id);
        let select_ms = pick
            .filter(|c| {
                matches!(
                    c.effective(),
                    CullFlag::Best | CullFlag::Highlight | CullFlag::Keeper
                )
            })
            .map(|c| c.info.start_ms);
        let hook = lines
            .iter()
            .max_by_key(|l| {
                (
                    strength(l) + 2 * usize::from(select_ms == Some(l.start_ms)),
                    std::cmp::Reverse(l.start_ms),
                )
            })
            .unwrap();
        let at = time(item, 0).map(|t| t + hook.start_ms / 1000);
        let cutaways = at.map_or_else(Vec::new, |t| inserts(&pool, t));
        let photo = at.and_then(|t| {
            photos
                .iter()
                .filter(|(_, p)| p.abs_diff(t) <= 1200)
                .min_by_key(|(i, p)| {
                    (
                        std::cmp::Reverse(i.rating.unwrap_or_default()),
                        p.abs_diff(t),
                        i.id,
                    )
                })
                .map(|(i, p)| Finale {
                    asset: i.id,
                    revision: i.revision.clone(),
                    gap: p - t,
                })
        });
        if lines.len() == 1 && cutaways.is_empty() && photo.is_none() {
            continue;
        }
        let score = strength(hook)
            + lines.len().min(4)
            + cutaways.len().min(3)
            + usize::from(photo.is_some()) * 3;
        stories.push((
            score,
            Pitch {
                reviewed,
                select_ms,
                preferred: match pick {
                    Some(c) if c.preferred.is_some() && c.effective() == CullFlag::Alternative => {
                        c.preferred
                    }
                    Some(c)
                        if c.effective() == CullFlag::Alternative
                            && c.info.group != item.id
                            && picks.get(&c.info.group).is_some_and(|other| {
                                matches!(
                                    other.effective(),
                                    CullFlag::Best | CullFlag::Keeper | CullFlag::Highlight
                                )
                            }) =>
                    {
                        Some(c.info.group)
                    }
                    Some(c) if c.decision.is_some() || c.effective() == CullFlag::Best => None,
                    _ => visuals
                        .get(&item.id)
                        .and_then(|v| v.preferred)
                        .filter(|id| {
                            !picks.get(id).is_some_and(|c| {
                                matches!(
                                    c.effective(),
                                    CullFlag::Reject | CullFlag::AudioOnly | CullFlag::Duplicate
                                )
                            })
                        }),
                },
                asset: item.id,
                hook: hook.start_ms,
                lines,
                cutaways,
                photo,
            },
        ));
    }
    stories.sort_by_key(|(score, p)| {
        let v = visuals.get(&p.asset);
        (
            p.preferred.is_some(),
            std::cmp::Reverse(
                picks
                    .get(&p.asset)
                    .is_some_and(|c| matches!(c.effective(), CullFlag::Highlight | CullFlag::Best)),
            ),
            std::cmp::Reverse(*score),
            std::cmp::Reverse(v.map(|x| x.score)),
            p.asset,
        )
    });
    prefer_clearer(&mut stories, |(_, p)| {
        if p.reviewed {
            return None;
        }
        p.lines.iter().find(|l| l.start_ms == p.hook)?.measured()
    });
    Ok(stories.into_iter().map(|(_, p)| p).collect())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::studio) struct Brief {
    pub scope: Scope,
    pub asset: i64,
    pub hook: i64,
    pub focus: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_frame: bool,
    pub cutaways: Vec<i64>,
    pub photo: bool,
    #[serde(default)]
    pub omit: Vec<i64>,
}

#[derive(Serialize)]
pub(super) struct Version {
    pub key: char,
    pub label: &'static str,
    pub frames: u32,
    pub quotes: Vec<i64>,
    pub plan: Plan,
}

fn sequence(lines: &[&Line], hook: usize, budget: u32) -> Vec<usize> {
    let mut left = hook;
    let mut right = hook + 1;
    let mut frames = lines[hook].frames;
    loop {
        if right < lines.len() && frames + lines[right].frames <= budget {
            frames += lines[right].frames;
            right += 1;
        } else if left > 0 && frames + lines[left - 1].frames <= budget {
            left -= 1;
            frames += lines[left].frames;
        } else {
            break;
        }
    }
    (left..right).collect()
}

pub(super) fn variants(p: &Pitch, b: &Brief, look: &Look) -> Result<Vec<Version>> {
    ensure!(
        p.asset == b.asset && b.focus <= 100 && (!b.photo || p.photo.is_some()),
        "invalid selection"
    );
    let lines = p
        .lines
        .iter()
        .filter(|l| !b.omit.contains(&l.start_ms))
        .collect::<Vec<_>>();
    let hook = lines
        .iter()
        .position(|l| l.start_ms == b.hook)
        .ok_or_else(|| anyhow::anyhow!("unknown hook"))?;
    ensure!(p.lines.len() - lines.len() == b.omit.len(), "unknown quote");
    let mut used = HashSet::new();
    let mut inserts = vec![];
    for id in &b.cutaways {
        ensure!(used.insert(*id), "duplicate cutaway");
        inserts.push(
            p.cutaways
                .iter()
                .find(|c| c.asset == *id)
                .ok_or_else(|| anyhow::anyhow!("unknown cutaway"))?,
        );
    }
    let mut versions = Vec::new();
    let mut seen = HashSet::new();
    let title = lines[hook].text.chars().take(42).collect::<String>();
    for (key, label, indices) in [
        ('a', "Cytat", vec![hook]),
        ('b', "Opowieść", sequence(&lines, hook, 42 * FPS)),
        ('c', "W obrazach", sequence(&lines, hook, 20 * FPS)),
    ] {
        let mut plan = Plan {
            version: 1,
            name: format!("{label} · {title}"),
            shots: vec![],
            audio: vec![],
            sound: Default::default(),
        };
        let mut frames = 0;
        let mut quotes = vec![];
        let mut pool = inserts.iter();
        for index in indices {
            let l = lines[index];
            quotes.push(l.start_ms);
            plan.audio.push(Sound {
                asset: p.asset,
                start_ms: l.start_ms,
                frames: l.frames,
                at_frame: frames,
                gain_db: 0.,
                speech: true,
            });
            frames += l.frames;
            let mut sync = shot(p.asset, l.start_ms, l.frames, look.clone());
            sync.focus_x = f32::from(b.focus) / 100.;
            if key == 'c'
                && let Some(c) = pool.next()
            {
                let n = if l.frames < 3 * FPS {
                    l.frames
                } else {
                    (l.frames / 2).min(3 * FPS)
                };
                plan.shots.push(shot(c.asset, c.start_ms, n, look.clone()));
                sync.start_ms += (i64::from(n) * 1000 + 15) / i64::from(FPS);
                sync.frames -= n;
            }
            if sync.frames > 0 {
                plan.shots.push(sync);
            }
        }
        if key != 'a'
            && b.photo
            && let Some(photo) = &p.photo
        {
            let mut still = shot(photo.asset, 0, 3 * FPS, Look::Native);
            still.fit = true;
            plan.shots.push(still);
            frames += 3 * FPS;
        }
        plan.default_speech_cleanup();
        plan.shots.last_mut().unwrap().fade_out = true;
        if seen.insert(serde_json::to_vec(&(&plan.audio, &plan.shots))?) {
            versions.push(Version {
                key,
                label,
                frames,
                quotes,
                plan,
            });
        }
    }
    ensure!(versions.len() > 1, "need distinct versions");
    Ok(versions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study::Sample;

    fn lines(texts: &[&str]) -> Vec<Line> {
        let cues = texts
            .iter()
            .enumerate()
            .map(|(i, text)| Cue {
                start_ms: i as i64 * 6500,
                end_ms: i as i64 * 6500 + 5800,
                text: text.to_string(),
            })
            .collect::<Vec<_>>();
        quotes(1, &cues, None, false)
    }

    fn example() -> (Pitch, Brief) {
        let pitch = Pitch {
            reviewed: false,
            select_ms: None,
            preferred: None,
            asset: 1,
            hook: 6500,
            lines: lines(&[
                "We boarded the boat this morning.",
                "Why are we here at 4 am?",
                "This is when the tide turns.",
                "We made it home for breakfast.",
            ]),
            cutaways: vec![Insert {
                asset: 2,
                moment: 5,
                label: "shore".into(),
                start_ms: 1000,
                gap: 16,
            }],
            photo: Some(Finale {
                asset: 3,
                revision: Some("first".into()),
                gap: 60,
            }),
        };
        let brief = Brief {
            asset: 1,
            hook: 6500,
            focus: 36,
            auto_frame: false,
            photo: true,
            cutaways: vec![2],
            omit: vec![],
            scope: Scope {
                project: None,
                collection: "trip".into(),
                photos: "album".into(),
                offset: 0,
            },
        };
        (pitch, brief)
    }

    #[test]
    fn ignore_repetitions_and_fragments() {
        let quotes = lines(&[
            "Oh no oh no oh no.",
            "Waiting for a train...",
            "Waiting for a train,",
            "The train just left the station.",
            "The train just left the station.",
        ]);
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].start_ms, 19500);
    }

    #[test]
    fn preserve_sync_under_cutaways_and_reveal() {
        let (p, b) = example();
        let versions = variants(&p, &b, &Look::LogPreview).unwrap();
        assert_eq!(versions.len(), 3);
        assert_eq!(versions[0].quotes, [6500]);
        assert_eq!(versions[1].quotes, [0, 6500, 13000, 19500]);
        assert_eq!(versions[2].quotes, [6500, 13000, 19500]);
        let plan = &versions[2].plan;
        assert_eq!(plan.audio[0].asset, 1);
        assert_eq!(plan.audio[1].at_frame, 174);
        assert_eq!(plan.shots[0].asset, 2);
        assert_eq!(plan.shots[0].frames, 87);
        assert_eq!(plan.shots[1].start_ms, 9400);
        assert_eq!(plan.shots[1].focus_x, 0.36);
        let last = plan.shots.last().unwrap();
        assert!(last.fit && last.fade_out && last.look == Look::Native);
        assert_eq!(versions[2].frames, 612);
        assert_eq!(
            versions[2].frames,
            plan.shots.iter().map(|s| s.frames).sum::<u32>()
        );
    }

    #[test]
    fn reject_unknown_sources_and_duplicate_variants() {
        let (p, mut b) = example();
        b.cutaways = vec![2, 2];
        assert!(variants(&p, &b, &Look::Native).is_err());
        b.cutaways = vec![4];
        assert!(variants(&p, &b, &Look::Native).is_err());
        b.cutaways.clear();
        b.photo = false;
        b.omit = vec![6500];
        assert!(variants(&p, &b, &Look::Native).is_err());
        b.omit = vec![0, 19500];
        let cuts = variants(&p, &b, &Look::Native).unwrap();
        assert_eq!(cuts.len(), 2);
        assert_eq!(cuts[1].quotes, [6500, 13000]);
        b.omit.push(13000);
        assert!(variants(&p, &b, &Look::Native).is_err());
    }

    #[test]
    fn poor_samples_disqualify_the_entire_insert() {
        let mut samples = (0..12)
            .map(|_| Sample {
                motion: 1.,
                clipped: 0.,
                detail: 4.,
                light: 0.4,
                hash: 0,
            })
            .collect::<Vec<_>>();
        assert!(crate::direct::insert_quality(&samples, 0).is_some());
        samples[6].detail = 0.1;
        assert!(crate::direct::insert_quality(&samples, 0).is_none());
    }

    #[test]
    fn changes_to_quotes_or_lightroom_export_invalidate_revision() {
        let (mut pitch, _) = example();
        let id = super::super::digest(&pitch).unwrap();
        pitch.photo.as_mut().unwrap().revision = Some("second".into());
        let next = super::super::digest(&pitch).unwrap();
        assert_ne!(id, next);
        pitch.lines[0].text.push('!');
        assert_ne!(next, super::super::digest(&pitch).unwrap());
    }
}
