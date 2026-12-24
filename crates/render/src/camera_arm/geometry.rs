//! Build once on opt-in. Keep the verified foundation rather than chasing
//! streamer state. Meshes shared by placements are stored once in model space.
use super::{Cast, Contact};
use art::scene::{Geometry, INSTANCE, Manifest};
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use world::visual::{evaluator, placement};

/// Foundation size is bounded only by available memory and `Geometry::decode_for`
/// verification (no arbitrary 16 MiB cap).
pub(super) const MAX_BYTES: usize = usize::MAX;
const BLOCK: usize = 16;
const TLAS_LEAF: usize = 4;
// Per cast safety valve for degenerate coincident-triangle piles. Normal
// geometry prunes in O(log N) via the two-level CPU BVH.
const MAX_BLOCKS: usize = 4096;
const MAX_TESTS: usize = 8192;

#[derive(Clone, Copy)]
struct Bounds {
    center: Vec3,
    half: Vec3,
}
impl Bounds {
    fn from_min_max(low: Vec3, high: Vec3) -> Self {
        Self {
            center: (low + high) * 0.5,
            half: (high - low) * 0.5,
        }
    }

    fn face(tri: &[Vec3; 3]) -> Self {
        let low = tri[0].min(tri[1]).min(tri[2]);
        let high = tri[0].max(tri[1]).max(tri[2]);
        Self::from_min_max(low, high)
    }

    fn min(self) -> Vec3 {
        self.center - self.half
    }

    fn max(self) -> Vec3 {
        self.center + self.half
    }

    fn placed(self, model: Mat4) -> Self {
        let half = model.x_axis.truncate().abs() * self.half.x
            + model.y_axis.truncate().abs() * self.half.y
            + model.z_axis.truncate().abs() * self.half.z;
        Self {
            center: model.transform_point3(self.center),
            half,
        }
    }

    fn entry(self, ray: &Cast) -> Option<f32> {
        let origin = self.center - ray.target;
        let half = self.half + Vec3::splat(ray.arm.radius + 0.004);
        let mut lo: f32 = 0.;
        let mut hi = ray.length;
        for i in 0..3 {
            if ray.axis[i].abs() < 1e-12 {
                if origin[i].abs() > half[i] {
                    return None;
                }
            } else {
                let a = (origin[i] - half[i]) / ray.axis[i];
                let b = (origin[i] + half[i]) / ray.axis[i];
                lo = lo.max(a.min(b));
                hi = hi.min(a.max(b));
                if lo > hi {
                    return None;
                }
            }
        }
        Some(lo)
    }
}

#[derive(Clone, Copy)]
struct BvhNode {
    bounds: Bounds,
    /// Leaf when `count > 0`: slice `first..first + count`.
    /// Interior when `count == 0`: left child is `idx + 1`, right child is `first`.
    first: u32,
    count: u32,
}

fn build_bvh<T>(
    items: &mut [T],
    leaf_size: usize,
    bounds_of: impl Fn(&T) -> Bounds,
) -> Vec<BvhNode> {
    if items.is_empty() {
        return Vec::new();
    }
    let leaf = leaf_size.max(1);
    let mut nodes = Vec::with_capacity((items.len() / leaf).saturating_mul(2).max(1));
    build_bvh_node(&mut nodes, items, 0, leaf, &bounds_of);
    nodes
}

fn build_bvh_node<T>(
    nodes: &mut Vec<BvhNode>,
    items: &mut [T],
    base: usize,
    leaf_size: usize,
    bounds_of: &impl Fn(&T) -> Bounds,
) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut c_lo = Vec3::splat(f32::INFINITY);
    let mut c_hi = Vec3::splat(f32::NEG_INFINITY);
    for item in items.iter() {
        let b = bounds_of(item);
        lo = lo.min(b.min());
        hi = hi.max(b.max());
        c_lo = c_lo.min(b.center);
        c_hi = c_hi.max(b.center);
    }
    let bounds = Bounds::from_min_max(lo, hi);
    let idx = nodes.len();
    nodes.push(BvhNode {
        bounds,
        first: base as u32,
        count: items.len() as u32,
    });
    if items.len() <= leaf_size {
        return;
    }
    let span = c_hi - c_lo;
    let axis = if span.x >= span.y && span.x >= span.z {
        0
    } else if span.y >= span.z {
        1
    } else {
        2
    };
    let mid = items.len() / 2;
    if span[axis] > 1e-6 {
        items.select_nth_unstable_by(mid, |a, b| {
            bounds_of(a).center[axis].total_cmp(&bounds_of(b).center[axis])
        });
    }
    let (left, right) = items.split_at_mut(mid);
    build_bvh_node(nodes, left, base, leaf_size, bounds_of);
    let right_idx = nodes.len() as u32;
    build_bvh_node(nodes, right, base + mid, leaf_size, bounds_of);
    nodes[idx] = BvhNode {
        bounds,
        first: right_idx,
        count: 0,
    };
}

struct Mesh {
    faces: Box<[[Vec3; 3]]>,
    nodes: Box<[BvhNode]>,
    bounds: Bounds,
}

struct Instance {
    id: String,
    world: Mat4,
    mesh: usize,
    bounds: Bounds,
    source: &'static str,
}

struct Tlas {
    nodes: Vec<BvhNode>,
    order: Vec<u32>,
}
impl Tlas {
    fn build(instances: &[Instance]) -> Self {
        let mut order: Vec<u32> = (0..instances.len() as u32).collect();
        let nodes = build_bvh(&mut order, TLAS_LEAF, |&i| instances[i as usize].bounds);
        Self { nodes, order }
    }
}

#[derive(Default)]
pub(super) struct Index {
    meshes: Vec<Mesh>,
    instances: Vec<Instance>,
    tlas: OnceLock<Tlas>,
    faces: usize,
    skipped_dynamic: usize,
    skipped_scatter: usize,
    /// How far the frame of a streamed level has moved since the triangles were placed.
    pub(super) shift: Vec3,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Coverage {
    instances: usize,
    stored_faces: usize,
    skipped_dynamic: usize,
    skipped_scatter: usize,
    blocks: usize,
    pub(super) tested_faces: usize,
    pub(super) bounds_fallback: bool,
}

impl Index {
    fn store(&mut self, mut faces: Vec<[Vec3; 3]>) -> Result<usize, String> {
        if faces.is_empty() {
            return Err("empty camera mesh".into());
        }
        let nodes = build_bvh(&mut faces, BLOCK, Bounds::face);
        let bounds = nodes[0].bounds;
        self.faces += faces.len();
        let handle = self.meshes.len();
        self.meshes.push(Mesh {
            bounds,
            nodes: nodes.into_boxed_slice(),
            faces: faces.into_boxed_slice(),
        });
        Ok(handle)
    }

    fn place(
        &mut self,
        id: &str,
        world: Mat4,
        mesh: usize,
        source: &'static str,
    ) -> Result<(), String> {
        let bounds = self.meshes[mesh].bounds.placed(world);
        if !bounds.center.is_finite() || !bounds.half.is_finite() {
            return Err("invalid camera mesh transform".into());
        }
        self.tlas.take();
        self.instances.push(Instance {
            id: id.into(),
            world,
            mesh,
            bounds,
            source,
        });
        Ok(())
    }

    pub(super) fn cast(&self, ray: &Cast, hit: &mut Option<Contact>) -> Coverage {
        self.trace(ray, hit, MAX_BLOCKS, MAX_TESTS)
    }

    pub(super) fn preview(&self, ray: &Cast, hit: &mut Option<Contact>) -> Coverage {
        self.trace(ray, hit, 1024, 384)
    }

    fn trace(
        &self,
        ray: &Cast,
        hit: &mut Option<Contact>,
        blocks: usize,
        tests: usize,
    ) -> Coverage {
        // The triangles stand in the frame that the level opened in.
        let ray = &Cast { eye: ray.eye - self.shift, target: ray.target - self.shift, ..*ray };
        let mut coverage = Coverage {
            instances: self.instances.len(),
            stored_faces: self.faces,
            skipped_dynamic: self.skipped_dynamic,
            skipped_scatter: self.skipped_scatter,
            ..Default::default()
        };
        let tlas = self.tlas.get_or_init(|| Tlas::build(&self.instances));
        let Some(root) = tlas.nodes.first() else {
            return coverage;
        };
        let Some(root_entry) = root.bounds.entry(ray) else {
            return coverage;
        };
        let mut t_stack = [(0u32, root_entry); 64];
        let mut t_top = 1usize;
        while t_top > 0 {
            t_top -= 1;
            let (node_idx, node_entry) = t_stack[t_top];
            if hit.as_ref().is_some_and(|h| node_entry >= h.distance) {
                continue;
            }
            let node = tlas.nodes[node_idx as usize];
            if node.count > 0 {
                let first = node.first as usize;
                let end = first + node.count as usize;
                for &inst_idx in &tlas.order[first..end] {
                    let instance = &self.instances[inst_idx as usize];
                    if ray.arm.ignore.as_deref() == Some(instance.id.as_str()) {
                        continue;
                    }
                    let Some(entry) = instance.bounds.entry(ray) else {
                        continue;
                    };
                    if hit.as_ref().is_some_and(|h| entry >= h.distance) {
                        continue;
                    }
                    if coverage.blocks >= blocks {
                        Contact::record(hit, entry, &instance.id, "instanceBounds");
                        coverage.bounds_fallback = true;
                        continue;
                    }
                    let model = &self.meshes[instance.mesh];
                    let Some(m_root) = model.nodes.first() else {
                        continue;
                    };
                    let Some(m_entry) = m_root.bounds.placed(instance.world).entry(ray) else {
                        continue;
                    };
                    if hit.as_ref().is_some_and(|h| m_entry >= h.distance) {
                        continue;
                    }
                    let mut m_stack = [(0u32, m_entry); 64];
                    let mut m_top = 1usize;
                    while m_top > 0 {
                        m_top -= 1;
                        let (m_idx, leaf_entry) = m_stack[m_top];
                        if hit.as_ref().is_some_and(|h| leaf_entry >= h.distance) {
                            continue;
                        }
                        let m_node = model.nodes[m_idx as usize];
                        if m_node.count > 0 {
                            if coverage.blocks >= blocks {
                                let min_rem = m_stack[..m_top]
                                    .iter()
                                    .map(|s| s.1)
                                    .fold(leaf_entry, f32::min);
                                Contact::record(hit, min_rem, &instance.id, "blockBounds");
                                coverage.bounds_fallback = true;
                                break;
                            }
                            coverage.blocks += 1;
                            let f0 = m_node.first as usize;
                            let f1 = f0 + m_node.count as usize;
                            let faces = &model.faces[f0..f1];
                            if coverage.tested_faces + faces.len() > tests {
                                let min_rem = m_stack[..m_top]
                                    .iter()
                                    .map(|s| s.1)
                                    .fold(leaf_entry, f32::min);
                                Contact::record(hit, min_rem, &instance.id, "blockBounds");
                                coverage.bounds_fallback = true;
                                break;
                            }
                            coverage.tested_faces += faces.len();
                            for face in faces {
                                let points =
                                    face.map(|p| instance.world.transform_point3(p).as_dvec3());
                                let sweep = art::camera::sweep_triangle(
                                    points,
                                    ray.target.as_dvec3(),
                                    ray.eye.as_dvec3(),
                                    f64::from(ray.arm.radius),
                                );
                                if sweep.contact <= 1. {
                                    Contact::record(
                                        hit,
                                        sweep.contact as f32 * ray.length,
                                        &instance.id,
                                        instance.source,
                                    );
                                }
                            }
                        } else {
                            let left = m_idx + 1;
                            let right = m_node.first;
                            let le = model.nodes[left as usize]
                                .bounds
                                .placed(instance.world)
                                .entry(ray)
                                .filter(|&e| !hit.as_ref().is_some_and(|h| e >= h.distance));
                            let re = model.nodes[right as usize]
                                .bounds
                                .placed(instance.world)
                                .entry(ray)
                                .filter(|&e| !hit.as_ref().is_some_and(|h| e >= h.distance));
                            match (le, re) {
                                (Some(l), Some(r)) => {
                                    if l <= r {
                                        if m_top + 2 <= m_stack.len() {
                                            m_stack[m_top] = (right, r);
                                            m_stack[m_top + 1] = (left, l);
                                            m_top += 2;
                                        }
                                    } else if m_top + 2 <= m_stack.len() {
                                        m_stack[m_top] = (left, l);
                                        m_stack[m_top + 1] = (right, r);
                                        m_top += 2;
                                    }
                                }
                                (Some(l), None) => {
                                    if m_top < m_stack.len() {
                                        m_stack[m_top] = (left, l);
                                        m_top += 1;
                                    }
                                }
                                (None, Some(r)) => {
                                    if m_top < m_stack.len() {
                                        m_stack[m_top] = (right, r);
                                        m_top += 1;
                                    }
                                }
                                (None, None) => {}
                            }
                        }
                    }
                }
            } else {
                let left = node_idx + 1;
                let right = node.first;
                let le = tlas.nodes[left as usize]
                    .bounds
                    .entry(ray)
                    .filter(|&e| !hit.as_ref().is_some_and(|h| e >= h.distance));
                let re = tlas.nodes[right as usize]
                    .bounds
                    .entry(ray)
                    .filter(|&e| !hit.as_ref().is_some_and(|h| e >= h.distance));
                match (le, re) {
                    (Some(l), Some(r)) => {
                        if l <= r {
                            if t_top + 2 <= t_stack.len() {
                                t_stack[t_top] = (right, r);
                                t_stack[t_top + 1] = (left, l);
                                t_top += 2;
                            }
                        } else if t_top + 2 <= t_stack.len() {
                            t_stack[t_top] = (left, l);
                            t_stack[t_top + 1] = (right, r);
                            t_top += 2;
                        }
                    }
                    (Some(l), None) => {
                        if t_top < t_stack.len() {
                            t_stack[t_top] = (left, l);
                            t_top += 1;
                        }
                    }
                    (None, Some(r)) => {
                        if t_top < t_stack.len() {
                            t_stack[t_top] = (right, r);
                            t_top += 1;
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        coverage
    }
}

fn append(
    faces: &mut Vec<[Vec3; 3]>,
    indices: &[u32],
    first: u32,
    count: u32,
    position: impl Fn(usize) -> Option<[f32; 3]>,
    model: Mat4,
) -> Result<(), String> {
    if count % 3 != 0 {
        return Err("invalid camera triangle range".into());
    }
    let end = first.checked_add(count).ok_or("camera index overflow")?;
    let range = indices
        .get(first as usize..end as usize)
        .ok_or("invalid camera index range")?;
    let point = |i: u32| -> Result<Vec3, String> {
        let raw = position(i as usize).ok_or("invalid camera vertex index")?;
        let p = model.transform_point3(Vec3::from_array(raw));
        p.is_finite()
            .then_some(p)
            .ok_or("invalid camera vertex".into())
    };
    faces.reserve(range.len() / 3);
    for ix in range.chunks_exact(3) {
        faces.push([point(ix[0])?, point(ix[1])?, point(ix[2])?]);
    }
    Ok(())
}

fn sensor(e: &world::Entity) -> bool {
    e.components.body.as_ref().is_some_and(|b| b.sensor)
        || e.components.collider.as_ref().is_some_and(|b| b.sensor)
}

impl Index {
    pub(super) fn build(
        p: &world::Project,
        scene: &Manifest,
        bytes: &[u8],
    ) -> Result<Self, String> {
        let page = scene
            .pages
            .first()
            .filter(|page| page.id == 0)
            .ok_or("missing camera foundation")?;
        let data = Geometry::decode_for(page, bytes, true)?;
        let mut index = Self::default();
        for cluster in &data.clusters {
            let [first, _, key, _] = cluster.coarse;
            let count = cluster.fallback_indices();
            if count == 0 {
                continue;
            }
            let owners = if cluster.fine[2] & INSTANCE != 0 {
                let group = scene
                    .prototypes
                    .iter()
                    .find(|g| g.id == key)
                    .ok_or("missing camera prototype")?;
                // Runtime landscape scatter can reuse an authored prototype.
                // Its terrain-band tags are not entity handles. Preserve all
                // authored placements on the same mesh.
                let scatter = group
                    .instances
                    .iter()
                    .filter(|instance| instance.tag < 2000)
                    .count();
                index.skipped_scatter += scatter;
                if scatter == group.instances.len() {
                    continue;
                }
                Some(&group.instances)
            } else {
                None
            };
            let mut faces = vec![];
            append(
                &mut faces,
                &data.mesh.indices,
                first,
                count,
                |i| data.mesh.verts.get(i).map(|v| v.pos),
                Mat4::IDENTITY,
            )?;
            let mesh = index.store(faces)?;
            let mut add = |tag: u32, world: Mat4| -> Result<(), String> {
                let e = tag
                    .checked_sub(2000)
                    .and_then(|i| p.scene.entities.get(i as usize))
                    .ok_or("unknown camera prop tag")?;
                if !sensor(e)
                    && e.components
                        .prop
                        .as_ref()
                        .is_some_and(|v| v.kind != "water")
                {
                    index.place(&e.id, world, mesh, "prop")?;
                }
                Ok(())
            };
            if let Some(owners) = owners {
                for placement in owners.iter().filter(|v| v.tag >= 2000) {
                    add(placement.tag, Mat4::from_cols_array(&placement.matrix))?;
                }
            } else {
                add(key, Mat4::IDENTITY)?;
            }
        }
        let mut visuals = Visuals {
            cursor: scene.visuals.slots.iter(),
            slots: BTreeMap::new(),
            scene,
            data: &data,
            index: &mut index,
        };
        for e in &p.scene.entities {
            let Some(visual) = e.components.visual.as_ref() else {
                continue;
            };
            let root = placement::Anchor::new(p, e)?;
            let visible = root.visible && !sensor(e);
            // Shared scenery of a streamed world has a controller as well, but only moves with the frame.
            let actor = |id: &str| p.by_id(id).is_some_and(|e| e.components.driver.is_some() || e.components.body.is_some());
            let driven = root.controller.as_deref().is_some_and(actor) && p.game.play.is_some();
            visuals.visit(&e.id, visual, root.fallback, visible, driven)?;
        }
        if visuals.cursor.next().is_some() {
            return Err("unused camera Visual slot".into());
        }
        let _ = index.tlas.get_or_init(|| Tlas::build(&index.instances));
        Ok(index)
    }
}

struct Visuals<'a> {
    cursor: std::slice::Iter<'a, u32>,
    slots: BTreeMap<usize, usize>,
    scene: &'a Manifest,
    data: &'a Geometry,
    index: &'a mut Index,
}

impl Visuals<'_> {
    fn visit(
        &mut self,
        id: &str,
        v: &world::Visual,
        parent: Mat4,
        visible: bool,
        driven: bool,
    ) -> Result<(), String> {
        // Preserve the player's depth-first slot walk even when hidden.
        let local = placement::local(parent, v);
        let visible = visible && v.visible && v.opacity > 0.;
        if v.kind != "group" {
            let slot = *self.cursor.next().ok_or("missing camera Visual slot")? as usize;
            let model = self
                .scene
                .visuals
                .models
                .get(slot)
                .ok_or("unknown camera Visual slot")?;
            if model.source != v.asset.as_deref().unwrap_or(&v.kind) {
                return Err("camera Visual identity mismatch".into());
            }
            if visible {
                if driven
                    || v.clip.is_some()
                    || model
                        .pieces
                        .iter()
                        .any(|piece| piece.skin.is_some() || piece.morph.is_some())
                {
                    self.index.skipped_dynamic += 1;
                } else {
                    let mesh = if let Some(&mesh) = self.slots.get(&slot) {
                        mesh
                    } else {
                        let mut rest = evaluator::Pose::default();
                        let data = &self.data.visuals;
                        model.rig.sample(&data.keys, None, 0., false, &mut rest);
                        let mut faces = vec![];
                        for piece in &model.pieces {
                            let matrix = piece.node.map_or(Mat4::IDENTITY, |i| rest.world[i]);
                            append(
                                &mut faces,
                                &data.indices,
                                piece.first,
                                piece.count,
                                |i| data.vertices.get(i).map(|vertex| vertex.pos),
                                matrix,
                            )?;
                        }
                        let mesh = self.index.store(faces)?;
                        self.slots.insert(slot, mesh);
                        mesh
                    };
                    let world = placement::fit(local, v.size, model.correction.as_ref());
                    self.index.place(id, world, mesh, "visual")?;
                }
            }
        }
        for child in &v.parts {
            self.visit(id, child, local, visible, driven)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, vec3};
    use serde_json::json;

    fn query() -> world::Lens {
        serde_json::from_value(
            json!({"eye":[0,2,10],"target":[0,2,0],"fov":48,"arm":{"radius":0.5}}),
        )
        .unwrap()
    }

    fn wall(count: usize) -> Index {
        let mut scene = Index::default();
        let mesh = scene
            .store(vec![
                [vec3(0., -3., 6.), vec3(5., 2., 6.), vec3(0., 7., 6.)];
                count
            ])
            .unwrap();
        scene.place("wall", Mat4::IDENTITY, mesh, "visual").unwrap();
        scene
    }

    #[derive(Default)]
    struct Track {
        previous: Option<super::super::Previous>,
        state: Option<super::super::forecast::Predictor>,
    }

    impl Track {
        fn tick(
            &mut self,
            scene: &Index,
            lens: &world::Lens,
            frame: i32,
            cut: bool,
        ) -> super::super::Resolution {
            use super::super::{forecast, resolve};
            let time = f64::from(frame) / 60.;
            let ray = Cast::new(lens).unwrap();
            let mut hit = None;
            scene.cast(&ray, &mut hit);
            let preview = forecast::preview(
                &mut self.state,
                &ray,
                time,
                cut,
                self.previous.as_ref(),
                Some(scene),
            );
            resolve(&mut self.previous, &ray, lens, hit, time, cut, 1.5, preview)
        }
    }

    fn tracking(x: f32) -> world::Lens {
        let mut lens = query();
        lens.eye[0] = x;
        lens.target[0] = x;
        lens.arm.as_mut().unwrap().look_ahead = Some(0.24);
        lens
    }

    #[test]
    fn preview_spreads_the_approach_and_keeps_current_contacts_authoritative() {
        let scene = wall(1);
        let (mut old, mut off, mut ahead) = (Track::default(), Track::default(), Track::default());
        let (mut prev, mut peak, mut probes) = (10_f32, 0_f32, 0);
        let mut pre_contact = false;
        for tick in 0..40 {
            let mut lens = tracking(-1.8 + tick as f32 * 0.06);
            let sample = ahead.tick(&scene, &lens, tick, false);
            lens.arm.as_mut().unwrap().look_ahead = None;
            let original = old.tick(&scene, &lens, tick, false);
            lens.arm.as_mut().unwrap().look_ahead = Some(0.);
            let disabled = off.tick(&scene, &lens, tick, false);
            let base = serde_json::to_value(&original).unwrap();
            assert_eq!(base, serde_json::to_value(disabled).unwrap());
            assert!(
                base.get("anticipation").is_none() && off.state.is_none() && old.state.is_none()
            );
            assert_eq!(base["hit"], serde_json::to_value(&sample.hit).unwrap());
            if let Some(contact) = &sample.hit {
                assert!(sample.length < contact.distance);
            } else if sample.length < original.length {
                pre_contact = true;
            }
            let detail = serde_json::to_value(&sample).unwrap();
            probes += i32::from(detail["anticipation"]["sampled"] == true);
            peak = peak.max(prev - sample.length);
            prev = sample.length;
        }
        assert!(pre_contact && peak < 0.7 && prev < 5.5);
        assert!((1..=14).contains(&probes));
    }

    #[test]
    fn prediction_cannot_cross_a_cut_reversal_or_stopped_request() {
        let scene = wall(1);
        for (x, tick, cut, orbit, reason) in [
            (-1., 6, false, false, "stationary"),
            (-1.06, 6, false, false, "heading"),
            (-0.94, 6, true, false, "reset"),
            (-0.94, 6, false, true, "reset"),
            (-0.94, 0, false, false, "reset"),
            (-0.94, 14, false, false, "reset"),
        ] {
            let mut track = Track::default();
            let mut prior = 10.;
            for frame in 0..=5 {
                prior = track
                    .tick(&scene, &tracking(-1.3 + frame as f32 * 0.06), frame, false)
                    .length;
            }
            assert!(prior < 10.);
            let mut lens = tracking(x);
            if orbit {
                lens.eye[2] += 0.2;
            }
            let sample = track.tick(&scene, &lens, tick, cut);
            let hint = sample.anticipation.unwrap();
            assert_eq!(hint.reason, reason);
            assert!(!hint.applied && hint.limit.is_none() && sample.length >= prior);
            if cut {
                assert_eq!(sample.length, sample.requested_length);
            }
        }
    }

    #[test]
    fn hints_never_override_subject_fit_or_approximate_geometry() {
        for (count, reason) in [(1, "framing"), (385, "budget")] {
            let scene = wall(count);
            let mut track = Track::default();
            let mut rejected = false;
            for frame in 0..12 {
                let x = -1.3 + frame as f32 * 0.06;
                let mut lens = tracking(x);
                lens.arm.as_mut().unwrap().subjects = vec![[x, 2., 0., 3.45]];
                let sample = track.tick(&scene, &lens, frame, false);
                assert!(sample.framing.fit && sample.length == 10.);
                let hint = sample.anticipation.unwrap();
                rejected |= hint.reason == reason;
                assert!(!hint.applied);
            }
            assert!(rejected);
        }
    }

    #[test]
    fn verified_foundation_walks_hidden_slots_and_skips_sensors() {
        use art::visual::{Model, ModelVertex, Piece};
        let mut project = world::fixtures::example();
        project.game.terrain = Some(world::Terrain::default());
        project.scene.entities=serde_json::from_value(json!([
            {"id":"box","name":"Box","components":{"Prop":{}}},
            {"id":"pivot","name":"Pivot","components":{"Transform":{"translation":[0,2,0]}}},
            {"id":"screen","name":"Screen","parent":"pivot","components":{"Visual":{"kind":"group","parts":[
                {"kind":"box","visible":false,"translation":[0,0,1]},
                {"kind":"box","translation":[0,0,4]}
            ]}}},
            {"id":"trigger","name":"Trigger","components":{"Body":{"sensor":true},"Visual":{"kind":"box","translation":[0,2,2]}}}
        ])).unwrap();
        let mut manifest = Manifest::default();
        let mut geometry = Geometry::default();
        let mut prop = art::Mesh::default();
        prop.cuboid(vec3(0., 2., 8.), Vec3::ONE, 0xffffff_u32);
        geometry.add(&prop, 6, 0, INSTANCE, 0);
        manifest.prototypes.push(art::scene::Prototype {
            id: 6,
            scatter: true,
            instances: vec![
                art::scene::Placement::place(Mat4::IDENTITY, Vec3::ONE, 2000, true),
                art::scene::Placement::place(Mat4::IDENTITY, Vec3::ONE, 1003, true),
            ],
            ..Default::default()
        });
        for p in [vec3(-2., -2., 0.), vec3(2., -2., 0.), vec3(0., 2., 0.)] {
            geometry
                .visuals
                .vertices
                .push(ModelVertex::new(p, Vec3::Z, glam::Vec2::ZERO));
        }
        geometry.visuals.indices = vec![0, 1, 2];
        let (page, bytes) = geometry.encode(0, "foundation", 0);
        manifest.pages.push(page);
        manifest.visuals.slots = vec![0, 0, 0];
        manifest.visuals.models.push(Model {
            source: "box".into(),
            pieces: vec![Piece {
                count: 3,
                ..Default::default()
            }],
            ..Default::default()
        });
        let index = Index::build(&project, &manifest, &bytes).unwrap();
        let mut hit = None;
        let coverage = index.cast(&Cast::new(&query()).unwrap(), &mut hit);
        assert_eq!(coverage.instances, 2);
        assert_eq!(coverage.skipped_scatter, 1);
        let contact = hit.unwrap();
        assert_eq!(contact.entity, "screen");
        assert!((contact.distance - 3.5).abs() < 0.00001);
        let mut forged = bytes;
        forged[0] ^= 1;
        assert!(Index::build(&project, &manifest, &forged).is_err());
        manifest.pages[0].bytes = forged.len() + 1;
        assert!(Index::build(&project, &manifest, &forged).is_err());
    }

    #[test]
    fn shared_nonuniform_instances_use_world_sphere_radius() {
        let mut scene = Index::default();
        let mesh = scene
            .store(vec![[
                vec3(-2., -2., 0.),
                vec3(2., -2., 0.),
                vec3(0., 2., 0.),
            ]])
            .unwrap();
        for (id, z) in [("far", 8.), ("near", 4.)] {
            let m = Mat4::from_scale_rotation_translation(
                vec3(1., 0.5, 2.),
                Quat::from_rotation_z(0.4),
                vec3(0., 2., z),
            );
            scene.place(id, m, mesh, "visual").unwrap();
        }
        let mut lens = query();
        let mut hit = None;
        let coverage = scene.cast(&Cast::new(&lens).unwrap(), &mut hit);
        assert_eq!((coverage.stored_faces, coverage.instances), (1, 2));
        let contact = hit.unwrap();
        assert_eq!(contact.entity, "near");
        assert!((contact.distance - 3.5).abs() < 0.00001);
        lens.arm.as_mut().unwrap().ignore = Some("near".into());
        let mut hit = None;
        scene.cast(&Cast::new(&lens).unwrap(), &mut hit);
        assert_eq!(hit.unwrap().entity, "far");
    }

    #[test]
    fn broad_and_narrow_phase_limits_are_reported_and_conservative() {
        for count in [MAX_TESTS + 1, MAX_BLOCKS * BLOCK + 1] {
            let mut index = Index::default();
            // Both ends of the trace lie outside this triangle.
            let face = [vec3(-0.2, 1.8, 5.), vec3(-0.2, 6., 5.), vec3(4., 6., 5.)];
            let mesh = index.store(vec![face; count]).unwrap();
            index.place("awning", Mat4::IDENTITY, mesh, "prop").unwrap();
            let mut hit = None;
            let coverage = index.cast(&Cast::new(&query()).unwrap(), &mut hit);
            assert!(coverage.bounds_fallback);
            assert!(coverage.blocks <= MAX_BLOCKS && coverage.tested_faces <= MAX_TESTS);
            assert!(hit.unwrap().distance <= 4.5);
        }
    }

    #[test]
    fn cpu_bvh_handles_large_worlds_beyond_old_caps_in_log_time() {
        let mut index = Index::default();
        // >131,072 faces spanning across the ray's root AABB so the ray enters the
        // mesh BLAS and must prune in O(log N) without hitting block/test caps.
        let mut big_faces: Vec<[Vec3; 3]> = (0..140_000usize)
            .map(|i| {
                let x = -100. + (i % 400) as f32 * 0.5;
                let z = 12. + (i / 400) as f32 * 0.5;
                [vec3(x, 0., z), vec3(x + 0.3, 0., z), vec3(x, 0.3, z)]
            })
            .collect();
        big_faces.push([vec3(-2., 0., 8.), vec3(2., 0., 8.), vec3(0., 4., 8.)]);
        let big_mesh = index.store(big_faces).unwrap();
        index.place("big", Mat4::IDENTITY, big_mesh, "prop").unwrap();

        // >4,096 instances spread across a grid (no 4096 crash, TLAS prunes in O(log N)).
        let wall_mesh = index
            .store(vec![[
                vec3(-2., -2., 0.),
                vec3(2., -2., 0.),
                vec3(0., 2., 0.),
            ]])
            .unwrap();
        for i in 0..8_192usize {
            let col = (i % 128) as f32 * 10. + 50.;
            let row = (i / 128) as f32 * 10. + 50.;
            index
                .place(
                    &format!("inst_{i}"),
                    Mat4::from_translation(vec3(col, 2., row)),
                    wall_mesh,
                    "visual",
                )
                .unwrap();
        }
        // Place one target wall directly in front of the camera arm at z = 5.
        index
            .place(
                "hero_wall",
                Mat4::from_translation(vec3(0., 2., 5.)),
                wall_mesh,
                "visual",
            )
            .unwrap();

        let mut hit = None;
        let coverage = index.cast(&Cast::new(&query()).unwrap(), &mut hit);
        assert!(!coverage.bounds_fallback);
        assert_eq!(coverage.instances, 8_194);
        assert_eq!(coverage.stored_faces, 140_002);
        assert!(coverage.blocks <= 16 && coverage.tested_faces <= 64, "BVH must prune large worlds: blocks={}, faces={}", coverage.blocks, coverage.tested_faces);
        let contact = hit.unwrap();
        assert_eq!(contact.entity, "hero_wall");
        assert!((contact.distance - 4.5).abs() < 1e-4);

        // Ignoring hero_wall sweeps cleanly into big_mesh's BLAS and finds the z = 8 face in O(log N).
        let mut lens = query();
        lens.arm.as_mut().unwrap().ignore = Some("hero_wall".into());
        let mut hit2 = None;
        let cov2 = index.cast(&Cast::new(&lens).unwrap(), &mut hit2);
        assert!(!cov2.bounds_fallback);
        assert!(cov2.blocks <= 16 && cov2.tested_faces <= 64, "BLAS must prune 140k faces: blocks={}, faces={}", cov2.blocks, cov2.tested_faces);
        let contact2 = hit2.unwrap();
        assert_eq!(contact2.entity, "big");
        assert!((contact2.distance - 7.5).abs() < 1e-4);
    }
}
