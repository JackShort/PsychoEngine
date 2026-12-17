use super::*;
use crate::{
    refinement::foliage::Budget,
    scene::{INSTANCE, PARENT},
};

fn quad(x: f32, kind: u8) -> Mesh {
    let mut m = Mesh::default();
    for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
        m.verts.push(Vertex {
            pos: [x + u as f32, v as f32, 1.],
            normal: [11, -17, 124, 0],
            uv: [u * 65535, v * 65535],
            finish: [17, 5, kind, 1],
            ..Default::default()
        });
    }
    m.indices.extend([0, 1, 2, 0, 2, 3]);
    m
}

fn vertices(m: &Mesh) -> Vec<[u8; VERTEX_BYTES]> {
    m.indices
        .iter()
        .map(|&i| bytemuck::cast(m.verts[i as usize]))
        .collect()
}

#[test]
fn match_all_attributes_and_only_the_current_coarse_range() {
    let a = quad(0., 37);
    let mut low = a.clone();
    low.join(&quad(3., 37));
    assert!(Savings::find(&low, 6, a.clone()).is_none());
    let mut other = a.clone();
    other.verts[0].uv[0] += 1;
    other.verts[1].finish[2] += 1;
    other.verts[2].normal[3] = -1;
    other.verts[3].tag = 1;
    assert!(Savings::find(&low, 0, other.clone()).is_none());
    other.verts[0] = a.verts[0];
    other.verts[0].pos[0] = -0.;
    assert!(Savings::find(&low, 0, other.clone()).is_none());
    other.verts[0].pos[0] = 0.;
    let credit = Savings::find(&low, 0, other).unwrap();
    assert_eq!(credit.bytes, VERTEX_BYTES);
    assert!(credit.add(&a).is_none());
    // Four shared vertices alone cannot pay for the six extra indices.
    let credit = Savings::find(&low, 0, a.clone()).unwrap();
    assert_eq!(credit.bytes, 4 * VERTEX_BYTES);
    assert!(credit.add(&a).is_none());
}

fn source() -> (Mesh, Mesh, Mesh) {
    let mut coarse = quad(0., 37);
    coarse.join(&quad(2., 37));
    let mut branch = coarse.clone();
    branch.indices = vec![0, 1, 3, 1, 2, 3, 4, 5, 7, 5, 6, 7];
    (coarse, branch, quad(7., 38))
}

#[test]
fn relocate_shared_indices_after_earlier_insertions_and_keep_whole_grants() {
    let (low, wood, extra) = source();
    let prefix = quad(-3., 39);
    let retained = quad(-8., 39);
    let near = quad(12., 39);
    let other = quad(18., 39);
    for (spare, fits) in [(607, false), (608, true)] {
        let mut g = Geometry::default();
        g.add(&prefix, 10, 7, INSTANCE | PARENT, 140);
        g.clusters[0].fine[2] |= 6 << 8;
        g.mesh.join(&retained);
        let first = g.mesh.indices.len();
        g.add(&low, 11, 7, INSTANCE | PARENT, 160);
        let shared = Savings::find(&g.mesh, first, wood.clone())
            .unwrap()
            .add(&extra)
            .unwrap();
        assert_eq!(cost(&shared.packet), cost(&wood) - 8);
        g.clusters[1].fine[2] |= 6 << 8;
        g.mesh.join(&retained);
        g.add(&other, 12, 7, INSTANCE, 0);
        let before = g.size();
        let budget = Budget {
            additions: vec![(0, near.clone()), (1, near.clone())],
            canopies: vec![(1, wood.clone())],
            shared: Some((1, shared)),
            ..Budget::default()
        };
        budget.finish(&mut g, &mut [], 500, spare);
        assert_eq!(g.size() - before, if fits { 600 } else { 304 });
        let mut expected = prefix.clone();
        for m in [&retained, &near, &low, &retained, &near] {
            expected.join(m);
        }
        if fits {
            expected.join(&wood);
            expected.join(&extra);
        }
        assert_eq!(g.clusters[2].coarse[0] as usize, expected.indices.len());
        expected.join(&other);
        assert_eq!(vertices(&g.mesh), vertices(&expected));
        let (page, data) = g.encode(0, "foundation", 0);
        Geometry::decode(&page, &data).unwrap();
    }
}

#[test]
fn index_or_vertex_pressure_leaves_the_original_packet_available() {
    let (low, wood, extra) = source();
    for (max_v, max_i) in [(19, 36), (20, 35)] {
        let mut g = Geometry::default();
        g.add(&low, 11, 7, INSTANCE | PARENT, 160);
        let shared = Savings::find(&g.mesh, 0, wood.clone())
            .unwrap()
            .add(&extra)
            .unwrap();
        g.clusters[0].fine[2] |= 6 << 8;
        g.mesh.join(&quad(-2., 39));
        let before = g.encode(0, "foundation", 0).1;
        assert!(!shared.commit(&mut g, &mut [], 0, 12, &wood, max_v, max_i));
        assert_eq!(g.encode(0, "foundation", 0).1, before);
    }
}
