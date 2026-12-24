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
    let mut skins: BTreeMap<(usize, usize), Vec<Vec3>> = BTreeMap::new();
    for piece in pieces {
        let Some(skin) = piece.skin else { continue };
        let first = piece.first as usize;
        let mut used = indices.get(first..first + piece.count as usize).unwrap_or(&[]).to_vec();
        used.sort_unstable();
        used.dedup();
        for v in used.iter().filter_map(|&i| vertices.get(i as usize)) {
            if let Some(k) = (0..v.weights.len()).find(|&k| v.weights[k] >= 128) {
                skins.entry((skin, usize::from(v.joints[k]))).or_default().push(Vec3::from_array(v.pos));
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

/// Along the direction in which the points reach furthest.
fn capsule(points: &[Vec3]) -> Option<ClothCollider> {
    if points.len() < FEW {
        return None;
    }
    let mid = points.iter().sum::<Vec3>() / points.len() as f32;
    let spread = points.iter().map(|p| *p - mid).fold(Mat3::ZERO, |m, d| m + Mat3::from_cols(d * d.x, d * d.y, d * d.z));
    let columns = [spread.x_axis, spread.y_axis, spread.z_axis];
    let mut axis = columns.into_iter().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?.try_normalize()?;
    for _ in 0..32 {
        axis = (spread * axis).try_normalize()?;
    }
    let sorted = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v
    };
    let along = sorted(points.iter().map(|p| (*p - mid).dot(axis)).collect());
    let off = sorted(points.iter().map(|p| (*p - mid).reject_from_normalized(axis).length()).collect());
    // The middle keeps a thumb or a heel from making the limb wide.
    let at = |v: &[f32], share: f32| v[((v.len() - 1) as f32 * share) as usize];
    let (from, to) = (at(&along, 0.02), at(&along, 0.98));
    let radius = at(&off, 0.5).min((to - from) * 0.5);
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

    #[test]
    fn a_limb_leaves_room_for_the_cloth_at_rest() {
        let limb = ClothCollider::Capsule { a: Vec3::ZERO, b: Vec3::Y, radius: 0.1 };
        let radius = |x: f32| beneath(limb, [vec3(x, 0.5, 0.), vec3(1., 0., 0.)].into_iter(), 0.01).map(|c| c.endpoints_radius().2);
        assert_eq!(radius(0.5), Some(0.1));
        assert!((radius(0.08).unwrap() - 0.07).abs() < 1e-6);
        assert_eq!(radius(0.02), None);
    }
}
