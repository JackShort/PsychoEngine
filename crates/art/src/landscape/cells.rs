//! The full and compact players draw the same ground triangles as physics.
//! Split at fixed lattice offsets so adjacent levels share culling boundaries.
use super::*;
use world::levels::window::Patch;

pub(super) fn ground(t: &world::Terrain, patch: &Patch, level: f32) -> Geometry {
    let mut geometry = Geometry::default();
    let water = world::water::Field::new(t, level, None);
    let half = patch.segments as i32 * 3 / 2;
    let edge = patch.segments.min(16);
    for row in (-half..half).step_by(edge as usize) {
        for col in (-half..half).step_by(edge as usize) {
            let mut mesh = Mesh::default();
            mesh.tag = 1000;
            for j in 0..=edge {
                for i in 0..=edge {
                    let x = col + i as i32;
                    let z = row + j as i32;
                    let px = x as f32 * patch.spacing;
                    let pz = z as f32 * patch.spacing;
                    let point = t.position(px, pz);
                    let (turf, beach, k) = patch.colors(x, z);
                    let sand = water.sand_fraction(px, pz, point.y, k);
                    let color = shade(tint(turf, beach, sand), 0.77 + 0.49 * k);
                    let uv = vec2(t.road(px, pz).min(4.), sand);
                    let a = mesh.vert(point, t.normal(px, pz), mat(color, GROUND), uv);
                    if i > 0 && j > 0 {
                        mesh.face(a - edge - 2, a - 1, a, a - edge - 1);
                    }
                }
            }
            geometry.add(&mesh, 1000, 0, FIXED | CAST, 0);
        }
    }
    geometry
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn joined_tiles_keep_world_space_surface_for_both_quality_paths() {
        let source:world::Project=serde_json::from_value(json!({
            "game":{"schema":1,"id":"cross","name":"Cross","scene":"world","seed":13,"tickLimit":900,
                "armies":[],"rules":"game","terrain":{"turf":"#527733"},"environment":{},
                "play":{"levels":{"version":1,"initial":"west","shared":["camera"],
                    "scenes":{"west":{},"east":{"terrain":{"turf":"#325B4F","brushes":[{"center":[-11,1],"radius":4,"add":2}]}}},
                    "cells":{"size":32,"origins":{"west":[1900000000,0,-1700000000],"east":[1900000001,0,-1700000000]},
                        "terrain":{"segments":32,"relief":1.25,"seed":719}}}}},
            "scene":{"schema":1,"scene":"world","entities":[{"id":"camera","name":"Lens","components":{
                "Transform":{"translation":[0,4,8]},"Camera":{"target":[0,0,0],"fov":50}}}]},
            "scripts":{"game":"return {step(){return {}}}"}
        })).unwrap();
        let build = |level: &str, compact: bool, offset: i32| {
            let scene = world::levels::presentation(&source, level).unwrap();
            let t = scene.game.terrain();
            let g = valley(&scene, compact);
            assert_eq!(g.clusters.len(), 36);
            assert_eq!(g.mesh.indices.len(), 96 * 96 * 6);
            assert_eq!(g.mesh.verts.len(), 36 * 17 * 17);
            for tri in g.mesh.indices.chunks_exact(3) {
                let at = |i: usize| Vec3::from(g.mesh.verts[tri[i] as usize].pos);
                assert!((at(1) - at(0)).cross(at(2) - at(0)).y > 0.);
                let q = at(0) * 0.25 + at(1) * 0.5 + at(2) * 0.25;
                assert!((q.y - t.height(q.x, q.z)).abs() < 0.00001);
            }
            let mut seen = BTreeMap::new();
            for v in g.mesh.verts {
                let [x, y, z] = v.pos;
                let key = (x as i32 + offset, z as i32);
                if !(-16..=48).contains(&key.0) {
                    continue;
                }
                assert_eq!(y, t.height(x, z));
                let appearance = (y.to_bits(), v.normal, v.color, v.uv, v.tag);
                if let Some(previous) = seen.insert(key, appearance) {
                    assert_eq!(previous, appearance);
                }
            }
            assert_eq!(seen.len(), 65 * 97);
            seen
        };
        assert_eq!(build("west", false, 0), build("east", true, 32));
    }
}
