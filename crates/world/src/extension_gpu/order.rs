//! Public ordering contract for independent GPU ABI 1 graphs. Resolution
//! runs on authoring, simulation and player hosts before any GPU allocation.
use super::{Graph, Stage, TOTAL_PASSES, identifier};
use crate::{Result, arcade::Play};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

pub const VERSION: u32 = 1;
pub const MAX_EDGES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Order {
    pub version: u32,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Edge {
    pub pass: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default)]
    pub optional: bool,
}

/// Cadence stays with each pass. Draw and post form one raster phase so
/// an authored composite can feed a later draw just as in an ABI 1 graph.
pub fn phase(stage: Stage) -> u8 {
    match stage {
        Stage::Init => 0,
        Stage::Compute | Stage::Particle | Stage::Update => 1,
        Stage::Draw | Stage::Post => 2,
    }
}

impl Edge {
    fn target(&self) -> Result<(&str, &str, bool)> {
        let (qualified, after) = match (self.after.as_deref(), self.before.as_deref()) {
            (Some(target), None) => (target, true),
            (None, Some(target)) => (target, false),
            _ => return Err("specify exactly one of after or before".into()),
        };
        let Some((owner, pass)) = qualified.rsplit_once('.') else {
            return Err("expected a qualified plugin.pass reference".into());
        };
        if !crate::valid_id(owner)
            || matches!(owner, "constructor" | "prototype" | "__proto__")
            || !identifier(pass)
        {
            return Err("invalid plugin.pass reference".into());
        }
        Ok((owner, qualified, after))
    }
}

pub(super) fn validate(graph: &Graph) -> Result<()> {
    let Some(order) = &graph.order else {
        return Ok(());
    };
    if order.version != VERSION || order.edges.len() > MAX_EDGES {
        return Err(format!(
            "gpu.order requires version {VERSION} and at most {MAX_EDGES} edges"
        ));
    }
    let mut seen = Set::new();
    for (i, edge) in order.edges.iter().enumerate() {
        let (_, target, after) = edge
            .target()
            .map_err(|e| format!("gpu.order.edges[{i}]: {e}"))?;
        if !identifier(&edge.pass) || !graph.passes.iter().any(|p| p.id == edge.pass) {
            return Err(format!("gpu.order.edges[{i}]: unknown local pass"));
        }
        if !seen.insert((&edge.pass, target, after)) {
            return Err(format!(
                "gpu.order.edges[{i}]: duplicate edge for {} and {target}",
                edge.pass
            ));
        }
    }
    Ok(())
}

/// A compiler-side CPU probe deliberately has no renderer or installed
/// peers. Validate local references before disabling scheduling in the
/// temporary probe copy. Project and package plans still use resolve().
#[cfg(any(feature = "compiler", test))]
pub(crate) fn isolate_probe(owner: &str, graph: &mut Graph) -> Result<()> {
    validate(graph)?;
    if let Some(order) = graph.order.take() {
        for edge in order.edges {
            if edge.target()?.0 == owner {
                return Err(format!(
                    "{owner}.{}: use declaration order within a single plugin",
                    edge.pass
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ResolvedEdge {
    pub owner: String,
    pub from: String,
    pub to: String,
    pub optional: bool,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Schedule {
    pub version: u32,
    pub mode: &'static str,
    pub passes: Vec<String>,
    /// Prefix of passes that must complete before any surface or shadow.
    #[serde(rename = "beforeGeometry", skip_serializing_if = "zero")]
    pub before_geometry: usize,
    pub edges: Vec<ResolvedEdge>,
    /// Indices in the sorted GPU package list and original local pass list.
    /// Inspection exposes names. The renderer never needs to parse a name.
    #[serde(skip)]
    pub slots: Vec<(usize, usize)>,
}

fn zero(v: &usize) -> bool {
    *v == 0
}
impl Default for Schedule {
    fn default() -> Self {
        Self {
            version: VERSION,
            mode: "package",
            passes: Vec::new(),
            before_geometry: 0,
            edges: Vec::new(),
            slots: Vec::new(),
        }
    }
}

/// Resolve against the final installed set. Validation of one artifact in a
/// registry cannot decide which peers an application will actually install.
pub fn resolve(play: &Play) -> Result<Schedule> {
    resolve_set(
        play.plugins
            .iter()
            .map(|(id, plugin)| (id.as_str(), plugin.manifest.gpu.as_ref()))
            .collect(),
    )
}

struct Slot {
    owner: usize,
    local: usize,
    key: String,
    phase: u8,
    // One bit per predecessor, bounded by the same limit as timestamp masks.
    needs: u128,
}
const _: () = assert!(TOTAL_PASSES <= u128::BITS as usize);

fn resolve_set(installed: Map<&str, Option<&Graph>>) -> Result<Schedule> {
    let graphs: Vec<_> = installed
        .iter()
        .filter_map(|(&id, &g)| Some((id, g?)))
        .collect();
    let mut slots = vec![];
    let mut early = 0u128;
    let mut indices = Map::new();
    let mut schedule = Schedule::default();
    for (owner, &(id, graph)) in graphs.iter().enumerate() {
        if graph.passes.len() > TOTAL_PASSES - slots.len() {
            return Err(format!("GPU order exceeds {TOTAL_PASSES} passes"));
        }
        validate(graph).map_err(|e| format!("{id}.{e}"))?;
        let mut last_phase = 0;
        for (local, pass) in graph.passes.iter().enumerate() {
            let key = format!("{id}.{}", pass.id);
            let rank = phase(pass.stage);
            if rank < last_phase {
                return Err(format!(
                    "{key}: GPU phase runs before an earlier declaration"
                ));
            }
            last_phase = rank;
            let n = slots.len();
            if graph.deformations.values().any(|stream| {
                pass.bindings
                    .iter()
                    .any(|b| b.resource == stream.buffer && b.access == super::Access::ReadWrite)
            }) {
                early |= 1u128 << n;
                schedule.mode = "ordered";
            }
            if indices.insert(key.clone(), n).is_some() {
                return Err(format!("duplicate GPU pass {key}"));
            }
            slots.push(Slot {
                owner,
                local,
                key,
                phase: rank,
                needs: if local == 0 { 0 } else { 1u128 << (n - 1) },
            });
        }
    }

    for &(owner, graph) in &graphs {
        let Some(order) = &graph.order else { continue };
        schedule.mode = "ordered";
        for edge in &order.edges {
            let (peer, target, after) = edge.target()?;
            let own = format!("{owner}.{}", edge.pass);
            let (from, to) = if after {
                (target, own.as_str())
            } else {
                (own.as_str(), target)
            };
            if peer == owner {
                return Err(format!(
                    "{own}: use declaration order within a single plugin"
                ));
            }
            let active = installed.contains_key(peer);
            if !active && !edge.optional {
                return Err(format!("{own}: missing required GPU dependency {target}"));
            }
            if active {
                let (Some(&a), Some(&b)) = (indices.get(from), indices.get(to)) else {
                    return Err(format!(
                        "{own}: installed plugin {peer} does not expose GPU pass {target}"
                    ));
                };
                if slots[a].phase > slots[b].phase {
                    return Err(format!(
                        "GPU order {from} -> {to} reverses the stage barrier"
                    ));
                }
                slots[b].needs |= 1u128 << a;
            }
            schedule.edges.push(ResolvedEdge {
                owner: owner.into(),
                from: from.into(),
                to: to.into(),
                optional: edge.optional,
                active,
            });
        }
    }
    // Within a graph, stage ranks cannot decrease. All incoming explicit
    // dependencies are similarly monotone. Picking the first ready pass in
    // the lowest phase therefore enforces barriers without O(N²) edges.
    // Promote the transitive prerequisite set of vertex producers. CPU
    // channels and authored arrays with no writer require no GPU passes.
    let mut remaining = early;
    while remaining != 0 {
        let i = remaining.trailing_zeros() as usize;
        remaining &= remaining - 1;
        let slot = &slots[i];
        let pass = &graphs[slot.owner].1.passes[slot.local];
        if !pass.compute()
            || ["@scene", "@depth", "@normals", "@ids", "@materialIds"]
                .into_iter()
                .any(|key| pass.requests(key))
        {
            return Err(format!(
                "{}: a deformation producer or prerequisite cannot consume opaque-frame data before geometry",
                slot.key
            ));
        }
        remaining |= slot.needs & !early;
        early |= slot.needs;
    }
    schedule.before_geometry = early.count_ones() as usize;
    let ordered = schedule.mode == "ordered";
    let mut done = 0u128;
    while schedule.slots.len() < slots.len() {
        let Some((i, step)) = slots
            .iter()
            .enumerate()
            .filter(|(i, slot)| done & (1u128 << *i) == 0 && slot.needs & !done == 0)
            .min_by_key(|(i, slot)| {
                (
                    early & (1u128 << *i) == 0,
                    if ordered { slot.phase } else { 0 },
                    *i,
                )
            })
        else {
            return Err(cycle(&slots, done));
        };
        schedule.passes.push(step.key.clone());
        schedule.slots.push((step.owner, step.local));
        done |= 1u128 << i;
    }
    Ok(schedule)
}

// Follow unfulfilled predecessors until a vertex repeats. Only the actual
// cycle is shown, without any downstream passes that happened to be blocked.
fn cycle(slots: &[Slot], done: u128) -> String {
    let mut at = done.trailing_ones() as usize;
    let mut path = Vec::new();
    loop {
        if let Some(start) = path.iter().position(|&i| i == at) {
            path.push(at);
            let names: Vec<_> = path[start..]
                .iter()
                .rev()
                .map(|&i| slots[i].key.as_str())
                .collect();
            return format!("GPU pass order cycle: {}", names.join(" -> "));
        }
        path.push(at);
        at = (slots[at].needs & !done).trailing_zeros() as usize;
    }
}

#[cfg(test)]
mod tests;
