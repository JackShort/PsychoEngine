//! Static opaque geometry for traced probe and reflection rays.
//!
//! The resident coarse geometry of a level becomes model triangle trees
//! (`art::trace`) placed by an instance tree. Model parts that never move,
//! deform or blend contribute one instance each. Legacy scenery is already
//! in world space and becomes one more model. Everything else keeps its box
//! proxies. The rows go into the occluder buffer after the box rows. See
//! docs/mesh-tracing.md.
use art::{
    scene::Geometry,
    trace::{self, Cooked, Model, Placement, Plan, Row, Triangle, INSTANCE_ROWS},
    Mat4, Vec3,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Rows the standard profile may spend on model parts and on scenery.
/// Together with the box rows they make about 12.4 MiB at most.
pub const VISUAL_ROWS: usize = 196_608;
pub use art::trace::{MODEL_TRIANGLES, SCENERY_ROWS};

pub struct Instance {
    pub model: usize,
    pub world: Mat4,
    pub tint: Vec3,
    pub emission: f32,
    pub tag: u32,
}
/// Model trees and their placements, within a row budget.
#[derive(Default)]
pub struct Library {
    pub models: Vec<Model>,
    pub instances: Vec<Instance>,
    pub rows: usize,
    pub budget: usize,
    /// Triangles that stayed with box proxies for lack of room.
    pub refused: usize,
    /// Scenery entities whose box proxies the traced rows replace.
    pub covered: BTreeSet<u32>,
    /// Time spent making trees, and how many came from cooked shapes.
    pub millis: f64,
    pub cooked: usize,
}
impl Library {
    pub fn new(budget: usize) -> Self {
        Self { budget, ..Default::default() }
    }
    /// Keep a model tree if it and one placement fit: fitted to a cooked
    /// shape when one matches, else built.
    pub fn model(&mut self, triangles: &[Triangle], plan: Option<&Plan>) -> Option<usize> {
        self.model_within(triangles, MODEL_TRIANGLES, plan)
    }
    fn model_within(&mut self, triangles: &[Triangle], limit: usize, plan: Option<&Plan>) -> Option<usize> {
        if triangles.is_empty() {
            return None;
        }
        if triangles.len() > limit || self.rows + triangles.len() + INSTANCE_ROWS > self.budget {
            self.refused += triangles.len();
            return None;
        }
        let start = crate::timestamp();
        let fitted = plan.and_then(|p| Model::with_plan(triangles, p));
        self.cooked += fitted.is_some() as usize;
        let model = fitted.unwrap_or_else(|| Model::build(triangles));
        self.millis += crate::timestamp() - start;
        if self.rows + model.rows.len() + INSTANCE_ROWS > self.budget {
            self.refused += triangles.len();
            return None;
        }
        self.rows += model.rows.len();
        self.models.push(model);
        Some(self.models.len() - 1)
    }
    pub fn place(&mut self, model: usize, world: Mat4, tint: Vec3, emission: f32, tag: u32) -> bool {
        if self.rows + INSTANCE_ROWS > self.budget || !world.is_finite() || world.determinant().abs() < 1e-12 {
            self.refused += self.models[model].triangles;
            return false;
        }
        self.rows += INSTANCE_ROWS;
        self.instances.push(Instance { model, world, tint, emission, tag });
        true
    }
}

/// Rows ready for the occluder buffer, with the instance tree first.
#[derive(Default)]
pub struct Mesh {
    pub rows: Vec<Row>,
    /// Rows of the instance tree, which a ray walks from the first row.
    pub tree: u32,
    pub instances: usize,
    pub models: usize,
    pub triangles: usize,
    pub refused: usize,
    pub millis: f64,
    pub cooked: usize,
    pub covered: BTreeSet<u32>,
    /// Each model's rows within `rows`, and each placement in the order of
    /// the instance tree's input: what hardware ray queries rebuild the
    /// same scene from (ray_query.rs).
    pub shapes: Vec<(usize, usize)>,
    pub placed: Vec<Placed>,
}
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct Placed {
    pub shape: usize,
    pub world: Mat4,
    pub tint: Vec3,
    pub emission: f32,
}
/// Lay out `parts` from absolute row `base`: the instance tree, then
/// every model tree with its escapes rebased.
pub fn assemble(parts: &[&Library], base: u32) -> Mesh {
    let count: usize = parts.iter().map(|p| p.instances.len()).sum();
    let tree = if count == 0 { 0 } else { 4 * count - 1 };
    let mut mesh = Mesh {
        tree: tree as u32,
        instances: count,
        refused: parts.iter().map(|p| p.refused).sum(),
        millis: parts.iter().map(|p| p.millis).sum(),
        cooked: parts.iter().map(|p| p.cooked).sum(),
        covered: parts.iter().flat_map(|p| p.covered.iter().copied()).collect(),
        ..Default::default()
    };
    if count == 0 {
        return mesh;
    }
    let mut at = base + tree as u32;
    let mut models = Vec::with_capacity(parts.len());
    let mut body = Vec::new();
    for part in parts {
        let mut first = Vec::with_capacity(part.models.len());
        for m in &part.models {
            let mut rows = m.rows.clone();
            trace::rebase(&mut rows, at);
            first.push((at, at + rows.len() as u32, m.bounds(), mesh.shapes.len()));
            mesh.shapes.push(((at - base) as usize, (at - base) as usize + rows.len()));
            at += rows.len() as u32;
            body.extend(rows);
            mesh.models += 1;
            mesh.triangles += m.triangles;
        }
        models.push(first);
    }
    let placements: Vec<Placement> = parts
        .iter()
        .zip(&models)
        .flat_map(|(part, first)| {
            part.instances.iter().map(move |i| {
                let (model, end, bounds, _) = first[i.model];
                Placement { world: i.world, bounds: bounds.transform(i.world), model, end, tint: i.tint, emission: i.emission, tag: i.tag }
            })
        })
        .collect();
    mesh.placed = parts
        .iter()
        .zip(&models)
        .flat_map(|(part, first)| part.instances.iter().map(move |i| Placed { shape: first[i.model].3, world: i.world, tint: i.tint, emission: i.emission }))
        .collect();
    let top = trace::instances(&placements, base);
    debug_assert_eq!(top.len(), tree);
    mesh.rows = top;
    mesh.rows.extend(body);
    mesh
}

/// Legacy scenery from the resident base page as one world-space model.
/// The entities it holds have their box proxies covered.
pub fn scenery(g: &Geometry, cooked: &Cooked, budget: usize) -> Library {
    let mut library = Library::new(budget);
    if budget == 0 {
        return library;
    }
    let found = trace::scenery(g, budget);
    library.refused = found.refused;
    if let Some(model) = library.model_within(&found.triangles, usize::MAX, cooked.scenery.as_ref()) {
        if library.place(model, Mat4::IDENTITY, Vec3::ONE, 0., 0) {
            library.covered.extend(found.tags);
        }
    }
    library
}

/// Report of the rows written to the occluder buffer.
/// `mesh` without its rows, which went to the GPU, and how many there were.
pub fn summary(mesh: &Mesh, rows: usize, capacity: usize, compact: bool, reason: Option<&str>) -> Value {
    let mut v = json!({
        "available": rows > 0 && mesh.tree > 0,
        "representation": "two-level triangle hierarchy in compute",
        "instances": mesh.instances, "models": mesh.models, "triangles": mesh.triangles,
        "rows": rows, "capacityRows": capacity, "bytes": rows * trace::ROW_BYTES,
        "buildMs": (mesh.millis * 100.).round() / 100.,
        "cookedTrees": mesh.cooked,
        "coveredScenery": mesh.covered.len(), "refusedTriangles": mesh.refused,
        "rowBudget": if compact { 0 } else { VISUAL_ROWS + SCENERY_ROWS },
        "source": "resident coarse geometry of static opaque model parts and scenery",
    });
    if let Some(r) = reason {
        v["unavailable"] = json!(r);
    } else if compact {
        v["unavailable"] = json!("The compact profile traces box proxies.");
    }
    v
}

/// A unit cube of the given colour for tests.
#[cfg(test)]
pub(crate) fn cube(albedo: Vec3) -> Vec<Triangle> {
    let mut out = vec![];
    for axis in 0..3 {
        for sign in [-1f32, 1.] {
            let mut n = Vec3::ZERO;
            n[axis] = sign;
            let u = Vec3::from_array(std::array::from_fn(|k| if k == (axis + 1) % 3 { 0.5 } else { 0. }));
            let v = n.cross(u);
            let c = n * 0.5;
            let q = [c - u - v, c + u - v, c + u + v, c - u + v];
            for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                out.push(Triangle { points: tri, albedo, emission: 0., two_sided: false }.facing(n));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::vec3;

    #[test]
    fn assembled_rows_trace_every_instance_at_its_offset() {
        let mut lib = Library::new(1000);
        let red = lib.model(&cube(vec3(0.8, 0.1, 0.1)), None).unwrap();
        assert!(lib.place(red, Mat4::from_translation(vec3(0., 0.5, -4.)), Vec3::ONE, 0., 2001));
        assert!(lib.place(red, Mat4::from_scale_rotation_translation(vec3(2., 1., 2.), art::Quat::from_rotation_y(0.4), vec3(6., 0.5, 0.)), vec3(0.5, 1., 1.), 2., 2002));
        let base = 8192;
        let mesh = assemble(&[&lib], base);
        assert_eq!((mesh.instances, mesh.models, mesh.triangles, mesh.tree), (2, 1, 12, 7));
        // The buffer holds box rows before these.
        let mut rows = vec![[0.; 12]; base as usize];
        rows.extend(mesh.rows.iter().copied());
        let first = base as usize;
        let end = first + mesh.tree as usize;
        let ahead = trace::trace(&rows, first, end, vec3(0., 0.5, 0.), -Vec3::Z, 1e-3, 50.).unwrap();
        assert!((ahead.t - 3.5).abs() < 1e-4 && ahead.front && ahead.tag == 2001);
        assert!((ahead.albedo - vec3(0.8, 0.1, 0.1)).abs().max_element() < 2e-3);
        let side = trace::trace(&rows, first, end, vec3(0., 0.5, 0.), Vec3::X, 1e-3, 50.).unwrap();
        assert!(side.tag == 2002 && side.emission == 2. && (side.albedo.x - 0.4).abs() < 2e-3);
        assert!(trace::trace(&rows, first, end, vec3(0., 0.5, 0.), Vec3::Y, 1e-3, 50.).is_none());
        assert_eq!(summary(&mesh, mesh.rows.len(), mesh.rows.len(), false, None)["bytes"], mesh.rows.len() * 48);
    }

    #[test]
    fn shapes_and_placements_rebuild_the_same_scene() {
        // What ray_query.rs reads: each model's rows hold its triangles in
        // whole leaves, and each placement names its model and transform.
        let mut a = Library::new(1000);
        let red = a.model(&cube(vec3(0.8, 0.1, 0.1)), None).unwrap();
        assert!(a.place(red, Mat4::from_translation(vec3(0., 0.5, -4.)), Vec3::ONE, 0., 1));
        let mut b = Library::new(1000);
        let blue = b.model(&cube(vec3(0.1, 0.1, 0.8)), None).unwrap();
        let world = Mat4::from_scale_rotation_translation(vec3(2., 1., 2.), art::Quat::from_rotation_y(0.4), vec3(6., 0.5, 0.));
        assert!(b.place(blue, world, vec3(0.5, 1., 1.), 2., 2));
        assert!(b.place(blue, Mat4::IDENTITY, Vec3::ONE, 0., 3));
        let mesh = assemble(&[&a, &b], 8192);
        assert_eq!(mesh.shapes.len(), 2);
        let mut triangles = 0;
        for &(start, end) in &mesh.shapes {
            let mut j = start;
            while j < end {
                let count = mesh.rows[j][7] as usize;
                triangles += count;
                j += 1 + count;
            }
            assert_eq!(j, end);
        }
        assert_eq!(triangles, mesh.triangles);
        let placed: Vec<_> = mesh.placed.iter().map(|p| (p.shape, p.emission)).collect();
        assert_eq!(placed, vec![(0, 0.), (1, 2.), (1, 0.)]);
        assert_eq!(mesh.placed[1].world, world);
        assert_eq!(mesh.placed[1].tint, vec3(0.5, 1., 1.));
    }

    #[test]
    fn budgets_refuse_models_whole() {
        let mut lib = Library::new(30);
        let a = lib.model(&cube(Vec3::ONE), None).unwrap();
        assert!(lib.place(a, Mat4::IDENTITY, Vec3::ONE, 0., 1));
        assert!(lib.model(&cube(Vec3::ONE), None).is_none());
        assert_eq!(lib.refused, 12);
        assert!(lib.rows <= 30);
        assert!(assemble(&[&Library::new(0)], 8192).rows.is_empty());
    }

    #[test]
    fn scenery_replaces_only_entities_that_are_wholly_solid() {
        use art::{*, scene::{CAST, MOVEMENT}};
        let mut g = Geometry::default();
        let mut push = |id: u32, class: u8, flags: u32, at: Vec3| {
            let mut m = Mesh::default();
            m.set(Mat4::from_translation(at));
            m.cuboid(Vec3::ZERO, Vec3::ONE, mat(0xc04040, class));
            g.add(&m, id, 0, flags, 0);
        };
        push(2000, STANDARD, CAST, Vec3::ZERO);
        push(2001, LEAF, CAST, vec3(4., 0., 0.));
        push(2002, STANDARD, MOVEMENT, vec3(8., 0., 0.));
        push(12, STANDARD, CAST, vec3(12., 0., 0.));
        let lib = scenery(&g, &Cooked::default(), SCENERY_ROWS);
        assert_eq!(lib.covered.iter().copied().collect::<Vec<_>>(), vec![2000]);
        assert_eq!((lib.models.len(), lib.instances.len(), lib.cooked), (1, 1, 0));
        // A cooked shape gives the same rows.
        let cooked = Cooked { scenery: Model::plan(&trace::scenery(&g, SCENERY_ROWS).triangles), ..Default::default() };
        let fitted = scenery(&g, &cooked, SCENERY_ROWS);
        assert_eq!((fitted.cooked, &fitted.models[0].rows), (1, &lib.models[0].rows));
        let mesh = assemble(&[&lib], 0);
        let hit = trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(0., 0., 5.), -Vec3::Z, 1e-3, 50.).unwrap();
        // A cuboid is closed, so a ray from outside meets its front.
        assert!(hit.front && hit.albedo.x > hit.albedo.y);
        assert!(trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(4., 0., 5.), -Vec3::Z, 1e-3, 50.).is_none());
        assert!(scenery(&g, &cooked, 0).models.is_empty());
    }
}
