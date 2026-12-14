use crate::edit::Plan;
use anyhow::{Result, ensure};
use cinebase_catalog::Catalog;
use std::{fs, path::PathBuf};

#[derive(clap::Args)]
pub struct Reframe {
    pub plan: PathBuf,
    /// Per-shot normalized horizontal target positions at uniform intervals
    pub tracks: PathBuf,
    pub output: PathBuf,
}

pub(crate) fn smooth(row: &[Option<f32>]) -> Result<Vec<f32>> {
    ensure!(
        row.len() <= 33 && row.iter().flatten().all(|x| (0.0..=1.0).contains(x)),
        "invalid framing samples"
    );
    if row.iter().flatten().count() < 2 || row.iter().flatten().count() * 2 < row.len() {
        return Ok(vec![]);
    }
    let mut filled = Vec::new();
    for (i, p) in row.iter().enumerate() {
        let value = match p {
            Some(x) => *x,
            None => {
                let before = row[..i].iter().rposition(Option::is_some);
                let after = row[i..].iter().position(Option::is_some).map(|d| i + d);
                match (before, after) {
                    (Some(a), Some(b)) => {
                        row[a].unwrap()
                            + (row[b].unwrap() - row[a].unwrap()) * (i - a) as f32 / (b - a) as f32
                    }
                    (Some(a), None) => row[a].unwrap(),
                    (None, Some(b)) => row[b].unwrap(),
                    _ => unreachable!(),
                }
            }
        };
        filled.push(value);
    }
    Ok((0..filled.len())
        .map(|i| {
            (filled[i.saturating_sub(1)] + 2. * filled[i] + filled[(i + 1).min(filled.len() - 1)])
                * 0.25
        })
        .collect())
}

pub fn reframe(db: &Catalog, o: Reframe) -> Result<Plan> {
    let mut plan: Plan = serde_json::from_slice(&fs::read(o.plan)?)?;
    let tracks: Vec<Vec<Option<f32>>> = serde_json::from_slice(&fs::read(o.tracks)?)?;
    ensure!(
        tracks.len() == plan.shots.len(),
        "expected one track per shot"
    );
    for (s, row) in plan.shots.iter_mut().zip(tracks) {
        let curve = smooth(&row)?;
        if let Some((&x, rest)) = curve.split_first() {
            s.focus_x = x;
            s.pan = rest.to_vec();
        }
    }
    plan.validate(db)?;
    serde_json::to_writer_pretty(fs::File::create_new(o.output)?, &plan)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interpolate_and_ignore_sparse_detections() {
        assert_eq!(
            smooth(&[Some(0.), None, Some(1.)]).unwrap(),
            [0.125, 0.5, 0.875]
        );
        assert!(smooth(&[None, Some(0.5), None]).unwrap().is_empty());
        assert!(smooth(&[Some(-1.)]).is_err());
    }
}
