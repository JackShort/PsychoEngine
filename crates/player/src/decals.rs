//! Projected decals. A decal is a box that paints the base colour and
//! roughness of every lit surface inside it, along the box's local -Y axis.
//!
//! Decals are found the way lamps are: a grid of columns around the camera
//! focus, built by the light cluster code over each decal's bounding sphere.
//! The grid and the decal rows follow the light clusters in the same storage
//! buffer, so no pipeline needs another binding. Match decals() in main.wgsl.
use crate::lamps::Mount;
use crate::lighting::clusters::{self, Clusters, Layout};
use glam::{Mat4, Vec3};
use serde_json::{Value, json};
use world::{Presentation, Project};

pub const MAX: usize = world::Decal::LIMIT;
/// Words per row: three rows of the world to box matrix, colour and
/// opacity, then shape, edge, roughness and a reserved word.
pub const ROW_WORDS: usize = 20;
/// Decals kept per grid cell, in scene order. The compact profile keeps
/// half as many, which bounds the loop in its forward pass.
pub const CELL_LIMIT: usize = 16;
pub const COMPACT_CELL_LIMIT: usize = 8;
/// Two levels: 8 m cells to 64 m from the focus, 32 m cells to 256 m.
pub const LEVELS: usize = 2;
const CELLS: usize = 16 * 16;
/// The grid's share of the buffer: a header word for every cell of every
/// cluster level, then the lists of the two levels in use, full; then rows.
pub const GRID_WORDS: usize = clusters::LEVELS * CELLS + LEVELS * CELLS * CELL_LIMIT;
pub const WORDS: usize = GRID_WORDS + MAX * ROW_WORDS;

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
    /// Decals with any opacity on a visible entity.
    pub active: usize,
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
            .take(MAX)
            .collect();
        let layout = Layout { levels: LEVELS, limit: if compact { COMPACT_CELL_LIMIT } else { CELL_LIMIT }, lamps: MAX };
        Self { sites, grid: Clusters::default(), layout, rows: vec![], spheres: vec![], enabled: false, active: 0 }
    }
    /// Packs every decal at its entity's presented pose. Returns whether the
    /// buffer section changed and must be written again.
    pub fn update(&mut self, enabled: bool, focus: [f32; 2], mut pose: impl FnMut(&str) -> Option<Presentation>) -> bool {
        let mut rows = Vec::with_capacity(self.sites.len() * ROW_WORDS);
        let mut spheres = Vec::with_capacity(self.sites.len());
        self.active = 0;
        for site in &self.sites {
            // A running game moves, hides and fades the decal with its entity.
            let pose = pose(&site.mount.root);
            let opacity = pose.as_ref().map_or(1., |p| if p.visible { p.opacity.clamp(0., 1.) } else { 0. }) * site.decal.opacity;
            let model = pose.as_ref().map_or(site.rest, |p| site.mount.model(p)) * Mat4::from_scale(Vec3::from_array(site.decal.size) * 0.5);
            let inverse = model.inverse();
            let shown = enabled && opacity > 0. && inverse.is_finite();
            for row in 0..3 {
                rows.extend_from_slice(&inverse.row(row).to_array());
            }
            rows.extend_from_slice(&[site.color.x, site.color.y, site.color.z, if shown { opacity } else { 0. }]);
            rows.extend_from_slice(&[
                if site.decal.shape == "disc" { 1. } else { 0. },
                site.decal.edge,
                site.decal.roughness.unwrap_or(-1.),
                0.,
            ]);
            // The box's half diagonal bounds it at any rotation.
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
        let rows = if self.enabled && self.active > 0 { self.sites.len() } else { 0 };
        [LEVELS as u32, clusters::WORDS as u32, (clusters::WORDS + GRID_WORDS) as u32, rows as u32]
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
    pub fn report(&self, enabled: bool) -> Value {
        let grid = self.grid.report();
        json!({"enabled":enabled,"decals":self.sites.len(),"active":self.active,"limit":MAX,"cellLimit":self.layout.limit,
            "cellSizesM":grid["cellSizesM"],"extentM":grid["extentM"],"largestCell":grid["largestCell"],
            "overflow":self.grid.overflow,"bytes":WORDS*4,"appliesTo":"base colour and roughness of lit opaque and blended surfaces"})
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
        assert!(d.update(true, [0., 0.], pose(&p)));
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
        assert!(d.update(true, [0., 0.], pose(&p)));
        assert!(!d.update(true, [0.4, 0.4], pose(&p)), "the focus stayed in its cell");
        assert!(d.update(true, [40., 0.], pose(&p)), "the grid moved");
        assert!(d.update(false, [40., 0.], pose(&p)));
        assert_eq!((d.active, d.header()[3]), (0, 0));
        assert!(listed(&d, 0., 0.).is_empty() && !inside(&d, 0, [0., 0., 0.]));
        assert!(d.update(true, [40., 0.], |_| Some(Presentation { visible: false, ..Default::default() })));
        assert_eq!(d.active, 0);
        // Without presented poses the authored transform stands.
        assert!(d.update(true, [40., 0.], |_| None));
        assert!(d.active == 1 && inside(&d, 0, [0.9, 0.4, -0.9]));
    }
    #[test]
    fn a_full_cell_keeps_the_first_sixteen_in_scene_order_and_compact_the_first_eight() {
        let rows: Vec<Value> = (0..20).map(|_| json!({"at":[1.,0.,1.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        let p = project(json!(rows));
        let mut d = Decals::new(&p, false);
        d.update(true, [0., 0.], pose(&p));
        assert_eq!(listed(&d, 1., 1.), (0..16).collect::<Vec<u32>>());
        assert_eq!(d.report(true)["overflow"], 4);
        let mut compact = Decals::new(&p, true);
        compact.update(true, [0., 0.], pose(&p));
        assert_eq!(listed(&compact, 1., 1.), (0..8).collect::<Vec<u32>>());
        assert_eq!((compact.report(true)["overflow"].as_u64(), compact.report(true)["cellLimit"].as_u64()), (Some(12), Some(8)));
        // A full grid of the standard profile still fits its reservation.
        assert!(d.grid.words.len() <= GRID_WORDS && WORDS * 4 < 56 * 1024);
    }
    #[test]
    fn the_component_accepts_its_documented_fields_only() {
        let decal = |v: Value| serde_json::from_value::<world::Decal>(v);
        let d = decal(json!({"size":[1.,1.,1.],"color":"#102030"})).unwrap();
        assert!(d.valid() && d.opacity == 1. && d.shape == "box" && d.edge == 0.1 && d.roughness.is_none());
        assert!(!decal(json!({"size":[1.,0.,1.],"color":"#102030"})).unwrap().valid());
        assert!(!decal(json!({"size":[1.,1.,1.],"color":"#102030","shape":"star"})).unwrap().valid());
        assert!(decal(json!({"size":[1.,1.,1.],"color":"#102030","texture":"x"})).is_err());
    }
    #[test]
    fn scene_validation_reports_bad_fields_and_more_than_256_decals() {
        let rules = |p: &Project| p.issues().into_iter().filter(|i| i.rule.starts_with("decal.")).map(|i| (i.rule, i.path)).collect::<Vec<_>>();
        let ok = project(json!([{"at":[0.,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#102030"}}]));
        assert!(rules(&ok).is_empty());
        let bad = project(json!([{"at":[0.,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#102030","edge":1.5}}]));
        assert_eq!(rules(&bad), [("decal.bounds".to_string(), "d0".to_string())]);
        let many: Vec<Value> = (0..257).map(|i| json!({"at":[i as f32,0.,0.],"decal":{"size":[1.,1.,1.],"color":"#808080"}})).collect();
        assert_eq!(rules(&project(json!(many))), [("decal.capacity".to_string(), "d256".to_string())]);
    }
}
