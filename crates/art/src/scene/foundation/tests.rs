use super::*;
use crate::visual::{Key, ModelVertex, MorphDelta};

/// A model of `n` vertices, which differ by `seed`. Number 7 has no triangles of its own for rays.
fn model(n: u32, seed: u32) -> Stream {
    let vertex = |i: u32| {
        let mut v = ModelVertex::new(crate::vec3(i as f32 * 0.25, seed as f32, (i % 7) as f32), crate::Vec3::Y, crate::vec2(0.5, 0.25));
        v.color = [(i % 251) as u8, seed as u8, 3, 255];
        v
    };
    Stream {
        vertices: (0..n).map(vertex).collect(),
        indices: (0..n / 3 * 3).rev().collect(),
        keys: vec![Key { time: seed as f32, ..Default::default() }; seed as usize % 3],
        packed: vec![seed; seed as usize % 4],
        deltas: vec![MorphDelta { position: [seed as i16; 3], ..Default::default() }; seed as usize % 5],
        traced: (0..if seed == 7 { 0 } else { n / 6 * 3 }).collect(),
        ..Default::default()
    }
}
/// All of them one after the other, as the cook puts them, the large ones in shares.
fn scene(models: &[(u32, u32, bool)]) -> (Stream, Vec<Share>) {
    let mut all = Stream::default();
    let (mut shares, mut coarse) = (vec![], vec![]);
    for (slot, &(n, seed, large)) in models.iter().enumerate() {
        let mut m = model(n, seed);
        if large {
            pad(&mut all);
        }
        let ends = |s: &Stream| [s.vertices.len(), s.indices.len(), s.keys.len(), s.packed.len(), s.deltas.len(), 0].map(|n| n as u32);
        let from = ends(&all);
        if !m.traced.is_empty() {
            coarse.push(Coarse { slot: slot as u32, error: 0., pieces: vec![[0; 3], [all.traced.len() as u32, m.traced.len() as u32, 1]] });
        }
        all.indices.extend(m.indices.iter().map(|i| i + from[0]));
        all.traced.extend(m.traced.iter().map(|i| i + from[0]));
        all.vertices.append(&mut m.vertices);
        all.keys.append(&mut m.keys);
        all.packed.append(&mut m.packed);
        all.deltas.append(&mut m.deltas);
        if large {
            pad(&mut all);
            shares.push(Share { slot: slot as u32, from, to: ends(&all) });
        }
    }
    all.pack();
    (all, with_rays(&shares, &coarse))
}
fn raw(s: &Stream) -> &[u8] {
    bytemuck::cast_slice(&s.vertices)
}
type Files = (Page, Vec<u8>, Vec<Vec<u8>>);
fn files(models: &[(u32, u32, bool)]) -> Files {
    let (visuals, shares) = scene(models);
    let mut g = Geometry { visuals, ..Default::default() };
    g.mesh.cuboid(crate::Vec3::ZERO, crate::Vec3::ONE, 0xabcdef);
    g.encode_foundation(&shares, |slot| format!("model-{slot}"))
}
fn joined((_, base, parts): &Files) -> Vec<u8> {
    std::iter::once(base).chain(parts).flatten().copied().collect()
}
const CITY: [(u32, u32, bool); 7] = [(30, 1, false), (2_500, 2, true), (3_000, 11, true), (1_700, 4, false), (90, 5, false), (1_024, 7, true), (33, 6, false)];

#[test]
fn files_of_a_foundation_are_the_one_file_again() {
    let mixed: [&[(u32, u32, bool)]; 6] = [&CITY, &CITY[1..3], &CITY[..2], &CITY[5..], &CITY[1..2], &CITY[3..5]];
    for models in mixed {
        let made = files(models);
        let (whole, shares) = scene(models);
        assert_eq!((made.0.parts.len(), made.2.len()), (shares.len(), shares.len()));
        assert!(made.0.parts.is_sorted_by(|a, b| a.name < b.name));
        assert_eq!([made.0.visual_vertices, made.0.visual_indices, made.0.visual_blocks], [whole.vertices.len(), whole.indices.len(), whole.blocks()].map(|n| n as u32));
        let read = Geometry::decode(&made.0, &joined(&made)).unwrap();
        let bytes = |s: &Stream| {
            let mut out = vec![];
            s.write(&mut out);
            out
        };
        assert!(bytes(&read.visuals) == bytes(&whole), "{models:?}");
        assert!(raw(&read.visuals) == raw(&whole));
        assert_eq!(read.mesh.indices.len(), 36);
        assert_eq!(Geometry::fixed_bytes(&made.1), Some(20 + read.mesh.verts.len() * 32 + 36 * 4));
    }
}
#[test]
fn a_changed_model_leaves_the_files_of_the_others() {
    let before = files(&CITY);
    let mut models = CITY;
    // It grows by more than a group, so everything after it has another place.
    models[1] = (5_000, 9, true);
    let after = files(&models);
    let new = after.0.parts.iter().filter(|p| !before.0.parts.iter().any(|q| q.name == p.name)).collect::<Vec<_>>();
    assert_eq!((new.len(), &new[0].models), (1, &vec!["model-1".to_string()]));
    assert!(before.1 == after.1, "foundation.mesh holds none of it");
    // Two models with the same contents share a file.
    models[2] = models[1];
    let twice = files(&models);
    assert_eq!((twice.0.parts.len(), twice.2.len()), (2, 2));
    assert!(twice.0.parts.iter().any(|p| p.models == ["model-1", "model-2"] && p.at.len() == 2));
    assert!(Geometry::decode(&twice.0, &joined(&twice)).map(|g| raw(&g.visuals) == raw(&scene(&models).0)).unwrap());
}
#[test]
fn many_models_with_the_same_contents_share_one_file() {
    let models = [(3_000, 11, true); 9];
    let made = files(&models);
    assert_eq!((made.2.len(), made.0.parts[0].at.len()), (1, 9));
    let read = Geometry::decode(&made.0, &joined(&made)).unwrap();
    assert!(raw(&read.visuals) == raw(&scene(&models).0));
}
#[test]
fn a_damaged_or_missing_file_names_its_model() {
    let made = files(&CITY);
    let whole = joined(&made);
    let fails = |page: &Page, bytes: &[u8]| Geometry::decode(page, bytes).err().unwrap();
    let mut at = made.1.len();
    for part in &made.0.parts {
        let mut bytes = whole.clone();
        bytes[at + 100] ^= 1;
        let error = fails(&made.0, &bytes);
        assert!(error.contains(&part.models[0]) && error.contains(&part.name), "{error}");
        at += part.bytes;
    }
    assert!(fails(&made.0, &made.1).contains("invalid geometry page 0"));
    assert!(fails(&made.0, &whole[..whole.len() - 1]).contains("invalid geometry page 0"));
    let list = |p: Place, k: usize, by: u32| {
        let mut p = p;
        p[k] = p[k].wrapping_add(by);
        p
    };
    for (k, by) in [(0, 1), (0, 1 << 30), (1, 1 << 30), (2, u32::MAX), (5, 1 << 20)] {
        let mut page = made.0.clone();
        page.parts[0].at[0] = list(page.parts[0].at[0], k, by);
        assert!(Geometry::decode(&page, &whole).is_err(), "{k} {by}");
    }
}
