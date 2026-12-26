//! The bodies of a piece of glass. The four panes of a lantern or all windows of
//! a house are often one piece, and glass has to draw from back to front. So
//! what hangs together draws by itself.
use super::{ModelVertex, glass::Depth, pane::Panes};
use crate::{Vec3, trace::Bounds};
use std::collections::{BTreeMap, HashMap};

/// Each body is a draw of its own, so a piece with more of them stays whole.
const MOST: usize = 32;
/// Triangles a mesh may have before it is left whole unseen.
const TRIANGLES: usize = 20_000;

/// One body of a piece, and its triangles in the list that [`split`] returns,
/// or in that of the mesh if it returns none.
#[derive(Clone, Debug)]
pub struct Body {
    pub middle: Vec3,
    pub first: u32,
    pub count: u32,
    pub depth: Option<Depth>,
    pub panes: Option<Panes>,
}

/// The bodies of a mesh, and its triangles in their order. That list is empty
/// if each body already lies in one run of the mesh. Points at the same place
/// join triangles, and what lies within the bounds of a body belongs to it, as
/// the inside of a bottle does. `None` for more bodies than can draw by
/// themselves.
pub fn split(vertices: &[ModelVertex], indices: &[u32]) -> Option<(Vec<Body>, Vec<u32>)> {
    fn root(up: &mut [u32], mut i: u32) -> u32 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    if indices.is_empty() || indices.len() / 3 > TRIANGLES {
        return None;
    }
    let corners = indices.iter().map(|&i| Some(Vec3::from_array(vertices.get(i as usize)?.pos))).collect::<Option<Vec<_>>>()?;
    let all = Bounds::of(&corners);
    let cell = ((all.hi - all.lo).max_element() * 1e-6).max(1e-9);
    let mut up: Vec<u32> = (0..indices.len() as u32 / 3).collect();
    let mut seen = HashMap::with_capacity(vertices.len().min(indices.len()));
    for (i, &p) in corners.iter().enumerate() {
        let triangle = i as u32 / 3;
        let first = *seen.entry(((p - all.lo) / cell).round().as_ivec3()).or_insert(triangle);
        let (a, b) = (root(&mut up, first), root(&mut up, triangle));
        up[a.max(b) as usize] = a.min(b);
    }
    // By their first triangle.
    let mut found: BTreeMap<u32, (Bounds, Vec<u32>)> = BTreeMap::new();
    for (i, triangle) in corners.chunks_exact(3).enumerate() {
        let (bounds, list) = found.entry(root(&mut up, i as u32)).or_insert((Bounds::EMPTY, vec![]));
        *bounds = bounds.union(Bounds::of(triangle));
        list.push(i as u32);
        if found.len() > MOST * 2 {
            return None;
        }
    }
    let mut found: Vec<_> = found.into_values().collect();
    // The widest first, so whatever holds others comes before them.
    let size = |b: &Bounds| (b.hi - b.lo).length_squared();
    found.sort_by(|a, b| size(&b.0).total_cmp(&size(&a.0)));
    let mut whole: Vec<(Bounds, Vec<u32>)> = vec![];
    for (bounds, list) in found {
        let holds = |b: &Bounds| b.lo.cmple(bounds.lo).all() && b.hi.cmpge(bounds.hi).all();
        match whole.iter_mut().find(|(b, _)| holds(b)) {
            Some((_, of)) => of.extend(list),
            None => whole.push((bounds, list)),
        }
    }
    if whole.len() > MOST {
        return None;
    }
    // Triangles are listed once each, so a run is as long as it reaches.
    let run = |list: &[u32]| Some((*list.iter().min()?, *list.iter().max()? + 1));
    let placed = whole.iter().all(|(_, list)| run(list).is_some_and(|(from, to)| (to - from) as usize == list.len()));
    let mut order = Vec::with_capacity(if placed { 0 } else { indices.len() });
    let bodies = whole.into_iter().map(|(bounds, mut list)| {
        if placed {
            list.sort_unstable();
        }
        let own: Vec<u32> = list.iter().flat_map(|&t| &indices[t as usize * 3..][..3]).copied().collect();
        let body = Body {
            middle: (bounds.lo + bounds.hi) * 0.5,
            first: if placed { list[0] * 3 } else { order.len() as u32 },
            count: own.len() as u32,
            depth: Depth::measure(vertices, &own),
            panes: Panes::find(vertices, &own),
        };
        if !placed {
            order.extend(own);
        }
        body
    });
    Some((bodies.collect(), order))
}
/// Put the triangles of each body into one run, where a piece of glass has
/// several. A page that comes and goes has no room for another list of them.
pub fn arrange(vertices: &[ModelVertex], indices: &mut [u32]) {
    if let Some((_, order)) = split(vertices, indices)
        && !order.is_empty()
    {
        indices.copy_from_slice(&order);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mat4, vec2, vec3};

    fn mesh(boxes: &[(Vec3, Vec3)]) -> (Vec<ModelVertex>, Vec<u32>) {
        let (mut vertices, mut indices) = (vec![], vec![]);
        for &(middle, half) in boxes {
            for axis in 0..3 {
                for side in [-1f32, 1.] {
                    let (mut normal, mut across, mut up) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
                    normal[axis] = side;
                    across[(axis + 1) % 3] = side;
                    up[(axis + 2) % 3] = 1.;
                    let v = vertices.len() as u32;
                    for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                        vertices.push(ModelVertex::new(middle + (normal + across * a + up * b) * half, normal, vec2(0., 0.)));
                    }
                    indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
                }
            }
        }
        (vertices, indices)
    }
    #[test]
    fn the_panes_of_a_lantern_are_four_bodies_and_a_bottle_is_one() {
        let (wide, deep) = (vec3(0.08, 0.12, 0.0015), vec3(0.0015, 0.12, 0.08));
        let panes = [(Vec3::Z * 0.09, wide), (Vec3::Z * -0.09, wide), (Vec3::X * 0.09, deep), (Vec3::X * -0.09, deep)];
        let (vertices, mut indices) = mesh(&panes);
        // The triangles of all panes in turn.
        let triangles: Vec<_> = indices.chunks_exact(3).map(<[u32]>::to_vec).collect();
        indices = (0..12).flat_map(|k| (0..4).map(move |pane| pane * 12 + k)).flat_map(|t| triangles[t].clone()).collect();
        let (bodies, order) = split(&vertices, &indices).unwrap();
        assert_eq!(bodies.iter().map(|b| (b.first, b.count)).collect::<Vec<_>>(), [(0, 36), (36, 36), (72, 36), (108, 36)]);
        for body in &bodies {
            let own = &order[body.first as usize..][..body.count as usize];
            assert!(own.iter().all(|&i| i / 24 == own[0] / 24), "{own:?}");
            let pane = body.panes.as_ref().unwrap().at(&Mat4::IDENTITY).unwrap();
            assert!((pane.depth - 0.003).abs() < 1e-5 && panes.iter().any(|p| p.0.distance(body.middle) < 1e-5));
        }
        let (mut a, mut b) = (order.clone(), indices.clone());
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
        // In that order nothing has to move, whichever body comes first.
        arrange(&vertices, &mut indices);
        assert_eq!(indices, order);
        indices.rotate_left(72);
        let (placed, none) = split(&vertices, &indices).unwrap();
        assert!(none.is_empty() && placed.len() == 4);
        for body in &placed {
            let own = &indices[body.first as usize..][..body.count as usize];
            assert!(own.len() == 36 && own.iter().all(|&i| i / 24 == own[0] / 24), "{own:?}");
            let corner = Vec3::from_array(vertices[own[0] as usize].pos);
            assert!(corner.distance(body.middle) < 0.15);
        }

        let (vertices, indices) = mesh(&[(Vec3::ZERO, Vec3::splat(0.096)), (Vec3::ZERO, Vec3::splat(0.1))]);
        let (bodies, order) = split(&vertices, &indices).unwrap();
        assert!(bodies.len() == 1 && order.is_empty() && (bodies[0].first, bodies[0].count) == (0, 72));

        let row: Vec<_> = (0..40).map(|k| (Vec3::X * k as f32, wide)).collect();
        let (vertices, indices) = mesh(&row);
        assert!(split(&vertices, &indices).is_none() && split(&vertices, &indices[..32 * 36]).unwrap().0.len() == 32);
    }
}
