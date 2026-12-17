use super::*;
use crate::{
    VERTEX_BYTES, Vertex,
    scene::{Geometry, INSTANCE, PARENT},
};
use serde_json::json;

const SLOT: u8 = 5;
fn packet(slot: u32, flags: u32) -> Vec<u8> {
    // Only slot, flags, unique levels and payload framing are used here.
    let mut bytes = b"MAT1".to_vec();
    for x in [slot, 64, flags, 1, 1, 1] {
        bytes.extend(x.to_le_bytes())
    }
    bytes.extend([1, 2, 3]);
    bytes
}
fn asset(settings: serde_json::Value, bytes: &[u8]) -> world::Asset {
    let format = if settings.get("parts").is_some() {
        "prototype"
    } else {
        "surface"
    };
    serde_json::from_value(json!({"format":format,"source":"fixture","license":"test",
        "distribute":true,"digest":world::digest(bytes),"bytes":bytes.len(),
        "settings":settings}))
    .unwrap()
}
#[test]
fn only_verified_fixed_opaque_parts_are_eligible() {
    let data = packet(5, 0);
    let mesh = asset(
        json!({"parts":[{"slot":5},{"slot":6,"leaves":true},{"slot":20}]}),
        &[],
    );
    let sheet = asset(json!({"slot":5,"flags":0}), &data);
    let mut registry = BTreeMap::from([("wood".to_string(), sheet.clone())]);
    let lookup = |k, m: &world::Asset, r: &BTreeMap<_, _>, d: &[u8]| {
        Branches::verified(k, r, m, |_| Some(d.into()))
    };
    assert_eq!(lookup(8, &mesh, &registry, &data).bytes, LIMIT);
    assert_eq!(lookup(8, &mesh, &registry, &data).half().bytes, LIMIT / 2);
    assert_eq!(lookup(8, &mesh, &registry, &data).opaque, 1 << SLOT);
    for i in [0, 9] {
        assert_eq!(
            Branches::verified(i, &registry, &mesh, |_| panic!("disabled")).bytes,
            0
        );
    }
    // Even if the reader returned a syntactically plausible different file.
    let mut other = data.clone();
    *other.last_mut().unwrap() += 4;
    assert_eq!(lookup(8, &mesh, &registry, &other).bytes, 0);
    let mut denied = mesh.clone();
    denied.distribute = false;
    assert_eq!(
        Branches::verified(8, &registry, &denied, |_| panic!("denied mesh")).bytes,
        0
    );
    registry.insert("alias".into(), sheet.clone());
    assert_eq!(
        Branches::verified(8, &registry, &mesh, |_| panic!("ambiguous")).bytes,
        0
    );
    registry.remove("alias");
    registry.get_mut("wood").unwrap().distribute = false;
    assert_eq!(
        Branches::verified(8, &registry, &mesh, |_| panic!("denied surface")).bytes,
        0
    );
    for invalid in [
        packet(6, 0),
        packet(5, 1),
        packet(5, 3),
        data.repeat(2),
        vec![],
        vec![42],
    ] {
        registry.insert("wood".into(), asset(json!({"slot":5,"flags":0}), &invalid));
        assert_eq!(lookup(1, &mesh, &registry, &invalid).bytes, 0)
    }
    let moving = asset(json!({"slot":20,"flags":0}), &packet(20, 0));
    registry.clear();
    registry.insert("moving".into(), moving);
    assert_eq!(
        Branches::verified(8, &registry, &mesh, |_| panic!("wind layer")).bytes,
        0
    )
}

fn quad(mesh: &mut Mesh, x: f32, kind: u8) {
    let start = mesh.verts.len() as u32;
    for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
        mesh.verts.push(Vertex {
            pos: [x + u as f32, v as f32, 0.],
            normal: [0, 0, 127, 0],
            uv: [u * 65535, v * 65535],
            finish: [7, 5, kind, 0],
            ..Default::default()
        });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + start));
}
fn inputs() -> (Mesh, Mesh) {
    let mut low = Mesh::default();
    for i in 0..4 {
        quad(&mut low, i as f32 * 2., 32 + SLOT);
    }
    quad(&mut low, 9., 38);
    let mut high = Mesh::default();
    quad(&mut high, 11., 32 + SLOT);
    quad(&mut high, 13., 32 + SLOT);
    // These share positions with solid and cutout triangles in the parent.
    quad(&mut high, 0., 32 + SLOT);
    for v in &mut high.verts[8..] {
        v.pos[2] = -0.0;
        v.uv = [31, 1]
    }
    high.indices[12..15].reverse();
    quad(&mut high, 9., 32 + SLOT);
    quad(&mut high, 15., 38);
    quad(&mut high, 17., 32 + SLOT);
    high.verts[20].normal[3] = -34;
    (low, high)
}
fn survey(low: &Mesh, high: &Mesh, bytes: usize) -> Survey {
    Survey::new(
        Branches {
            bytes,
            opaque: 1 << SLOT,
        },
        low,
        0,
        high,
    )
    .unwrap()
}
#[test]
fn shared_vertices_are_charged_once_and_no_ray_is_rewarded_twice() {
    let (low, high) = inputs();
    let limit = 4 * VERTEX_BYTES + 24;
    let select = |bytes, waiting, room| {
        let mut s = survey(&low, &high, bytes);
        assert_eq!(s.coarse, 8);
        assert_eq!(
            s.eligible,
            [
                true, true, true, true, false, false, false, false, false, false, false, false
            ]
        );
        s.hit(0, 0);
        s.hit(0, 2);
        s.hit(1, 1);
        s.close(&[7, 3], &[u32::MAX; 2], &[false; 2]);
        s.choose(&high, &[], &[], &[], 0, waiting, room)
    };
    assert_eq!(select(limit, 10, 2), [0, 1]);
    assert_eq!(select(limit - 1, 10, 2), [0]);
    assert_eq!(select(limit, 9, 2), [0]);
    assert_eq!(select(limit, 10, 1), [0]);
    assert_eq!(select(LIMIT, 10, 2), [0, 1]);
    assert!(select(limit, 4, 2).is_empty())
}
#[test]
fn already_kept_leaves_clear_matching_branch_demand_and_overflow_discards_it() {
    let (low, high) = inputs();
    let mut s = survey(&low, &high, LIMIT);
    for i in 0..4 {
        s.hit(i, i)
    }
    s.close(&[4; 4], &[0, 1, 2, u32::MAX], &[false, false, true, false]);
    let patches = [
        Patch {
            triangles: vec![8],
            cells: vec![0],
            bytes: 108,
        },
        Patch {
            triangles: vec![9],
            cells: vec![1],
            bytes: 108,
        },
    ];
    assert_eq!(s.choose(&high, &patches, &[8], &[9], 2, 40, 9), [3]);
    let mut s = survey(&low, &high, LIMIT);
    s.hit(0, 1);
    s.close(&[5], &[u32::MAX], &[false]);
    for _ in 0..=MAX_VIEW {
        s.hit(0, 1)
    }
    assert!(s.exhausted);
    assert!(s.choose(&high, &[], &[], &[], 0, 40, 9).is_empty())
}
#[test]
fn existing_card_allocations_have_priority_even_when_solid_faces_would_fit() {
    let mut card = Mesh::default();
    quad(&mut card, 1., 38);
    let mut branch = Mesh::default();
    quad(&mut branch, 3., 32 + SLOT);
    let branch = super::super::extract(&branch, &[0]);
    for (spare, vertices, bytes) in [
        (152, 19, 152),
        (259, 19, 152),
        (260, 18, 152),
        (260, 19, 260),
    ] {
        let mut g = Geometry::default();
        g.add(&card, 8, 7, INSTANCE | PARENT, 120);
        g.clusters[0].fine[2] |= 6 << 8;
        g.mesh.join(&card);
        g.add(&card, 9, 7, INSTANCE, 0);
        let old = g.size();
        let mut budget = super::super::Budget::default();
        budget.additions.push((0, card.clone()));
        budget.canopies.push((0, branch.clone()));
        budget.finish(&mut g, &mut [], vertices, spare);
        assert_eq!(g.size() - old, bytes);
        let (page, data) = g.encode(0, "foundation", 0);
        let decoded = Geometry::decode(&page, &data).unwrap();
        assert_eq!(
            decoded.clusters[1].coarse[0],
            decoded.clusters[0].fallback_indices()
        );
        assert_eq!(decoded.mesh.verts[8].finish[2], 38);
        if bytes == 260 {
            assert_eq!(decoded.mesh.verts[12].finish[2], 32 + SLOT)
        }
    }
}
#[test]
fn zero_budget_does_not_change_serialized_defaults() {
    let original = serde_json::to_value(crate::refinement::Settings::default()).unwrap();
    assert!(original.get("canopySupportKiB").is_none());
    let request = json!({"clustered":{"canopySupportKiB":0}});
    let settings = crate::refinement::Settings::resolve(&request)
        .unwrap()
        .unwrap();
    assert_eq!(serde_json::to_value(settings).unwrap(), original)
}
