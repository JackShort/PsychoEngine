//! Render-only spatial hierarchy shared by the cooker and the player.
//! The coarsest whole level of a group, or its roots where it has none, is an
//! unconditional fallback. Everything finer lives in verified pages, and all
//! children of a refinement in one of them. No dependency on a network
//! completion order.
use crate::{Vec3, scene::Page};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
pub(crate) mod tests;
#[cfg(feature = "cook")]
mod builder;
#[cfg(feature = "cook")]
mod outer;
#[cfg(feature = "cook")]
mod drafts;
#[cfg(feature = "cook")]
mod pages;
#[cfg(feature = "cook")]
pub(crate) mod foliage;
#[cfg(feature = "cook")]
mod support;
#[cfg(feature = "cook")]
pub(crate) use support::Support;
#[cfg(feature = "cook")]
pub(crate) use pages::{Budget, Models, prototype};

/// Where a page holds the vertices of a model. Only looked up, never walked.
#[cfg(feature = "cook")]
type Places = std::collections::HashMap<u32, u32, std::hash::BuildHasherDefault<Scatter>>;
/// Spreads vertex numbers, which need no protection from chosen keys.
#[cfg(feature = "cook")]
#[derive(Default)]
struct Scatter(u64);
#[cfg(feature = "cook")]
impl std::hash::Hasher for Scatter {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(4) {
            self.write_u32(part.iter().rev().fold(0, |a, &b| a << 8 | u32::from(b)));
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(23) ^ u64::from(v)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 ^= self.0 >> 32;
    }
}

/// Nodes of every placed copy in one domain. The packer folds its
/// workgroups into rows, so this is bounded by the 64-byte records within
/// one 128 MiB storage binding, with room to spare.
pub const MAX_PLACED_NODES: usize = 1 << 20;
/// Placed copies in one domain: one indirect command and grant each. The
/// single allocate workgroup walks them 64 to a lane at most.
pub const MAX_PLACED_GROUPS: usize = 16_384;
/// Indices of one domain's shared output when it must hold every floor and
/// the largest cut together. The profile budget is usually far smaller.
pub const MAX_CUT_INDICES: usize = 16 << 20;
/// Visual detail pages use IDs `32..` outside the 32-bit scenery request mask.
/// Portable/browser builds cap detail pages at 1,024 (`1056` max page ID).
pub const PORTABLE_DETAIL_PAGES: usize = 1_024;
pub const PORTABLE_MAX_PAGE_ID: u32 = 32 + PORTABLE_DETAIL_PAGES as u32;
/// All other builds (`game.budgets.target` other than `"web"`) lift browser-sized
/// clustering and page limits so dense scenes can fill multi-hundred-MiB to GiB
/// desktop geometry pools. A page costs an address, two feedback words and
/// a few bytes on the CPU, so this only keeps a broken manifest from asking
/// for the address table's worth: 256 GiB at the default page size.
pub const NATIVE_DETAIL_PAGES: usize = 1 << 20;
pub const NATIVE_MAX_PAGE_ID: u32 = 32 + NATIVE_DETAIL_PAGES as u32;
pub const NATIVE_MAX_PLACED_NODES: usize = 4 << 20;
pub const NATIVE_MAX_PLACED_GROUPS: usize = 65_535;
pub const NATIVE_MAX_CUT_INDICES: usize = 64 << 20;

/// Active clustered-geometry and detail-page ceilings: portable with
/// `game.budgets.target = "web"`, desktop-native for all other projects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub placed_nodes: usize,
    pub placed_groups: usize,
    pub cut_indices: usize,
    pub detail_pages: usize,
    pub max_page_id: u32,
}

impl Limits {
    pub const PORTABLE: Self = Self {
        placed_nodes: MAX_PLACED_NODES,
        placed_groups: MAX_PLACED_GROUPS,
        cut_indices: MAX_CUT_INDICES,
        detail_pages: PORTABLE_DETAIL_PAGES,
        max_page_id: PORTABLE_MAX_PAGE_ID,
    };
    pub const NATIVE: Self = Self {
        placed_nodes: NATIVE_MAX_PLACED_NODES,
        placed_groups: NATIVE_MAX_PLACED_GROUPS,
        cut_indices: NATIVE_MAX_CUT_INDICES,
        detail_pages: NATIVE_DETAIL_PAGES,
        max_page_id: NATIVE_MAX_PAGE_ID,
    };
    pub const fn for_native(native: bool) -> Self {
        if native { Self::NATIVE } else { Self::PORTABLE }
    }
    pub fn for_project(project: &world::Project) -> Self {
        Self::for_native(project.budgets().is_unlimited())
    }
}
pub const MAX_DEPTH: u32 = 12;
/// Levels of a group below its roots.
pub const MAX_APEX: usize = 8;
/// Advice only: the cooker never reads these. A model is clustered when
/// its settings ask, whatever its size. From the measurements in
/// docs/clustered-geometry.md, taken on one Mac: below this many source
/// triangles a model's result was mixed, from a small gain to a small loss.
pub const ADVICE_MODEL_TRIANGLES: usize = 65_536;
/// Advice only. Source triangles of every placement of the models at or
/// above `ADVICE_MODEL_TRIANGLES`, added together, from which clusters
/// likely pay when those copies are seen near the camera.
pub const ADVICE_SCENE_TRIANGLES: usize = 1 << 18;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Settings {
    pub leaf_triangles: usize,
    pub pixel_error: f32,
    #[serde(rename = "pageKiB", alias = "pageKib")]
    pub page_kib: usize,
    /// Retain a small set of terminal faces on smooth silhouettes where
    /// the normal interior coverage pilot did not find a missing region.
    pub contour_support: bool,
    /// Additional raw fallback bytes in KiB. Zero preserves original packing.
    #[serde(rename = "nearSupportKiB", skip_serializing_if = "zero_kib")]
    pub near_support_kib: usize,
    /// Optional raw allowance for branches and steep-angle cards under a dense canopy.
    #[serde(rename = "canopySupportKiB", skip_serializing_if = "zero_kib")]
    pub canopy_support_kib: usize,
    /// Set by the cooker for a skinned piece, never authored.
    #[serde(skip)]
    pub skinned: bool,
    /// Set by the cooker for a cutout piece, never authored: every level
    /// keeps the surface and texture area its alpha test covers.
    #[serde(skip)]
    pub cutout: bool,
}
fn zero_kib(v: &usize) -> bool {
    *v == 0
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            leaf_triangles: 192,
            pixel_error: 1.25,
            page_kib: 144,
            contour_support: false,
            near_support_kib: 0,
            canopy_support_kib: 0,
            skinned: false,
            cutout: false,
        }
    }
}
impl Settings {
    pub fn resolve(settings: &serde_json::Value) -> Result<Option<Self>, String> {
        let value = match settings.get("clustered") {
            Some(serde_json::Value::Bool(false)) => return Ok(None),
            None | Some(serde_json::Value::Bool(true)) => Self::default(),
            Some(serde_json::Value::String(mode)) if mode == "auto" => Self::default(),
            Some(v) => serde_json::from_value::<Self>(v.clone())
                .map_err(|e| format!("invalid clustered settings: {e}"))?,
        };
        if !(64..=512).contains(&value.leaf_triangles)
            || !(0.05..=64.).contains(&value.pixel_error)
            || !(32..=2048).contains(&value.page_kib)
        {
            return Err("clustered requires leafTriangles 64..512, pixelError 0.05..64 and pageKiB 32..2048".into());
        }
        if value.near_support_kib > 32 {
            return Err("clustered.nearSupportKiB must be an integer in 0..32".into());
        }
        if value.canopy_support_kib > 8 {
            return Err("clustered.canopySupportKiB must be an integer in 0..8".into());
        }
        Ok(Some(value))
    }
}

/// True when `settings.clustered` explicitly asks for `"auto"`, enabling cluster
/// hierarchies at scene build time when the model and scene meet `clusterAdvice`
/// thresholds (`ADVICE_MODEL_TRIANGLES` and `ADVICE_SCENE_TRIANGLES`).
pub fn is_auto(settings: &serde_json::Value) -> bool {
    settings.get("clustered").and_then(serde_json::Value::as_str) == Some("auto")
}

/// Whether a model with these settings asked for clusters that the cooker could
/// not give it, for this reason. `"auto"` leaves the choice to the cooker, so
/// only a limit of the scene counts there.
pub fn refused(settings: &serde_json::Value, why: &str) -> bool {
    match why {
        "page budget" | "stream budget" | "placed buffer budget" => is_auto(settings) || is_explicitly_requested(settings),
        "clustered" | "not requested" | "disabled" | "unplaced" | "below cluster threshold" => false,
        _ => is_explicitly_requested(settings),
    }
}

/// True when `settings.clustered` explicitly forces clustering (`true` or an
/// options object), as opposed to omitted, `false`, or `"auto"`.
pub fn is_explicitly_requested(settings: &serde_json::Value) -> bool {
    matches!(
        settings.get("clustered"),
        Some(serde_json::Value::Bool(true) | serde_json::Value::Object(_))
    )
}

/// Apply the same setting to masked prototypes that do not use a split.
#[cfg(feature = "cook")]
pub(crate) fn near_support(settings: &serde_json::Value) -> Result<usize, String> {
    Ok(Settings::resolve(settings)?.map_or(0, |v| v.near_support_kib * 1024))
}

/// A procedural canopy reads its policy from its driving sheet. Respect
/// the same package override and stored local/Fab recipes as cardAtlas.
/// Do not interpret unrelated sheet metadata as a clustering request.
#[cfg(feature = "cook")]
pub fn surface_support(settings: &serde_json::Value) -> Result<usize, String> {
    for record in [Some(settings), settings.get("recipe"), settings.get("settings")]
        .into_iter()
        .flatten()
    {
        if let Some(section) = record.get("clustered") {
            return if section.get("nearSupportKiB").is_some() {
                near_support(record)
            } else {
                Ok(0)
            };
        }
    }
    Ok(0)
}

/// A material group, possibly with multiple spatial roots. Node numbers are
/// local to the group. Indices are relative to their declared page, never file
/// offsets. Page 0 is the foundation, which is always there. A small group has
/// its roots and whole levels in it. Otherwise only the levels that stand in
/// for the model elsewhere stay there and the roots are pages like the rest.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Group {
    pub slot: u32,
    pub piece: u32,
    pub materials: Vec<u32>,
    pub roots: u32,
    pub pixels: f32,
    pub nodes: Vec<Node>,
    /// Optional foundation source faces for a close root waiting on its
    /// children. [first, count] per root, packed after all ordinary roots.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub support: Vec<[u32;2]>,
    /// Simplified meshes of the whole group, finest first, for views where
    /// one error suits all of it. Only the group's open border is locked. Each
    /// level is coarser than the last and no more exact. The coarser ones lie
    /// in the foundation back to back, after the support spans if the roots are
    /// there as well. Each finer one fills a page of its own.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub apex: Vec<Apex>,
    /// A skinned group's bounds. Per node, sorted by joint: the bind-pose
    /// box of the vertices each joint weights, merged with every
    /// descendant's, so a posed parent always encloses its posed children.
    /// Empty for a rigid group.
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub bones: Vec<Vec<Bone>>,
}
/// A joint and the bind-pose box of the vertices it weights. A skinned
/// vertex is a weighted mean of its joints' transforms of it, so the union
/// of every joint's transformed box encloses the posed surface.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Bone(pub u16, pub [f32; 3], pub [f32; 3]);
impl Bone {
    pub fn contains(&self, other: &Bone) -> bool {
        self.0 == other.0 && (0..3).all(|k| self.1[k] <= other.1[k] && other.2[k] <= self.2[k])
    }
}
fn foundation(page: &u32) -> bool {
    *page == 0
}
/// Triangles of a whole level that lie together at most: they belong to one part
/// and face about the same way.
pub const CLUMP: usize = 128;
/// The way a triangle faces most: its axis, and whether against it.
pub fn facing([a, b, c]: [Vec3; 3]) -> u32 {
    let n = (b - a).cross(c - a);
    let k = if n.x.abs() >= n.y.abs().max(n.z.abs()) { 0 } else if n.y.abs() >= n.z.abs() { 1 } else { 2 };
    k as u32 * 2 + u32::from(n[k] < 0.)
}
/// One level of a whole group, drawn instead of its cut.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Apex {
    /// 0 for the foundation.
    #[serde(default, skip_serializing_if = "crate::refinement::foundation")]
    pub page: u32,
    /// First index in the page and index count.
    pub first: u32,
    pub count: u32,
    /// Object-space error against the source.
    pub error: f32,
    /// How many indices at the front are of triangles whose back never shows.
    #[serde(default, skip_serializing_if = "crate::refinement::foundation")]
    pub closed: u32,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Accumulated absolute simplified-surface error in object units.
    pub error: f32,
    /// [page, first index, index count].
    pub geometry: [u32; 3],
    /// [first child, number of children]. Both zero for a leaf.
    pub children: [u32; 2],
}
impl Node {
    pub fn contains(&self, point: Vec3) -> bool {
        point.cmpge(self.min.into()).all() && point.cmple(self.max.into()).all()
    }
    pub fn child_range(&self) -> std::ops::Range<usize> {
        self.children[0] as usize..self.children[0] as usize + self.children[1] as usize
    }
}
/// Nodes that the cut goes through at once. Each copy of a group starts a new
/// block in the node table.
pub const BLOCK: usize = 64;
impl Group {
    /// Places that a copy takes in the node table.
    pub fn places(&self) -> usize {
        self.nodes.len().next_multiple_of(BLOCK)
    }
    pub fn support_indices(&self) -> u32 {
        self.support.iter().fold(0u32, |sum, span| sum.saturating_add(span[1]))
    }
    /// Whether the roots come as pages. The finest level in the foundation
    /// then takes their place there.
    pub fn streams_roots(&self) -> bool {
        self.nodes.first().is_some_and(|n| n.geometry[0] != 0)
    }
    /// The levels in the foundation, finest first.
    pub fn kept(&self) -> impl Iterator<Item = &Apex> {
        self.apex.iter().filter(|a| a.page == 0)
    }
    /// Foundation indices after the piece's own range: support spans, then the
    /// levels.
    pub fn extra_indices(&self) -> u32 {
        self.kept().skip(self.streams_roots() as usize).fold(self.support_indices(), |sum, a| sum.saturating_add(a.count))
    }
    /// Page, first index and count of every node, then of every level.
    pub fn spans(&self) -> impl Iterator<Item = [u32; 3]> {
        self.nodes.iter().map(|n| n.geometry).chain(self.apex.iter().map(|a| [a.page, a.first, a.count]))
    }
    /// The pages that hold a root or a level. They stand in for all finer ones.
    pub fn coarse_pages(&self) -> impl Iterator<Item = u32> {
        self.nodes.iter().take(self.roots as usize).map(|n| n.geometry[0]).chain(self.apex.iter().map(|a| a.page)).filter(|&p| p != 0)
    }
    pub fn leaves(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(|n| n.children[1] == 0)
    }
    pub fn capacity(&self) -> usize {
        self.leaves().map(|n| n.geometry[2] as usize).sum()
    }
    /// Indices of the coarsest representation: the last apex level, else
    /// every root.
    pub fn floor(&self) -> usize {
        self.apex.last().map_or_else(|| self.nodes.iter().take(self.roots as usize).map(|n| n.geometry[2] as usize).sum(), |a| a.count as usize)
    }
    // Only after checking the complete acyclic partition and depth bound.
    // A missing-page fallback occupies this branch instead of any descendants.
    fn terminal_indices(&self, i: usize) -> u64 {
        let n = &self.nodes[i];
        if n.children[1] == 0 {
            u64::from(n.geometry[2])
        } else {
            n.child_range().map(|j| self.terminal_indices(j)).sum()
        }
    }
    /// Joints used by any node, one past the largest.
    pub fn joints(&self) -> u32 {
        self.bones.iter().flatten().map(|b| u32::from(b.0) + 1).max().unwrap_or(0)
    }
    fn validate_bones(&self) -> Result<(), String> {
        if self.bones.len() != self.nodes.len() {
            return Err("cluster bones do not match the nodes".into());
        }
        for (i, list) in self.bones.iter().enumerate() {
            let valid = !list.is_empty()
                && list.windows(2).all(|w| w[0].0 < w[1].0)
                && list.iter().all(|b| b.1.iter().chain(&b.2).all(|v| v.is_finite()) && (0..3).all(|k| b.1[k] <= b.2[k]));
            let enclosed = self.nodes[i].child_range().all(|j| {
                self.bones[j].iter().all(|child| list.binary_search_by_key(&child.0, |b| b.0).is_ok_and(|k| list[k].contains(child)))
            });
            if !valid || !enclosed {
                return Err(format!("invalid cluster bones at node {i}"));
            }
        }
        Ok(())
    }
    pub fn validate(&self, base: [u32; 2], pages: &BTreeMap<u32, u32>) -> Result<(), String> {
        let n = self.nodes.len();
        if !(0.05..=64.).contains(&self.pixels)
            // The renderer holds the scene to the project's own limit.
            || n > NATIVE_MAX_PLACED_NODES
            || self.roots == 0
            || self.roots as usize >= n
            || (!self.support.is_empty() && self.support.len()!=self.roots as usize)
        {
            return Err("invalid cluster forest, roots or pixel error".into());
        }
        // Without its roots the group stands on a level that is always there.
        let streams = self.streams_roots();
        if streams && (self.kept().next().map(|a| [a.first, a.count]) != Some(base) || !self.support.is_empty()) {
            return Err("clustered roots stream without a level in their place".into());
        }
        let mut end = self.roots as usize;
        let mut first = base[0];
        let mut extra = base[0].checked_add(base[1]).ok_or("cluster span overflow")?;
        let mut depth = vec![0; n];
        for (i, node) in self.nodes.iter().enumerate() {
            let [page, start, size] = node.geometry;
            let [offset, count] = self.support.get(i).copied().unwrap_or_default();
            if count>0 {
                if offset!=extra || count%3!=0 || count>0xffffff || node.children[1]==0 {
                    return Err("invalid cluster support span".into());
                }
                extra=extra.checked_add(count).filter(|&end|pages.get(&0).is_some_and(|&n|end<=n))
                    .ok_or("cluster support outside foundation")?;
            } else if offset!=0 {
                return Err("invalid empty cluster support".into());
            }
            let min = Vec3::from_array(node.min);
            let max = Vec3::from_array(node.max);
            if i >= end
                || size == 0
                || size % 3 != 0
                || start % 3 != 0
                || !min.is_finite()
                || !max.is_finite()
                || !min.cmple(max).all()
                || !node.error.is_finite()
                || node.error < 0.
                || depth[i] > MAX_DEPTH
                || pages
                    .get(&page)
                    .is_none_or(|&capacity| start.checked_add(size).is_none_or(|e| e > capacity))
            {
                return Err(format!("invalid cluster {i} bounds, depth or page range"));
            }
            if i < self.roots as usize {
                if (page != 0) != streams || !streams && first != start {
                    return Err("cluster root coverage mismatch".into());
                }
                first += if streams { 0 } else { size };
            } else if page == 0 {
                return Err("cluster child must use a stream page".into());
            }
            if node.children[1] == 0 {
                if node.children[0] != 0 || node.error != 0. {
                    return Err("invalid terminal cluster".into());
                }
                continue;
            }
            let range = node.child_range();
            if range.start != end || !(2..=4).contains(&range.len()) || range.end > n {
                return Err("cluster links are not a complete acyclic partition".into());
            }
            end = range.end;
            let mut child_count = 0u64;
            let child_page = self.nodes[range.start].geometry[0];
            for j in range {
                let child = &self.nodes[j];
                if child.geometry[0] != child_page
                    || child.error > node.error
                    || !node.contains(child.min.into())
                    || !node.contains(child.max.into())
                {
                    return Err(
                        "cluster siblings must install atomically inside their parent".into(),
                    );
                }
                child_count += u64::from(child.geometry[2]);
                depth[j] = depth[i] + 1;
            }
            if child_count < u64::from(size) {
                return Err("cluster did not simplify its descendants".into());
            }
            if u64::from(size) + u64::from(count) > child_count + child_count / 4 {
                return Err("cluster fallback exceeds the first split budget".into());
            }
        }
        if end != n || !streams && first.checked_sub(base[0]) != Some(base[1]) {
            return Err("incomplete clustered foundation".into());
        }
        if !self.bones.is_empty() {
            self.validate_bones()?;
        }
        // Apex levels follow the support spans back to back, or fill a page
        // each, each coarser than the last and no more exact. The coarsest is
        // always there.
        let mut error = 0f32;
        let mut fine = self.capacity() as u64;
        let mut next = if streams { base[0] } else { extra };
        let mut kept = false;
        if self.apex.len() > MAX_APEX {
            return Err("invalid cluster apex".into());
        }
        for apex in &self.apex {
            let whole = pages.get(&apex.page).copied();
            kept |= apex.page == 0;
            let place = if apex.page == 0 {
                apex.first == next && whole.is_some_and(|n| apex.first.checked_add(apex.count).is_some_and(|end| end <= n))
            } else {
                streams && !kept && apex.first == 0 && whole == Some(apex.count)
            };
            if !place
                || apex.count == 0
                || apex.count % 3 != 0
                || apex.closed > apex.count
                || apex.closed % 3 != 0
                || u64::from(apex.count) >= fine
                || !apex.error.is_finite()
                || apex.error < error
            {
                return Err("invalid cluster apex".into());
            }
            (error, fine) = (apex.error, u64::from(apex.count));
            next += if apex.page == 0 { apex.count } else { 0 };
        }
        if !self.apex.is_empty() && !kept {
            return Err("invalid cluster apex".into());
        }
        // Ordinary levels must still simplify monotonically. Optional source
        // faces on a streaming miss draw from *only* the owning root's
        // terminal allocation. Different roots can refine independently.
        for (i, &[_, count]) in self.support.iter().enumerate() {
            if count != 0
                && u64::from(self.nodes[i].geometry[2]) + u64::from(count) > self.terminal_indices(i)
            {
                return Err("cluster fallback exceeds its terminal allocation".into());
            }
        }
        Ok(())
    }
}

/// Validated mapping of page ranges. Multiple material regions can share a
/// physical model page but may never alias another region's payload.
pub fn pages(groups: &[Group], manifest: &[Page], model: bool) -> Result<BTreeSet<u32>, String> {
    let mut spans = BTreeMap::<u32, Vec<(u32, u32)>>::new();
    let mut seen = BTreeSet::new();
    for g in groups {
        if !seen.insert((g.slot, g.piece)) {
            return Err("duplicate cluster group".into());
        }
        for [page, at, size] in g.spans() {
            if page > 0 {
                if (page >= 32) != model {
                    return Err("cluster page has wrong geometry domain".into());
                }
                spans.entry(page).or_default().push((at, size));
            }
        }
    }
    // Spans are in page order. Walk a sorted manifest once, instead of
    // restarting a linear scan for every page in a large city. Imported
    // manifests can be unordered and still use first-match semantics.
    let sorted = manifest.is_sorted_by_key(|p| p.id);
    let mut remaining = manifest;
    for (&id, sections) in &mut spans {
        let page = if sorted {
            while remaining.first().is_some_and(|p| p.id < id) {
                remaining = &remaining[1..];
            }
            remaining.first().filter(|p| p.id == id)
        } else {
            manifest.iter().find(|p| p.id == id)
        }
        .ok_or("unknown cluster page")?;
        sections.sort_unstable();
        let mut next = 0u32;
        for &(at, size) in sections.iter() {
            if at < next || model && at != next {
                return Err("overlapping or missing cluster range".into());
            }
            next = at.checked_add(size).ok_or("cluster range overflow")?;
        }
        if model && next != page.visual_indices || !model && next > page.index_count {
            return Err("incomplete cluster page geometry".into());
        }
    }
    Ok(spans.into_keys().collect())
}

pub trait Point: Copy {
    fn position(&self) -> Vec3;
}

pub fn validate_models(m:&crate::scene::Manifest,base:&crate::visual::Stream)->Result<(),String>{
    let groups=&m.visuals.hierarchy;
    if groups.is_empty(){return Ok(())}
    let streamed=pages(groups,&m.pages,true)?;
    let lengths=m.pages.iter().map(|p|(p.id,p.visual_indices)).collect();
    let placed=m.visuals.slots.iter().copied().chain(m.visuals.cells.values().map(|c|c.slot)).collect::<BTreeSet<_>>();
    for group in groups{
        let model=m.visuals.models.get(group.slot as usize).ok_or("missing clustered model")?;
        let piece=model.pieces.get(group.piece as usize).ok_or("missing clustered material section")?;
        // A skinned group carries bones for every node, within its skin.
        let joints=piece.skin.and_then(|k|model.rig.skins.get(k)).map(|s|s.joints.len() as u32);
        if !placed.contains(&group.slot)||model.detail.is_some()||piece.morph.is_some()||piece.material.blend||
            !model.rig.morphs.is_empty()||!group.materials.iter().copied().eq(piece.material.texture)||
            joints.is_some()!=!group.bones.is_empty()||piece.skin.is_some()&&joints.is_none()||joints.is_some_and(|n|group.joints()>n){
           return Err("invalid clustered model binding".into())
        }
        group.validate([piece.first,piece.count],&lengths)?;
    }
    let mut ids=streamed;
    for page in m.visuals.models.iter().flat_map(|model|model.detail.as_ref().map(|d|d.page).into_iter().chain(model.page)){
        if !ids.insert(page){return Err("visual page has conflicting owners".into())}
    }
    if m.pages.iter().any(|p|p.id>=32&&!ids.contains(&p.id)){return Err("visual page has no owner".into())}
    verify(groups,0,&base.vertices,&base.indices)
}

pub fn validate_prototypes(m:&crate::scene::Manifest,base:&crate::scene::Geometry)->Result<(),String>{
    let groups=&m.prototype_hierarchy;
    if groups.is_empty(){return Ok(())}
    pages(groups,&m.pages,false)?;
    let lengths=m.pages.iter().map(|p|(p.id,p.index_count)).collect();
    for g in groups{
        let parent=base.clusters.iter().find(|c|c.coarse[2]==g.slot&&c.fine[2]&crate::scene::INSTANCE!=0).ok_or("missing cluster prototype")?;
        if g.piece!=0||!g.apex.is_empty()||g.support_indices()!=parent.support_indices()||
            g.nodes.iter().any(|n|n.geometry[0]!=0&&n.geometry[0]!=parent.coarse[3])||
            !m.prototypes.iter().any(|p|p.id==g.slot&&!p.scatter){
            return Err("invalid clustered prototype binding".into())
        }
        g.validate([parent.coarse[0],parent.coarse[1]],&lengths)?;
    }
    verify(groups,0,&base.mesh.verts,&base.mesh.indices)
}

pub fn verify_prototype_page(groups:&[Group],id:u32,data:&crate::scene::Geometry)->Result<(),String>{
    if groups.is_empty(){return Ok(())}
    for group in groups{
        let mut sections=group.nodes.iter().filter(|n|n.geometry[0]==id).map(|n|n.geometry);
        let Some([_,start,size])=sections.next()else{continue};
        let mut next=start.checked_add(size).ok_or("cluster overflow")?;
        for [_,offset,count] in sections{
            if offset!=next{return Err("non-contiguous prototype refinement".into())}
            next=next.checked_add(count).ok_or("cluster overflow")?;
        }
        if !data.clusters.iter().any(|c|c.coarse==[start,next-start,group.slot,id]){
            return Err("prototype refinement range does not match page".into())
        }
    }
    verify(groups,id,&data.mesh.verts,&data.mesh.indices)
}
impl Point for crate::visual::ModelVertex {
    fn position(&self) -> Vec3 {
        self.pos.into()
    }
}
impl Point for crate::Vertex {
    fn position(&self) -> Vec3 {
        self.pos.into()
    }
}

pub fn verify<V: Point>(
    groups: &[Group],
    page: u32,
    vertices: &[V],
    indices: &[u32],
) -> Result<(), String> {
    groups
        .iter()
        .flat_map(|g| g.spans().enumerate().filter(|(_, s)| s[0] == page).map(move |(i, _)| (g, i)))
        .try_for_each(|(g, i)| within(g, i, vertices, indices))
}
/// Whether the triangles of a node, or past them of a level, lie where the
/// group says.
fn within<V: Point>(group: &Group, i: usize, vertices: &[V], indices: &[u32]) -> Result<(), String> {
    match i.checked_sub(group.nodes.len()) {
        None => enclosed(group, i, vertices, indices),
        Some(level) => surrounded(group, level, vertices, indices),
    }
}
/// Whether a node's triangles lie within the bounds it declares.
fn enclosed<V: Point>(group: &Group, i: usize, vertices: &[V], indices: &[u32]) -> Result<(), String> {
    let node = &group.nodes[i];
    let [_, start, size] = node.geometry;
    for [start, size] in std::iter::once([start, size]).chain(group.support.get(i).copied()) {
        let first = start as usize;
        let values = indices
            .get(first..first.checked_add(size as usize).ok_or("cluster range overflow")?)
            .ok_or("cluster index extent")?;
        if values.iter().any(|&i| vertices.get(i as usize).is_none_or(|v| !node.contains(v.position()))) {
            return Err("cluster triangles outside declared bounds".into());
        }
    }
    Ok(())
}
/// Whether the triangles of a whole level lie within the bounds of the roots.
fn surrounded<V: Point>(group: &Group, level: usize, vertices: &[V], indices: &[u32]) -> Result<(), String> {
    let Apex { first, count, .. } = group.apex[level];
    let roots = &group.nodes[..group.roots as usize];
    let min = roots.iter().fold(Vec3::INFINITY, |m, n| m.min(n.min.into()));
    let max = roots.iter().fold(Vec3::NEG_INFINITY, |m, n| m.max(n.max.into()));
    let inside = |v: &V| v.position().cmpge(min).all() && v.position().cmple(max).all();
    let values = first.checked_add(count).and_then(|end| indices.get(first as usize..end as usize)).ok_or("cluster index extent")?;
    if values.iter().any(|&i| !vertices.get(i as usize).is_some_and(inside)) {
        return Err("cluster triangles outside declared bounds".into());
    }
    Ok(())
}
/// The nodes and levels of every page. A scene can have tens of thousands of pages, and
/// each one that arrives is checked, so that must not walk all groups.
#[derive(Default)]
pub struct Contents(Vec<[u32; 3]>);
impl Contents {
    pub fn new(groups: &[Group]) -> Self {
        let mut rows: Vec<_> = groups
            .iter()
            .enumerate()
            .flat_map(|(g, group)| group.spans().enumerate().map(move |(n, [page, ..])| [page, g as u32, n as u32]))
            .filter(|row| row[0] != 0)
            .collect();
        rows.sort_unstable();
        Self(rows)
    }
    fn page(&self, page: u32) -> &[[u32; 3]] {
        let start = self.0.partition_point(|row| row[0] < page);
        &self.0[start..start + self.0[start..].partition_point(|row| row[0] == page)]
    }
    /// [`verify`] for the groups that this was made from.
    pub fn verify<V: Point>(&self, groups: &[Group], page: u32, vertices: &[V], indices: &[u32]) -> Result<(), String> {
        self.page(page).iter().try_for_each(|&[_, g, n]| within(&groups[g as usize], n as usize, vertices, indices))
    }
}
