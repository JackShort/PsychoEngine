//! Projected decals. A decal is a box that paints the base colour and
//! roughness of every lit surface inside it, along the box's local -Y axis.
//! One that names an imported surface paints its colour, opacity, normal,
//! roughness and metalness too, and glows with an emissive surface.
//!
//! Decals are found in a grid of columns around the camera focus. Every
//! column lists the decals whose footprint reaches it, and all lists share one
//! pool, so a crowded spot takes what it needs. The grid and the decal rows
//! follow the light clusters in the same storage buffer, so no pipeline needs
//! another binding. Match decals() in main.wgsl.
use crate::lamps::Mount;
use crate::lighting::clusters;
use glam::{Mat4, Quat, Vec3};
use serde_json::{Value, json};
use world::{Presentation, Project, RuntimeDecals};

/// Total decal row slots: static scene decals + dynamic runtime decals.
pub const MAX: usize = 4096;
/// Words per row: three rows of the world to box matrix, colour and
/// opacity, then shape, edge, roughness and surface slot, then emissive
/// slot, emission, normal strength and metalness. A slot word is the slot
/// plus one, zero for none. Roughness and metalness are -1 when unset.
pub const ROW_WORDS: usize = 24;
/// Columns along each side of a level. Match DECAL_SIDE in the shaders.
pub const SIDE: usize = 64;
const CELLS: usize = SIDE * SIDE;
/// Two levels: 4 m columns to 128 m from the focus, 16 m columns to 512 m.
pub const LEVELS: usize = 2;
const SIZES: [f32; LEVELS] = [4., 16.];
/// A column's header holds where its list starts and, in the low bits, its
/// length. Match DECAL_COUNT_BITS in the shaders.
const COUNT_BITS: u32 = 12;
/// Decals that one column can list. The compact profile stops earlier, which
/// bounds the loop in its forward pass.
pub const CELL_LIMIT: usize = (1 << COUNT_BITS) - 1;
pub const COMPACT_CELL_LIMIT: usize = 32;
/// Entries that all lists of both levels share.
pub const POOL: usize = 65536;
/// The grid's share of the buffer: a header for every column, then the pool.
pub const GRID_WORDS: usize = LEVELS * CELLS + POOL;
/// After the rows, two words per material slot link it to its relief map.
/// See art::material::relief::link. The shader finds them at the row start
/// plus MAX rows. Match LINKS in main.wgsl.
pub const LINK_WORDS: usize = art::material::MAX_LAYERS * 2;
pub const WORDS: usize = GRID_WORDS + MAX * ROW_WORDS + LINK_WORDS;

struct Site {
    mount: Mount,
    /// Authored world matrix, for a project that presents no poses.
    rest: Mat4,
    decal: world::Decal,
    color: Vec3,
}
/// The columns around the camera focus and the decals each one lists.
struct Columns {
    grids: [[f32; 4]; LEVELS],
    /// Column headers, then the lists end to end.
    words: Vec<u32>,
    largest: usize,
    /// Entries left out because a column or the pool was full.
    overflow: usize,
}
impl Default for Columns {
    fn default() -> Self {
        Self { grids: Self::grids([0.; 2]), words: vec![0; LEVELS * CELLS], largest: 0, overflow: 0 }
    }
}
impl Columns {
    /// Origin x and z, column size and half extent of each level.
    fn grids(focus: [f32; 2]) -> [[f32; 4]; LEVELS] {
        SIZES.map(|cell| [(focus[0] / cell).round() * cell, (focus[1] / cell).round() * cell, cell, cell * SIDE as f32 / 2.])
    }
    /// The first and last column that `reach` metres to each side of `at` touch.
    fn span(at: f32, reach: f32, origin: f32, [cell, half]: [f32; 2]) -> [usize; 2] {
        [at - reach, at + reach].map(|p| ((p - origin + half) / cell).floor().clamp(0., SIDE as f32 - 1.) as usize)
    }
    /// Calls `each` with every column that lists the decal. The widest level
    /// takes what lies outside it into its edge columns. A column that the
    /// finer level covers is never read, so it stays empty.
    fn visit(&self, [x, z, w, l]: [f32; 4], mut each: impl FnMut(usize)) {
        for (level, &[ox, oz, cell, half]) in self.grids.iter().enumerate() {
            if level + 1 < LEVELS && ((x - ox).abs() - w >= half || (z - oz).abs() - l >= half) {
                continue;
            }
            let ([a, b], [c, d]) = (Self::span(x, w, ox, [cell, half]), Self::span(z, l, oz, [cell, half]));
            let covered = |i: usize, origin: f32, fine: f32, reach: f32| {
                let start = origin - half + i as f32 * cell;
                i > 0 && i < SIDE - 1 && start >= fine - reach && start + cell <= fine + reach
            };
            for row in c..=d {
                for column in a..=b {
                    let hidden = level > 0 && {
                        let [fx, fz, _, reach] = self.grids[level - 1];
                        covered(column, ox, fx, reach) && covered(row, oz, fz, reach)
                    };
                    if !hidden {
                        each(level * CELLS + row * SIDE + column);
                    }
                }
            }
        }
    }
    /// Lists every footprint `[x, z, half width, half length]`, in order. The
    /// first `fixed` belong to the scene. When a column or the pool runs out,
    /// those stay and of the others the oldest go first, so that a new mark
    /// always shows.
    fn build(&mut self, focus: [f32; 2], footprints: &[Option<[f32; 4]>], fixed: usize, limit: usize) {
        self.grids = Self::grids(focus);
        let mut used = 0;
        let mut kept = vec![false; footprints.len()];
        self.overflow = 0;
        for i in (0..fixed.min(footprints.len())).chain((fixed..footprints.len()).rev()) {
            let Some(at) = footprints[i] else { continue };
            let mut n = 0;
            self.visit(at, |_| n += 1);
            if used + n > POOL {
                self.overflow += n;
                continue;
            }
            used += n;
            kept[i] = true;
        }
        let mut counts = vec![[0u32; 2]; LEVELS * CELLS];
        for (i, at) in footprints.iter().enumerate().filter(|(i, _)| kept[*i]) {
            self.visit(at.unwrap(), |k| counts[k][usize::from(i >= fixed)] += 1);
        }
        // Where each list starts, how much of it is free, and how many of the oldest to skip.
        let mut next = vec![0u32; LEVELS * CELLS];
        self.words.clear();
        self.words.resize(LEVELS * CELLS, 0);
        let mut start = LEVELS * CELLS;
        self.largest = 0;
        for (k, count) in counts.iter_mut().enumerate() {
            let total = (count[0] + count[1]) as usize;
            let n = total.min(limit);
            self.words[k] = (start as u32) << COUNT_BITS | n as u32;
            next[k] = start as u32;
            start += n;
            self.largest = self.largest.max(n);
            self.overflow += total - n;
            let room = limit as u32;
            *count = [count[0].min(room), (count[0] + count[1]).saturating_sub(room).min(count[1])];
        }
        self.words.resize(start, 0);
        let mut lists = std::mem::take(&mut self.words);
        for (i, at) in footprints.iter().enumerate().filter(|(i, _)| kept[*i]) {
            self.visit(at.unwrap(), |k| {
                let [scene, skip] = &mut counts[k];
                if i < fixed {
                    if *scene == 0 {
                        return;
                    }
                    *scene -= 1;
                } else if *skip > 0 {
                    *skip -= 1;
                    return;
                }
                lists[next[k] as usize] = i as u32;
                next[k] += 1;
            });
        }
        self.words = lists;
    }
    /// The same lookup as decals() in main.wgsl.
    #[cfg(test)]
    fn lookup(&self, x: f32, z: f32) -> &[u32] {
        let level = (0..LEVELS - 1).find(|&l| (x - self.grids[l][0]).abs() < self.grids[l][3] && (z - self.grids[l][1]).abs() < self.grids[l][3]).unwrap_or(LEVELS - 1);
        let [ox, oz, cell, half] = self.grids[level];
        let word = self.words[level * CELLS + Self::span(z, 0., oz, [cell, half])[0] * SIDE + Self::span(x, 0., ox, [cell, half])[0]];
        let (start, count) = ((word >> COUNT_BITS) as usize, (word & CELL_LIMIT as u32) as usize);
        &self.words[start..start + count]
    }
}
pub(crate) struct Decals {
    sites: Vec<Site>,
    grid: Columns,
    limit: usize,
    rows: Vec<f32>,
    spheres: Vec<[f32; 4]>,
    /// Centre and half extents, across the ground, of every shown decal's box.
    footprints: Vec<Option<[f32; 4]>>,
    enabled: bool,
    /// Whether a frame has been packed yet, and how many of its decals were the scene's.
    built: bool,
    fixed: usize,
    /// Decals with any opacity on a visible entity (packed into GPU rows).
    pub active: usize,
    /// Active decals omitted this frame when more than `MAX` are visible.
    culled: usize,
    /// Of those, the ones painting with a surface.
    pub textured: usize,
    /// Active runtime decal rows appended after static scene sites.
    pub runtime: usize,
    /// Named surfaces that this level does not load.
    missing: std::collections::BTreeSet<String>,
    /// The material links last written to the buffer (flattened as `u32` words).
    links: Option<Vec<u32>>,
}
impl Decals {
    pub fn new(p: &Project, compact: bool) -> Self {
        let sites = p
            .scene
            .entities
            .iter()
            .filter_map(|e| {
                let decal = e.components.decal.clone()?;
                let color = art::linear(art::to_rgb(&decal.color));
                Some(Site { mount: Mount::new(p, e), rest: art::scene::entity_matrix(p, e), decal, color })
            })
            .collect();
        Self {
            sites,
            grid: Columns::default(),
            limit: if compact { COMPACT_CELL_LIMIT } else { CELL_LIMIT },
            rows: vec![],
            spheres: vec![],
            footprints: vec![],
            enabled: false,
            built: false,
            fixed: 0,
            active: 0,
            culled: 0,
            textured: 0,
            runtime: 0,
            missing: Default::default(),
            links: None,
        }
    }
    /// Packs every static and runtime decal at its presented pose. Returns whether
    /// the buffer section changed and must be written again. `slot` finds a level
    /// surface by its ID. With `maps` off a decal paints its colour.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        enabled: bool,
        maps: bool,
        focus: [f32; 2],
        runtime: Option<&RuntimeDecals>,
        tick_f: f32,
        mut pose: impl FnMut(&str) -> Option<Presentation>,
        slot: impl Fn(&str) -> Option<u32>,
    ) -> bool {
        let mut candidates = Vec::with_capacity(self.sites.len());
        for (index, site) in self.sites.iter().enumerate() {
            // A running game moves, hides and fades the decal with its entity.
            let pose = pose(&site.mount.root);
            let opacity = pose.as_ref().map_or(1., |p| if p.visible { p.opacity.clamp(0., 1.) } else { 0. }) * site.decal.opacity;
            let model = pose.as_ref().map_or(site.rest, |p| site.mount.model(p)) * Mat4::from_scale(Vec3::from_array(site.decal.size) * 0.5);
            let inverse = model.inverse();
            let shown = enabled && opacity > 0. && inverse.is_finite();
            // The box's half diagonal bounds it at any rotation.
            let radius = (model.x_axis.truncate().length_squared() + model.y_axis.truncate().length_squared() + model.z_axis.truncate().length_squared()).sqrt();
            let center = model.w_axis.truncate();
            let dx = center.x - focus[0];
            let dz = center.z - focus[1];
            let dist2 = dx * dx + dz * dz;
            candidates.push((index, shown, opacity, inverse, center, radius, dist2, footprint(&model)));
        }
        let mut culled = 0usize;
        if candidates.len() > MAX {
            candidates.retain(|c| c.1);
            if candidates.len() > MAX {
                culled = candidates.len() - MAX;
                candidates.select_nth_unstable_by(MAX, |a, b| a.6.total_cmp(&b.6).then_with(|| a.0.cmp(&b.0)));
                candidates.truncate(MAX);
            }
            candidates.sort_by_key(|c| c.0);
        }
        let room = MAX.saturating_sub(candidates.len());
        let mut dynamic: Vec<&world::RuntimeDecal> = runtime
            .map(|r| r.items.values().collect())
            .unwrap_or_default();
        dynamic.sort_unstable_by_key(|d| d.serial);
        if dynamic.len() > room {
            // The newest stay.
            culled += dynamic.len() - room;
            dynamic.drain(..dynamic.len() - room);
        }
        let total = candidates.len() + dynamic.len();
        let mut rows = Vec::with_capacity(total * ROW_WORDS);
        let mut spheres = Vec::with_capacity(total);
        let mut footprints = Vec::with_capacity(total);
        let fixed = candidates.len();
        self.active = 0;
        self.culled = culled;
        self.textured = 0;
        self.runtime = dynamic.len();
        let mut find_slot = |id: &Option<String>| match id {
            Some(id) if maps => slot(id).map_or_else(
                || {
                    self.missing.insert(id.clone());
                    0.
                },
                |s| (s + 1) as f32,
            ),
            _ => 0.,
        };
        for (index, shown, opacity, inverse, center, radius, _, on_ground) in candidates {
            let site = &self.sites[index];
            for row in 0..3 {
                rows.extend_from_slice(&inverse.row(row).to_array());
            }
            rows.extend_from_slice(&[site.color.x, site.color.y, site.color.z, if shown { opacity } else { 0. }]);
            let (texture, glow) = (find_slot(&site.decal.texture), find_slot(&site.decal.emissive));
            rows.extend_from_slice(&[
                if site.decal.shape == "disc" { 1. } else { 0. },
                site.decal.edge,
                site.decal.roughness.unwrap_or(-1.),
                texture,
            ]);
            rows.extend_from_slice(&[
                glow,
                site.decal.emission,
                if texture > 0. { site.decal.normal } else { 0. },
                site.decal.metallic.unwrap_or(-1.),
            ]);
            self.textured += usize::from(shown && texture > 0.);
            spheres.push([center.x, center.y, center.z, if shown { radius } else { 0. }]);
            footprints.push(shown.then_some(on_ground));
            self.active += usize::from(shown);
        }
        for d in dynamic {
            let fade = match (d.ttl_ticks, d.fade_ticks) {
                (Some(ttl), Some(ft)) if ft > 0 => {
                    let expire = d.born_tick.saturating_add(ttl) as f32;
                    ((expire - tick_f) / ft as f32).clamp(0., 1.)
                }
                (Some(ttl), _) => {
                    let expire = d.born_tick.saturating_add(ttl) as f32;
                    if tick_f < expire { 1. } else { 0. }
                }
                _ => 1.,
            };
            let q = Quat::from_array(d.rotation);
            let q = if q.is_finite() && q.length_squared() > 1e-8 { q.normalize() } else { Quat::IDENTITY };
            let local = Mat4::from_scale_rotation_translation(
                Vec3::from_array(d.size) * 0.5,
                q,
                Vec3::from_array(d.translation),
            );
            let (model, attach_opacity) = if let Some(actor_id) = &d.attach {
                if let Some(p) = pose(actor_id) {
                    let pq = Quat::from_array(p.rotation);
                    let pq = if pq.is_finite() && pq.length_squared() > 1e-8 { pq.normalize() } else { Quat::IDENTITY };
                    let parent = Mat4::from_scale_rotation_translation(
                        Vec3::from_array(p.scale),
                        pq,
                        Vec3::from_array(p.translation),
                    );
                    (parent * local, if p.visible { p.opacity.clamp(0., 1.) } else { 0. })
                } else {
                    (local, 0.)
                }
            } else {
                (local, 1.)
            };
            let opacity = d.opacity.clamp(0., 1.) * fade * attach_opacity;
            let inverse = model.inverse();
            let shown = enabled && opacity > 0. && inverse.is_finite();
            for row in 0..3 {
                rows.extend_from_slice(&inverse.row(row).to_array());
            }
            rows.extend_from_slice(&[d.color[0], d.color[1], d.color[2], if shown { opacity } else { 0. }]);
            let (texture, glow) = (find_slot(&d.texture), find_slot(&d.emissive));
            rows.extend_from_slice(&[
                if d.shape == "disc" { 1. } else { 0. },
                d.edge,
                d.roughness.unwrap_or(-1.),
                texture,
            ]);
            rows.extend_from_slice(&[
                glow,
                d.emission,
                if texture > 0. { d.normal } else { 0. },
                d.metallic.unwrap_or(-1.),
            ]);
            self.textured += usize::from(shown && texture > 0.);
            let radius = (model.x_axis.truncate().length_squared() + model.y_axis.truncate().length_squared() + model.z_axis.truncate().length_squared()).sqrt();
            let center = model.w_axis.truncate();
            spheres.push([center.x, center.y, center.z, if shown { radius } else { 0. }]);
            footprints.push(shown.then(|| footprint(&model)));
            self.active += usize::from(shown);
        }
        if self.built && enabled == self.enabled && rows == self.rows && spheres == self.spheres && Columns::grids(focus) == self.grid.grids {
            return false;
        }
        self.built = true;
        if self.grid.grids != Columns::grids(focus) || footprints != self.footprints || fixed != self.fixed {
            self.grid.build(focus, &footprints, fixed, self.limit);
        }
        self.footprints = footprints;
        self.fixed = fixed;
        self.rows = rows;
        self.spheres = spheres;
        self.enabled = enabled;
        true
    }
    /// Levels, first grid word, first row word and row count, with both
    /// offsets counted in words from the start of the cluster buffer.
    pub fn header(&self) -> [u32; 4] {
        let rows = if self.enabled && self.active > 0 { self.spheres.len() } else { 0 };
        [LEVELS as u32, clusters::WORDS as u32, (clusters::WORDS + GRID_WORDS) as u32, rows as u32]
    }
    /// Project active textured/emissive decals into per-slot material demand scores
    /// so non-virtual 512px decal textures upgrade on screen just like Visual meshes.
    pub fn accumulate_demand(&self, clip: Mat4, scores: &mut [f32]) {
        if !self.enabled || self.active == 0 || clip == Mat4::ZERO {
            return;
        }
        let extent = [0, 1, 3].map(|i| clip.row(i).truncate().abs());
        let span = |center: f32, radius: f32, near: f32, far: f32| -> f32 {
            let lo = center - radius;
            let hi = center + radius;
            let a = lo / if lo < 0. { near } else { far };
            let b = hi / if hi > 0. { near } else { far };
            (b.min(1.) - a.max(-1.)).max(0.) * 0.5
        };
        for (i, &[cx, cy, cz, r]) in self.spheres.iter().enumerate() {
            if r <= 0. {
                continue;
            }
            let base = i * ROW_WORDS;
            let opacity = self.rows[base + 15];
            if opacity <= 0. {
                continue;
            }
            let tex = (self.rows[base + 19] as u32).checked_sub(1);
            let glow = (self.rows[base + 20] as u32)
                .checked_sub(1)
                .filter(|_| self.rows[base + 21] > 0.);
            if tex.is_none() && glow.is_none() {
                continue;
            }
            let h = Vec3::splat(r);
            let v = clip * Vec3::new(cx, cy, cz).extend(1.);
            let depth = extent[2].dot(h);
            let far = v.w + depth;
            if far <= 0.00001 {
                continue;
            }
            let near = (v.w - depth).max(0.00001);
            let x = span(v.x, extent[0].dot(h), near, far);
            let y = span(v.y, extent[1].dot(h), near, far);
            let area = x * y * opacity.min(1.);
            if !area.is_finite() || area <= 0. {
                continue;
            }
            for s in [tex, glow.filter(|id| tex != Some(*id))].into_iter().flatten() {
                let idx = s as usize;
                if idx < scores.len() {
                    scores[idx] = (scores[idx] + area).min(1.);
                }
            }
        }
    }
    pub fn grids(&self) -> [[f32; 4]; clusters::LEVELS] {
        std::array::from_fn(|level| self.grid.grids[level.min(LEVELS - 1)])
    }
    /// The parts of this module's section in use, each with its word offset
    /// from the start of the cluster buffer: the columns and lists, then the rows.
    pub fn sections(&self) -> [(usize, &[u32]); 2] {
        [(clusters::WORDS, &self.grid.words), (clusters::WORDS + GRID_WORDS, bytemuck::cast_slice(&self.rows))]
    }
    /// The whole section with the free part of the pool filled in, for tests.
    #[cfg(test)]
    pub fn words(&self) -> Vec<u32> {
        let mut words = self.grid.words.clone();
        debug_assert!(words.len() <= GRID_WORDS);
        words.resize(GRID_WORDS, 0);
        words.extend(self.rows.iter().map(|v| v.to_bits()));
        words
    }
    /// The material links when they differ from those last written, with
    /// their word offset from the start of the cluster buffer. A new buffer
    /// comes with new decals, so its links are always written once.
    pub fn links(&mut self, links: &[[u32; 2]]) -> Option<(usize, Vec<u32>)> {
        let mut flat = Vec::with_capacity(LINK_WORDS);
        for &[w0, w1] in links.iter().take(art::material::MAX_LAYERS) {
            flat.push(w0);
            flat.push(w1);
        }
        flat.resize(LINK_WORDS, 0);
        if self.links.as_ref() == Some(&flat) {
            return None;
        }
        self.links = Some(flat.clone());
        Some((clusters::WORDS + GRID_WORDS + MAX * ROW_WORDS, flat))
    }
    pub fn report(&self, enabled: bool) -> Value {
        json!({"enabled":enabled,"decals":self.sites.len()+self.runtime,"staticDecals":self.sites.len(),"runtimeDecals":self.runtime,"active":self.active,"culled":self.culled,"textured":self.textured,"limit":MAX,"cellLimit":self.limit,
            "cellSizesM":SIZES,"extentM":SIZES[LEVELS - 1] * SIDE as f32,"largestCell":self.grid.largest,
            "assignments":self.grid.words.len() - LEVELS * CELLS,"poolLimit":POOL,"overflow":self.grid.overflow,"bytes":WORDS*4,"missingSurfaces":self.missing,
            "appliesTo":"base colour and roughness of lit opaque and blended surfaces, and with a surface their normal, metalness and emission"})
    }
}

/// Where a decal's box lies seen from above: centre x and z, half extents.
fn footprint(model: &Mat4) -> [f32; 4] {
    let reach = |axis: usize| model.x_axis[axis].abs() + model.y_axis[axis].abs() + model.z_axis[axis].abs();
    [model.w_axis.x, model.w_axis.z, reach(0), reach(2)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(decals: Value) -> Project {
        let mut p = world::fixtures::example();
        p.scene.entities.clear();
        for (i, decal) in decals.as_array().unwrap().iter().enumerate() {
            let entity = json!({"id":format!("d{i}"),"name":format!("Decal {i}"),"components":{"Transform":{"translation":decal["at"]},"Decal":decal["decal"]}});
            p.scene.entities.push(serde_json::from_value(entity).unwrap());
        }
        p
    }
    fn pose(p: &Project) -> impl FnMut(&str) -> Option<Presentation> + '_ {
        |id| {
            let t = &p.by_id(id)?.components.transform;
            Some(Presentation { translation: t.translation, rotation: t.rotation, scale: t.scale, ..Default::default() })
        }
    }
    /// The shader's lookup and box test for one decal row.
    fn inside(d: &Decals, index: usize, p: [f32; 3]) -> bool {
        let words = d.words();
        let row = GRID_WORDS + index * ROW_WORDS;
        let f = |k: usize| f32::from_bits(words[row + k]);
        (0..3).all(|r| (f(4 * r) * p[0] + f(4 * r + 1) * p[1] + f(4 * r + 2) * p[2] + f(4 * r + 3)).abs() <= 1.) && f(15) > 0.
    }
    fn none(_: &str) -> Option<u32> {
        None
    }
    fn listed(d: &Decals, x: f32, z: f32) -> Vec<u32> {
        d.grid.lookup(x, z).to_vec()
    }

    #[test]
    fn rows_map_the_box_to_a_unit_cube_and_cells_list_every_decal_that_reaches_them() {
        let p = project(json!([
            {"at":[10.,0.,-4.],"decal":{"size":[2.,1.,4.],"color":"#ff0000"}},
            {"at":[150.,0.,0.],"decal":{"size":[6.,2.,6.],"color":"#00ff00","shape":"disc","opacity":0.5,"roughness":0.2}},
        ]));
        let mut d = Decals::new(&p, false);
        assert!(d.update(true, true, [0., 0.], None, 0., pose(&p), none));
        assert_eq!((d.sites.len(), d.active), (2, 2));
        assert_eq!(d.header(), [2, clusters::WORDS as u32, (clusters::WORDS + GRID_WORDS) as u32, 2]);
        // Half extents are 1 x 0.5 x 2 m around the entity.
        assert!(inside(&d, 0, [10.9, 0.4, -5.9]) && !inside(&d, 0, [11.1, 0., -4.]) && !inside(&d, 0, [10., 0.6, -4.]));
        assert!(listed(&d, 10.5, -4.).contains(&0) && !listed(&d, 30., 30.).contains(&0));
        // One beyond the 4 m level is found in the 16 m one.
        assert!(listed(&d, 151., 1.).contains(&1) && !listed(&d, 10.5, -4.).contains(&1));
        let words = d.words();
        // Only the rows in use are written. The buffer holds room for all.
        assert!(words.len() == GRID_WORDS + 2 * ROW_WORDS && words.len() <= WORDS);
        let second = GRID_WORDS + ROW_WORDS;
        assert_eq!([16, 15, 18].map(|k| f32::from_bits(words[second + k])), [1., 0.5, 0.2]);
        assert_eq!(f32::from_bits(words[GRID_WORDS + 18]), -1.);
    }
    #[test]
    fn an_unchanged_frame_writes_nothing_and_a_disabled_or_hidden_decal_leaves_the_lists() {
        let p = project(json!([{"at":[0.,0.,0.],"decal":{"size":[2.,1.,2.],"color":"#ffffff"}}]));
        let mut d = Decals::new(&p, false);
        assert!(d.update(true, true, [0., 0.], None, 0., pose(&p), none));
        assert!(!d.update(true, true, [0.4, 0.4], None, 0., pose(&p), none), "the focus stayed in its cell");
        assert!(d.update(true, true, [40., 0.], None, 0., pose(&p), none), "the grid moved");
        assert!(d.update(false, true, [40., 0.], None, 0., pose(&p), none));
        assert_eq!((d.active, d.header()[3]), (0, 0));
        assert!(listed(&d, 0., 0.).is_empty() && !inside(&d, 0, [0., 0., 0.]));
        assert!(d.update(true, true, [40., 0.], None, 0., |_| Some(Presentation { visible: false, ..Default::default() }), none));
        assert_eq!(d.active, 0);
        // Without presented poses the authored transform stands.
        assert!(d.update(true, true, [40., 0.], None, 0., |_| None, none));
        assert!(d.active == 1 && inside(&d, 0, [0.9, 0.4, -0.9]));
    }
    fn mark(serial: u32, at: [f32; 2], size: f32) -> world::RuntimeDecal {
        serde_json::from_value(json!({"translation":[at[0],0.,at[1]],"size":[size,1.,size],"color":[1.,0.,0.],"bornTick":serial,"serial":serial})).unwrap()
    }
    fn marks(rows: impl Iterator<Item = world::RuntimeDecal>) -> RuntimeDecals {
        RuntimeDecals { items: rows.map(|m| (format!("m{:05}", m.serial), m)).collect(), serial: 0 }
    }
    #[test]
    fn a_crowded_spot_lists_every_decal_in_order() {
        let rows: Vec<Value> = (0..300).map(|_| json!({"at":[1.,0.,1.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let p = project(json!(rows));
        let rt = marks((0..700).map(|i| mark(i, [1., 1.], 1.)));
        let mut d = Decals::new(&p, false);
        d.update(true, true, [0., 0.], Some(&rt), 800., pose(&p), none);
        assert_eq!(listed(&d, 1., 1.), (0..1000).collect::<Vec<u32>>());
        assert_eq!((d.report(true)["overflow"].as_u64(), d.report(true)["largestCell"].as_u64()), (Some(0), Some(1000)));
        assert!(WORDS * 4 < 1024 * 1024);
    }
    #[test]
    fn a_full_column_keeps_the_scene_and_the_newest_marks() {
        let rows: Vec<Value> = (0..5).map(|_| json!({"at":[1.,0.,1.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let p = project(json!(rows));
        let rt = marks((0..60).map(|i| mark(i, [1., 1.], 1.)));
        let mut d = Decals::new(&p, true);
        d.update(true, true, [0., 0.], Some(&rt), 100., pose(&p), none);
        // Five of the scene, then the newest 27 of the 60.
        assert_eq!(listed(&d, 1., 1.), (0..5).chain(38..65).collect::<Vec<u32>>());
        assert_eq!((d.report(true)["overflow"].as_u64(), d.report(true)["cellLimit"].as_u64()), (Some(33), Some(32)));
        // More of the scene than fits: the first, and no marks.
        let rows: Vec<Value> = (0..40).map(|_| json!({"at":[1.,0.,1.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let p = project(json!(rows));
        let mut d = Decals::new(&p, true);
        d.update(true, true, [0., 0.], Some(&rt), 100., pose(&p), none);
        assert_eq!(listed(&d, 1., 1.), (0..32).collect::<Vec<u32>>());
    }
    #[test]
    fn a_full_pool_and_a_full_buffer_drop_the_oldest_marks() {
        let p = project(json!([{"at":[0.,0.,0.],"decal":{"size":[64.,1.,64.],"color":"#808080"}}]));
        // Each covers 17 columns a side: 289 entries, so the pool holds 225 of them.
        let rt = marks((0..400).map(|i| mark(i, [0., 0.], 64.)));
        let mut d = Decals::new(&p, false);
        d.update(true, true, [0., 0.], Some(&rt), 500., pose(&p), none);
        let list = listed(&d, 1., 1.);
        assert!(d.grid.words.len() <= GRID_WORDS && d.report(true)["overflow"].as_u64().unwrap() > 0);
        assert_eq!((list[0], *list.last().unwrap()), (0, 400));
        assert!(list.len() > 200 && list.windows(2).skip(1).all(|w| w[1] == w[0] + 1), "{list:?}");
        // More marks than rows: the newest are packed.
        let many = marks((0..MAX as u32 + 50).map(|i| mark(i, [(i % 100) as f32, 0.], 1.)));
        d.update(true, true, [0., 0.], Some(&many), 9000., pose(&p), none);
        assert_eq!((d.active, d.culled), (MAX, 51));
        assert_eq!(d.spheres[1][0], (51 % 100) as f32);
    }
    #[test]
    fn every_point_finds_the_boxes_over_it_at_any_turn_and_distance() {
        let mut dice = art::Dice::new(7);
        let mut roll = |lo: f32, hi: f32| lo + (hi - lo) * dice.unit();
        let rows: Vec<Value> = (0..500)
            .map(|_| {
                let mut m = json!(mark(0, [roll(-700., 700.), roll(-700., 700.)], 1.));
                let q = Quat::from_rotation_y(roll(0., 6.)) * Quat::from_rotation_x(roll(-0.4, 0.4));
                m["size"] = json!([roll(0.5, 30.), roll(0.5, 6.), roll(0.5, 30.)]);
                m["rotation"] = json!(q.to_array());
                m
            })
            .collect();
        let rt = marks(rows.into_iter().enumerate().map(|(i, mut m)| {
            m["serial"] = json!(i);
            serde_json::from_value(m).unwrap()
        }));
        let p = project(json!([]));
        let mut d = Decals::new(&p, false);
        let focus = [37., -61.];
        d.update(true, true, focus, Some(&rt), 1., |_| None, none);
        let mut found = 0;
        for (i, m) in rt.items.values().enumerate() {
            let q = Quat::from_array(m.rotation);
            for _ in 0..20 {
                let local = Vec3::from_array(m.size) * 0.5 * Vec3::new(roll(-0.99, 0.99), roll(-0.99, 0.99), roll(-0.99, 0.99));
                let at = Vec3::from_array(m.translation) + q * local;
                assert!(inside(&d, i, at.to_array()));
                assert!(listed(&d, at.x, at.z).contains(&(i as u32)), "mark {i} is missing at {at}");
                found += 1;
            }
        }
        assert_eq!(found, 10000);
        assert_eq!(d.report(true)["overflow"], 0);
    }
    #[test]
    fn the_component_accepts_its_documented_fields_only() {
        let decal = |v: Value| serde_json::from_value::<world::Decal>(v);
        let d = decal(json!({"size":[1.,1.,1.],"color":"#102030"})).unwrap();
        assert!(d.valid() && d.opacity == 1. && d.shape == "box" && d.edge == 0.1 && d.roughness.is_none());
        assert!(!decal(json!({"size":[1.,0.,1.],"color":"#102030"})).unwrap().valid());
        assert!(!decal(json!({"size":[1.,1.,1.],"color":"#102030","shape":"star"})).unwrap().valid());
        assert!(decal(json!({"size":[1.,1.,1.],"color":"#102030","image":"x"})).is_err());
        let t = decal(json!({"size":[1.,1.,1.],"color":"#ffffff","texture":"rust","metallic":1.,"normal":0.5,"emission":2.,"emissive":"glow"})).unwrap();
        assert!(t.valid() && t.surfaces().count() == 2);
        assert!(!decal(json!({"size":[1.,1.,1.],"color":"#ffffff","normal":3.})).unwrap().valid());
        assert!(!decal(json!({"size":[1.,1.,1.],"color":"#ffffff","metallic":-0.5})).unwrap().valid());
    }
    #[test]
    fn scene_validation_reports_bad_fields_and_more_than_256_decals() {
        let rules = |p: &Project| p.issues().into_iter().filter(|i| i.rule.starts_with("decal.")).map(|i| (i.rule, i.path)).collect::<Vec<_>>();
        let ok = project(json!([{"at":[0.,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#102030"}}]));
        assert!(rules(&ok).is_empty());
        let bad = project(json!([{"at":[0.,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#102030","edge":1.5}}]));
        assert_eq!(rules(&bad), [("decal.bounds".to_string(), "d0".to_string())]);
        // More than MAX decals validate cleanly and cull gracefully to the MAX nearest to focus.
        let count = MAX + 4;
        let far_x = (count - 1) as f32 * 2.;
        let many: Vec<Value> = (0..count).map(|i| json!({"at":[i as f32 * 2.,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let big = project(json!(many));
        assert!(rules(&big).is_empty());
        let mut d = Decals::new(&big, false);
        assert!(d.update(true, false, [far_x, 0.], None, 0., pose(&big), |_| None));
        assert_eq!(d.active, MAX);
        assert_eq!(d.culled, 4);
        assert_eq!(d.header()[3] as usize, MAX);
        // The farthest decal at x=0 was culled so the decal at x=far_x is kept.
        assert!(d.spheres.iter().any(|s| (s[0] - far_x).abs() < 0.01));
        assert!(!d.spheres.iter().any(|s| s[0].abs() < 0.01));
    }
    #[test]
    fn a_textured_decal_names_its_surface_slots_and_maps_off_paints_its_colour() {
        let p = project(json!([
            {"at":[0.,0.,0.],"decal":{"size":[2.,1.,2.],"color":"#ffffff","texture":"rust","emissive":"glow","emission":3.,"normal":0.5,"metallic":1.}},
            {"at":[0.,0.,0.],"decal":{"size":[2.,1.,2.],"color":"#ffffff","texture":"absent"}},
            {"at":[0.,0.,0.],"decal":{"size":[2.,1.,2.],"color":"#ffffff"}},
        ]));
        let slots = |id: &str| match id {
            "rust" => Some(4),
            "glow" => Some(9),
            _ => None,
        };
        let mut d = Decals::new(&p, false);
        assert!(d.update(true, true, [0., 0.], None, 0., pose(&p), slots));
        let words = d.words();
        let at = |row: usize, k: usize| f32::from_bits(words[GRID_WORDS + row * ROW_WORDS + k]);
        assert_eq!([19, 20, 21, 22, 23].map(|k| at(0, k)), [5., 10., 3., 0.5, 1.]);
        // A surface this level does not load leaves a flat decal, reported.
        assert_eq!((at(1, 19), at(1, 22)), (0., 0.));
        assert_eq!(d.report(true)["missingSurfaces"], json!(["absent"]));
        // Flat decals keep their old words: no surface, no normal, metalness unset.
        assert_eq!([19, 20, 21, 22, 23].map(|k| at(2, k)), [0., 0., 0., 0., -1.]);
        assert_eq!((d.active, d.textured), (3, 1));
        assert!(d.update(true, false, [0., 0.], None, 0., pose(&p), slots));
        assert_eq!((f32::from_bits(d.words()[GRID_WORDS + 19]), d.textured), (0., 0));
    }
    #[test]
    fn the_shader_reads_rows_and_links_where_they_are_written() {
        let shader = include_str!("shaders/main.wgsl");
        for shader in [shader, include_str!("shaders/custom_gbuf.wgsl")] {
            assert!(shader.contains(&format!("const DECAL_ROW_WORDS={ROW_WORDS}u;")));
            assert!(shader.contains(&format!("const DECAL_ROWS={MAX}u;")));
            assert!(shader.contains(&format!("const DECAL_SIDE={SIDE}u;")));
            assert!(shader.contains(&format!("const DECAL_COUNT_BITS={COUNT_BITS}u;")));
        }
        assert!(shader.contains("DECAL_ROWS*DECAL_ROW_WORDS"));
        assert!(
            shader.contains("2u*slot")
                || shader.contains("2u * slot")
                || shader.contains("slot*2u")
                || shader.contains("slot * 2u")
        );
        assert!(shader.contains(&format!("const HEIGHT_STEP_M={};", format!("{:?}", art::material::relief::HEIGHT_STEP_M).trim_start_matches('0'))));
    }
    #[test]
    fn material_links_follow_the_rows_and_are_written_when_they_change() {
        let p = project(json!([]));
        let mut d = Decals::new(&p, false);
        let mut links = vec![[0u32; 2]; art::material::MAX_LAYERS];
        links[3] = [8 | (40 << 16), 12 | (7 << 16)];
        let (offset, words) = d.links(&links).unwrap();
        assert_eq!(offset, clusters::WORDS + GRID_WORDS + MAX * ROW_WORDS);
        assert_eq!(words.len(), LINK_WORDS);
        assert_eq!([words[6], words[7]], links[3]);
        assert_eq!(offset + LINK_WORDS, clusters::WORDS + WORDS);
        assert!(d.links(&links).is_none());
        links[3] = [0, 0];
        assert!(d.links(&links).is_some());
    }
    #[test]
    fn runtime_decals_support_indices_past_256_zero_static_fade_attach_and_demand() {
        // 1. Zero static decals + runtime decal with attach, smooth fade, and texture/emissive demand.
        let empty_p = project(json!([]));
        let mut d = Decals::new(&empty_p, false);
        let mut rt = RuntimeDecals::default();
        rt.items.insert(
            "hit".into(),
            world::RuntimeDecal {
                translation: [1., 0., 0.],
                rotation: [0., 0., 0., 1.],
                size: [2., 1., 2.],
                color: [1., 0., 0.],
                opacity: 1.,
                shape: "disc".into(),
                edge: 0.1,
                roughness: Some(0.3),
                metallic: None,
                normal: 1.,
                emission: 2.,
                texture: Some("rust".into()),
                emissive: Some("glow".into()),
                attach: Some("mover".into()),
                born_tick: 10,
                ttl_ticks: Some(10),
                fade_ticks: Some(4),
                serial: 0,
            },
        );
        let slots = |id: &str| match id {
            "rust" => Some(4),
            "glow" => Some(9),
            _ => None,
        };
        let mover_at = |x: f32, visible: bool| {
            move |id: &str| {
                (id == "mover").then(|| Presentation {
                    translation: [x, 0., -5.],
                    visible,
                    ..Default::default()
                })
            }
        };
        // Full opacity at tick_f = 16.0 (4 ticks remaining == fade_ticks).
        assert!(d.update(true, true, [0., 0.], Some(&rt), 16.0, mover_at(3., true), slots));
        assert_eq!(d.header()[3], 1, "zero static + 1 runtime must report row count 1");
        assert_eq!((d.active, d.runtime, d.textured), (1, 1, 1));
        // Attached at mover (3, 0, -5) + local (1, 0, 0) => world (4, 0, -5).
        assert!(inside(&d, 0, [4.5, 0., -5.]));
        assert!(!inside(&d, 0, [1., 0., 0.]));
        // Material demand covers both texture slot 4 and emissive slot 9 when in view.
        let clip = Mat4::perspective_rh(std::f32::consts::FRAC_PI_2, 1., 0.1, 100.);
        let mut demand = vec![0f32; art::material::MAX_LAYERS];
        d.accumulate_demand(clip, &mut demand);
        assert!(demand[4] > 0. && demand[9] > 0., "expected decal demand for slots 4 and 9: {:?}", (&demand[4], &demand[9]));
        // Smooth fade: at tick_f = 18.0 (2/4 remaining => opacity 0.5), at 19.0 => 0.25.
        assert!(d.update(true, true, [0., 0.], Some(&rt), 18.0, mover_at(3., true), slots));
        let op = |d: &Decals| f32::from_bits(d.words()[GRID_WORDS + 15]);
        assert!((op(&d) - 0.5).abs() < 1e-5, "got {}", op(&d));
        assert!(d.update(true, true, [0., 0.], Some(&rt), 19.0, mover_at(3., true), slots));
        assert!((op(&d) - 0.25).abs() < 1e-5, "got {}", op(&d));
        // Moving the attached actor moves the decal cleanly, and hiding hides it.
        assert!(d.update(true, true, [0., 0.], Some(&rt), 16.0, mover_at(-10., true), slots));
        assert!(inside(&d, 0, [-9., 0., -5.]) && !inside(&d, 0, [4., 0., -5.]));
        assert!(d.update(true, true, [0., 0.], Some(&rt), 16.0, mover_at(-10., false), slots));
        assert_eq!((d.active, d.header()[3]), (0, 0));

        // 2. >256 total decals: 256 static + 60 runtime -> index 300 must NOT wrap mod 256!
        let static_rows: Vec<Value> = (0..256)
            .map(|_| json!({"at":[120.,0.,120.],"decal":{"size":[1.,1.,1.],"color":"#808080"}}))
            .collect();
        let big_p = project(json!(static_rows));
        let mut big_rt = RuntimeDecals::default();
        for i in 0..60u32 {
            // Runtime index 44 -> global row 256 + 44 = 300 placed at (4, 0, 4).
            let at = if i == 44 { [4., 0., 4.] } else { [-120., 0., -120.] };
            big_rt.items.insert(
                format!("r{i}"),
                world::RuntimeDecal {
                    translation: at,
                    rotation: [0., 0., 0., 1.],
                    size: [2., 2., 2.],
                    color: [0., 0., 1.],
                    opacity: 1.,
                    shape: "box".into(),
                    edge: 0.1,
                    roughness: None,
                    metallic: None,
                    normal: 1.,
                    emission: 0.,
                    texture: None,
                    emissive: None,
                    attach: None,
                    born_tick: 1,
                    ttl_ticks: None,
                    fade_ticks: None,
                    serial: i,
                },
            );
        }
        let mut big = Decals::new(&big_p, false);
        assert!(big.update(true, true, [0., 0.], Some(&big_rt), 1., pose(&big_p), none));
        assert_eq!(big.header()[3], 316);
        assert_eq!(listed(&big, 4., 4.), vec![300], "index 300 must not wrap mod 256");
        assert!(inside(&big, 300, [4., 0., 4.]));
    }
}
