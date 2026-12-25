use super::*;
use crate::props::cook_lit;
use serde_json::json;

fn level(parts: serde_json::Value) -> Project {
    let mut p = world::fixtures::example();
    p.scene.entities = parts
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, components)| serde_json::from_value(json!({"id": format!("e{i}"), "name": "part", "components": components})).unwrap())
        .collect();
    p
}
fn cook(p: &Project, ask: &Ask) -> crate::props::Package {
    let mut made = cook_lit(p, &BTreeMap::new(), BTreeMap::new(), None, usize::MAX, &crate::work::Bare, Some(ask)).unwrap();
    let texels = vec![0; { let l = made.index.visuals.light.as_ref().unwrap(); l.size[0] as usize * l.size[1] as usize * l.pages as usize }];
    let room = made.room.clone();
    made.fill(texels, 1, [0.; 4], Default::default()).unwrap();
    made.room = room;
    made
}
fn at(x: f32) -> serde_json::Value {
    json!({"translation": [x, 0, 0]})
}

/// Each texel that the triangles of a part cover, by the triangle's plane.
fn covered(made: &crate::props::Package, block: &Block) -> Vec<([u32; 2], usize)> {
    let light = made.index.visuals.light.as_ref().unwrap();
    let base = crate::scene::Geometry::decode(&made.index.pages[0], &made.pages[0]).unwrap().visuals;
    let model = &made.index.visuals.models[made.index.visuals.slots[block.slot as usize] as usize];
    let mut out = vec![];
    for piece in &model.pieces {
        let list = &base.indices[piece.first as usize..(piece.first + piece.count) as usize];
        for (t, tri) in list.chunks_exact(3).enumerate() {
            let uv = [0, 1, 2].map(|k| {
                let c = made.room.coordinates[(tri[k] - light.first) as usize];
                DVec2::new(f64::from(c & 0xffff), f64::from(c >> 16)) / f64::from(STEPS)
            });
            let (lo, hi) = (uv[0].min(uv[1]).min(uv[2]).floor(), uv[0].max(uv[1]).max(uv[2]).ceil());
            for y in lo.y as u32..hi.y as u32 {
                for x in lo.x as u32..hi.x as u32 {
                    let p = DVec2::new(f64::from(x), f64::from(y)) + 0.5;
                    let side = |k: usize| (uv[(k + 1) % 3] - uv[k]).perp_dot(p - uv[k]);
                    let s = [side(0), side(1), side(2)];
                    if s.iter().all(|v| *v >= -1e-9) || s.iter().all(|v| *v <= 1e-9) {
                        assert!(x < block.size[0] && y < block.size[1]);
                        out.push(([x, y], t));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn every_still_part_gets_room_of_its_own_and_the_rest_say_why_not() {
    let box_ = json!({"kind": "box", "size": [4, 0.2, 6]});
    let mut p = level(json!([
        {"Transform": at(0.), "Visual": box_},
        {"Transform": at(9.), "Visual": box_},
        {"Transform": at(20.), "Visual": {"kind": "sphere", "size": [2, 2, 2]}},
        {"Transform": at(30.), "Visual": {"kind": "group", "parts": [{"kind": "cylinder", "size": [1, 3, 1]}, {"kind": "box", "opacity": 0.5}]}},
        {"Transform": at(40.), "Driver": {}, "Visual": {"kind": "box"}},
        {"Transform": at(50.), "Visual": {"kind": "box", "shading": {"family": "glass", "weight": 1}}},
        {"Transform": at(60.), "Visual": {"kind": "box", "material": "veil"}},
    ]));
    p.materials.insert("veil".into(), serde_json::from_value(json!({"blend": "translucent", "opacity": 0.5})).unwrap());
    let ask = Ask { texels_per_meter: 8., ..Default::default() };
    let made = cook(&p, &ask);
    let again = cook(&p, &ask);
    assert!(made.pages == again.pages && made.room.blocks == again.room.blocks, "the same level gave another atlas");
    let left: Vec<_> = made.room.left.iter().map(|l| (l.entity.as_str(), l.part, l.why.as_str())).collect();
    assert_eq!(left, [("e3", 1, "it is transparent"), ("e4", 0, "it can move"), ("e5", 0, PASSES), ("e6", 0, PASSES)]);
    let light = made.index.visuals.light.clone().unwrap();
    light.check(made.index.visuals.slots.len()).unwrap();
    assert_eq!(light.places.iter().filter(|p| **p == 0).count(), 4);
    let slots = &made.index.visuals.slots;
    assert_eq!(slots[0], slots[1], "equal boxes share one mesh");
    assert_ne!(light.places[0], light.places[1]);
    // No texel serves two places, and none lies in the margin of another.
    let mut used = vec![None; (light.size[0] * light.size[1]) as usize];
    for block in &made.room.blocks {
        let own = covered(&made, block).iter().map(|t| t.0).collect::<std::collections::BTreeSet<_>>().len();
        println!("{} {:?} {} charts, {own} of {}", block.entity, block.size, block.charts, block.size[0] * block.size[1]);
        let (page, corner) = light::corner(block.place);
        assert_eq!(page, 0);
        for (texel, _) in covered(&made, block) {
            used[((texel[1] + corner[1]) * light.size[0] + texel[0] + corner[0]) as usize].get_or_insert(block.slot);
            assert_eq!(used[((texel[1] + corner[1]) * light.size[0] + texel[0] + corner[0]) as usize], Some(block.slot));
        }
    }
    let share = used.iter().flatten().count() as f64 / used.len() as f64;
    println!("{} texels, {share:.2} used, {:?}", used.len(), light.size);
    assert!(share > 0.6, "{share}");
    // A side of the box of four by six metres: 33 by 49 texels, up to the step
    // of its scale.
    let floor = &made.room.blocks[0];
    assert_eq!(floor.charts, 6);
    let texels = covered(&made, floor).iter().map(|t| t.0).collect::<std::collections::BTreeSet<_>>().len() as f64;
    let area = 2. * (4. * 6. + 0.2 * 4. + 0.2 * 6.) * 64.;
    assert!((0.8..1.5).contains(&(texels / area)), "{texels} texels for {area}");
}

#[test]
fn charts_of_a_part_never_touch() {
    let p = level(json!([{"Transform": at(0.), "Visual": {"kind": "torus", "size": [3, 3, 3]}}, {"Transform": at(0.), "Visual": {"kind": "box", "bevel": 0.2, "size": [1, 2, 3], "segments": 48}}]));
    for margin in [1, 3] {
        let made = cook(&p, &Ask { texels_per_meter: 10., margin, ..Default::default() });
        for block in &made.room.blocks {
            let texels = covered(&made, block);
            let base = crate::scene::Geometry::decode(&made.index.pages[0], &made.pages[0]).unwrap().visuals;
            let light = made.index.visuals.light.as_ref().unwrap();
            let model = &made.index.visuals.models[made.index.visuals.slots[block.slot as usize] as usize];
            // Triangles that share a vertex of the split mesh hang together.
            let list = &base.indices[model.pieces[0].first as usize..][..model.pieces[0].count as usize];
            let mut island: Vec<u32> = (0..light.count).collect();
            fn root(of: &mut [u32], mut i: u32) -> u32 {
                while of[i as usize] != i {
                    of[i as usize] = of[of[i as usize] as usize];
                    i = of[i as usize];
                }
                i
            }
            // Vertices with one coordinate count as one, whatever their normal.
            let mut same = HashMap::new();
            for tri in list.chunks_exact(3) {
                let ids = [0, 1, 2].map(|k| *same.entry(made.room.coordinates[(tri[k] - light.first) as usize]).or_insert(tri[k] - light.first));
                let [a, b, c] = ids.map(|i| root(&mut island, i));
                island[b as usize] = a;
                let c = root(&mut island, c);
                island[c as usize] = a;
            }
            let of: HashMap<[u32; 2], u32> = texels
                .iter()
                .map(|&(at, t)| (at, root(&mut island, same[&made.room.coordinates[(list[t * 3] - light.first) as usize]])))
                .collect();
            assert!(of.values().collect::<std::collections::BTreeSet<_>>().len() > 1);
            for (at, chart) in &of {
                for y in 0..=margin {
                    for x in 0..=margin {
                        if let Some(other) = of.get(&[at[0] + x, at[1] + y]) {
                            assert_eq!(other, chart, "{at:?} and {x} {y} from it");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_part_that_is_too_large_takes_larger_texels() {
    let p = level(json!([{"Transform": at(0.), "Visual": {"kind": "plane", "size": [400, 1, 400]}}]));
    let made = cook(&p, &Ask { texels_per_meter: 12., edge: 1024, ..Default::default() });
    let block = &made.room.blocks[0];
    assert!((2.0..2.6).contains(&block.texels_per_meter), "{}", block.texels_per_meter);
    assert!(block.size.iter().all(|s| *s <= 1024));
    // Many large parts take several pages, all of one size.
    let row: Vec<_> = (0..9).map(|i| json!({"Transform": at(i as f32 * 100.), "Visual": {"kind": "plane", "size": [40, 1, 40]}})).collect();
    let made = cook(&level(row.into()), &Ask { texels_per_meter: 12., edge: 1024, ..Default::default() });
    let light = made.index.visuals.light.as_ref().unwrap();
    assert!(light.pages > 1 && light.size == [1024; 2], "{light:?}");
}

#[test]
fn a_level_that_asks_for_no_light_has_nothing_of_it() {
    let p = level(json!([{"Transform": at(0.), "Visual": {"kind": "box"}}]));
    let made = cook_lit(&p, &BTreeMap::new(), BTreeMap::new(), None, usize::MAX, &crate::work::Bare, None).unwrap();
    assert!(!serde_json::to_string(&made.index).unwrap().contains("light\":{") && made.index.visuals.light.is_none());
    assert_eq!(made.index.pages.len(), 1);
}

#[test]
fn a_model_that_asks_for_clusters_keeps_them_and_its_live_light() {
    let mut p = level(json!([
        {"Transform": at(0.), "Visual": {"kind": "model", "asset": "panels"}},
        {"Transform": at(9.), "Visual": {"kind": "box"}},
    ]));
    let mut cook = |clustered: serde_json::Value| {
        p.assets.clear();
        p.assets.insert("panels".into(), serde_json::from_value(json!({"digest": "", "format": "model", "source": "fixture", "license": "original", "settings": {"clustered": clustered}})).unwrap());
        let models = BTreeMap::from([("panels".to_owned(), crate::refinement::tests::cooker::grid())]);
        let made = cook_lit(&p, &BTreeMap::new(), models, None, usize::MAX, &crate::work::Bare, Some(&Ask::default())).unwrap();
        (made.index.visuals.hierarchy.len(), made.room.blocks.len(), made.room.left.iter().map(|l| l.why.clone()).collect::<Vec<_>>())
    };
    assert_eq!(cook(json!({"pageKiB": 48, "leafTriangles": 96})), (1, 1, vec![CLUSTERED.to_owned()]));
    assert_eq!(cook(json!(false)), (0, 2, vec![]));
}
