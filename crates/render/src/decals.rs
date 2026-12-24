//! Projected decals. A decal is a box that paints the base colour and
//! roughness of every lit surface inside it, along the box's local -Y axis.
//! One that names an imported surface paints its colour, opacity, normal,
//! roughness and metalness too, and glows with an emissive surface.
//!
//! Decals are found the way lamps are: a grid of columns around the camera
//! focus, built by the light cluster code over each decal's bounding sphere.
//! The grid and the decal rows follow the light clusters in the same storage
//! buffer, so no pipeline needs another binding. Match decals() in main.wgsl.
use crate::lamps::Mount;
use crate::lighting::clusters::{self, Clusters, Layout};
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
/// Decals kept per grid cell, in scene order. The compact profile keeps
/// a quarter as many, which bounds the loop in its forward pass.
pub const CELL_LIMIT: usize = 32;
pub const COMPACT_CELL_LIMIT: usize = 8;
/// Two levels: 8 m cells to 64 m from the focus, 32 m cells to 256 m.
pub const LEVELS: usize = 2;
const CELLS: usize = 16 * 16;
/// The grid's share of the buffer: a header word for every cell of every
/// cluster level, then the lists of the two levels in use, full; then rows.
pub const GRID_WORDS: usize = clusters::LEVELS * CELLS + LEVELS * CELLS * CELL_LIMIT;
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
pub(crate) struct Decals {
    sites: Vec<Site>,
    grid: Clusters,
    layout: Layout,
    rows: Vec<f32>,
    spheres: Vec<[f32; 4]>,
    enabled: bool,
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
        let layout = Layout { levels: LEVELS, limit: if compact { COMPACT_CELL_LIMIT } else { CELL_LIMIT }, lamps: MAX };
        Self {
            sites,
            grid: Clusters::default(),
            layout,
            rows: vec![],
            spheres: vec![],
            enabled: false,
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
            candidates.push((index, shown, opacity, inverse, center, radius, dist2));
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
            culled += dynamic.len() - room;
            dynamic.truncate(room);
        }
        let total = candidates.len() + dynamic.len();
        let mut rows = Vec::with_capacity(total * ROW_WORDS);
        let mut spheres = Vec::with_capacity(total);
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
        for (index, shown, opacity, inverse, center, radius, _) in candidates {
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
            self.active += usize::from(shown);
        }
        let first = self.grid.layout != self.layout;
        if !first && enabled == self.enabled && rows == self.rows && spheres == self.spheres && self.layout.grids(focus) == self.grid.grids {
            return false;
        }
        self.grid.build(self.layout, focus, &spheres);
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
        self.grid.grids
    }
    /// This module's section of the buffer: the grid, padded, then the rows.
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
        let grid = self.grid.report();
        json!({"enabled":enabled,"decals":self.sites.len()+self.runtime,"staticDecals":self.sites.len(),"runtimeDecals":self.runtime,"active":self.active,"culled":self.culled,"textured":self.textured,"limit":MAX,"cellLimit":self.layout.limit,
            "cellSizesM":grid["cellSizesM"],"extentM":grid["extentM"],"largestCell":grid["largestCell"],
            "overflow":self.grid.overflow,"bytes":WORDS*4,"missingSurfaces":self.missing,
            "appliesTo":"base colour and roughness of lit opaque and blended surfaces, and with a surface their normal, metalness and emission"})
    }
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
            {"at":[100.,0.,0.],"decal":{"size":[6.,2.,6.],"color":"#00ff00","shape":"disc","opacity":0.5,"roughness":0.2}},
        ]));
        let mut d = Decals::new(&p, false);
        assert!(d.update(true, true, [0., 0.], None, 0., pose(&p), none));
        assert_eq!((d.sites.len(), d.active), (2, 2));
        assert_eq!(d.header(), [2, clusters::WORDS as u32, (clusters::WORDS + GRID_WORDS) as u32, 2]);
        // Half extents are 1 x 0.5 x 2 m around the entity.
        assert!(inside(&d, 0, [10.9, 0.4, -5.9]) && !inside(&d, 0, [11.1, 0., -4.]) && !inside(&d, 0, [10., 0.6, -4.]));
        assert!(listed(&d, 10.5, -4.).contains(&0) && !listed(&d, 30., 30.).contains(&0));
        // The second decal lies beyond the 8 m level and is found in the 32 m one.
        assert!(listed(&d, 101., 1.).contains(&1) && !listed(&d, 10.5, -4.).contains(&1));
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
    #[test]
    fn a_full_cell_keeps_the_first_thirty_two_in_scene_order_and_compact_the_first_eight() {
        let rows: Vec<Value> = (0..40).map(|_| json!({"at":[1.,0.,1.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let p = project(json!(rows));
        let mut d = Decals::new(&p, false);
        d.update(true, true, [0., 0.], None, 0., pose(&p), none);
        assert_eq!(listed(&d, 1., 1.), (0..CELL_LIMIT as u32).collect::<Vec<u32>>());
        assert_eq!(d.report(true)["overflow"], 8);
        let mut compact = Decals::new(&p, true);
        compact.update(true, true, [0., 0.], None, 0., pose(&p), none);
        assert_eq!(listed(&compact, 1., 1.), (0..COMPACT_CELL_LIMIT as u32).collect::<Vec<u32>>());
        assert_eq!((compact.report(true)["overflow"].as_u64(), compact.report(true)["cellLimit"].as_u64()), (Some(32), Some(8)));
        // A full grid of the standard profile still fits its reservation cleanly.
        assert!(d.grid.words.len() <= GRID_WORDS && WORDS * 4 < 1024 * 1024);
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
        assert!(shader.contains(&format!("const DECAL_ROW_WORDS={ROW_WORDS}u;")));
        assert!(shader.contains(&format!("const DECAL_ROWS={MAX}u;")));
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
