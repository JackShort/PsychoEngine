//! Measurements an agent can act on: holes, floating parts, overlaps through
//! the whole joint motion, size and budget. Owner: check.
//!
//! An agent sees still pictures and misses small gaps, so these numbers cover
//! what a picture hides. Every finding says what was measured and one change
//! that would fix it. A false alarm teaches an agent to stop reading, so each
//! rule prefers silence when a shape could be deliberate, and `touches` on a
//! part is always taken as "I meant that".
pub mod body;
#[cfg(test)]
mod body_tests;
mod clips;
mod decals;
pub mod depth;
#[cfg(test)]
pub mod fixtures;
pub mod measure;
#[cfg(test)]
mod measure_tests;
mod memo;
pub mod motion;
mod parts;
mod pieces;
mod reach;
mod rest;
mod rig;
pub mod scene;
#[cfg(test)]
mod noise_tests;
#[cfg(test)]
mod tests;
mod text;
pub mod tri;
mod whole;

pub use memo::Cache;
pub use pieces::PIECES;

use crate::kernel::{doc::Doc, model::Model};
use glam::DVec3;
use scene::Scene;
use serde::Serialize;

/// Findings listed before the rest become one line.
const MOST: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    /// The model is broken or will misbehave.
    Problem,
    /// Probably a mistake. The agent should look.
    Warning,
    Note,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub level: Level,
    /// Stable identifier such as `parts_overlap`.
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fix: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// Where to look, in model space. Previews mark it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 3]>,
    /// Joint values, in recipe units, that show the problem.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pose: std::collections::BTreeMap<String, f64>,
}
impl Finding {
    pub fn new(level: Level, code: &str, message: impl Into<String>) -> Self {
        Self {
            level,
            code: code.into(),
            message: message.into(),
            fix: String::new(),
            parts: vec![],
            at: None,
            pose: Default::default(),
        }
    }
    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = fix.into();
        self
    }
    fn parts<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        for name in names {
            let name = name.into();
            if !self.parts.contains(&name) {
                self.parts.push(name);
            }
        }
        self
    }
    fn at(mut self, p: Option<DVec3>) -> Self {
        self.at = p.map(|p| p.to_array().map(|x| (x * 1e5).round() / 1e5 + 0.));
        self
    }
    fn pose(mut self, values: impl IntoIterator<Item = (String, f64)>) -> Self {
        self.pose.extend(values);
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// No problems. Warnings do not clear it.
    pub ok: bool,
    /// Worst first.
    pub findings: Vec<Finding>,
    pub size: [f64; 3],
    pub triangles: usize,
    /// One row for each part. See `measure::table`.
    pub parts: serde_json::Value,
}

/// Findings of one level in the order an agent should take them. A wrong size
/// or a broken part explains much of what follows it.
const ORDER: [&str; 34] = [
    "model_empty",
    "part_empty",
    "part_open",
    "part_inside_out",
    "wrong_units",
    "wrong_axis",
    "wrong_size",
    "floating_part",
    "joint_collision",
    "joints_collide",
    reach::APART,
    reach::TOO_LONG,
    motion::NOT_TESTED,
    "clip_collision",
    "clip_past_limits",
    "clip_left_behind",
    "parts_overlap",
    "loose_pieces",
    "uneven_contact",
    "near_miss",
    "flickering_faces",
    "off_ground",
    "tips_over",
    "uneven_sides",
    "thin_wall",
    "hidden_part",
    "decal_misses",
    "decal_cropped",
    "loose_skin",
    "idle_bone",
    "too_many_pieces",
    "too_many_triangles",
    "too_many_materials",
    "thin_triangles",
];

pub fn check(model: &Model, doc: &Doc) -> Report {
    check_with(model, doc, &mut Cache::default())
}
/// `check` that measures only what changed since the last few checks.
pub fn check_with(model: &Model, doc: &Doc, cache: &mut Cache) -> Report {
    cache.turn();
    let scene = Scene::with(model, Some(cache));
    let stats = parts::measure(&scene);
    let contacts = rest::contacts(&scene);
    let mut findings = parts::findings(&scene, &stats);
    findings.extend(rest::findings(&scene, &contacts));
    findings.extend(motion::findings(&scene, &contacts));
    findings.extend(reach::findings(&scene));
    findings.extend(whole::findings(&scene, &stats, &doc.budget, doc.is_held()));
    findings.extend(pieces::findings(model, doc));
    findings.extend(rig::findings(model));
    findings.extend(clips::findings(doc));
    findings.extend(decals::findings(model));
    let rank = |code: &str| ORDER.iter().position(|c| *c == code).unwrap_or(ORDER.len());
    findings.sort_by_key(|f| (f.level, rank(&f.code)));
    let ok = findings.iter().all(|f| f.level != Level::Problem);
    Report {
        ok,
        size: scene.bounds.map_or([0.; 3], |b| b.size().to_array().map(|x| (x * 1e5).round() / 1e5)),
        triangles: model.triangles(),
        parts: measure::rows(&scene, &stats, &contacts),
        findings: shorten(findings),
    }
}

/// Keep every problem's first mention and close the list with a count. What was
/// not tested is always said.
fn shorten(mut findings: Vec<Finding>) -> Vec<Finding> {
    if findings.len() <= MOST {
        return findings;
    }
    let kept: Vec<Finding> = findings.extract_if(.., |f| f.code == motion::NOT_TESTED).collect();
    let rest = findings.split_off(MOST - 1 - kept.len());
    let mut codes: Vec<(String, usize)> = vec![];
    for f in &rest {
        match codes.iter_mut().find(|c| c.0 == f.code) {
            Some(c) => c.1 += 1,
            None => codes.push((f.code.clone(), 1)),
        }
    }
    let list: Vec<String> = codes.iter().map(|(c, n)| format!("{n} {c}")).collect();
    findings.push(
        Finding::new(
            rest[0].level,
            "more_findings",
            format!("{} more findings are not listed: {}.", rest.len(), list.join(", ")),
        )
        .fix("Fix the ones above and check again."),
    );
    findings.extend(kept);
    findings
}
