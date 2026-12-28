//! Capsules around the limbs of whoever wears a cloth, fitted to the skin of the model.
use super::ClothCollider;
use art::visual::{ModelVertex, Piece};
use art::*;
use std::collections::BTreeMap;

/// Limbs that push one cloth. Fingers and toes come last.
pub(super) const MAX_LIMBS: usize = 24;
/// Vertices that a bone moves most, below which it is no limb.
const FEW: usize = 12;

/// A capsule at bind, in the coordinates of the model.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    pub skin: usize,
    pub joint: usize,
    pub capsule: ClothCollider,
}

impl Shape {
    /// Nowhere for a bone of no size, which hides what it moves.
    pub fn at(&self, bone: Mat4) -> ClothCollider {
        if bone.determinant() == 0. { super::NOWHERE } else { self.capsule.transform(bone) }
    }
}

/// A limb of a placed model.
#[derive(Clone, Copy)]
pub(super) struct Limb {
    pub root: usize,
    pub part: usize,
    pub shape: Shape,
}

/// Who moves the entity `id`: itself or the nearest above it with a driver or a body, else the
/// nearest above it that shows a model.
pub(super) fn wearer<'a>(project: &'a world::Project, id: &str) -> Option<&'a str> {
    let mut above = std::iter::successors(project.by_id(id), |e| project.by_id(e.parent.as_deref()?)).take(64);
    let moves = |e: &&world::Entity| e.components.driver.is_some() || e.components.body.is_some();
    let shown = |e: &&world::Entity| e.components.visual.is_some();
    let found = above.clone().find(moves).or_else(|| above.by_ref().skip(1).find(shown));
    found.map(|e| &*e.id)
}

/// The limbs of a model, from the vertices that each bone of `pieces` moves most.
pub(super) fn fit<'a>(vertices: &[ModelVertex], indices: &[u32], pieces: impl Iterator<Item = &'a Piece>) -> Vec<Shape> {
    let mut skins: BTreeMap<(usize, usize), Vec<(Vec3, f32)>> = BTreeMap::new();
    for piece in pieces {
        let Some(skin) = piece.skin else { continue };
        let first = piece.first as usize;
        // A simplified mesh has more vertices on one side of a limb than on the other. So each
        // counts as much as the skin around it.
        let mut used: BTreeMap<u32, f32> = BTreeMap::new();
        for t in indices.get(first..first + piece.count as usize).unwrap_or(&[]).as_chunks::<3>().0 {
            let [Some(a), Some(b), Some(c)] = t.map(|i| vertices.get(i as usize).map(|v| Vec3::from_array(v.pos))) else { continue };
            let area = (b - a).cross(c - a).length();
            t.iter().for_each(|&i| *used.entry(i).or_default() += area);
        }
        for (v, area) in used.iter().map(|(&i, &area)| (&vertices[i as usize], area)) {
            if let Some(k) = (0..v.weights.len()).find(|&k| v.weights[k] >= 128) {
                skins.entry((skin, usize::from(v.joints[k]))).or_default().push((Vec3::from_array(v.pos), area));
            }
        }
    }
    let fitted = skins.into_iter().filter_map(|((skin, joint), points)| Some(Shape { skin, joint, capsule: capsule(&points)? }));
    fitted.collect()
}

/// Of two that are equal the first stays.
pub(super) fn keep_largest(limbs: &mut Vec<Limb>) {
    let size = |l: &Limb| {
        let (a, b, radius) = l.shape.capsule.endpoints_radius();
        radius * radius * (a.distance(b) + 4. / 3. * radius)
    };
    limbs.sort_by(|a, b| size(b).total_cmp(&size(a)));
    limbs.truncate(MAX_LIMBS);
}

/// Along the direction in which the points reach furthest. Each comes with its share of the skin.
fn capsule(points: &[(Vec3, f32)]) -> Option<ClothCollider> {
    let all = points.iter().map(|(_, area)| area).sum::<f32>();
    if points.len() < FEW || all <= 0. {
        return None;
    }
    let mid = points.iter().map(|&(p, area)| p * area).sum::<Vec3>() / all;
    let spread = points.iter().fold(Mat3::ZERO, |m, &(p, area)| {
        let d = p - mid;
        m + Mat3::from_cols(d * d.x, d * d.y, d * d.z) * (area / all)
    });
    let columns = [spread.x_axis, spread.y_axis, spread.z_axis];
    let mut axis = columns.into_iter().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?.try_normalize()?;
    for _ in 0..32 {
        axis = (spread * axis).try_normalize()?;
    }
    // The value that `share` of the skin stays below.
    let at = |of: &dyn Fn(Vec3) -> f32, share: f32| {
        let mut v: Vec<_> = points.iter().map(|&(p, area)| (of(p - mid), area)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut below = 0.;
        let found = v.iter().find(|(_, area)| {
            below += area;
            below >= all * share
        });
        found.or(v.last()).map_or(0., |v| v.0)
    };
    let along = |d: Vec3| d.dot(axis);
    // The middle keeps a thumb or a heel from making the limb wide.
    let (from, to) = (at(&along, 0.02), at(&along, 0.98));
    let radius = at(&|d| d.reject_from_normalized(axis).length(), 0.5).min((to - from) * 0.5);
    (radius > 1e-3).then(|| ClothCollider::Capsule { a: mid + axis * (from + radius), b: mid + axis * (to - radius), radius })
}

/// The limb, thin enough that the cloth at rest is outside it. None if the cloth runs through its
/// middle. `free` are the points at rest that nothing holds.
pub(super) fn beneath(capsule: ClothCollider, free: impl Iterator<Item = Vec3>, thickness: f32) -> Option<ClothCollider> {
    let (a, b, full) = capsule.endpoints_radius();
    let gap = free.map(|p| p.distance(capsule.closest_spine_point(p).0)).fold(f32::MAX, f32::min) - thickness;
    (gap > full * 0.25).then(|| ClothCollider::Capsule { a, b, radius: full.min(gap) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tube of `rings` rings around the way from `a` to `b`, moved by `joint`.
    fn tube(stream: &mut art::visual::Stream, joint: u16, a: Vec3, b: Vec3, radius: f32) {
        let (side, up) = (b - a).normalize().any_orthonormal_pair();
        for i in 0..11 * 12 {
            let turn = (i % 12) as f32 / 12. * std::f32::consts::TAU;
            let out = (side * turn.cos() + up * turn.sin()) * radius;
            let mut v = ModelVertex::new(a.lerp(b, (i / 12) as f32 / 10.) + out, out, Vec2::ZERO);
            v.joints[0] = joint;
            stream.indices.push(stream.vertices.len() as u32);
            stream.vertices.push(v);
        }
    }

    #[test]
    fn a_limb_gets_a_capsule_along_its_bone() {
        let mut stream = art::visual::Stream::default();
        let (a, b) = (vec3(0.1, 1., 0.), vec3(0.3, 0.5, 0.2));
        tube(&mut stream, 3, a, b, 0.07);
        tube(&mut stream, 1, vec3(0., 1., 0.), vec3(0., 1.6, 0.), 0.18);
        stream.vertices.extend([ModelVertex { joints: [2, 0, 0, 0], ..Default::default() }; 5]);
        let piece = Piece { count: stream.indices.len() as u32, skin: Some(0), ..Default::default() };
        let shapes = fit(&stream.vertices, &stream.indices, [&piece].into_iter());
        assert_eq!(shapes.iter().map(|s| s.joint).collect::<Vec<_>>(), [1, 3]);
        let (from, to, radius) = shapes[1].capsule.endpoints_radius();
        assert!((radius - 0.07).abs() < 2e-3, "{radius}");
        let (from, to) = if from.y > to.y { (from, to) } else { (to, from) };
        let along = (b - a).normalize() * radius;
        assert!(from.distance(a + along) < 0.01 && to.distance(b - along) < 0.01, "{from} {to}");
        let mut limbs: Vec<_> = shapes.iter().rev().map(|&shape| Limb { root: 0, part: 0, shape }).collect();
        keep_largest(&mut limbs);
        assert_eq!(limbs.iter().map(|l| l.shape.joint).collect::<Vec<_>>(), [1, 3]);
    }

    /// As simplifying leaves it: a quarter of the way round has most of the vertices.
    #[test]
    fn an_uneven_mesh_does_not_push_a_limb_aside() {
        let mut stream = art::visual::Stream::default();
        const TURNS: [f32; 9] = [0., 0.03, 0.06, 0.09, 0.12, 0.15, 0.2, 0.45, 0.7];
        const ROWS: [f32; 5] = [0., 0.02, 0.05, 0.3, 0.8];
        for y in ROWS {
            for turn in TURNS {
                let out = Quat::from_rotation_y(turn * std::f32::consts::TAU) * Vec3::X * 0.075;
                stream.vertices.push(ModelVertex::new(vec3(0.1, y, 0.) + out, out, Vec2::ZERO));
            }
        }
        let n = TURNS.len() as u32;
        for i in 0..n * (ROWS.len() as u32 - 1) {
            let (p, q) = (i, i / n * n + (i + 1) % n);
            stream.indices.extend([p, p + n, q, q, p + n, q + n]);
        }
        let piece = Piece { count: stream.indices.len() as u32, skin: Some(0), ..Default::default() };
        let (a, b, radius) = fit(&stream.vertices, &stream.indices, [&piece].into_iter())[0].capsule.endpoints_radius();
        assert!([a, b].iter().all(|p| vec2(p.x, p.z).distance(vec2(0.1, 0.)) < 0.01), "{a} {b} {radius}");
    }

    #[test]
    fn a_bone_of_no_size_has_no_limb() {
        let capsule = ClothCollider::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.1 };
        let limb = Shape { skin: 0, joint: 0, capsule };
        for none in [Mat4::ZERO, Mat4::from_scale(Vec3::ZERO)] {
            assert_eq!(limb.at(none), super::super::NOWHERE);
        }
        assert_eq!(limb.at(Mat4::from_translation(Vec3::X)).endpoints_radius(), (Vec3::X, vec3(1., 1., 0.), 0.1));
    }

    #[test]
    fn a_limb_leaves_room_for_the_cloth_at_rest() {
        let limb = ClothCollider::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.1 };
        let radius = |x: f32| beneath(limb, [vec3(x, 0.5, 0.), vec3(1., 0., 0.)].into_iter(), 0.01).map(|c| c.endpoints_radius().2);
        assert_eq!(radius(0.5), Some(0.1));
        assert!((radius(0.08).unwrap() - 0.07).abs() < 1e-6);
        assert_eq!(radius(0.02), None);
    }

    /// Only the coarsest levels of a large model are in memory when a level opens.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_model_whose_roots_stream_has_the_same_limbs() {
        let mut model = art::visual::Imported::default();
        let ends = [(vec3(0., 0.9, 0.), vec3(0., 0.5, 0.)), (vec3(0., 0.45, 0.), vec3(0.1, 0.05, 0.05))];
        const TURNS: u32 = 192;
        for (joint, (a, b)) in (0..).zip(ends) {
            let (side, up) = (b - a).normalize().any_orthonormal_pair();
            let first = model.stream.vertices.len() as u32;
            for i in 0..=TURNS * TURNS {
                let turn = (i % TURNS) as f32 / TURNS as f32 * std::f32::consts::TAU;
                let bump = 0.07 + 0.002 * (turn * 9.).sin() * (i as f32 * 0.002).sin();
                let out = side * turn.cos() + up * turn.sin();
                let mut v = ModelVertex::new(a.lerp(b, (i / TURNS) as f32 / TURNS as f32) + out * bump, out, Vec2::ZERO);
                v.joints[0] = joint;
                model.stream.vertices.push(v);
            }
            for i in 0..TURNS * (TURNS - 1) {
                let (p, q) = (first + i, first + i / TURNS * TURNS + (i + 1) % TURNS);
                model.stream.indices.extend([p, p + TURNS, q, q, p + TURNS, q + TURNS]);
            }
        }
        model.model.source = "legs".into();
        model.model.pieces.push(Piece { skin: Some(0), ..Piece::measure(&model.stream, 0).unwrap() });
        model.model.rig.nodes = vec![Default::default(), Default::default()];
        model.model.rig.skins.push(art::visual::Skin { joints: vec![0, 1], inverse: vec![Mat4::IDENTITY.to_cols_array(); 2] });
        let whole = fit(&model.stream.vertices, &model.stream.indices, model.model.pieces.iter());

        let mut project = world::fixtures::example();
        let settings = serde_json::json!({"digest": "", "format": "model", "source": "fixture", "license": "original", "settings": {"clustered": true}});
        project.assets = [("legs".to_owned(), serde_json::from_value(settings).unwrap())].into();
        project.scene.entities = serde_json::from_value(serde_json::json!([{"id": "a", "name": "A", "components": {"Visual": {"kind": "model", "asset": "legs"}}}])).unwrap();
        let (mut catalog, mut base) = Default::default();
        let source = model.stream.indices.len();
        art::visual::compile(&project, &BTreeMap::new(), [("legs".to_owned(), model)].into(), &mut catalog, &mut base).unwrap();
        assert!(catalog.hierarchy[0].streams_roots() && base.indices.len() * 10 < source, "{} of {source}", base.indices.len());
        let coarse = fit(&base.vertices, &base.indices, catalog.models[0].pieces.iter());

        assert_eq!((whole.len(), coarse.len()), (2, 2));
        for (w, c) in whole.iter().zip(&coarse) {
            let ((a, b, r), (mut p, mut q, s)) = (w.capsule.endpoints_radius(), c.capsule.endpoints_radius());
            if a.distance(p) > a.distance(q) {
                (p, q) = (q, p);
            }
            assert_eq!(w.joint, c.joint);
            assert!(a.distance(p) < 0.02 && b.distance(q) < 0.02 && (r - s).abs() < 0.005, "{w:?} {c:?}");
        }
    }
}
