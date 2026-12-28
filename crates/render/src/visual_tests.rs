use super::*;
use crate::rig::View;
use world::Presentation;

pub(super) fn project(entities: Value) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(world::Terrain::default());
    p.scene.entities = serde_json::from_value(entities).unwrap();
    p
}
pub(super) fn camera() -> View {
    View {
        eye: vec3(0., 0., 10.),
        clip: Mat4::from_scale(Vec3::splat(0.05)),
        px: 700.,
        compact: false,
    }
}
pub(super) fn triangle(manifest: &mut Manifest, stream: &mut Stream, name: &str) {
    let first = stream.indices.len();
    for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
        stream.indices.push(stream.vertices.len() as u32);
        stream
            .vertices
            .push(ModelVertex::new(pos, Vec3::Z, Vec2::ZERO));
    }
    manifest.visuals.models.push(Model {
        source: name.into(),
        pieces: vec![Piece::measure(stream, first).unwrap()],
        ..Default::default()
    });
}

#[test]
fn morph_weights_preserve_history_and_move_shadow_and_probe_geometry() {
    let p = project(
        json!([{"id":"shape","name":"Shape","components":{"Driver":{},"Visual":{"kind":"model","asset":"shape"}}}]),
    );
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    m.visuals.slots = vec![0];
    let model = &mut m.visuals.models[0];
    model.rig.nodes.push(Node {
        name: "face".into(),
        ..Default::default()
    });
    model.rig.morphs.insert(
        0,
        vec![MorphTarget {
            name: "up".into(),
            weight: 0.,
            wrinkle: [0.; 4],
        }],
    );
    model.pieces[0].node = Some(0);
    model.pieces[0].morph = Some(MorphSpan {
        vertex: 0,
        vertices: 3,
        first: 0,
        scales: vec![2.],
        blocks: vec![],
        ends: vec![],
    });
    g.deltas = vec![MorphDelta::pack(Vec3::Y * 2., Vec3::ZERO, 2.); 3];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    for (reset, now, old) in [
        (true, 0.5f32, 0.5f32),
        (false, -0.5, 0.5),
        (false, 0., -0.5),
        (false, 0., 0.),
        (true, 1., 1.),
    ] {
        let actor = Presentation {
            animation: Some(
                serde_json::from_value(
                    json!({"morphs":[{"node":"face","target":"up","weight":now}]}),
                )
                .unwrap(),
            ),
            ..Default::default()
        };
        plan.extract(&m.visuals, &camera(), 0., reset, true, 16, None, |_| {
            Some(actor.clone())
        });
        assert_eq!(plan.stats.morph_controls, 1);
        assert_eq!(plan.instances.len(), 2);
        assert_eq!(plan.instances[0].meta, plan.instances[1].meta);
        assert_eq!(unpack_glow_slot(plan.instances[0].meta[3], plan.instances[0].custom_mat[2]), NO_LAYER);
        assert!((plan.proxies[0].min[1] - 2. * now).abs() < 0.03);
        let active = now != 0. || old != 0.;
        assert_eq!(plan.instances[0].meta[3] >> 8, active as u32);
        if active {
            assert_eq!(plan.morphs.capacity, 4);
            assert_eq!(plan.morphs.rows[0], [0, 1, 3, 0]);
            let delta_offset = (plan.morphs.capacity * 4) as u32;
            assert_eq!(
                plan.morphs.rows[1],
                [delta_offset, 2f32.to_bits(), now.to_bits(), old.to_bits()]
            );
        } else {
            assert!(plan.morphs.rows.is_empty());
        }
    }
}

#[test]
fn child_follows_driver_through_static_ancestors_and_resets_motion_after_hide() {
    let p = project(json!([
        {"id":"root","name":"root","components":{"Driver":{}}},
        {"id":"link","name":"link","parent":"root","components":{"Transform":{"translation":[1,0,0]}}},
        {"id":"tip","name":"tip","parent":"link","components":{
            "Transform":{"translation":[0,2,0]},"Visual":{"translation":[0,1,0],"parts":[
                {"kind":"box","translation":[0,0,3],"emission":2},{"kind":"box","visible":false}
            ]}
        }}
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0, 0];
    let mut planner = Planner::new(&p, &manifest, &mut stream).unwrap();
    let mut pose = Presentation {
        rotation: Quat::from_rotation_y(FRAC_PI_2).to_array(),
        scale: [2.; 3],
        translation: [2., 0., 0.],
        ..Default::default()
    };
    planner.extract(&manifest.visuals, &camera(), 0., true, true, 128, None, |id| {
        assert_eq!(id, "root");
        Some(pose.clone())
    });
    assert_eq!(planner.stats.submitted, 1);
    assert_eq!(planner.stats.shadow, 1);
    assert_eq!(planner.marks[0]["controller"], "root");
    let frame = planner.instances[0];
    assert_eq!(frame.meta[0], 2002);
    assert_eq!(frame.previous, frame.current);
    let origin = Vec3::from_array(frame.current.map(|v| v.w));
    assert!(origin.abs_diff_eq(vec3(8., 6., -2.), 0.0001));
    assert_eq!(planner.proxies[0].max[3], 2.);
    pose.translation[0] = 3.;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert_eq!(planner.instances[0].previous, frame.current);
    assert!((planner.instances[0].current[0].w - 9.).abs() < 0.0001);
    pose.visible = false;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert!(planner.instances.is_empty() && planner.proxies.is_empty());
    assert_eq!(planner.stats.hidden, 1);
    pose.visible = true;
    pose.translation[0] = 4.;
    planner.extract(&manifest.visuals, &camera(), 0., false, false, 128, None, |_| {
        Some(pose.clone())
    });
    assert_eq!(planner.instances[0].previous, planner.instances[0].current);
}

#[test]
fn live_cells_place_shared_models_that_survive_rebases_and_leave_with_their_cell() {
    use art::visual::CellModel;
    use world::levels::stream::{Looks, region};
    let source = "return {step(f){const [x]=f.actors.hero.translation,view={eye:[x,6,9],target:[x,0,0],fov:55}
        return {camera:view,views:[view],renderTargets:{cctv:view}}}}";
    let mut p = world::fixtures::example();
    p.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
    p.game.play = Some(serde_json::from_value(json!({"state":{},"physics":{"gravity":[0,0,0]},"levels":{
        "version":1,"initial":"start","shared":["camera","hero","sign","cctv"],"references":["hero"],"scenes":{"start":{}},
        "cells":{"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
            "terrain":{"segments":16,"seed":9,"relief":0.6,"ridges":6},
            "stream":{"extent":{"min":[-20,0,-4],"max":[20,0,4]},"assign":true,
                "budget":{"maxLive":25,"loadsPerTick":4,"maxEntities":4096,"maxParked":32},
                "stamps":[{"id":"crate","prefab":"crate","count":2,"seed":4,"margin":2,"spacing":3,"yaw":true},
                    {"id":"cart","prefab":"cart","count":1,"chance":0.4,"seed":8,"margin":3}]}}}}))
    .unwrap());
    p.scene.prefabs = serde_json::from_value(json!({
        "crate":{"Visual":{"kind":"box","parts":[{"kind":"box","translation":[0,1,0]},{"kind":"box","visible":false}]}},
        "cart":{"Driver":{},"Visual":{"kind":"sphere"}}
    }))
    .unwrap();
    p.scene.entities = serde_json::from_value(json!([
        {"id":"camera","name":"Eye","components":{"Transform":{"translation":[0,6,9]},"Camera":{"target":[0,0,0],"fov":55}}},
        {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,0]},
            "Body":{"velocity":[40,0,0],"linearDamping":0,"shape":{"type":"sphere","radius":0.4}},"Driver":{}}},
        {"id":"sign","name":"Sign","components":{"Transform":{"translation":[6,2,-5]},"Visual":{"kind":"box"}}},
        {"id":"cctv","name":"Monitor","components":{"Transform":{"translation":[2,5,3]},"RenderTarget":{"target":[8,2,-6]}}}
    ]))
    .unwrap();
    p.scripts = BTreeMap::from([(p.game.rules.clone(), source.to_string())]);
    let code = world::cook_rules(&world::sdk::link(&p, source).unwrap()).unwrap();
    let mut run = world::Run::new(&p, &code, 17, 0).unwrap();
    let w = run.stream_region().unwrap().world.clone();
    let shell = region::shell(&w, "start").unwrap();
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    for (slot, (key, places)) in Looks::new(&w).places.into_iter().enumerate() {
        triangle(&mut manifest, &mut stream, key.split('/').next().unwrap());
        manifest.visuals.cells.insert(key, CellModel { slot: slot as u32, places });
    }
    manifest.visuals.slots = vec![manifest.visuals.models.len() as u32];
    triangle(&mut manifest, &mut stream, "box");
    let sign = run.state.play.as_ref().unwrap().poses["sign"].translation;
    let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
    assert!(!planner.roots.iter().any(|r| r.movable));
    planner.cells.limit_pieces(1 << 20);
    let room = |p: &Planner| p.cells.report(p.roots.len())["free"].as_u64().unwrap();
    let whole = room(&planner);
    let view = View { eye: vec3(0., 0., 10.), clip: Mat4::from_scale(Vec3::splat(1e-3)), px: 1e6, compact: false };
    let (mut rebases, mut left) = (0, 0);
    let mut gone = std::collections::BTreeSet::<String>::new();
    for tick in 0..300 {
        run.step().unwrap();
        let region = run.stream_region().unwrap();
        let live = run.active_level().unwrap().stream.as_ref().unwrap();
        let shifted = live.rebases != rebases;
        rebases = live.rebases;
        planner.sync_cells(&shell, &manifest, &region, live, &[], &[], run.state.tick, false).unwrap();
        planner.set_origin(run.frame_shift().into());
        let ids = planner.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let unique = ids.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique.len(), ids.len(), "an entity is placed twice at tick {tick}");
        // Whoever asks for an entity gets the one that stands in the list now.
        let found = |id: &str| planner.names.find(&planner.roots, id);
        assert!(planner.roots.iter().all(|r| found(&r.id).is_some_and(|f| std::ptr::eq(f, r))), "tick {tick}");
        assert!(found("nobody").is_none() && gone.iter().all(|id| found(id).is_some() == unique.contains(id)), "tick {tick}");
        gone.extend(ids.iter().cloned());
        for cell in live.cells() {
            for e in w.content(cell).unwrap().entities.iter().filter(|e| e.components.visual.is_some()) {
                assert!(unique.contains(&e.id) || live.absent.contains(&e.id), "{} is missing", e.id);
            }
        }
        // Hidden parts take no room, and whatever leaves gives its room back.
        let parts = planner.roots.iter().map(|r| r.parts.len() as u64).sum::<u64>();
        assert_eq!(room(&planner) + parts - 1, whole);
        left += usize::from(cells::leaving(live, run.state.tick).next().is_some());
        let poses = &run.state.play.as_ref().unwrap().poses;
        planner.extract(&manifest.visuals, &view, 0., tick == 0, false, 4096, None, |id| poses.get(id).cloned());
        assert_eq!(planner.stats.submitted as u64, parts, "tick {tick}");
        // What the cells share stays at its place in the world.
        let wanted = Vec3::from_array(sign) + Vec3::from_array(run.frame_shift());
        let shared = |i: &&Object| vec3(i.current[0].w, i.current[1].w, i.current[2].w).abs_diff_eq(wanted, 1e-3);
        assert!(planner.instances.iter().any(|i| shared(&i)), "tick {tick}: {wanted}");
        // A change of the frame origin is not motion.
        for i in &planner.instances {
            for (a, b) in i.current.iter().zip(&i.previous) {
                assert!(a.abs_diff_eq(*b, 0.01), "tick {tick} shifted {shifted}: {a} {b}");
            }
        }
    }
    assert!(rebases >= 2 && left > 0, "{rebases} {left}");

    // Without room, a placement stays with the cell renderer.
    for c in manifest.visuals.cells.values_mut() {
        c.places = 2;
    }
    let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
    planner.cells.limit_pieces(1 << 20);
    let region = run.stream_region().unwrap();
    let live = run.active_level().unwrap().stream.as_ref().unwrap();
    planner.sync_cells(&shell, &manifest, &region, live, &[], &[], run.state.tick, false).unwrap();
    let report = planner.cells.report(planner.roots.len());
    assert!(report["standIns"].as_u64().unwrap() > 0 && report["placements"].as_u64().unwrap() > 0, "{report}");
    let drawn = |id: &str| planner.cells.draws(id, "box", None);
    let ids = w.content(live.cells()[0]).unwrap().entities.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert!(ids.iter().all(|id| drawn(id) == planner.roots.iter().any(|r| r.id == *id)));

    // A model past the live cells takes room for its triangles alone, and
    // gives it back once the view no longer asks for it.
    let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
    planner.cells.limit_pieces(1 << 20);
    let (whole, far) = (room(&planner), [live.origin[0] - 9, 0, 3]);
    let there = w.glimpse(far).unwrap();
    let tree = *there.trees.iter().find(|t| there.entities[t.0].id.starts_with("crate.")).unwrap();
    planner.sync_cells(&shell, &manifest, &region, live, &[(there.clone(), tree)], &[], run.state.tick, false).unwrap();
    let id = &there.entities[tree.0].id;
    assert!(planner.cells.beyond(far, tree.0) && planner.roots.iter().any(|r| r.id == *id));
    planner.sync_cells(&shell, &manifest, &region, live, &[], &[], run.state.tick, false).unwrap();
    assert!(!planner.cells.beyond(far, tree.0) && planner.roots.iter().all(|r| r.id != *id));
    let parts = planner.roots.iter().map(|r| r.parts.len() as u64).sum::<u64>();
    assert_eq!(room(&planner) + parts - 1, whole);

    // Clustered copies borrow rows. In a full room the nearest have them, whichever
    // cell came first, and the others draw their coarsest mesh.
    use crate::refinement::{Jobs, rows::{Ledger, Room}};
    // Copies take up whole blocks of nodes.
    use art::refinement::{BLOCK, Group, Limits, Node};
    let slots = manifest.visuals.cells.values().map(|c| c.slot).collect::<std::collections::BTreeSet<_>>();
    let node = Node { min: [-1.; 3], max: [1.; 3], geometry: [0, 0, 3], children: [0; 2], error: 0. };
    let groups = slots.iter().map(|&slot| Group { slot, roots: 1, nodes: vec![node; 2 * BLOCK], ..Default::default() }).collect::<Vec<_>>();
    for (nodes, all) in [(1 << 20, true), (15 * 2 * BLOCK, false)] {
        for c in manifest.visuals.cells.values_mut() {
            c.places = 99;
        }
        let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
        planner.cells.limit_pieces(1 << 20);
        planner.cells.rows = Ledger::new(&groups, (0..groups.len()).collect(), &Jobs::default());
        let limits = Limits { placed_nodes: nodes, ..Limits::PORTABLE };
        planner.cells.rows.open(Room::default(), (limits, 1 << 30, 1 << 20));
        planner.sync_cells(&shell, &manifest, &region, live, &[], &[], run.state.tick, false).unwrap();
        for focus in [vec3(60., 0., 0.), vec3(-60., 0., 0.)] {
            planner.focus = focus;
            // As when a border was crossed.
            planner.cells.unsettled = true;
            for _ in 0..4 {
                planner.lend(true);
                if let Some(plan) = planner.cells.rows.plan() {
                    planner.cells.rows.moved(&plan);
                }
            }
            assert!(!planner.cells.unsettled);
            let away = |r: &&Root| r.fallback.w_axis.truncate().distance(focus);
            let (with, without): (Vec<&Root>, Vec<_>) = planner.roots[planner.cells.shared..].iter()
                .partition(|r| r.parts.iter().all(|p| p.cluster_jobs.iter().any(Option::is_some)));
            let rows = with.iter().flat_map(|r| &r.parts).flat_map(|p| p.cluster_jobs.iter().flatten()).collect::<std::collections::BTreeSet<_>>();
            assert_eq!(rows.len(), with.iter().map(|r| r.parts.len()).sum::<usize>(), "two copies share rows");
            assert_eq!(without.is_empty(), all, "{} {}", with.len(), without.len());
            assert_eq!(planner.jobs.rows.len(), planner.cells.rows.len());
            if !all {
                // One of two parts can hold the last of the fifteen.
                assert!(rows.len() >= 14 && planner.cells.rows.held().whole == 15 * 6 * BLOCK, "{}", rows.len());
                let far = with.iter().map(away).fold(0., f32::max);
                assert!(without.iter().all(|r| away(r) >= far));
            }
        }
        // Rows go back with their cell.
        let held = planner.cells.rows.held();
        assert!(held.whole > 0);
        let roots = planner.roots.split_off(planner.cells.shared);
        roots.into_iter().for_each(|r| planner.cells.release(&manifest.visuals, r));
        assert_eq!(planner.cells.rows.held().whole, 0);
    }

    // Models with pages of their own: a cell keeps its distant form until all
    // of them are in, and hands over from that tick on.
    let slots = manifest.visuals.cells.values().map(|c| c.slot as usize).collect::<Vec<_>>();
    for &slot in &slots {
        let model = &mut manifest.visuals.models[slot];
        model.page = Some(40 + slot as u32);
        model.pieces[0].first = 0;
        model.vertex_count = 3;
    }
    let mut page = Stream::default();
    triangle(&mut Manifest::default(), &mut page, "box");
    // Only the shared sign is left in the foundation.
    let mut stream = Stream { vertices: page.vertices.clone(), indices: page.indices.clone(), ..Default::default() };
    manifest.visuals.models.last_mut().unwrap().pieces[0].first = 0;
    let pages = slots.iter().map(|s| 40 + *s as u32).collect::<Vec<_>>();
    // One cell needs every model. Its neighbours without a cart need fewer.
    let holds = |cell, kind: &str| w.content(cell).unwrap().entities.iter().any(|e| e.id.starts_with(kind));
    let first = live.cells.iter().find(|r| holds(r.cell, "crate.") && holds(r.cell, "cart.")).unwrap().clone();
    let tick = live.cells.iter().map(|r| r.since).max().unwrap() + 1;
    let mut new = || {
        let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
        planner.cells.limit_pieces(1 << 20);
        planner
    };
    let mut planner = new();
    let sync = |planner: &mut Planner, tick: u32, whole: bool| {
        planner.sync_cells(&shell, &manifest, &region, live, &[], &[], tick, whole).unwrap();
        (planner.roots.len() - 1, planner.cells.since(first.cell, first.since))
    };
    assert_eq!(sync(&mut planner, tick, false), (0, None));
    let [now, later] = planner.pages.missing();
    assert!(!now.is_empty() && now.iter().all(|p| pages.contains(p)) && later.is_empty(), "{now:?} {later:?}");
    for (n, &page_id) in now.iter().enumerate() {
        assert_eq!(sync(&mut planner, tick + 1, false).1, None, "before page {n}");
        assert!(w.content(first.cell).unwrap().entities.iter().all(|e| planner.roots.iter().all(|r| r.id != e.id)));
        planner.place_page(&manifest.visuals, page_id, &page, 300 + 3 * n as u32);
    }
    let (placed, since) = sync(&mut planner, tick + 2, false);
    assert!(placed > 0 && since == Some(tick + 2), "{placed} {since:?}");
    assert_eq!(sync(&mut planner, tick + 9, false), (placed, since));
    // It draws them from where their pages lie.
    let poses = &run.state.play.as_ref().unwrap().poses;
    planner.extract(&manifest.visuals, &view, 0., true, false, 4096, None, |id| poses.get(id).cloned());
    let firsts = planner.opaque.draws.iter().map(|d| d.indices.start).collect::<std::collections::BTreeSet<_>>();
    assert!((0..now.len()).all(|n| firsts.contains(&(300 + 3 * n as u32))), "{firsts:?}");
    // A film shows the cell as if the pages had always been there.
    let mut planner = new();
    assert_eq!(sync(&mut planner, tick, true), (0, None));
    now.iter().for_each(|&p| planner.place_page(&manifest.visuals, p, &page, 300));
    assert_eq!(sync(&mut planner, tick, true), (placed, Some(first.since)));
    // A page that never comes leaves its own models to the boxes.
    let mut planner = new();
    sync(&mut planner, tick, false);
    now[1..].iter().for_each(|&p| planner.place_page(&manifest.visuals, p, &page, 300));
    assert_eq!(sync(&mut planner, tick + 1, false).1, None);
    let (some, since) = sync(&mut planner, tick + cells::PATIENCE, false);
    assert!(some < placed && since == Some(tick + cells::PATIENCE), "{some} {placed} {since:?}");
    assert!(planner.cells.report(planner.roots.len())["standIns"].as_u64().unwrap() > 0);
    // Whether a model is a thin pane of glass shows once its page is in.
    let mut pane = Stream::default();
    for (axis, side) in (0..3).flat_map(|axis| [(axis, -1f32), (axis, 1.)]) {
        let [mut normal, mut across, mut up] = [Vec3::ZERO; 3];
        (normal[axis], across[(axis + 1) % 3], up[(axis + 2) % 3]) = (side, side, 1.);
        let at = pane.vertices.len() as u32;
        pane.vertices.extend([(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(a, b)| {
            ModelVertex::new((normal + across * a + up * b) * vec3(0.9, 0.7, 0.01), normal, Vec2::ZERO)
        }));
        pane.indices.extend([0, 1, 2, 0, 2, 3].map(|i| at + i));
    }
    let glass = json!({"family": "glass", "roughness": 0.05});
    let model = &mut manifest.visuals.models[slots[0]];
    model.pieces[0] = Piece::measure(&pane, 0).unwrap();
    model.pieces[0].material.shading = Some(serde_json::from_value(glass).unwrap());
    let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
    assert!(planner.models[slots[0]].volume[0].panes.is_none());
    planner.place_page(&manifest.visuals, pages[0], &pane, 300);
    let found = planner.models[slots[0]].volume[0].panes.as_ref().unwrap().at(&Mat4::IDENTITY).unwrap();
    assert!(found.axis == 2 && (found.depth - 0.02).abs() < 1e-4, "{found:?}");
    // Two of them in one piece draw by themselves if each lies in one run, as
    // the cook leaves them. From where they lie, a page can't bring them there.
    for v in pane.vertices.clone() {
        pane.vertices.push(ModelVertex { pos: [v.pos[0], v.pos[1], v.pos[2] - 1.], ..v });
    }
    pane.indices.extend(pane.indices.clone().iter().map(|i| 24 + i));
    let shading = manifest.visuals.models[slots[0]].pieces[0].material.shading;
    let model = &mut manifest.visuals.models[slots[0]];
    model.pieces[0] = Piece::measure(&pane, 0).unwrap();
    model.pieces[0].material.shading = shading;
    let mut bodies = |pane: &Stream| {
        let mut planner = Planner::new(&shell, &manifest, &mut stream).unwrap();
        planner.place_page(&manifest.visuals, pages[0], pane, 300);
        planner.models[slots[0]].volume[0].bodies.iter().map(|b| (b.first, b.count)).collect::<Vec<_>>()
    };
    assert_eq!(bodies(&pane), [(0, 36), (36, 36)]);
    pane.indices.rotate_left(18);
    assert_eq!(bodies(&pane), []);

    // The renderer hears of no cut, and every camera glides on in the tick that moves the origin.
    drop(region);
    while run.active_level().unwrap().stream.as_ref().unwrap().rebases == rebases {
        run.step().unwrap();
    }
    let game = crate::Game {
        renderer_epoch: 1,
        base_revision: String::new(),
        shell_source: Default::default(),
        project: p,
        run,
        metrics: vec![],
        monitoring: false,
        spans: vec![],
        preview_params: Default::default(),
        sequence: None,
        rearranged: None,
        capture_captions: None,
    };
    let play = game.run.state.play.as_ref().unwrap();
    assert!(play.camera.cut && play.views[0].cut && play.render_targets["cctv"].cut);
    let parse = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
    // Half a tick ago the cameras were between where the hero was one and two ticks ago.
    let hero = play.poses["hero"].translation[0] - 1.5 * 40. / 60.;
    for camera in [parse(game.game_camera(0.5)), parse(game.game_views(0.5, 640, 360))[0].take(), parse(game.game_render_targets(0.5))["cctv"].take()] {
        assert_eq!(camera["cut"], false, "{camera}");
        assert!((camera["eye"][0].as_f64().unwrap() as f32 - hero).abs() < 1e-3, "{camera} {hero}");
    }
}

#[test]
fn translucency_sorts_back_to_front_and_all_light_boxes_are_handed_on() {
    let p = project(
        json!([{"id":"test","name":"test","components":{"Visual":{"parts":[
            {"kind":"box","opacity":0.72,"translation":[0,0,3],"castsShadow":false},
            {"kind":"box","opacity":0.68,"translation":[0,0,-2],"emission":80},
            {"kind":"box","opacity":0.21,"translation":[0,0,1]}
        ]}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0, 0, 0];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 1, None, |_| None);
    assert!(plan.opaque.draws.is_empty());
    assert_eq!(plan.transparent.draws.len(), 1);
    assert_eq!(plan.transparent.draws[0].instances, 0..3);
    assert_eq!(plan.stats.transparent, 3);
    assert_eq!(
        plan.instances
            .iter()
            .take(3)
            .map(|v| v.current[2].w)
            .collect::<Vec<_>>(),
        [-2., 1., 3.]
    );
    assert_eq!(plan.stats.shadow, 2);
    // The light has room for one of them. It gets both and picks by itself.
    assert_eq!(plan.stats.omitted_proxies, 1);
    assert_eq!(plan.proxies.iter().map(|b| b.max[3]).collect::<Vec<_>>(), [0., 80.]);
}

#[test]
fn a_sort_offset_moves_only_the_order_of_what_is_see_through() {
    // Seen from +z, so without offsets the far end of the row draws first.
    let mut p = project(json!([
        {"id":"far","name":"far","components":{"Driver":{},"Visual":{"kind":"box","opacity":0.5,"translation":[0,0,-2]}}},
        {"id":"middle","name":"middle","components":{"Driver":{},"Visual":{"kind":"box","opacity":0.5}}},
        {"id":"near","name":"near","components":{"Driver":{},"Visual":{"parts":[
            {"kind":"box","opacity":0.5,"translation":[0,0,2]},
            {"kind":"box","opacity":0.5,"translation":[0,0,2.5]}
        ]}}}
    ]));
    let order = |p: &Project, moved: &[(&str, f32)]| {
        let mut manifest = Manifest::default();
        let mut stream = Stream::default();
        triangle(&mut manifest, &mut stream, "box");
        manifest.visuals.slots = vec![0; 4];
        let mut plan = Planner::new(p, &manifest, &mut stream).unwrap();
        plan.extract(&manifest.visuals, &camera(), 0., true, false, 1, None, |id| {
            let &(_, sort_offset) = moved.iter().find(|m| m.0 == id)?;
            Some(world::Presentation { sort_offset, ..Default::default() })
        });
        plan.instances.iter().take(4).map(|v| v.current[2].w).collect::<Vec<_>>()
    };
    assert_eq!(order(&p, &[]), [-2., 0., 2., 2.5]);
    // A script brings the farthest to the front, and it stays where it is.
    assert_eq!(order(&p, &[("far", -4.)]), [0., 2., -2., 2.5]);
    // More than the distance to the eye still sorts.
    assert_eq!(order(&p, &[("far", -4000.), ("middle", -5000.)]), [2., 2.5, -2., 0.]);
    // Set in the scene it holds for all parts below and adds to theirs and to the script's.
    let near = p.scene.entities[2].components.visual.as_mut().unwrap();
    near.sort_offset = 3.;
    assert_eq!(order(&p, &[]), [-2., 2., 2.5, 0.]);
    near_part(&mut p).sort_offset = 6.;
    assert_eq!(order(&p, &[]), [2.5, -2., 2., 0.]);
    assert_eq!(order(&p, &[("near", -3.)]), [2.5, -2., 0., 2.]);
}
/// The last part of the last entity.
fn near_part(p: &mut Project) -> &mut Visual {
    p.scene.entities[2].components.visual.as_mut().unwrap().parts.last_mut().unwrap()
}

#[test]
fn animation_previous_pose_script_override_detail_and_camera_seek() {
    let p = project(
        json!([{"id":"rig","name":"Rig","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"move"}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    manifest.visuals.slots = vec![0];
    manifest.pages.push(scene::Page {
        id: 32,
        visual_vertices: 3,
        visual_indices: 3,
        ..Default::default()
    });
    let model = &mut manifest.visuals.models[0];
    model.detail = Some(Detail {
        page: 32,
        threshold: 95.,
        ranges: vec![[0, 3]],
    });
    model.pieces[0].skin = Some(0);
    model.rig.nodes.push(Node::default());
    model.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    model.rig.clips.push(Clip {
        name: "move".into(),
        length: 1.,
        channels: vec![Channel {
            node: 0,
            path: Path::Translation,
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    stream.keys = vec![
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [2., 0., 0., 0.],
        },
    ];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let mut state = Presentation {
        clip: Some("move".into()),
        seconds: 0.25,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., true, true, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.requests, BTreeSet::from([32]));
    assert_eq!(plan.stats.skinned, 1);
    assert_eq!(plan.instances[0].meta[1], 1);
    assert_eq!(plan.joints[0].current.w_axis.x, 0.5);
    assert_eq!(plan.joints[0].previous, plan.joints[0].current);
    plan.models[0].loaded = Some(3);
    state.seconds = 0.75;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].previous.w_axis.x, 0.5);
    assert_eq!(plan.joints[0].current.w_axis.x, 1.5);
    assert_eq!(plan.stats.high, 1);
    assert_eq!(plan.opaque.draws[0].indices, 3..6);
    // What runs between two pictures leaves no trace in the motion of the second.
    let shown = Shown::of(&plan.roots[0].parts[0]);
    state.seconds = 0.9;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| Some(state.clone()));
    assert_eq!(plan.joints[0].previous.w_axis.x, 1.5);
    shown.restore(&mut plan.roots[0].parts[0]);
    state.seconds = 0.875;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| Some(state.clone()));
    assert_eq!(plan.joints[0].previous.w_axis.x, 1.5);
    assert_eq!(plan.joints[0].current.w_axis.x, 1.75);
    state.seconds = 0.12;
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].previous, plan.joints[0].current);
    state.clip = None;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.joints[0].current, Mat4::IDENTITY);
    state.clip = Some("absent".into());
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 32, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.stats.missing_clips, 1);
    assert!(plan.requests.is_empty());

    // Live play keeps the fine mesh down to 0.82 of the threshold, also through a cut. A film
    // chooses for each picture by itself.
    let mut fine = |manifest: &Manifest, reset: bool, film: bool| {
        plan.filming = film;
        plan.extract(&manifest.visuals, &camera(), 0., reset, false, 32, None, |_| None);
        plan.stats.high == 1
    };
    while fine(&manifest, false, false) {
        manifest.visuals.models[0].detail.as_mut().unwrap().threshold *= 1.02;
    }
    manifest.visuals.models[0].detail.as_mut().unwrap().threshold /= 1.1;
    assert!(!fine(&manifest, true, false), "0.9 of the threshold is too small to begin with");
    for film in [false, true] {
        manifest.visuals.models[0].detail.as_mut().unwrap().threshold /= 2.;
        assert!(fine(&manifest, true, film));
        manifest.visuals.models[0].detail.as_mut().unwrap().threshold *= 2.;
        assert_eq!(fine(&manifest, true, film), !film);
    }
}

#[test]
fn the_size_on_screen_chooses_between_several_levels() {
    let p = project(json!([{"id":"rock","name":"Rock","components":{"Visual":{"kind":"model","asset":"rock"}}}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rock");
    manifest.visuals.slots = vec![0];
    manifest.pages.push(scene::Page { id: 32, visual_vertices: 3, visual_indices: 9, ..Default::default() });
    let model = &mut manifest.visuals.models[0];
    model.detail = Some(Detail { page: 32, threshold: 10., ranges: vec![[0, 3]] });
    model.steps = vec![art::visual::Step { below: 40., ranges: vec![[3, 3]] }, art::visual::Step { below: 20., ranges: vec![[6, 3]] }];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.models[0].loaded = Some(3);
    // The model stays where it is, and the sizes that its levels are for move.
    let mut drawn = |scale: f32, reset: bool| {
        let model = &mut manifest.visuals.models[0];
        model.detail.as_mut().unwrap().threshold = 10. * scale;
        (model.steps[0].below, model.steps[1].below) = (40. * scale, 20. * scale);
        plan.extract(&manifest.visuals, &camera(), 0., reset, false, 32, None, |_| None);
        plan.opaque.draws[0].indices.clone()
    };
    let mut seen = vec![drawn(0.01, true)];
    for i in 1..400 {
        let now = drawn(0.01 * 1.03f32.powi(i), false);
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    // The page starts at index 3. The coarse mesh is always there.
    assert_eq!(seen, [3..6, 6..9, 9..12, 0..3]);
}

#[test]
fn a_level_with_maps_of_its_own_is_drawn_with_them() {
    let p = project(json!([{"id":"rock","name":"Rock","components":{"Visual":{"kind":"model","asset":"rock"}}}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rock");
    manifest.visuals.slots = vec![0];
    manifest.materials = (4..7).map(|slot| art::material::Layer { slot, id: format!("rock/{slot}"), ..Default::default() }).collect();
    manifest.pages.push(scene::Page { id: 32, visual_vertices: 3, visual_indices: 9, ..Default::default() });
    let wears = |slot| Finish { texture: Some(slot), ..Default::default() };
    let model = &mut manifest.visuals.models[0];
    model.detail = Some(Detail { page: 32, threshold: 10., ranges: vec![[0, 3]] });
    model.steps = vec![art::visual::Step { below: 40., ranges: vec![[3, 3]] }, art::visual::Step { below: 20., ranges: vec![[6, 3]] }];
    model.pieces[0].material = wears(4);
    model.pieces[0].level_materials = vec![None, Some(wears(5)), Some(wears(6))];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.models[0].loaded = Some(3);
    let mut seen = vec![];
    for scale in [0.01, 1e3] {
        for i in 0..400 {
            let scale = scale * 1.03f32.powi(i);
            let model = &mut manifest.visuals.models[0];
            model.detail.as_mut().unwrap().threshold = 10. * scale;
            (model.steps[0].below, model.steps[1].below) = (40. * scale, 20. * scale);
            plan.extract(&manifest.visuals, &camera(), 0., i == 0, false, 32, None, |_| None);
            let now = (plan.opaque.draws[0].indices.clone(), plan.objects[0].meta[2] & 0xff);
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
    }
    assert_eq!(seen, [(3..6, 4), (6..9, 4), (9..12, 5), (0..3, 6)]);
    // A level may not name a layer that the scene does not have.
    let model = &mut manifest.visuals.models[0];
    model.detail.as_mut().unwrap().threshold = 10.;
    (model.steps[0].below, model.steps[1].below) = (40., 20.);
    model.pieces[0].level_materials[1] = Some(wears(9));
    assert_eq!(Planner::new(&p, &manifest, &mut stream).err().unwrap(), "missing material layer 9");
}

#[test]
fn many_textured_models_batch_by_geometry_and_keep_stable_instance_ids() {
    assert_eq!(std::mem::size_of::<Object>(), 192);
    assert_eq!(std::mem::size_of::<Joint>(), 128);
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    let mut entities = vec![];
    for id in 0..40u32 {
        let model = format!("model-{id}");
        triangle(&mut manifest, &mut stream, &model);
        manifest.visuals.models[id as usize].pieces[0]
            .material
            .texture = Some(50 + id);
        manifest.materials.push(material::Layer {
            digest: None,
            detail_edge: None,
            virtual_edge: None,
            id: model.clone(),
            slot: 50 + id,
            flags: material::MODEL,
            average: None,
            coverage: None,
            ..Default::default()
        });
        for k in 0..3 {
            manifest.visuals.slots.push(id);
            entities.push(json!({"id":format!("e-{id}-{k}"),"name":model,"components":{"Visual":{"kind":"model","asset":model,"translation":[k,0,0]}}}));
        }
    }
    let mut plan = Planner::new(&project(Value::Array(entities)), &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 128, None, |_| None);
    assert_eq!(plan.stats.submitted, 120);
    assert_eq!(plan.opaque.draws.len(), 40);
    assert_eq!(plan.shadow.draws.len(), 40);
    let mut seen = BTreeSet::new();
    for instance in plan.instances.iter().take(120) {
        assert!(seen.insert(instance.meta[0]));
        assert_eq!(instance.meta[2], 50 + (instance.meta[0] - 2000) / 3);
    }
}

#[test]
fn named_surface_albedo_reaches_primitive_and_model_proxies() {
    let p = project(
        json!([{"id":"pair","name":"Pair","components":{"Visual":{"parts":[
            {"kind":"box","material":"tile"},
            {"kind":"model","asset":"ornament","material":"tile"}
        ]}}}]),
    );
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    triangle(&mut manifest, &mut stream, "ornament");
    manifest.visuals.slots = vec![0, 1];
    manifest.visuals.models[1].pieces[0].material.average = [1., 0., 1.];
    manifest.materials.push(material::Layer {
        digest: None,
        detail_edge: None,
        virtual_edge: None,
        id: "tile".into(),
        slot: 12,
        flags: 0,
        average: Some([0.5, 0.25, 0.125]),
        coverage: None,
        ..Default::default()
    });
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| None);
    assert_eq!(plan.proxies.len(), 2);
    for b in plan.proxies.iter() {
        assert_eq!(b.albedo, [0.375, 0.1875, 0.09375, 0.]);
    }
}

#[test]
fn a_breaking_model_shows_its_whole_or_its_pieces_and_never_both() {
    use world::visual::Pieces;
    let p = project(json!([{"id":"wall","name":"Wall","components":{"Visual":{"kind":"model","asset":"wall","form":"whole",
        "parts":[{"kind":"model","asset":"pieces","form":"broken"},{"kind":"box","form":"whole"},{"kind":"sphere"}]}}}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "wall");
    triangle(&mut manifest, &mut stream, "box");
    triangle(&mut manifest, &mut stream, "sphere");
    manifest.visuals.slots = vec![0, 3, 1, 2];
    let first = stream.indices.len();
    for joint in 0..2 {
        for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
            stream.indices.push(stream.vertices.len() as u32);
            let mut v = ModelVertex::new(pos + Vec3::X * 3. * joint as f32, Vec3::Z, Vec2::ZERO);
            v.joints[0] = joint;
            stream.vertices.push(v);
        }
    }
    let mut model = Model { source: "pieces".into(), pieces: vec![Piece::measure(&stream, first).unwrap()], ..Default::default() };
    model.pieces[0].skin = Some(0);
    model.rig.nodes = vec![Node::default(), Node::default()];
    model.rig.skins.push(Skin { joints: vec![0, 1], inverse: vec![Mat4::IDENTITY.to_cols_array(); 2] });
    manifest.visuals.models.push(model);
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    // Compare the resident buffer to the ordinary contiguous upload after
    // *every* frame, including the last movement and the first settled pose.
    let mut reserved = Planner::new(&p, &manifest, &mut stream).unwrap();
    reserved.scenery.reserve(&mut reserved.roots, &manifest.visuals, 11).unwrap();
    let mut gpu = [Joint::zeroed(); 11];
    let mut writes = vec![];
    let mut state = Presentation::default();
    let mut lit = vec![];
    let mut look = |state: &Presentation, reset| {
        plan.extract(&manifest.visuals, &camera(), 0., reset, false, 32, None, |_| Some(state.clone()));
        reserved.extract(&manifest.visuals, &camera(), 0., reset, false, 32, None, |_| Some(state.clone()));
        assert!(reserved.joints.is_empty());
        assert_eq!(reserved.stats.skinned, plan.stats.skinned);
        assert_eq!(reserved.stats.logical_joints, plan.stats.logical_joints);
        assert_eq!(reserved.instances.len(), plan.instances.len());
        for (live, direct) in reserved.instances.iter().zip(&plan.instances) {
            let mut normalized = *live;
            if direct.meta[1] & JOINT_MASK != 0 {
                assert_eq!(live.meta[1] & JOINT_MASK, 10);
                normalized.meta[1] = (live.meta[1] & !JOINT_MASK) | (direct.meta[1] & JOINT_MASK);
            }
            assert_eq!(bytemuck::bytes_of(&normalized), bytemuck::bytes_of(direct));
        }
        assert_eq!(bytemuck::cast_slice::<_, u8>(&reserved.proxies), bytemuck::cast_slice::<_, u8>(&plan.proxies));
        if writes.len() == 5 {
            assert!(reserved.roots.iter().flat_map(|r| &r.parts).any(|p| p.debris.is_some() && p.rest.is_some()));
        }
        writes.push(reserved.scenery.count());
        reserved.scenery.send(0, |at, rows| {
            assert_eq!(at, 9);
            gpu[at..].copy_from_slice(rows);
        });
        if !plan.joints.is_empty() {
            assert_eq!(bytemuck::cast_slice::<_, u8>(&gpu[9..]), bytemuck::cast_slice::<_, u8>(&plan.joints));
        }
        let own = plan.opaque.pending.iter().map(|p| (p.reach, p.half)).collect::<Vec<_>>();
        lit.push((plan.proxies.iter().map(|b| (b.min, b.max, b.albedo)).collect::<Vec<_>>(), own));
        (plan.opaque.draws.iter().map(|d| d.instances.len()).sum::<usize>(), plan.stats.skinned, plan.joints.iter().map(|j| (j.previous, j.current)).collect::<Vec<_>>())
    };
    // The wall, its box and the sphere, which belongs to the whole like its parent.
    assert_eq!(look(&state, true), (3, 0, vec![]));
    let moved = Mat4::from_translation(vec3(0., 2., 0.));
    state.pieces = Some(Pieces { version: 1, joints: vec![Mat4::IDENTITY, moved].into() });
    let (n, skinned, joints) = look(&state, false);
    assert_eq!((n, skinned), (1, 1));
    assert_eq!(joints, [(Mat4::IDENTITY, Mat4::IDENTITY), (moved, moved)], "pieces that just appeared have not moved yet");
    let further = Mat4::from_translation(vec3(0., 5., 0.));
    state.pieces = Some(Pieces { version: 2, joints: vec![Mat4::ZERO, further].into() });
    let (_, _, joints) = look(&state, false);
    assert_eq!(joints[1], (moved, further));
    assert_eq!(joints[0].1, Mat4::ZERO);
    // They lie still, and all of the picture but their motion stays as it was.
    for _ in 0..4 {
        let (n, skinned, joints) = look(&state, false);
        assert_eq!((n, skinned), (1, 1));
        assert_eq!(joints, [(Mat4::ZERO, Mat4::ZERO), (further, further)]);
    }
    // One of them goes on after all.
    let last = Mat4::from_translation(vec3(4., 5., 0.));
    state.pieces = Some(Pieces { version: 3, joints: vec![Mat4::ZERO, last].into() });
    assert_eq!(look(&state, false).2[1], (further, last));
    // Put together again.
    state.pieces = None;
    assert_eq!(look(&state, false).0, 3);
    assert_eq!(writes, [0, 2, 2, 2, 0, 0, 0, 2, 0]);
    // The frames of the second version, and the one after them.
    assert!(lit[3..7].iter().all(|l| l.0 == lit[2].0 && l.1 == lit[2].1) && !lit[2].0.is_empty());
    assert_ne!(lit[7].0, lit[2].0);
}

#[test]
fn skin_occluders_follow_joints_and_mapped_emission_does_not_flood_probes() {
    let p = project(json!([{"id":"rig","name":"Rig","components":{
        "Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"lift"}
    }}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    manifest.visuals.slots = vec![0];
    manifest.materials.push(material::Layer {
        digest: None,
        detail_edge: None,
        virtual_edge: None,
        id: "emission".into(),
        slot: 3,
        flags: material::MODEL,
        average: None,
        coverage: None,
        ..Default::default()
    });
    for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
        stream.indices.push(stream.vertices.len() as u32);
        let mut vertex = ModelVertex::new(pos + Vec3::Y * 2., Vec3::Z, Vec2::ZERO);
        vertex.joints[0] = 1;
        stream.vertices.push(vertex);
    }
    let model = &mut manifest.visuals.models[0];
    let mut piece = Piece::measure(&stream, 0).unwrap();
    piece.skin = Some(0);
    piece.material.glow = [8., 4., 2.];
    piece.material.emissive_map = Some(3);
    piece.material.emissive_average = Some([0.05, 0.5, 0.3]);
    model.pieces[0] = piece;
    model.rig.nodes = vec![Node::default(), Node::default()];
    model.rig.skins.push(Skin {
        joints: vec![0, 1],
        inverse: vec![Mat4::IDENTITY.to_cols_array(); 2],
    });
    model.rig.clips.push(Clip {
        name: "lift".into(),
        length: 1.,
        channels: vec![Channel {
            node: 1,
            path: Path::Translation,
            curve: Curve::Linear,
            first: 0,
            count: 2,
        }],
    });
    stream.keys = vec![
        Key {
            time: 0.,
            value: [0.; 4],
        },
        Key {
            time: 1.,
            value: [0., 4., 0., 0.],
        },
    ];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let state = Presentation {
        clip: Some("lift".into()),
        seconds: 0.5,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.proxies.len(), 2);
    assert_eq!(plan.proxies[0].max[1], 1.);
    assert_eq!(plan.proxies[1].min[1], 4.);
    assert_eq!(plan.proxies[1].max[3], 2.);
    // The triangle covers half the envelope. Its emitted power is independent.
    // A negative red marks the box of a bone, which probes can see out of. Its
    // whole number is the same in every box of the model.
    let [red, green, blue, cover] = plan.proxies[1].albedo;
    assert!(red < -1. && red.trunc() == plan.proxies[0].albedo[0].trunc());
    assert!((red.fract() + 0.2).abs() < 1e-3);
    assert_eq!([green, blue, cover], [1., 0.3, -0.5]);
    assert_eq!(plan.instances[0].glow.truncate(), vec3(8., 4., 2.));
    let bright = plan.proxies[1].albedo;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(Presentation {
            emission: 0.5,
            ..state.clone()
        })
    });
    assert_eq!(plan.proxies[1].albedo[..3], bright[..3]);
    assert_eq!(plan.proxies[1].albedo, bright);
    assert_eq!(plan.proxies[1].max[3], 1.);
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 1, None, |_| {
        Some(state.clone())
    });
    assert_eq!(plan.proxies.len(), 1);
    assert_eq!(plan.proxies[0].min[1], 0.);
    assert_eq!(plan.proxies[0].max[1], 5.);
    assert!(plan.proxies[0].albedo[0] < 0.);
    assert!((plan.proxies[0].albedo[3] + 1. / 3.).abs() < 1e-6);
}

#[test]
fn compact_light_passes_between_raised_sections_of_large_skins() {
    let p = project(json!([{"id":"rig","name":"Rig","components":{
        "Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"lift"}
    }}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    manifest.visuals.slots = vec![0];
    for (v, x) in stream.vertices.iter_mut().zip([-5., 5., 0.]) {
        v.pos[0] = x;
    }
    for pos in [vec3(-5., 8., -4.), vec3(5., 8., -4.), vec3(0., 9., 4.)] {
        let mut vertex = ModelVertex::new(pos, Vec3::Y, Vec2::ZERO);
        vertex.joints[0] = 1;
        stream.indices.push(stream.vertices.len() as u32);
        stream.vertices.push(vertex);
    }
    let model = &mut manifest.visuals.models[0];
    model.pieces[0] = Piece::measure(&stream, 0).unwrap();
    model.pieces[0].skin = Some(0);
    model.rig.nodes = vec![Node::default(), Node::default()];
    model.rig.skins.push(Skin {
        joints: vec![0, 1],
        inverse: vec![Mat4::IDENTITY.to_cols_array(); 2],
    });
    model.rig.clips.push(Clip {
        name: "lift".into(),
        length: 1.,
        channels: vec![Channel {
            node: 1, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2,
        }],
    });
    stream.keys = vec![
        Key { time: 0., value: [0.; 4] },
        Key { time: 1., value: [0., 4., 0., 0.] },
    ];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let v = View { compact: true, ..camera() };
    plan.model_bias = 3.;
    // The middle of the air gap stays open as the top joint moves.
    for (frame, t) in [0., 0.25, 0.5, 0.5].into_iter().enumerate() {
        plan.extract(&manifest.visuals, &v, t, frame == 0, false, 2, None, |_| Some(Presentation {
            seconds: t, clip: Some("lift".into()), ..Default::default()
        }));
        assert_eq!(plan.proxies.len(), 2);
        assert_eq!(plan.proxies[0].max[1], 1.);
        assert_eq!(plan.proxies[1].min[1], 8. + t * 4.);
    }
    // A true shortage of room and a small model still use one box.
    for (limit, scale) in [(1, 1.), (10, 0.2)] {
        plan.extract(&manifest.visuals, &v, 0., true, false, limit, None, |_| Some(Presentation {
            scale: [scale; 3], clip: Some("lift".into()), ..Default::default()
        }));
        assert_eq!(plan.proxies.len(), 1);
    }
}

#[test]
fn cutout_threshold_and_actor_fade_are_independent() {
    let p = project(json!([{"id":"cutout","name":"Cutout","components":{
        "Driver":{},"Visual":{"kind":"model","asset":"leaf"}
    }}]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "leaf");
    manifest.visuals.slots = vec![0];
    let finish = &mut manifest.visuals.models[0].pieces[0].material;
    finish.cutoff = 0.3;
    finish.color[3] = 0.5;
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &camera(), 0., true, false, 10, None, |_| {
        Some(Presentation::default())
    });
    assert_eq!(plan.stats.submitted, 1);
    assert_eq!(plan.stats.transparent, 0);
    assert_eq!(plan.instances[0].glow.w, 0.6);
    assert_eq!(plan.instances[0].tint.w, 1.);
    let fade = Presentation {
        opacity: 0.75,
        ..Default::default()
    };
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(fade.clone())
    });
    assert_eq!(plan.stats.transparent, 1);
    assert_eq!(plan.instances[0].glow.w, 0.6);
    assert_eq!(plan.instances[0].tint.w, 0.75);
    manifest.visuals.models[0].pieces[0].material.cutoff = 0.7;
    plan.extract(&manifest.visuals, &camera(), 0., false, false, 10, None, |_| {
        Some(fade.clone())
    });
    assert_eq!(plan.stats.submitted, 0);
    assert!(plan.proxies.is_empty() && plan.instances.is_empty());
}
#[test]
fn coating_and_pane_keep_layer_references_and_gi_visibility() {
    let p = project(
        json!([{"id":"facade","name":"Facade","components":{"Visual":{"parts":[
            {"kind":"model","asset":"panel"},
            {"kind":"model","asset":"panel","shading":{"family":"clearcoat","roughness":0.2}},
            {"kind":"model","asset":"panel","shading":{"family":"standard"}}
        ]}}}]),
    );
    let mut m = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut m, &mut stream, "panel");
    m.visuals.slots = vec![0, 0, 0];
    m.visuals.models[0].pieces[0].material.shading = Some(world::shading::Shading {
        family: world::shading::Family::Glass,
        ..Default::default()
    });
    let mut plan = Planner::new(&p, &m, &mut stream).unwrap();
    plan.extract(&m.visuals, &camera(), 0., true, false, 12, None, |_| None);
    assert_eq!(plan.stats.transparent, 1);
    assert_eq!(plan.stats.families, [1, 1, 1, 0, 0, 0, 0, 0]);
    assert!(
        plan.instances
            .iter()
            .all(|v| unpack_primary_slot(v.meta[2], v.custom_mat[2]) == NO_LAYER
                && unpack_glow_slot(v.meta[3], v.custom_mat[2]) == NO_LAYER
                && v.meta[3] >> 8 == 0)
    );
    assert_eq!(
        plan.instances[plan.transparent.draws[0].instances.start as usize].meta[2] >> 8 & 7,
        2
    );
    assert_eq!(
        plan.proxies
            .iter()
            .filter(|b| b.albedo[3] < 0. && b.albedo[3] > -0.22)
            .count(),
        1
    );
    // Clear glass stays out of the shadow maps of the sun and of lamps. Tinted
    // glass covers a share of their texels, and in the compact profile it casts
    // a full shadow or none.
    let wide = crate::cascades::Frustum::from_clip(Mat4::orthographic_rh(-100., 100., -100., 100., -100., 100.));
    plan.sun_frustums = Some([wide; crate::cascades::CASCADES]);
    plan.shadow_keys = Some(vec![]);
    let mut cast = |color: f32, compact: bool| {
        m.visuals.models[0].pieces[0].material.color = [color, color, color, 1.];
        plan.forget();
        let view = View { compact, ..camera() };
        plan.extract(&m.visuals, &view, 0., true, false, 12, None, |_| None);
        let sun = plan.sun_static[0].pending.iter().map(|p| plan.objects[p.object as usize].tint.w).fold(1f32, f32::min);
        let lamps = plan.shadow.pending.iter().map(|p| plan.objects[p.object as usize].tint.w).fold(1f32, f32::min);
        assert_eq!(sun, lamps);
        (plan.sun_static_count[0], plan.shadow_keys.as_ref().unwrap().len(), sun)
    };
    assert_eq!(cast(1., false), (2, 2, 1.));
    let (sun, lamps, share) = cast(0.05, false);
    assert_eq!((sun, lamps), (3, 3));
    assert!(share > 0.6 && share < 0.8, "{share}");
    assert_eq!(cast(0.4, true), (2, 2, 1.));
    assert_eq!(cast(0.05, true), (3, 3, 1.));
}

#[path="visual_clock_tests.rs"]
mod shared_clocks;
#[test]
fn skin_region_preserves_solid_walls_but_does_not_fill_empty_space() {
    let quad = |region: &mut SkinRegion, p: Vec3, a: Vec3, b: Vec3| {
        region.add(p, p + a, p + b);
        region.add(p + b, p + a, p + a + b);
    };
    for scale in [0.125, 1., 32.] {
        let mut patch = SkinRegion::default();
        let dx = vec3(2. * scale, 0., 0.);
        let dy = vec3(0., 3. * scale, 0.);
        let dz = vec3(0., 0., scale);
        quad(&mut patch, Vec3::ZERO, dx, dy);
        assert_eq!(patch.coverage(), 1.);
        for (a, b, c) in [(dx, dy, dz), (dx, dz, dy), (dy, dz, dx)] {
            quad(&mut patch, c, b, a);
            quad(&mut patch, Vec3::ZERO, a, b);
        }
        assert_eq!(patch.coverage(), 1.);
        let mut pair = SkinRegion::default();
        quad(&mut pair, Vec3::ZERO, dx, dy);
        quad(&mut pair, 15. * dx, dx, -dy);
        assert_eq!(pair.coverage(), 1. / 16.);
        let mut empty = SkinRegion::default();
        empty.add(Vec3::ZERO, dx, dx);
        assert_eq!(empty.coverage(), 0.);
    }
    // Leaves with holes, in boxes. A wall stops what its texture does.
    use super::fill::Fill;
    let quad = |p: Vec3, a: Vec3, b: Vec3| [[p, p + a, p + b], [p + b, p + a, p + a + b]];
    let bounds = |t: &[[Vec3; 3]]| {
        let mut b = Bounds::default();
        t.iter().flatten().for_each(|&p| b.add(p));
        b
    };
    let fill = |t: &[[Vec3; 3]]| Fill::measure(&[bounds(t)], t.iter().copied())[0];
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.03, "{a} instead of {b}");
    let wall = quad(Vec3::ZERO, 3. * Vec3::X, 2. * Vec3::Y);
    for opaque in [0., 0.1, 0.3, 0.8, 1.] {
        assert_eq!(Fill::WALL.at(opaque), opaque);
        near(fill(&wall).at(opaque), opaque);
    }
    // One leaf across a cube fills it as far as its surface goes in that of the cube.
    near(fill(&quad(Vec3::ZERO, vec3(1., 0., 1.), Vec3::Y)).at(1.), 2_f32.sqrt() / 3.);
    // Leaves behind each other hide each other, and more so in one corner than all over the box.
    let stack = |size: f32| (0..8).flat_map(|i| quad(vec3(0., 0., i as f32 / 7.), size * Vec3::X, size * Vec3::Y)).collect::<Vec<_>>();
    let mut corner = stack(0.5);
    corner.extend(quad(Vec3::ZERO, 1e-3 * Vec3::X, Vec3::Y).into_iter().chain(quad(Vec3::ZERO, Vec3::X, 1e-3 * Vec3::Y)));
    let [all, some] = [stack(1.), corner].map(|t| fill(&t).at(0.5));
    assert!(some < 0.5 * all && all < 1., "{some} and {all}");
}

#[test]
fn compact_probes_split_broad_scenery_without_losing_the_global_budget() {
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "tile");
    let p = &mut manifest.visuals.models[0].pieces[0];
    p.min = [0.; 3];
    p.max = [179., 15., 182.];
    p.boxes = vec![[[0.; 3], [3., 4., 4.]], [[165., 1., 161.], p.max]];
    let v = Volume::bare(p);
    let room = |s| v.probe_budget(Mat4::from_scale(s), 0, 48);
    assert_eq!(room(Vec3::ONE), 48);
    assert_eq!(room(vec3(0.1, 1., 1.)), 0);
    assert_eq!(room(vec3(1., 0.1, 1.)), 0);
    assert_eq!(v.probe_budget(Mat4::from_rotation_y(1.4), 0, 48), 48);
    let mut cells = rest::Leaves::new(None, vec![], 2);
    cells.large_tile = true;
    assert!(cells.splits(46, room(Vec3::ONE)));
    assert!(!cells.splits(47, room(Vec3::ONE)));
    p.boxes.truncate(1);
    assert_eq!(Volume::bare(p).probe_budget(Mat4::IDENTITY, 0, 48), 0);
}
#[test]
fn compact_joint_choice_leaves_room_for_supports_outside_a_large_body() {
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "rig");
    let model = &mut manifest.visuals.models[0];
    model.pieces[0].skin = Some(0);
    model.rig.nodes = (0..8).map(|_| Node::default()).collect();
    model.rig.skins.push(Skin {
        joints: (0..8).collect(),
        inverse: vec![Mat4::IDENTITY.to_cols_array(); 8],
    });
    let piece = &model.pieces[0];
    let mut v = Volume::new(piece, &stream, model);
    // A broad body, a large contained turret, four feet, and two small
    // extremities. The four feet deserve the remaining slots.
    for (i, (x, y, length)) in [(0., 8., 10.), (0., 8., 7.), (-9., 0., 3.), (-3., 0., 3.),
        (3., 0., 3.), (9., 0., 3.), (15., 3., 2.), (19., 3., 2.)].into_iter().enumerate()
    {
        for p in [vec3(x - length, y, 0.), vec3(x + length, y, 0.), vec3(x, y, length)] {
            let mut vertex = ModelVertex::new(p, Vec3::Y, Vec2::ZERO);
            vertex.joints[0] = i as _;
            stream.indices.push(stream.vertices.len() as u32);
            stream.vertices.push(vertex);
        }
    }
    v.include_skin(piece, &stream, model, [3, 24]);
    assert_eq!(v.occluders.len(), 8);
    assert_eq!(v.compact_occluders.iter().map(|b| b.0).collect::<Vec<_>>(), [0, 2, 3, 4, 5]);
    v.include_skin(piece, &stream, model, [3, 6]);
    assert_eq!(v.compact_occluders.len(), 1);
}

#[test]
fn skinned_proxy_coverage_tracks_detail_without_losing_coarse_culling_bounds() {
    let mut m = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut m, &mut stream, "beam");
    let model = &mut m.visuals.models[0];
    model.rig.nodes = vec![Node::default()];
    model.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    model.pieces[0].skin = Some(0);
    let piece = &model.pieces[0];
    let mut volume = Volume::new(piece, &stream, model);
    assert_eq!(volume.coverage, 0.5);
    let previous = volume.bones[0].1;
    for x in [0., 15.] {
        for pos in [Vec3::ZERO, Vec3::X, Vec3::Y] {
            stream.indices.push(stream.vertices.len() as u32);
            stream.vertices.push(ModelVertex::new(
                pos + x * Vec3::X, Vec3::Z, Vec2::ZERO
            ));
        }
    }
    volume.include_skin(piece, &stream, model, [3, 6]);
    assert_eq!(volume.coverage, 1. / 16.);
    assert_eq!(volume.occluders.len(), 1);
    assert_eq!(volume.occluders[0].2, volume.coverage);
    assert_eq!(volume.bones[0].1.lo, previous.lo);
    assert_eq!(volume.bones[0].1.hi, vec3(16., 1., 0.));
}

/// Every change by hand made the whole scene anew, with all of its meshes and textures.
#[test]
fn an_object_is_held_and_placed_anew_in_the_scene_that_is_there() {
    let desk = |x: f32, color: &str| project(json!([
        {"id":"desk","name":"Desk","components":{"Transform":{"translation":[x,0,0]},"Visual":{"kind":"model","asset":"desk","color":color}}},
        {"id":"lamp","name":"Lamp","parent":"desk","components":{"Transform":{"translation":[1,1,0]},"Visual":{"kind":"model","asset":"desk"}}},
        {"id":"tree","name":"Tree","components":{"Transform":{"translation":[-2,0,0]},"Visual":{"kind":"model","asset":"desk"}}}
    ]));
    let p = desk(2., "#ffffff");
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "desk");
    m.visuals.slots = vec![0; 3];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let library = plan.trace(&m.visuals, &art::trace::Cooked::default(), &g, crate::traced::VISUAL_ROWS);
    let mut mesh = crate::traced::assemble(&[&library], 0);
    let mut time = 0.;
    // Where the pieces are drawn, where rays meet them, and whether the traced scene heard anything.
    let mut look = |plan: &mut Planner| {
        time += 0.1;
        plan.extract(&m.visuals, &camera(), time, false, false, 128, None, |_| None);
        let heard = mesh.refit_instances(0, &plan.traced_updates).is_some();
        plan.traced_sent += 1;
        let mut drawn: Vec<_> = plan.objects.iter().map(|o| o.current[0].w).collect();
        let mut traced: Vec<_> = mesh.placed.iter().filter(|p| p.active).map(|p| p.world.w_axis.x).collect();
        drawn.sort_by(f32::total_cmp);
        traced.sort_by(f32::total_cmp);
        (drawn, traced, heard)
    };
    let at = |x: f32| vec![-2., x, x + 1.];
    assert_eq!(look(&mut plan), (at(2.), at(2.), false));

    // What hangs on the object follows the hand, and rays meet both there.
    let held = |x: f32| [placed::HeldPose { id: "desk".into(), asset: None, translation: [x, 0., 0.], rotation: [0., 0., 0., 1.], scale: [1.; 3] }];
    for x in [3., 4.] {
        plan.hold(&p, &m, &held(x));
        assert_eq!(look(&mut plan), (at(x), at(x), true));
    }
    plan.hold(&p, &m, &held(4.));
    assert!(!look(&mut plan).2, "a hand that rests costs the traced scene nothing");
    plan.hold(&p, &m, &[]);
    assert_eq!(look(&mut plan), (at(2.), at(2.), true), "nothing was written");

    // A new one stands beside them as long as the hand has it. Whoever looks for what is under the
    // mouse sees through it.
    let new = |x: f32, asset: &str| [placed::HeldPose { id: "+1".into(), asset: Some(asset.into()), translation: [x, 0., 0.], rotation: [0., 0., 0., 1.], scale: [1.; 3] }];
    for x in [5., 6.] {
        plan.hold(&p, &m, &new(x, "desk"));
        let mut all = at(2.);
        all.push(x);
        assert_eq!(look(&mut plan), (all, at(2.), false));
        let runs = plan.opaque.draws.iter().flat_map(|d| plan.own(d.instances.clone())).map(|r| r.len()).sum::<usize>();
        assert_eq!((runs, plan.guests()), (3, 1));
    }
    plan.hold(&p, &m, &new(6., "sofa"));
    assert_eq!(look(&mut plan).0, at(2.), "the scene has not loaded a sofa");
    plan.hold(&p, &m, &new(6., "desk"));

    // The project has it there now.
    let next = desk(4., "#ff0000");
    let change = world::rearranged::Rearranged::between(&p, &next).unwrap();
    plan.hold(&p, &m, &held(4.));
    look(&mut plan);
    let told = plan.rearrange(&next, &m, &change.changed.union(&change.moved).cloned().collect()).unwrap().unwrap();
    assert_eq!(told.len(), 2);
    assert!(told.iter().any(|t| t.world.unwrap().w_axis.x == 4. && t.tint.y < 0.01));
    assert_eq!((plan.guests(), plan.roots.len()), (0, 3));
    plan.hold(&next, &m, &[]);
    assert_eq!(look(&mut plan).0, at(4.));
    assert!(plan.objects.iter().all(|o| o.current == o.previous), "nothing flew there");
    assert_eq!(look(&mut plan), (at(4.), at(4.), false));
    let fresh = Planner::new(&next, &m, &mut g).unwrap();
    for (a, b) in plan.roots.iter().zip(&fresh.roots) {
        assert_eq!((a.fallback, a.relative, a.parts[0].local), (b.fallback, b.relative, b.parts[0].local));
        assert_eq!(a.parts[0].finish.color, b.parts[0].finish.color);
    }

    // What takes another scene is refused, and nothing has changed then.
    let mut other = desk(9., "#ff0000");
    other.scene.entities[1].components.visual.as_mut().unwrap().opacity = 0.5;
    assert!(plan.rearrange(&other, &m, &["desk".to_string(), "lamp".to_string()].into()).unwrap().is_none());
    assert_eq!(look(&mut plan).0, at(4.));
}

/// A house whose door can swing was left to a few coarse boxes, and the light
/// around them drew a dark patch on its roof.
#[test]
fn the_parts_of_a_model_with_nodes_are_traced_each_where_its_node_is() {
    let p = project(json!([
        {"id":"house","name":"House","components":{"Transform":{"translation":[10,0,0]},"Visual":{"kind":"model","asset":"house"}}},
        {"id":"leaf","name":"Leaf","components":{"Driver":{},"Visual":{"kind":"model","asset":"house"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "house");
    triangle(&mut m, &mut g, "door");
    let door = m.visuals.models.pop().unwrap();
    let model = &mut m.visuals.models[0];
    model.pieces.extend(door.pieces);
    model.pieces.iter_mut().enumerate().for_each(|(i, p)| p.node = Some(i));
    model.rig.nodes = vec![Node { name: "walls".into(), ..Default::default() }, Node { name: "door".into(), parent: Some(0), ..Default::default() }];
    model.rig.nodes[1].rest.translation = [0., 0., 3.];
    let channels = vec![Channel { node: 1, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 }];
    model.rig.clips.push(Clip { name: "slide".into(), length: 1., channels });
    g.keys = vec![Key { time: 0., value: [0., 0., 3., 0.] }, Key { time: 1., value: [0., 0., 5., 0.] }];
    m.visuals.slots = vec![0, 0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let library = plan.trace(&m.visuals, &art::trace::Cooked::default(), &g, crate::traced::VISUAL_ROWS);
    // One tree for the walls, one for the door, and one for both while the door is shut.
    assert_eq!((library.instances.len(), library.models.len()), (6, 3));
    // The cooker plans the same trees.
    let mut base = scene::Geometry { visuals: std::mem::take(&mut g), ..Default::default() };
    let cooked = art::trace::cook(&p, &m.visuals, &mut base);
    let g = base.visuals;
    assert_eq!(plan.trace(&m.visuals, &cooked, &g, crate::traced::VISUAL_ROWS).cooked, 3);

    let mut mesh = crate::traced::assemble(&[&library], 0);
    let places = |mesh: &crate::traced::Mesh| {
        let mut all: Vec<_> = mesh.placed.iter().filter(|p| p.active).map(|p| p.world.w_axis.truncate().to_array()).collect();
        all.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
        all
    };
    // Whether the boxes of each actor give way to triangles.
    let covered = |plan: &Planner| {
        plan.roots.iter().map(|r| plan.proxies.iter().filter(|b| b.min[3] == r.tag as f32).map(|b| b.max[3] < 0.).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    plan.extract(&m.visuals, &camera(), 0., true, true, 128, None, |_| None);
    assert!(mesh.refit_instances(0, &plan.traced_updates).is_some());
    assert_eq!(places(&mesh), [[0., 0., 0.], [10., 0., 0.]]);
    assert_eq!(covered(&plan), [[true, true], [true, true]]);
    plan.traced_sent += 1;
    // One that shows the door alone leaves its walls out of the light.
    let door = Presentation { section_mask: 2, translation: [5., 0., 0.], ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0.1, false, false, 128, None, |id| (id == "leaf").then(|| door.clone()));
    assert!(mesh.refit_instances(0, &plan.traced_updates).is_some());
    assert_eq!(places(&mesh), [[5., 0., 3.], [10., 0., 0.]]);
    assert_eq!(covered(&plan), [vec![true, true], vec![true]]);
    // At rest nothing is told again.
    plan.traced_sent += 1;
    for t in [0.2, 0.3] {
        plan.extract(&m.visuals, &camera(), t, false, false, 128, None, |id| (id == "leaf").then(|| door.clone()));
    }
    assert!(plan.traced_updates.is_empty());
    // A clip slides the door in every frame, though the actor itself stays.
    for (t, z) in [(0.25, 3.5), (0.5, 4.), (0.75, 4.5)] {
        let slides = Presentation { clip: Some("slide".into()), seconds: t, ..door.clone() };
        plan.extract(&m.visuals, &camera(), 0.4 + t, false, false, 128, None, |id| (id == "leaf").then(|| slides.clone()));
        plan.traced_sent += 1;
        assert!(mesh.refit_instances(0, &plan.traced_updates).is_some(), "the door stays behind at {t}");
        assert_eq!(places(&mesh)[0], [5., 0., z]);
    }

    // Far away the door follows in every fourth frame, and comes to rest where it stops.
    let far = |t: f32| Presentation { clip: Some("slide".into()), seconds: t, translation: [5., 0., -200.], ..Default::default() };
    let mut told = vec![];
    for k in 0..16 {
        let at = far((k as f32 * 0.05).min(0.5));
        plan.extract(&m.visuals, &camera(), 2. + k as f32 * 0.1, false, false, 128, None, |id| (id == "leaf").then(|| at.clone()));
        told.push(mesh.refit_instances(0, &plan.traced_updates).is_some());
        plan.traced_sent += 1;
    }
    let count = told[1..].iter().filter(|t| **t).count();
    assert!((2..5).contains(&count), "{told:?}");
    assert!(places(&mesh).contains(&[5., 0., -196.]), "{:?}", places(&mesh));

    // With room for some of the nodes only, the others keep their boxes.
    let trees: usize = library.models[..2].iter().map(|m| m.rows.len()).sum();
    let short = plan.trace(&m.visuals, &art::trace::Cooked::default(), &g, trees + 3 * art::trace::INSTANCE_ROWS);
    assert_eq!(short.instances.len(), 3);
    plan.extract(&m.visuals, &camera(), 2., true, false, 128, None, |_| None);
    let mut mesh = crate::traced::assemble(&[&short], 0);
    assert!(mesh.refit_instances(0, &plan.traced_updates).is_some());
    let boxes = covered(&plan).concat();
    assert_eq!((boxes.len(), boxes.iter().filter(|c| **c).count()), (4, places(&mesh).len()));
    assert_eq!(places(&mesh).len(), 3);
}

/// Rays walk one tree for a house while all its parts are at rest. A door that
/// a clip swings and a hatch that a game poses must never stay behind in it.
#[test]
fn parts_that_stay_share_a_tree_until_a_game_poses_one() {
    let p = project(json!([
        {"id":"fixed","name":"Fixed","components":{"Transform":{"translation":[20,0,0]},"Visual":{"kind":"model","asset":"house"}}},
        {"id":"house","name":"House","components":{"Driver":{},"Visual":{"kind":"model","asset":"house"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    for name in ["house", "roof", "hatch", "door", "bell"] {
        triangle(&mut m, &mut g, name);
    }
    let pieces: Vec<_> = m.visuals.models.drain(1..).flat_map(|m| m.pieces).collect();
    let model = &mut m.visuals.models[0];
    model.pieces.extend(pieces);
    model.pieces.iter_mut().enumerate().for_each(|(i, p)| p.node = Some(i));
    let node = |name: &str, parent, x| {
        let mut n = Node { name: name.into(), parent, ..Default::default() };
        n.rest.translation = [x, 0., 0.];
        n
    };
    // The bell hangs on the door.
    model.rig.nodes = vec![node("walls", None, 0.), node("roof", Some(0), 1.), node("hatch", Some(1), 1.), node("door", Some(0), 3.), node("bell", Some(3), 1.)];
    let track = |node, first| Channel { node, path: Path::Translation, curve: Curve::Linear, first, count: 2 };
    // The clip has keys for the roof as well, which leave it at rest.
    model.rig.clips.push(Clip { name: "open".into(), length: 1., channels: vec![track(3, 0), track(1, 2)] });
    let key = |time, x| Key { time, value: [x, 0., 0., 0.] };
    g.keys = vec![key(0., 3.), key(1., 5.), key(0., 1.), key(1., 1.)];
    assert_eq!(model.rig.moved_by_clips(&g.keys), [false, false, false, true, true]);
    m.visuals.slots = vec![0, 0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let mut base = scene::Geometry { visuals: std::mem::take(&mut g), ..Default::default() };
    base.visuals.keys = vec![key(0., 3.), key(1., 5.), key(0., 1.), key(1., 1.)];
    let cooked = art::trace::cook(&p, &m.visuals, &mut base);
    let g = base.visuals;
    let library = plan.trace(&m.visuals, &cooked, &g, crate::traced::VISUAL_ROWS);
    // Both houses have a tree of everything, one of what no clip moves, the
    // door and the bell. The one that a game can pose keeps walls, roof and
    // hatch ready apart. All are cooked.
    assert_eq!((library.models.len(), library.cooked, library.instances.len()), (7, 7, 2 * 4 + 3));
    let mut mesh = crate::traced::assemble(&[&library], 0);
    let mut frame = |plan: &mut Planner, t: f32, state: Presentation| {
        plan.extract(&m.visuals, &camera(), t, t == 0., false, 128, None, |id| (id == "house").then(|| state.clone()));
        plan.traced_sent += 1;
        mesh.refit_instances(0, &plan.traced_updates);
        // Every piece is met where it is drawn, by a ray that looks straight at it.
        let rows = &mesh.rows;
        for root in &plan.roots {
            let part = &root.parts[0];
            for (i, place) in part.previous.iter().enumerate() {
                let point = place.transform_point3(vec3(0.2, 0.2, 0.));
                let up = place.transform_vector3(Vec3::Z) * 0.5;
                let hit = art::trace::trace(rows, 0, mesh.tree as usize, point + up, -2. * up, 1e-3, 1.);
                assert!(hit.is_some_and(|h| (h.t - 0.5).abs() < 1e-3 && h.tag == root.tag), "piece {i} of {} at {t}", root.id);
            }
        }
        assert!(plan.proxies.iter().all(|b| b.max[3] < 0.), "a box stands beside the triangles");
        mesh.placed.iter().filter(|p| p.active).count()
    };
    let at = |clip: Option<&str>, seconds| Presentation { clip: clip.map(Into::into), seconds, ..Default::default() };
    assert_eq!(frame(&mut plan, 0., at(None, 0.)), 2);
    assert_eq!(frame(&mut plan, 0.1, at(Some("open"), 0.5)), 1 + 3);
    assert_eq!(frame(&mut plan, 0.15, at(Some("open"), 0.)), 2);
    // A game turns the hatch by name. The house falls apart into its nodes.
    let look = world::visual::Look { node: "hatch".into(), target: [2., 9., 0.], ..Default::default() };
    let posed = Presentation { animation: Some(world::visual::Animation { look: vec![look], ..Default::default() }), ..at(Some("open"), 0.5) };
    assert_eq!(frame(&mut plan, 0.2, posed.clone()), 1 + 5);
    let house = &plan.roots[1].parts[0];
    assert!(!house.previous[2].abs_diff_eq(Mat4::from_translation(Vec3::X * 2.), 0.1), "the hatch did not turn");
    assert_eq!(frame(&mut plan, 0.3, at(None, 0.)), 2);
    assert_eq!(frame(&mut plan, 0.4, Presentation { clip: None, ..posed }), 1 + 5);

    // Without room for the spare trees a posed house goes back to its boxes.
    let trees: usize = library.models[..3].iter().map(|m| m.rows.len()).sum();
    let short = plan.trace(&m.visuals, &cooked, &g, trees + 6 * art::trace::INSTANCE_ROWS);
    assert_eq!((short.models.len(), short.instances.len()), (3, 6));
}

/// Placements that move in a tree are met as in a new one.
#[test]
fn a_refitted_instance_tree_answers_like_a_new_one() {
    let mut library = crate::traced::Library::new(100_000);
    let corner = |x, y| vec3(x, y, 0.);
    let model = library.model(&[art::trace::Triangle { points: [corner(-1., -1.), corner(1., -1.), corner(0., 1.)], albedo: Vec3::splat(0.5), emission: 0., two_sided: true }], None).unwrap();
    let spin = |i: usize, t: f32| Mat4::from_rotation_translation(Quat::from_rotation_y(i as f32 + t), vec3((i % 20) as f32 * 3. + t.sin(), (i / 20) as f32 * 3., (i as f32 + t).cos()));
    for i in 0..400 {
        library.place_instance(model, spin(i, 0.), Vec3::ONE, 0., 2000 + i as u32, true, true).unwrap();
    }
    let mut mesh = crate::traced::assemble(&[&library], 0);
    let mut met = 0;
    for step in 1..6 {
        let t = step as f32 * 0.3;
        // Every other one moves, and in the end one hides.
        let updates: Vec<_> = (0..400)
            .filter(|i| i % 2 == 0)
            .map(|slot| crate::traced::DynamicUpdate { slot, world: spin(slot, t), tint: Vec3::ONE, emission: 0., active: step < 5 || slot != 42 })
            .collect();
        assert!(mesh.refit_instances(0, &updates).is_some());
        let mut fresh = crate::traced::assemble(&[&library], 0);
        let all: Vec<_> = mesh.placed.iter().enumerate().map(|(slot, p)| crate::traced::DynamicUpdate { slot, world: p.world, tint: p.tint, emission: p.emission, active: p.active }).collect();
        fresh.refit_instances(0, &all);
        for i in 0..400 {
            let from = vec3((i % 20) as f32 * 3. + 0.1, (i / 20) as f32 * 3., 9.);
            let hit = |m: &crate::traced::Mesh| art::trace::trace(&m.rows, 0, m.tree as usize, from, vec3(0.02, 0.01, -1.).normalize(), 1e-3, 50.).map(|h| (h.tag, h.t));
            assert_eq!(hit(&mesh), hit(&fresh), "ray {i} in step {step}");
            met += usize::from(hit(&mesh).is_some());
        }
    }
    assert!(met > 500, "{met}");
}

#[test]
fn static_opaque_parts_are_traced_and_flag_their_proxies() {
    let p = project(json!([
        {"id":"still","name":"Still","components":{"Visual":{"kind":"model","asset":"shape","color":"#ff0000"}}},
        {"id":"staticBody","name":"StaticBody","components":{"Body":{"kind":"static","shape":{"type":"box","halfExtents":[1,1,1]}},"Visual":{"kind":"model","asset":"shape","color":"#00ff00"}}},
        {"id":"driven","name":"Driven","components":{"Driver":{},"Visual":{"kind":"model","asset":"shape"}}},
        {"id":"glass","name":"Glass","components":{"Visual":{"kind":"model","asset":"shape","opacity":0.5}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    m.visuals.slots = vec![0, 0, 0, 0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let none = art::trace::Cooked::default();
    let library = plan.trace(&m.visuals, &none, &g, crate::traced::VISUAL_ROWS);
    // Three instances sharing ONE resident model BLAS: pure static, static-body, and rigid driven.
    // Only glass (opacity < 1) stays box-proxy-only.
    assert_eq!((library.instances.len(), library.models.len(), library.cooked), (3, 1, 0));
    assert!(!library.instances[0].dynamic && !library.instances[1].dynamic && library.instances[2].dynamic);
    let flags: Vec<_> = plan.roots.iter().map(|r| r.parts[0].traced.clone()).collect();
    assert_eq!(flags, [vec![true], vec![true], vec![true], vec![false]]);
    assert_eq!(plan.trace(&m.visuals, &none, &g, 0).instances.len(), 0);
    // The cooker ships the shape of the fixed part's tree, and the planner
    // fits it once and shares it across static, static-body, and driven instances.
    let mut base = scene::Geometry { visuals: std::mem::take(&mut g), ..Default::default() };
    let cooked = art::trace::cook(&p, &m.visuals, &mut base);
    assert_eq!(cooked.models.iter().map(|c| (c.slot, c.imported, c.pieces.clone())).collect::<Vec<_>>(), [(0, true, vec![true])]);
    let g = base.visuals;
    let fitted = plan.trace(&m.visuals, &cooked, &g, crate::traced::VISUAL_ROWS);
    assert_eq!((fitted.cooked, fitted.models.len(), fitted.instances.len(), fitted.models[0].rows.clone()), (1, 1, 3, library.models[0].rows.clone()));
    plan.extract(&m.visuals, &camera(), 0., true, true, 128, None, |_| None);
    let glass = plan.roots.iter().find(|r| r.id == "glass").unwrap().tag as f32;
    let glows: Vec<_> = plan.proxies.iter().map(|b| (b.min[3] != glass, b.max[3] < 0.)).collect();
    assert!(!glows.is_empty() && glows.iter().all(|&(traced, flagged)| traced == flagged));
    // Static-body and driven parts both emit dynamic updates so moves/hides/fades refit TLAS.
    assert_eq!(plan.traced_updates.len(), 2);

    // Moving, fading, and hiding the driven part updates TLAS and unmasks its box proxy cleanly.
    let mut mesh = crate::traced::assemble(&[&fitted], 64);
    let moved = Presentation { translation: [4., 0., 0.], ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0.1, false, false, 128, None, |id| (id == "driven").then(|| moved.clone()));
    assert!(mesh.refit_instances(64, &plan.traced_updates).is_some());
    assert!(mesh.placed[2].active && (mesh.placed[2].world.w_axis.x - 4.).abs() < 1e-4);

    // Fading semi-transparent deactivates the opaque traced instance and unmasks its box proxy!
    let faded = Presentation { translation: [4., 0., 0.], opacity: 0.6, ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0.2, false, false, 128, None, |id| (id == "driven").then(|| faded.clone()));
    let driven_tag = plan.roots.iter().find(|r| r.id == "driven").unwrap().tag as f32;
    let driven_proxy = plan.proxies.iter().find(|b| b.min[3] == driven_tag).unwrap();
    assert!(driven_proxy.max[3] >= 0., "fading rigid prop must unmask its box proxy");
    assert!(mesh.refit_instances(64, &plan.traced_updates).is_some());
    assert!(!mesh.placed[2].active, "fading rigid prop must deactivate its traced TLAS instance");

    // Hiding completely also emits an inactive DynamicUpdate without dropping slot alignment.
    let hidden = Presentation { visible: false, ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0.3, false, false, 128, None, |id| (id == "driven").then(|| hidden.clone()));
    assert!(plan.traced_updates.iter().any(|u| u.slot == 2 && !u.active));

    // What stays as it is repeats itself until a list has reached the traced scene.
    let mut told = |state: &Presentation, reached: bool| {
        plan.extract(&m.visuals, &camera(), 0.4, false, false, 128, None, |id| (id == "driven").then(|| state.clone()));
        plan.traced_sent += u64::from(reached);
        plan.traced_updates.iter().map(|u| (u.slot, u.active)).collect::<Vec<_>>()
    };
    for (state, active) in [(&hidden, false), (&moved, true), (&faded, false), (&moved, true), (&hidden, false)] {
        for reached in [false, false, true] {
            assert!(told(state, reached).contains(&(2, active)));
        }
        // An actor that shows itself comes to rest in its second frame.
        assert_eq!(told(state, true), [], "at rest as {active}");
        assert_eq!(told(state, true), []);
    }
}

/// Vertex colours tint the boxes that stand for a model as they tint its
/// triangles. A program that blends with what lies behind it, whose vertices
/// may carry masks, neither returns light nor stops it.
#[test]
fn bounced_light_takes_paint_from_vertices_and_passes_through_blended_programs() {
    let mut p = project(json!([
        {"id":"wall","name":"Wall","components":{"Visual":{"kind":"model","asset":"shape","material":"paint"}}},
        {"id":"haze","name":"Haze","components":{"Visual":{"kind":"model","asset":"shape","material":"haze"}}},
        {"id":"lit","name":"Lit","components":{"Visual":{"kind":"model","asset":"shape","material":"haze","emission":2}}}
    ]));
    let program = |blend| world::materials::MaterialAsset {
        blend,
        surface: Some("var o = oe_surface(p); return o;".into()),
        ..Default::default()
    };
    p.materials.insert("paint".into(), program(world::materials::BlendMode::Opaque));
    p.materials.insert("haze".into(), program(world::materials::BlendMode::Translucent));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    // One corner in three is black: the mean is taken in linear light.
    for (v, c) in g.vertices.iter_mut().zip([[128, 64, 0, 255], [128, 64, 0, 255], [0, 0, 0, 255]]) {
        v.color = c;
    }
    m.visuals.slots = vec![0, 0, 0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let library = plan.trace(&m.visuals, &art::trace::Cooked::default(), &g, crate::traced::VISUAL_ROWS);
    assert_eq!(library.instances.len(), 1);
    assert_eq!(plan.roots.iter().map(|r| r.parts[0].traced[0]).collect::<Vec<_>>(), [true, false, false]);
    plan.extract(&m.visuals, &camera(), 0., true, true, 128, None, |_| None);
    let tag = |id: &str| plan.roots.iter().find(|r| r.id == id).unwrap().tag as f32;
    let boxes = |id: &str| plan.proxies.iter().filter(|b| b.min[3] == tag(id)).collect::<Vec<_>>();
    let [wall] = boxes("wall")[..] else { panic!("one box stands for the wall") };
    let want = vec3(128., 64., 0.) / 255.;
    let got = Vec3::from_slice(&wall.albedo);
    assert!(got.distance(want * want * 2. / 3.) < 1e-4, "{got}");
    assert!(boxes("haze").is_empty());
    // One that glows still lights what is around it.
    assert_eq!(boxes("lit").len(), 1);
    let mut base = scene::Geometry { visuals: g, ..Default::default() };
    p.scene.entities.remove(0);
    m.visuals.slots = vec![0, 0];
    assert!(art::trace::cook(&p, &m.visuals, &mut base).models.is_empty());
}

#[test]
fn procedural_proxy_albedo_replaces_vertex_paint_without_tinting_visible_instances() {
    let mut p = project(json!([
        {"id":"road","name":"Road","components":{"Visual":{"kind":"model","asset":"shape","material":"paint"}}}
    ]));
    p.materials.insert("paint".into(), world::materials::MaterialAsset {
        surface: Some("var o = oe_surface(p); o.base = vec3f(.32, .41, .52); return o;".into()),
        ..Default::default()
    });
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "shape");
    for v in &mut g.vertices {
        v.color = [12, 24, 48, 255];
    }
    m.visuals.slots = vec![0];
    let rgb = [0.32, 0.41, 0.52];
    m.visuals.models[0].pieces[0].material.proxy_albedo = Some(rgb);
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    plan.extract(&m.visuals, &camera(), 0., true, false, 128, None, |_| None);
    assert_eq!(plan.proxies.len(), 1);
    assert_eq!(plan.proxies[0].albedo[..3], rgb);
    assert_eq!(plan.instances[0].tint.truncate(), Vec3::ONE);
}

#[test]
fn textured_traced_models_enrich_triangle_albedo_per_uv_region() {
    let p = project(json!([
        {"id":"wall","name":"Wall","components":{"Visual":{"kind":"model","asset":"wall"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    // Two triangles in one piece: left half UV=(0.25,0.5), right half UV=(0.75,0.5).
    for (x0, x1, u0, u1) in [(-1f32, 0., 0.1, 0.4), (0., 1., 0.6, 0.9)] {
        for (pos, uv) in [
            (vec3(x0, 0., 0.), vec2(u0, 0.2)),
            (vec3(x1, 0., 0.), vec2(u1, 0.2)),
            (vec3((x0 + x1) * 0.5, 1., 0.), vec2((u0 + u1) * 0.5, 0.8)),
        ] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos, Vec3::Z, uv));
        }
    }
    let mut piece = Piece::measure(&g, 0).unwrap();
    piece.material.texture = Some(7);
    piece.material.average = [0.5, 0.5, 0.5];
    m.visuals.models.push(Model { source: "wall".into(), pieces: vec![piece], ..Default::default() });
    m.materials.push(material::Layer { id: "split".into(), slot: 7, flags: material::MODEL, average: Some([0.5, 0.5, 0.5]), ..Default::default() });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let lib = plan.trace(&m.visuals, &art::trace::Cooked::default(), &g, crate::traced::VISUAL_ROWS);
    let mut mesh = crate::traced::assemble(&[&lib], 0);
    assert_eq!(mesh.surfaces.len(), 2);
    // Feed a 4x4 texture: left columns pure red, right columns pure blue.
    let mut rgba = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..4 {
            let i = (y * 4 + x) * 4;
            if x < 2 { rgba[i] = 255; } else { rgba[i + 2] = 255; }
            rgba[i + 3] = 255;
        }
    }
    let mut cache = crate::traced::SurfaceAlbedoCache::default();
    assert!(cache.insert_rgba(7, 4, &rgba));
    assert_eq!(mesh.apply_albedo_cache(&cache), 2);
    assert_eq!(mesh.textured_triangles, 2);
    let left_hit = art::trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(-0.5, 0.3, 2.), Vec3::NEG_Z, 1e-3, 10.).unwrap();
    let right_hit = art::trace::trace(&mesh.rows, 0, mesh.tree as usize, vec3(0.5, 0.3, 2.), Vec3::NEG_Z, 1e-3, 10.).unwrap();
    assert!(left_hit.albedo.x > 0.7 && left_hit.albedo.z < 0.1, "left UV triangle should bounce red: {:?}", left_hit.albedo);
    assert!(right_hit.albedo.z > 0.7 && right_hit.albedo.x < 0.1, "right UV triangle should bounce blue: {:?}", right_hit.albedo);
}

#[test]
fn chunked_static_model_culls_sky_view_shadows_and_material_demand_and_sorts_front_to_back() {
    let p = project(json!([
        {"id":"village","name":"Village","components":{"Visual":{"kind":"model","asset":"village"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    let mut pieces = Vec::new();
    // Place 4 textured opaque ground chunks in far-to-near order to prove
    // front-to-back sorting actively reorders draws:
    //  0: far-front   (z = -180, beyond close shadow range 75 m)
    //  1: mid-front   (z = -50)
    //  2: near-front  (z = -15)
    //  3: behind-cam  (z = +40)
    for (idx, z) in [-180.0f32, -50.0, -15.0, 40.0].into_iter().enumerate() {
        let first = g.indices.len();
        let x0 = idx as f32 * 0.1;
        for pos in [
            vec3(-5. + x0, 0., z - 5.),
            vec3(5. + x0, 0., z - 5.),
            vec3(0. + x0, 0.2, z + 5.),
        ] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos, Vec3::Y, Vec2::ZERO));
        }
        let mut piece = Piece::measure(&g, first).unwrap();
        piece.material.texture = Some(0);
        pieces.push(piece);
    }
    m.materials.push(material::Layer {
        id: "stone".into(),
        slot: 0,
        flags: material::MODEL,
        ..Default::default()
    });
    m.visuals.models.push(Model {
        source: "village".into(),
        pieces,
        ..Default::default()
    });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    // 1. Looking straight up at empty sky from y = 2: 0 forward draws, 0 material demand,
    //    and the 180 m chunk is excluded from close shadows.
    let eye = vec3(0., 2., 0.);
    let sky = View {
        eye,
        clip: Mat4::perspective_rh(0.85, 1.78, 0.1, 350.) * Mat4::look_at_rh(eye, eye + Vec3::Y * 100., Vec3::NEG_Z),
        px: 760.,
        compact: false,
    };
    plan.extract(&m.visuals, &sky, 0., true, false, 128, None, |_| None);
    assert_eq!(plan.opaque.draws.len(), 0);
    assert_eq!(plan.stats.submitted, 0);
    assert_eq!(plan.demand.scores[0], 0.);
    // Only the 3 chunks within 75 m shadow range (z = -15, -50, +40) cast near shadows; z = -180 is culled.
    assert_eq!(plan.stats.shadow, 3);
    // 2. Looking along -Z: behind-camera chunk (+40) is culled; the 3 visible chunks
    //    (-15, -50, -180) draw in front-to-back order!
    let forward = View {
        eye,
        clip: Mat4::perspective_rh(0.85, 1.78, 0.1, 350.) * Mat4::look_at_rh(eye, vec3(0., 2., -100.), Vec3::Y),
        px: 760.,
        compact: false,
    };
    plan.extract(&m.visuals, &forward, 0., false, false, 128, None, |_| None);
    assert_eq!(plan.stats.submitted, 3);
    assert!(plan.demand.scores[0] > 0.);
    let starts: Vec<u32> = plan.opaque.draws.iter().map(|d| d.indices.start).collect();
    // Sorted front-to-back: Piece 2 (first=6, z=-15), Piece 1 (first=3, z=-50), Piece 0 (first=0, z=-180)
    assert_eq!(starts, [6, 3, 0]);
}

#[test]
fn sun_cascade_frustum_culling_and_dirty_invalidation_track_moving_and_fading_casters() {
    use crate::cascades::{Action, CASCADES, DETAIL_CASCADE, DETAIL_WIDTH, Frustum, matrix, reach};
    let sun = vec3(0.54, 0.91, 0.34).normalize();
    let side = sun.cross(Vec3::Y).normalize();
    // Place casters at: center (detail+near+far+dist), 7m sideways (near+far+dist),
    // 40m sideways (far+dist), 200m sideways (dist1 only), plus a driven fading tree
    // at 6m sideways and a skinned character at 5m sideways.
    let p_mid = side * 7.;
    let p_far = side * 40.;
    let p_wide = side * 200.;
    let p_tree = side * 6.;
    let p_actor = side * 5.;
    let proj = project(json!([
        {"id":"center","name":"Center","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"mid","name":"Mid","components":{"Transform":{"translation":[p_mid.x,0,p_mid.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"far","name":"Far","components":{"Transform":{"translation":[p_far.x,0,p_far.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"wide","name":"Wide","components":{"Transform":{"translation":[p_wide.x,0,p_wide.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"tree","name":"Tree","components":{"Driver":{},"Transform":{"translation":[p_tree.x,0,p_tree.z]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"actor","name":"Actor","components":{"Driver":{},"Transform":{"translation":[p_actor.x,0,p_actor.z]},"Visual":{"kind":"model","asset":"rig","clip":"move"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "box");
    triangle(&mut m, &mut g, "rig");
    let rig = &mut m.visuals.models[1];
    rig.pieces[0].skin = Some(0);
    rig.rig.nodes.push(Node::default());
    rig.rig.skins.push(Skin { joints: vec![0], inverse: vec![Mat4::IDENTITY.to_cols_array()] });
    rig.rig.clips.push(Clip {
        name: "move".into(),
        length: 1.,
        channels: vec![Channel { node: 0, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 }],
    });
    g.keys = vec![Key { time: 0., value: [0.; 4] }, Key { time: 1., value: [0., 0.5, 0., 0.] }];
    m.visuals.slots = vec![0, 0, 0, 0, 0, 1];
    let mut plan = Planner::new(&proj, &m, &mut g).unwrap();
    let frustums = [
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 18., 2048, 118.)),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 148., 2048, 118.)),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 384., 2048, reach(384.))),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, 1024., 2048, reach(1024.))),
        Frustum::from_clip(matrix(Vec3::ZERO, sun, DETAIL_WIDTH, 2048, 118.)),
    ];
    plan.sun_frustums = Some(frustums);
    let mut tree_pose = Presentation { translation: [p_tree.x, 0., p_tree.z], opacity: 1., ..Default::default() };
    let mut actor_pose = Presentation { translation: [p_actor.x, 0., p_actor.z], clip: Some("move".into()), seconds: 0.1, ..Default::default() };

    // Frame 0 (reset): verify strict per-cascade frustum culling.
    plan.extract(&m.visuals, &camera(), 0., true, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    // Detail (8 m, half=4 m): only `center` hits; mid(7m), far(40m), wide(200m), tree(6m), actor(5m) are culled!
    assert_eq!((plan.sun_static_count[DETAIL_CASCADE], plan.sun_dynamic_count[DETAIL_CASCADE]), (1, 0));
    // Near (18 m, half=9 m): center + mid + tree static (3), actor dynamic (1); far(40m) and wide(200m) culled!
    assert_eq!((plan.sun_static_count[0], plan.sun_dynamic_count[0]), (3, 1));
    // Far (148 m, half=74 m): center + mid + far + tree static (4), actor dynamic (1); wide(200m) culled!
    assert_eq!((plan.sun_static_count[1], plan.sun_dynamic_count[1]), (4, 1));
    // Distant 0 (384 m, half=192 m): wide(200m) still culled!
    assert_eq!((plan.sun_static_count[2], plan.sun_dynamic_count[2]), (4, 1));
    // Distant 1 (1024 m, half=512 m): all 5 static + 1 dynamic hit!
    assert_eq!((plan.sun_static_count[3], plan.sun_dynamic_count[3]), (5, 1));
    let h0_static = plan.sun_static_hash;
    let h0_dynamic = plan.sun_dynamic_hash;
    plan.commit_shadow_batches([Action::Full; CASCADES], [&[]; 2], &Default::default());
    assert_eq!(plan.sun_unique_drawn, 6);

    // Frame 1: actor animates (`seconds: 0.2`) while static scene & tree stay unchanged.
    actor_pose.seconds = 0.2;
    plan.extract(&m.visuals, &camera(), 0.1, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h0_static, "animating actor must not dirty static hash");
    assert_eq!(plan.sun_dynamic_hash[DETAIL_CASCADE], h0_dynamic[DETAIL_CASCADE], "culled actor must not dirty detail");
    for k in 0..4 {
        assert_ne!(plan.sun_dynamic_hash[k], h0_dynamic[k], "animating actor must dirty dynamic hash of cascade {k}");
    }
    // Skip detail, compose near..dist1: zero static shadow instances committed!
    let base_instances = plan.instances.len();
    plan.commit_shadow_batches([
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::ComposeOverStatic,
        Action::Skip,
    ], [&[]; 2], &Default::default());
    assert_eq!(plan.instances.len() - base_instances, 4, "only 4 dynamic actor instances should be committed");
    assert_eq!(plan.sun_unique_drawn, 1);
    assert_eq!(plan.sun_drawn_parts[DETAIL_CASCADE], 0);

    // Frame 2: driven tree begins fading (`opacity: 0.7`) -> immediately invalidates static hash
    // and promotes tree to dynamic so subsequent fade frames reuse static cache!
    tree_pose.opacity = 0.7;
    plan.extract(&m.visuals, &camera(), 0.2, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    for k in 0..4 {
        assert_ne!(plan.sun_static_hash[k], h0_static[k], "fading tree must immediately invalidate static hash of cascade {k}");
        assert_eq!(plan.sun_dynamic_count[k], 2, "fading tree must promote to dynamic in cascade {k}");
    }
    let h_after_promote_static = plan.sun_static_hash;
    let h_fade_70_dynamic = plan.sun_dynamic_hash;

    // Frame 3: tree keeps fading (`opacity: 0.4`) -> static hash holds steady, dynamic hash updates!
    tree_pose.opacity = 0.4;
    plan.extract(&m.visuals, &camera(), 0.3, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h_after_promote_static);
    assert_ne!(plan.sun_dynamic_hash[0], h_fade_70_dynamic[0]);

    // Frame 4: tree fades completely away (`opacity: 0.0`) -> dynamic count drops back to 1 (no stale shadow!).
    tree_pose.opacity = 0.0;
    plan.extract(&m.visuals, &camera(), 0.4, false, false, 64, None, |id| match id {
        "tree" => Some(tree_pose.clone()),
        "actor" => Some(actor_pose.clone()),
        _ => None,
    });
    assert_eq!(plan.sun_static_hash, h_after_promote_static);
    assert_eq!(plan.sun_dynamic_count[0], 1);
}

#[test]
fn between_two_turns_a_cascade_gathers_what_moves_and_what_rests_since() {
    use crate::cascades::{Action, CASCADES, Frustum, matrix, reach};
    let proj = project(json!([
        {"id":"house","name":"House","components":{"Transform":{"translation":[6,0,0]},"Visual":{"kind":"model","asset":"box"}}},
        {"id":"ship","name":"Ship","components":{"Driver":{},"Transform":{},"Visual":{"kind":"model","asset":"box"}}}
    ]));
    let (mut m, mut g) = (Manifest::default(), Stream::default());
    triangle(&mut m, &mut g, "box");
    m.visuals.slots = vec![0, 0];
    let mut plan = Planner::new(&proj, &m, &mut g).unwrap();
    let clip = matrix(Vec3::ZERO, vec3(0.3, 0.9, 0.2).normalize(), 1024., 2048, reach(1024.));
    let frame = |plan: &mut Planner, picture: u32, x: f32, kept: Option<u32>| {
        let mut frustums = [Frustum::default(); CASCADES];
        frustums[3] = kept.map_or(Frustum::from_clip(clip), |kept| Frustum::between(clip, kept));
        plan.sun_frustums = Some(frustums);
        plan.picture = picture;
        plan.extract(&m.visuals, &camera(), picture as f32 / 60., picture == 1, false, 64, None, |id| {
            (id == "ship").then(|| Presentation { translation: [x, 0., 0.], opacity: 1., ..Default::default() })
        });
        (plan.sun_static_count[3], plan.sun_dynamic_count[3])
    };
    // Its turn gathers all of them.
    assert_eq!(frame(&mut plan, 1, 0., None), (2, 0));
    assert_eq!(frame(&mut plan, 2, 1., None), (1, 1));
    // Between two turns the house needs no look, and the ship counts where it is now.
    assert_eq!(frame(&mut plan, 3, 2., Some(2)), (0, 1));
    let there = plan.sun_dynamic_hash[3];
    assert_eq!(frame(&mut plan, 4, 3., Some(2)), (0, 1));
    assert_ne!(plan.sun_dynamic_hash[3], there);
    // The ship lands. The kept depth is from before, so it stays among those that move, for as
    // long as it takes, and moves over to the still ones in the next turn.
    for picture in 5..40 {
        assert_eq!(frame(&mut plan, picture, 3., Some(2)), (0, 1), "frame {picture}");
    }
    assert_eq!(frame(&mut plan, 40, 3., None), (2, 0));
    assert_eq!(frame(&mut plan, 41, 3., Some(40)), (0, 0));
    plan.commit_shadow_batches([Action::Skip; CASCADES], [&[]; 2], &Default::default());
    assert_eq!(plan.sun_drawn_parts[3], 0);
}

#[test]
fn a_wide_map_draws_the_still_casters_that_reach_into_its_tiles() {
    use crate::cascades::{Action, CASCADES, Frustum, matrix, reach};
    use crate::sun_tiles::Tiles;
    let house = |id: &str, x: f32| json!({"id":id,"name":id,"components":{"Transform":{"translation":[x,0,0]},"Visual":{"kind":"model","asset":"box"}}});
    let proj = project(json!([house("west", -300.), house("middle", 0.), house("east", 300.),
        {"id":"ship","name":"Ship","components":{"Driver":{},"Transform":{},"Visual":{"kind":"model","asset":"box"}}}]));
    let (mut m, mut g) = (Manifest::default(), Stream::default());
    triangle(&mut m, &mut g, "box");
    m.visuals.slots = vec![0; 4];
    let mut plan = Planner::new(&proj, &m, &mut g).unwrap();
    let mut frustum = Frustum::from_clip(matrix(Vec3::ZERO, vec3(0.3, 0.9, 0.2).normalize(), 1024., 2048, reach(1024.)));
    frustum.calm = true;
    let mut frustums = [Frustum::default(); CASCADES];
    frustums[3] = frustum;
    let frame = |plan: &mut Planner, picture: u32| {
        plan.sun_frustums = Some(frustums);
        plan.picture = picture;
        plan.extract(&m.visuals, &camera(), picture as f32 / 60., picture == 1, false, 64, None, |id| {
            (id == "ship").then(|| Presentation { translation: [100. + picture as f32, 0., 0.], opacity: 1., ..Default::default() })
        });
    };
    frame(&mut plan, 1);
    frame(&mut plan, 2);
    assert_eq!((plan.stills[0].len(), plan.stills[1].len(), plan.sun_dynamic_count[3]), (0, 3, 1));
    // Each is told apart, stands where it is drawn and stays the same.
    let old = plan.stills[1].clone();
    frame(&mut plan, 3);
    assert_eq!(plan.stills[1], old);
    assert!(old[0].place != old[1].place && old[1].place != old[2].place);
    let middle = frustum.clip.transform_point3(Vec3::ZERO);
    let inside: Vec<_> = old.iter().map(|s| s.rect[0] < middle.x && middle.x < s.rect[2] && s.rect[1] < middle.y && middle.y < s.rect[3]).collect();
    assert_eq!(inside, [false, true, false]);
    // One tile at the middle, and the ship as ever.
    let mut actions = [Action::Skip; CASCADES];
    actions[3] = Action::PatchStaticAndCompose;
    let mut tiles = Tiles::default();
    tiles.add([middle.x, middle.y, middle.x, middle.y]);
    plan.commit_shadow_batches(actions, [&[]; 2], &[None, Some(tiles)]);
    assert_eq!((plan.sun_static[3].draws.len(), plan.sun_dynamic[3].draws.len(), plan.sun_drawn_parts[3]), (1, 1, 2));
    // Without tiles all of them.
    frame(&mut plan, 4);
    plan.commit_shadow_batches(actions, [&[]; 2], &Default::default());
    assert_eq!(plan.sun_drawn_parts[3], 4);
}

#[test]
fn a_lamp_face_draws_only_the_instances_that_reach_into_it() {
    let piece = |start, x: f32, radius| Pending {
        start, count: 3, distance: x, object: 0, program: Program::Plain, masked: false,
        custom_master: 0, unlit: false, deferred: false, reach: vec4(x, 0., 0., radius), half: Vec3::splat(radius.abs()), boxed: 0, frosted: false, glass: false, faces: false,
    };
    let make = |start, x| piece(start, x, 0.5);
    let mut batch = Batch { reach: Some(vec![]), ..Default::default() };
    // The face looks along +x and ends 6 m away. Two copies stand behind it or beyond it.
    batch.pending.extend([make(10, -3.), make(10, 2.), make(10, 4.), make(10, 9.), make(20, 5.), make(30, 40.)]);
    let mut instances = vec![Object::zeroed(); 7];
    batch.compile(&[Object::zeroed()], &mut instances, false);
    let clip = Mat4::perspective_rh(std::f32::consts::FRAC_PI_2, 1., 0.01, 6.) * Mat4::look_to_rh(Vec3::ZERO, Vec3::X, Vec3::Y);
    let volume = crate::shadows::Volume::new(&clip, Vec3::ZERO, 6., std::f32::consts::FRAC_PI_4);
    let runs: Vec<_> = batch.draws.iter().map(|d| (d.indices.start, batch.near(d, &volume, false).map(|r| r.len()).collect::<Vec<_>>())).collect();
    assert_eq!(runs, [(10, vec![2]), (20, vec![1]), (30, vec![])]);
    assert_eq!(batch.near(&batch.draws[0], &volume, false).next(), Some(8..10));
    assert_eq!(batch.near(&batch.draws[0], &volume, true).next(), None);
    // The copy at 3 m moves, so it is drawn apart from the two around it.
    batch.pending.extend([make(10, 2.), piece(10, 3., -0.5), make(10, 4.), piece(20, 9., -0.5)]);
    instances.clear();
    batch.compile(&[Object::zeroed()], &mut instances, false);
    let runs = |moving| batch.draws.iter().flat_map(|d| batch.near(d, &volume, moving).collect::<Vec<_>>()).collect::<Vec<_>>();
    assert_eq!((runs(false), runs(true)), (vec![0..1, 2..3], vec![1..2]));
}

#[test]
fn a_piece_moves_once_it_has_changed_a_few_times_in_a_row() {
    let mut stir = Stir::default();
    // A jump, and later a change of detail.
    assert!((0..60).all(|frame| !stir.moves(if frame < 5 { 1 } else if frame < 40 { 2 } else { 3 })));
    assert_eq!((10..14).map(|stamp| stir.moves(stamp)).collect::<Vec<_>>(), [false, false, true, true]);
    // It rests, and stays apart from what has never moved.
    assert!((0..600).all(|_| stir.moves(13)));
}

#[test]
fn opaque_batch_splits_solid_before_masked_and_sorts_front_to_back() {
    let mut objects = vec![];
    let mut make = |start, program, masked, distance, tag: u32| {
        let object = objects.len() as u32;
        objects.push(Object { meta: [tag, 0, 0, 0], ..Object::zeroed() });
        Pending { start, count: 3, distance, object, program, masked, custom_master: 0, unlit: false, deferred: false, reach: Vec4::ZERO, half: Vec3::ZERO, boxed: 0, frosted: false, glass: false, faces: false }
    };
    let mut batch = Batch::default();
    batch.pending.extend([
        // Same mesh (start=20) with both solid (at different distances) and masked copies.
        make(20, Program::Plain, true, 1., 10),
        make(20, Program::Plain, false, 9., 11),
        make(20, Program::Plain, false, 4., 12),
        // Farther solid mesh (start=10) orders after closer solid mesh (start=20).
        make(10, Program::Plain, false, 25., 13),
        make(10, Program::Plain, false, 16., 14),
        // Deep program with one solid and one masked draw.
        make(40, Program::Deep, true, 2., 15),
        make(30, Program::Deep, false, 5., 16),
    ]);
    let mut instances = vec![];
    batch.compile(&objects, &mut instances, false);
    let summary = |draws: &[Draw]| {
        draws.iter().map(|d| {
            let tags: Vec<u32> = instances[d.instances.start as usize..d.instances.end as usize]
                .iter()
                .map(|o| o.meta[0])
                .collect();
            (d.indices.start, d.masked, tags)
        }).collect::<Vec<_>>()
    };
    // Solid precedes masked within Plain; groups and instances sort front-to-back
    // (start=20 at d=4 before start=10 at d=16; within each mesh: 12 before 11, 14 before 13).
    assert_eq!(
        summary(batch.slice(Program::Plain, false)),
        vec![(20, false, vec![12, 11]), (10, false, vec![14, 13])]
    );
    assert_eq!(summary(batch.slice(Program::Plain, true)), vec![(20, true, vec![10])]);
    assert_eq!(
        summary(batch.of(Program::Plain)),
        vec![(20, false, vec![12, 11]), (10, false, vec![14, 13]), (20, true, vec![10])]
    );
    assert_eq!(summary(batch.slice(Program::Deep, false)), vec![(30, false, vec![16])]);
    assert_eq!(summary(batch.slice(Program::Deep, true)), vec![(40, true, vec![15])]);
    assert!(batch.slice(Program::Living, false).is_empty());
    assert!(batch.slice(Program::Living, true).is_empty());
}

#[test]
fn solid_prepass_classification_respects_cutoff_and_low_vertex_alpha() {
    let p = project(json!([
        {"id":"solid","name":"Solid","components":{"Visual":{"kind":"model","asset":"solid"}}},
        {"id":"cutout","name":"Cutout","components":{"Visual":{"kind":"model","asset":"cutout"}}},
        {"id":"lowalpha","name":"LowAlpha","components":{"Visual":{"kind":"model","asset":"lowalpha"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "solid");
    triangle(&mut m, &mut g, "cutout");
    triangle(&mut m, &mut g, "lowalpha");
    m.visuals.slots = vec![0, 1, 2];
    m.visuals.models[1].pieces[0].material.cutoff = 0.5;
    // Mark one vertex of `lowalpha` with alpha = 1 (< 2/255 < 0.005).
    g.vertices[6].color[3] = 1;
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    assert!(!plan.models[0].volume[0].has_low_alpha);
    assert!(!plan.models[1].volume[0].has_low_alpha);
    assert!(plan.models[2].volume[0].has_low_alpha);
    plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |_| None);
    assert_eq!(plan.opaque.slice(Program::Plain, false).len(), 1);
    assert_eq!(plan.opaque.slice(Program::Plain, true).len(), 2);

    // Detail vertices with alpha < 2 also promote a solid piece to masked.
    let mut detail = Stream::default();
    for (k, pos) in [Vec3::NEG_X, Vec3::X, Vec3::Y].into_iter().enumerate() {
        detail.indices.push(k as u32);
        let mut v = ModelVertex::new(pos, Vec3::Z, Vec2::ZERO);
        if k == 2 { v.color[3] = 0; }
        detail.vertices.push(v);
    }
    plan.models[0].volume[0].include_alpha(&detail, [0, 3]);
    assert!(plan.models[0].volume[0].has_low_alpha);
    plan.extract(&m.visuals, &camera(), 0., false, false, 16, None, |_| None);
    assert!(plan.opaque.slice(Program::Plain, false).is_empty());
    assert_eq!(plan.opaque.slice(Program::Plain, true).len(), 3);
}

#[test]
fn per_instance_section_mask_hides_damaged_pieces_from_draws_proxies_and_shadows() {
    let p = project(json!([
        {"id":"bldg","name":"Building","components":{"Driver":{},"Visual":{"kind":"model","asset":"bldg"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    let mut pieces = Vec::new();
    for offset in [Vec3::new(-2., 0., 0.), Vec3::new(0., 0., 0.), Vec3::new(2., 0., 0.)] {
        let first = g.indices.len();
        for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos + offset, Vec3::Z, Vec2::ZERO));
        }
        pieces.push(Piece::measure(&g, first).unwrap());
    }
    m.visuals.models.push(Model {
        source: "bldg".into(),
        pieces,
        ..Default::default()
    });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();

    // All 3 sections visible by default.
    let intact = Presentation::default();
    plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |_| Some(intact.clone()));
    assert_eq!(plan.opaque.of(Program::Plain).len(), 3);
    assert_eq!(plan.proxies.len(), 3);

    // Mask out section 0 and section 2 (leave only bit 1 set).
    let breached = Presentation { section_mask: 1u32 << 1, ..Default::default() };
    plan.extract(&m.visuals, &camera(), 0., false, false, 16, None, |_| Some(breached.clone()));
    assert_eq!(plan.opaque.of(Program::Plain).len(), 1);
    assert_eq!(plan.proxies.len(), 1);
}

/// `castsShadow: false` in a material keeps its pieces out of every shadow map.
#[test]
fn a_material_that_casts_no_shadow_is_still_drawn() {
    let p = project(json!([{"id":"case","name":"Case","components":{"Visual":{"kind":"model","asset":"case"}}}]));
    let counts = |casts_shadow: Option<bool>| {
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "case");
        m.visuals.models[0].pieces[0].material.shading = Some(world::shading::Shading { casts_shadow, ..Default::default() });
        m.visuals.slots = vec![0];
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |_| None);
        (plan.opaque.of(Program::Plain).len(), plan.stats.shadow)
    };
    assert_eq!([None, Some(true), Some(false)].map(counts), [(1, 1), (1, 1), (1, 0)]);
}

#[test]
fn foliage_wind_packs_bits_pads_bounds_and_routes_shadows_only_when_blowing() {
    use art::visual::wind::Wind;
    use crate::cascades::Frustum;

    let p = project(json!([
        {"id":"sun_lamp","name":"Lamp","components":{"Transform":{"translation":[0,5,5]},"Light":{"color":"#ffffff","radius":25,"lumens":1200,"shadow":"map"}}},
        {"id":"tree_wind","name":"WindTree","components":{"Visual":{"kind":"model","asset":"wind_tree"}}},
        {"id":"tree_still","name":"StillTree","components":{"Visual":{"kind":"model","asset":"still_tree"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "wind_tree");
    triangle(&mut m, &mut g, "still_tree");
    let cfg = Wind { amplitude: 0.22, flutter: 0.04, frequency: 1.5 };
    m.visuals.models[0].pieces[0].material.shading = Some(world::shading::Shading {
        family: world::shading::Family::Foliage,
        weight: 0.9,
        ..Default::default()
    });
    m.visuals.models[0].pieces[0].material.wind = Some(cfg);
    // Non-wind foliage piece must clear bits 18..32 so shader never misreads roughness/IOR as wind.
    m.visuals.models[1].pieces[0].material.shading = Some(world::shading::Shading {
        family: world::shading::Family::Foliage,
        weight: 0.9,
        roughness: 0.4,
        ior: 1.8,
        ..Default::default()
    });
    m.visuals.models[1].pieces[0].material.wind = None;
    m.visuals.slots = vec![0, 1];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let wide = Frustum::from_clip(Mat4::orthographic_rh(-100., 100., -100., 100., -100., 100.));
    plan.sun_frustums = Some([wide; crate::cascades::CASCADES]);

    // At wind == 0: both pieces stay in sun_static (zero dynamic shadow churn),
    // wind tree packs Wind into meta[2] bits 18..32, still foliage clears bits 18..32.
    plan.wind = 0.0;
    plan.wind_clock = 1.0;
    plan.extract(&m.visuals, &camera(), 1.0, true, false, 16, None, |_| None);
    assert!(plan.has_wind);
    assert_eq!(plan.sun_dynamic_count[0], 0);
    assert_eq!(plan.sun_static_count[0], 2);
    let wind_tag = plan.roots[0].tag;
    let still_tag = plan.roots[1].tag;
    let wind_obj = plan.instances.iter().find(|o| o.meta[0] == wind_tag).unwrap();
    let still_obj = plan.instances.iter().find(|o| o.meta[0] == still_tag).unwrap();
    let unpacked = Wind::unpack(wind_obj.meta[2]).expect("wind tree must unpack Wind from meta[2]");
    assert!((unpacked.amplitude - cfg.amplitude).abs() < 0.015);
    assert_eq!(unpacked.frequency, 1.5);
    assert_eq!((wind_obj.meta[2] >> 8) & 7, 6);
    assert!(Wind::unpack(still_obj.meta[2]).is_none(), "non-wind foliage must not trigger wind");
    assert_eq!((still_obj.meta[2] >> 8) & 7, 6);
    let r_still = plan.shadow_keys.as_ref().unwrap()[0].half.length();

    // At wind == 1.5: wind tree moves into sun_dynamic, bounds pad, and shadow hashes evolve with time.
    plan.wind = 1.5;
    plan.wind_clock = 1.0;
    plan.extract(&m.visuals, &camera(), 1.0, false, false, 16, None, |_| None);
    assert_eq!(plan.sun_dynamic_count[0], 1);
    assert_eq!(plan.sun_static_count[0], 1);
    let h1 = plan.sun_dynamic_hash[0];
    let k1 = plan.shadow_keys.as_ref().unwrap()[0];
    assert!(k1.half.length() > r_still + 0.1, "wind must pad caster radius: {} vs {}", k1.half.length(), r_still);

    plan.wind_clock = 2.0;
    plan.extract(&m.visuals, &camera(), 2.0, false, false, 16, None, |_| None);
    assert_ne!(plan.sun_dynamic_hash[0], h1, "dynamic sun shadow hash must advance with wind clock");
    let k2 = plan.shadow_keys.as_ref().unwrap()[0];
    assert_ne!(k2.sway, k1.sway, "the sway of a lamp's caster must advance with the wind clock");
    assert_eq!(k2.stamp, k1.stamp, "wind alone must leave older lamp depth usable");
    assert!(k1.sway != 0 && plan.shadow_keys.as_ref().unwrap()[1].sway == 0);
}

#[test]
fn lamps_draw_every_caster_in_their_reach_however_far_from_the_camera() {
    use crate::cascades::{Action, CASCADES, Frustum};
    use crate::shadows::{Draw, Tile, Volume};
    let at = |id: &str, x: f32| json!({"id":id,"name":id,"components":{"Transform":{"translation":[x,0,0]},"Visual":{"kind":"model","asset":"quad"}}});
    let lamp = json!({"id":"lamp","name":"Lamp","components":{"Transform":{"translation":[400,5,0]},"Light":{"color":"#ffffff","radius":25,"lumens":1200,"shadow":"map"}}});
    let p = project(json!([lamp, at("near", 0.), at("lit", 402.), at("beside", 440.)]));
    let (mut m, mut g) = (Manifest::default(), Stream::default());
    triangle(&mut m, &mut g, "quad");
    m.visuals.slots = vec![0; 3];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    plan.sun_frustums = Some([Frustum::from_clip(Mat4::orthographic_rh(-100., 100., -100., 100., -100., 100.)); CASCADES]);
    plan.lamp_reach.get_or_insert_default().fill([(vec3(400., 5., 0.), 25.)].into_iter());
    plan.extract(&m.visuals, &camera(), 1.0, true, false, 16, None, |_| None);
    let keys: Vec<_> = plan.shadow_keys.iter().flatten().map(|k| k.center.x.round()).collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert!((399. ..405.).contains(&keys[0]));
    // Its row goes to the card only with a face that sees it.
    let origin = vec3(400., 5., 0.);
    let face = |axis: Vec3| {
        let clip = Mat4::perspective_rh(1.571, 1., 0.05, 25.) * Mat4::look_to_rh(origin, axis, Vec3::X);
        Draw { slot: 0, tile: Tile { level: 0, x: 0, y: 0, size: 64 }, clip, axis, volume: Volume::new(&clip, origin, 25., 0.7854) }
    };
    for (faces, drawn) in [(vec![], 0), (vec![face(Vec3::Y)], 0), (vec![face(Vec3::Y), face(Vec3::NEG_Y)], 1)] {
        let mut rows = |lamps: [&[Draw]; 2]| {
            plan.extract(&m.visuals, &camera(), 1.0, false, false, 16, None, |_| None);
            plan.commit_shadow_batches([Action::Skip; CASCADES], lamps, &Default::default());
            plan.shadow.draws.iter().map(|d| d.instances.len()).sum::<usize>()
        };
        assert_eq!([rows([&faces, &[]]), rows([&[], &faces])], [drawn, 0]);
        // One that moves is drawn with the faces that are put together anew.
        for (lamps, rows) in [([&faces[..], &[]], 0), ([&[], &faces[..]], drawn)] {
            plan.extract(&m.visuals, &camera(), 1.0, false, false, 16, None, |_| None);
            plan.shadow.pending.iter_mut().for_each(|p| p.reach.w = -p.reach.w);
            plan.commit_shadow_batches([Action::Skip; CASCADES], lamps, &Default::default());
            assert_eq!(plan.shadow.draws.iter().map(|d| d.instances.len()).sum::<usize>(), rows);
        }
    }
}

#[test]
fn clustered_casters_of_kept_shadow_maps_are_told_of_and_take_no_rows() {
    use crate::cascades::{Action, CASCADES, Frustum};
    let at = |id: &str, x: f32| json!({"id":id,"name":id,"components":{"Transform":{"translation":[x,0,0]},"Visual":{"kind":"model","asset":"quad"}}});
    let p = project(json!([at("near", 0.), at("far", 60.)]));
    let (mut m, mut g) = (Manifest::default(), Stream::default());
    triangle(&mut m, &mut g, "quad");
    m.visuals.slots = vec![0; 2];
    let piece = &m.visuals.models[0].pieces[0];
    let node = |error, geometry, children| art::refinement::Node { min: piece.min, max: piece.max, error, geometry, children };
    for (id, visual_indices) in [(0, 3), (32, 6)] {
        m.pages.push(art::scene::Page { id, visual_vertices: 64, visual_indices, ..Default::default() });
    }
    let nodes = vec![node(0.6, [0, piece.first, piece.count], [1, 2]), node(0., [32, 0, 3], [0, 0]), node(0., [32, 3, 3], [0, 0])];
    m.visuals.hierarchy.push(art::refinement::Group { slot: 0, piece: 0, roots: 1, pixels: 1.25, nodes, ..Default::default() });
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let wide = |half: f32| Frustum::from_clip(Mat4::orthographic_rh(-half, half, -half, half, -100., 100.));
    // The first cascade holds the near one alone, the others both.
    plan.sun_frustums = Some(std::array::from_fn(|k| wide(if k == 0 { 20. } else { 100. })));
    for (first, others, drawn) in [(Action::Full, Action::Full, 2), (Action::Full, Action::Skip, 1), (Action::Skip, Action::Skip, 0)] {
        plan.extract(&m.visuals, &camera(), 1.0, true, false, 16, None, |_| None);
        let rows = plan.instances.len();
        plan.commit_shadow_batches(std::array::from_fn(|k| if k == 0 { first } else { others }), [&[]; 2], &Default::default());
        assert_eq!((plan.casts.len(), plan.casts.iter().filter(|c| c.drawn).count()), (2, drawn));
        assert_eq!(plan.instances.len() - rows, drawn);
    }
    assert_eq!(CASCADES, plan.cut_draws.len());
}

/// All that a frame hands on, to compare two planners.
pub(super) fn handed_on(plan: &Planner) -> String {
    let batch = |b: &Batch| b.draws.iter().map(|d| (d.indices.clone(), d.instances.clone())).collect::<Vec<_>>();
    let keys: Vec<_> = plan.shadow_keys.iter().flatten().chain(&plan.shadow_movers).map(|k| (k.center, k.half, k.stamp, k.sway)).collect();
    format!(
        "{:?} {:?} {:?} {keys:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        bytemuck::cast_slice::<_, u32>(&plan.instances),
        plan.proxies.iter().map(|p| (p.min, p.max, p.albedo)).collect::<Vec<_>>(),
        plan.proxies.planes().iter().map(|(i, p)| (i, p.min, p.max, p.albedo)).collect::<Vec<_>>(),
        [&plan.opaque, &plan.transparent, &plan.shadow].map(batch),
        [&plan.sun_static, &plan.sun_dynamic].map(|b| b.each_ref().map(batch)),
        [plan.sun_static_hash, plan.sun_static_places, plan.sun_dynamic_hash, plan.sun_wind_hash, plan.sun_non_wind_dynamic_hash],
        (plan.sun_static_count, plan.sun_dynamic_count, &plan.sun_piece_masks, plan.has_wind),
        (plan.stats.submitted, plan.stats.culled, plan.stats.hidden, plan.stats.visible, plan.stats.high),
        (plan.stats.triangles, plan.stats.opaque_triangles, plan.stats.programs, plan.stats.families),
    )
}

#[test]
fn an_actor_at_rest_is_drawn_from_what_was_kept_as_if_it_were_worked_out_again() {
    use art::visual::wind::Wind;
    use crate::cascades::Frustum;

    let p = project(json!([
        {"id":"lamp","name":"Lamp","components":{"Transform":{"translation":[0,5,5]},"Light":{"color":"#ffffff","radius":25,"lumens":1200,"shadow":"map"}}},
        {"id":"tree","name":"Tree","components":{"Driver":{},"Visual":{"kind":"model","asset":"tree"}}},
        {"id":"wall","name":"Wall","components":{"Driver":{},"Visual":{"kind":"model","asset":"wall","translation":[1,0,0]}}},
        {"id":"shade","name":"Shade","components":{"Driver":{},"Visual":{"kind":"model","asset":"shade","shadowOnly":true}}},
        {"id":"pane","name":"Pane","components":{"Driver":{},"Visual":{"kind":"model","asset":"pane","translation":[0,0,1]}}},
        {"id":"tinted","name":"Tinted","components":{"Driver":{},"Visual":{"kind":"model","asset":"tinted","translation":[0,0,2]}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "tree");
    triangle(&mut m, &mut g, "trunk");
    let trunk = m.visuals.models.pop().unwrap().pieces.remove(0);
    m.visuals.models[0].pieces.push(trunk);
    triangle(&mut m, &mut g, "wall");
    triangle(&mut m, &mut g, "shade");
    // Clear glass casts no shadow, and tinted glass a part of one.
    let glass = world::shading::Shading { family: world::shading::Family::Glass, ..Default::default() };
    for (name, color) in [("pane", [1.; 4]), ("tinted", [0.3, 0.1, 0.1, 1.])] {
        triangle(&mut m, &mut g, name);
        let material = &mut m.visuals.models.last_mut().unwrap().pieces[0].material;
        (material.shading, material.color) = (Some(glass), color);
    }
    m.visuals.models[0].pieces[0].material.wind = Some(Wind { amplitude: 0.22, flutter: 0.04, frequency: 1.5 });
    m.visuals.models[1].pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
    m.visuals.models[1].pieces[0].material.glow = [0.5; 3];
    m.visuals.models[1].detail = Some(Detail { page: 32, threshold: 1., ranges: vec![[0, 3]] });
    m.visuals.models[1].steps = vec![art::visual::Step { below: 40., ranges: vec![[3, 3]] }];
    // The trunk casts no shadow, and must not begin to when it rests.
    m.visuals.models[0].pieces[1].material.shading = Some(world::shading::Shading { casts_shadow: Some(false), ..Default::default() });
    m.pages.push(scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
    m.visuals.slots = vec![0, 1, 2, 3, 4];
    let wide = Frustum::from_clip(Mat4::orthographic_rh(-100., 100., -100., 100., -100., 100.));
    let [mut kept, mut anew] = [(); 2].map(|_| {
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        plan.sun_frustums = Some([wide; crate::cascades::CASCADES]);
        // The wall has baked light where it stands at first.
        let part = &mut plan.roots[1].parts[0];
        (part.place, part.baked_at) = (BAKED, vec![part.local]);
        plan
    });
    const BAKED: u32 = 0x1234_5678;
    let mut state = Presentation::default();
    let bend = crate::bends::Row {
        base: vec4(0., 0., 0., 1.),
        turn: Vec4::W,
        size: vec4(1., 0.5, 1., 0.2),
        reach: vec4(4., 1., 0.1, 0.),
    };
    // The boxes of the last frame, each with its planes, to compare the news with.
    let mut before = vec![];
    let mut quiet = 0;
    // Each change lasts for some frames, so that the actors come to rest again.
    for frame in 0..70 {
        match frame {
            5 => [&mut kept, &mut anew].map(|p| p.wind = 1.5).iter().for_each(drop),
            10 => [&mut kept, &mut anew].map(|p| p.bends = vec![bend]).iter().for_each(drop),
            15 => state.translation = [0.5, 0., 0.],
            20 => state.tint = [0.2, 0.5, 0.9],
            25 => state.visible = false,
            27 => state.visible = true,
            30 => state.opacity = 0.7,
            33 => state.opacity = 1.,
            35 => state.section_mask = 1,
            40 => state.section_mask = u32::MAX,
            45 => {
                for plan in [&mut kept, &mut anew] {
                    plan.models[1].loaded = Some(12);
                    plan.forget();
                }
            }
            50 => state.emission = 3.,
            // The page of the tree moves in the index buffer.
            52 => [&mut kept, &mut anew].map(|p| p.models[0].base = Some(24)).iter().for_each(drop),
            55 => [&mut kept, &mut anew].map(|p| p.set_origin(vec3(64., 0., 0.))).iter().for_each(drop),
            _ => {}
        }
        let limit = if frame % 2 == 0 || frame >= 60 { 16 } else { 3 };
        for plan in [&mut kept, &mut anew] {
            plan.wind_clock = frame as f32;
            if frame > 5 && frame % 3 == 0 {
                plan.wind = 1. + frame as f32 * 0.01;
            }
        }
        anew.forget();
        for plan in [&mut kept, &mut anew] {
            // From afar the wall goes back to its simple mesh.
            // Halfway back it is drawn from the second level of the detailed one.
            let px = match frame {
                47..49 => 0.1,
                51..54 => 70.,
                _ => 700.,
            };
            let view = View { px, ..camera() };
            plan.gather_next = frame % 4 == 3;
            // The sun turns away from what was baked, and back.
            plan.lit = frame % 3 != 1;
            plan.extract(&m.visuals, &view, frame as f32, frame == 0, false, limit, None, |_| Some(state.clone()));
            assert_eq!(plan.stats.high, usize::from(frame >= 45 && view.px > 1.), "frame {frame}");
        }
        assert_eq!(handed_on(&kept), handed_on(&anew), "frame {frame}");
        // The light hears of every box that differs, and of no other.
        for plan in [&kept, &anew] {
            let row = |b: &BoxProxy| bytemuck::cast::<_, [u32; 12]>(*b);
            let planes: BTreeMap<_, _> = plan.proxies.planes().iter().map(|(at, p)| (*at, row(p))).collect();
            let now: Vec<_> = plan.proxies.iter().enumerate().map(|(at, b)| (row(b), planes.get(&at).copied())).collect();
            let news = plan.proxies.news();
            assert_eq!(news.turn, 2 + frame);
            if let Some(places) = news.places {
                let told: Vec<_> = places.into_iter().flatten().collect();
                let differs: Vec<_> = (0..now.len()).filter(|at| before.get(*at) != Some(&now[*at])).collect();
                assert_eq!(told, differs, "frame {frame}");
                quiet += usize::from(told.is_empty());
            }
            if std::ptr::eq(plan, &anew) {
                before = now;
            }
        }
        let lit = |p: &Planner| p.objects.iter().filter(|o| o.custom_mat[3] == BAKED).count();
        assert_eq!(lit(&kept), usize::from(frame % 3 != 1 && frame < 15), "frame {frame}");
        // What the path tracer gets, with the shade that no camera sees.
        let traced = |p: &Planner| p.gathered.iter().flatten().map(|g| {
            let object = bytemuck::cast_slice::<_, u32>(std::slice::from_ref(&g.object)).to_vec();
            (object, g.matrix, g.start, g.count, (g.casts, g.blend, g.opacity, g.cutoff, g.family, g.weight, g.place, g.moves))
        }).collect::<Vec<_>>();
        assert_eq!(traced(&kept), traced(&anew), "frame {frame}");
        if frame % 4 == 3 && state.visible && state.section_mask == u32::MAX {
            assert_eq!(traced(&kept).len(), 6, "all pieces with the shade, frame {frame}");
        }
        let steps = |p: &Planner| p.roots.iter().flat_map(|r| &r.parts).filter(|p| p.high).map(|p| p.step).max();
        if frame >= 51 {
            assert_eq!(steps(&kept), Some(u8::from(frame < 54)), "frame {frame}");
        }
        assert!(kept.roots.iter().all(|r| r.hidden != state.visible), "decals go with the actor, frame {frame}");
        let ready = |p: &Planner| p.roots.iter().flat_map(|r| &r.parts).flat_map(|p| p.rest.iter().flat_map(|k| &k.rows)).filter(|r| r.ready).count();
        assert_eq!(ready(&anew), 0);
        if frame % 5 == 4 && state.section_mask == u32::MAX {
            assert_eq!(ready(&kept), 6, "frame {frame}");
            assert_eq!(kept.stats.submitted, 5, "the shade is not seen");
            // The trunk casts nothing, and clear glass neither until it is tinted.
            let casters = kept.shadow_keys.as_ref().unwrap().len() + kept.shadow_movers.len();
            assert_eq!(casters, if frame < 20 { 4 } else { 5 }, "frame {frame}");
        }
    }
    assert!(!kept.proxies.planes().is_empty());
    assert!(quiet > 20, "{quiet}");

    // A picture of a film keeps nothing, and works out no boxes that have no room. It hands on the same ones.
    let mut split = vec![];
    for limit in 0..6 {
        for (plan, filming) in [(&mut kept, false), (&mut anew, true)] {
            plan.forget();
            plan.filming = filming;
            plan.extract(&m.visuals, &camera(), 60., true, false, limit, None, |_| Some(state.clone()));
        }
        let boxes = |p: &Planner| {
            let planes: Vec<_> = p.proxies.planes().iter().map(|(i, p)| (*i, p.min, p.max, p.albedo)).collect();
            (p.proxies.iter().map(|p| (p.min, p.max, p.albedo)).collect::<Vec<_>>(), planes, p.stats.omitted_proxies)
        };
        assert_eq!(boxes(&kept), boxes(&anew), "limit {limit}");
        split.push(kept.proxies.len());
    }
    assert_eq!(split, [5, 5, 5, 5, 6, 6], "one box for each piece, or two for the wall");

    // One that moves on in every frame keeps its paint alone.
    let mut state = Presentation::default();
    for frame in 0..50 {
        state.translation = [frame as f32 * 0.01, 0., 0.];
        match frame {
            5 => state.tint = [0.9, 0.4, 0.2],
            10 => state.emission = 2.,
            15 => drop(state.materials.insert("*".into(), world::MaterialOverride { tint: Some([0.5, 1., 0.5]), roughness: Some(0.3), ..Default::default() })),
            20 => state.materials.get_mut("*").unwrap().opacity = Some(0.6),
            25 => state.materials.clear(),
            30 => (state.roughness, state.metallic, state.wetness) = (Some(0.2), Some(0.9), Some(0.7)),
            35 => state.opacity = 0.5,
            40 => state.opacity = 1.,
            _ => {}
        }
        anew.forget();
        for plan in [&mut kept, &mut anew] {
            (plan.filming, plan.wind_clock) = (false, frame as f32);
            // Another material for the simple mesh of the wall, and its detail comes and goes.
            let px = if (43..46).contains(&frame) { 0.1 } else { 700. };
            plan.extract(&m.visuals, &View { px, ..camera() }, frame as f32, frame == 0, false, 16, None, |_| Some(state.clone()));
        }
        assert_eq!(handed_on(&kept), handed_on(&anew), "frame {frame}");
        let painted = |p: &Planner| p.roots.iter().flat_map(|r| &r.parts).map(|p| p.paints.known()).sum::<usize>();
        assert_eq!((painted(&kept), painted(&anew)), (if frame % 5 > 0 { 6 } else { painted(&kept) }, 0), "frame {frame}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_imported_foliage_wind_preserves_roots_coverage_motion_and_shadows() {
    use crate::gpu::{buf, group, upload};
    use art::visual::wind::{Wind, displace, encode_weight};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;
    use wgpu as w;

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: std::future::Future>(d: Option<&w::Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    let Some((d, q)) = crate::test_card::device() else { return };

    // Append minimal test fragment entry points to the real production main.wgsl so we exercise
    // the exact production `visual`, `visual_depth`, and `visual_near` vertex shaders on Metal.
    let probe_fs = r#"
@fragment fn test_wind_probe(v: Varying) -> @location(0) vec4f {
    let cur_ndc = v.pos.xy / f.screen.xy;
    let old_ndc = uv_for(v.old);
    let motion = length(cur_ndc - old_ndc);
    return vec4f(v.p, motion);
}
@fragment fn test_shadow_probe(v: ModelShadow) -> @location(0) vec4f {
    return vec4f(1.0, 0.0, 0.0, 1.0);
}
"#;
    let linked = crate::gpu::shader_source::link(
        &[include_str!("shaders/main.wgsl"), probe_fs].join("\n"),
        true,
    );
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("main.wgsl foliage wind test"),
        source: w::ShaderSource::Wgsl(linked.into()),
    });

    let model_layouts = [Some(w::VertexBufferLayout {
        array_stride: 4,
        step_mode: w::VertexStepMode::Instance,
        attributes: &[w::VertexAttribute { format: w::VertexFormat::Uint32, offset: 0, shader_location: 6 }],
    })];

    let depth_pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("visual_depth test"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("visual_depth"),
            compilation_options: Default::default(),
            buffers: &model_layouts,
        },
        fragment: None,
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: w::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(w::CompareFunction::GreaterEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let color_pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("visual Equal-depth wind test"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("visual"),
            compilation_options: Default::default(),
            buffers: &model_layouts,
        },
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("test_wind_probe"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState {
                format: w::TextureFormat::Rgba32Float,
                blend: None,
                write_mask: w::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: w::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(w::CompareFunction::Equal),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let color_always_pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("visual Always-depth wind test"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("visual"),
            compilation_options: Default::default(),
            buffers: &model_layouts,
        },
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("test_wind_probe"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState {
                format: w::TextureFormat::Rgba32Float,
                blend: None,
                write_mask: w::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let shadow_pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("visual_near wind shadow test"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("visual_near"),
            compilation_options: Default::default(),
            buffers: &model_layouts,
        },
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("test_shadow_probe"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState {
                format: w::TextureFormat::Rgba32Float,
                blend: None,
                write_mask: w::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    // Two quads in one mesh: anchored root card at Y=0..1 (weight=0), flexible crown card at Y=3..4 (weight=1).
    let make_quad = |y0: f32, y1: f32, weight: f32| -> [ModelVertex; 6] {
        let mut pts = [
            ModelVertex::new(Vec3::new(-0.8, y0, 0.), Vec3::Z, Vec2::new(0., 0.)),
            ModelVertex::new(Vec3::new(0.8, y0, 0.), Vec3::Z, Vec2::new(1., 0.)),
            ModelVertex::new(Vec3::new(0.8, y1, 0.), Vec3::Z, Vec2::new(1., 1.)),
            ModelVertex::new(Vec3::new(-0.8, y1, 0.), Vec3::Z, Vec2::new(0., 1.)),
        ];
        for v in &mut pts {
            v.normal[3] = encode_weight(weight);
        }
        [pts[0], pts[1], pts[2], pts[0], pts[2], pts[3]]
    };
    let mut verts = Vec::new();
    verts.extend_from_slice(&make_quad(0.0, 1.0, 0.0)); // anchored root (weight 0)
    verts.extend_from_slice(&make_quad(3.0, 4.0, 1.0)); // flexible crown (weight 1)
    let vbuf = upload(&d, "wind test verts", B::STORAGE, &art::visual::pack::vertices(&verts));

    let cfg = Wind { amplitude: 0.35, flutter: 0.06, frequency: 1.0 };
    let shading_bits = ((world::shading::Shading {
        family: world::shading::Family::Foliage,
        weight: 1.0,
        ..Default::default()
    }
    .packed()
        & 0x3ff)
        << 8)
        | cfg.pack();
    let make_inst = |tx: f32| {
        let m = Mat4::from_translation(Vec3::new(tx, 0., 0.));
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, shading_bits, 0, 0);
        Object {
            current: rows(m),
            previous: rows(m),
            tint: Vec4::ONE,
            glow: Vec4::ZERO,
            response: vec4(0.5, 0., 1., 0.),
            meta: [1, 0, meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        }
    };
    let instances_buf = upload(&d, "wind test instances", B::STORAGE, &[make_inst(0.0), make_inst(10.0)]);
    let inst_ids = upload(&d, "wind test inst ids", B::VERTEX, &[0u32, 1u32]);

    let joints = empty(&d, "joints", B::STORAGE, 128);
    let deltas = empty(&d, "deltas", B::STORAGE, 64);
    let uniform = empty(&d, "frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

    let size = 64u32;
    let color_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("wind probe color"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba32Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("wind probe depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Depth32Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let color_view = color_tex.create_view(&Default::default());
    let depth_view = depth_tex.create_view(&Default::default());

    let bind_depth = group(&d, &depth_pipe, &[buf(0, &uniform), buf(14, &joints), buf(15, &instances_buf), buf(26, &deltas), buf(60, &vbuf)]);
    let bind_color = group(&d, &color_pipe, &[buf(0, &uniform), buf(14, &joints), buf(15, &instances_buf), buf(26, &deltas), buf(60, &vbuf)]);
    let bind_always = group(&d, &color_always_pipe, &[buf(0, &uniform), buf(14, &joints), buf(15, &instances_buf), buf(26, &deltas), buf(60, &vbuf)]);
    let bind_shadow = group(&d, &shadow_pipe, &[buf(0, &uniform), buf(14, &joints), buf(15, &instances_buf), buf(26, &deltas), buf(60, &vbuf)]);

    let read_rgba = |tex: &w::Texture| -> Vec<[f32; 4]> {
        let pitch = (size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&d, "readback", B::COPY_DST | B::MAP_READ, (pitch * size) as usize);
        let mut enc = d.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: Some(size) },
            },
            w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        q.submit([enc.finish()]);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        staging.map_async(w::MapMode::Read, .., move |r| *slot.lock().unwrap() = Some(r));
        wait(Some(&d), std::future::poll_fn(|_| match done.lock().unwrap().take() {
            Some(r) => Poll::Ready(r),
            None => Poll::Pending,
        })).unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap().to_vec();
        staging.unmap();
        let mut out = Vec::with_capacity((size * size) as usize);
        for y in 0..size as usize {
            let row = &data[y * pitch as usize..y * pitch as usize + (size * 16) as usize];
            out.extend_from_slice(bytemuck::cast_slice(row));
        }
        out
    };

    let render_case = |inst_idx: u32, tx: f32, wind: f32, t_now: f32, t_prev: f32, mode: u32| -> Vec<[f32; 4]> {
        let eye = vec3(tx, 2.0, 9.0);
        let target = vec3(tx, 2.0, 0.0);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let near = 0.5_f32;
        let proj = Mat4::perspective_infinite_reverse_rh(45_f32.to_radians(), 1.0, near);
        let ortho = Mat4::orthographic_rh(-4., 4., -4., 4., 1., 20.) * view;
        let mut frame = crate::lighting::Frame::zeroed();
        frame.clip = proj * view;
        frame.previous = proj * view;
        frame.sun_near = ortho;
        frame.eye = eye.extend(t_now);
        frame.view = target.extend(t_prev);
        frame.screen = vec4(size as f32, size as f32, size as f32, size as f32);
        frame.lens = vec4(size as f32 * 0.5, 0., 0., 1.);
        frame.clip_planes = vec4(near, 500., near.recip(), 1. / 500.);
        frame.weather = vec4(wind, 0., 0., -10.);
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
        let mut enc = d.create_command_encoder(&Default::default());
        if mode == 2 {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("shadow probe"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&shadow_pipe);
            pass.set_bind_group(0, &bind_shadow, &[]);
            pass.set_vertex_buffer(0, inst_ids.slice(..));
            pass.draw(0..12, inst_idx..inst_idx + 1);
        } else if mode == 1 {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("always-depth color"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: w::Operations { load: w::LoadOp::Clear(w::Color { r: -999., g: -999., b: -999., a: -1. }), store: w::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(&color_always_pipe);
            pass.set_bind_group(0, &bind_always, &[]);
            pass.set_vertex_buffer(0, inst_ids.slice(..));
            pass.draw(0..12, inst_idx..inst_idx + 1);
        } else {
            // Depth prepass via production `visual_depth`, then `visual` with Equal depth compare!
            {
                let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("depth prepass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&depth_pipe);
                pass.set_bind_group(0, &bind_depth, &[]);
                pass.set_vertex_buffer(0, inst_ids.slice(..));
                pass.draw(0..12, inst_idx..inst_idx + 1);
            }
            {
                let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("equal-depth color"),
                    color_attachments: &[Some(w::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color { r: -999., g: -999., b: -999., a: -1. }), store: w::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&color_pipe);
                pass.set_bind_group(0, &bind_color, &[]);
                pass.set_vertex_buffer(0, inst_ids.slice(..));
                pass.draw(0..12, inst_idx..inst_idx + 1);
            }
        }
        q.submit([enc.finish()]);
        read_rgba(&color_tex)
    };

    // Helper: average world position and motion over hit pixels in upper half (crown) vs lower half (root).
    let stats = |img: &[[f32; 4]], upper: bool| -> (usize, Vec3, f32) {
        let rows = if upper { 0..(size / 2) as usize } else { (size / 2) as usize..size as usize };
        let mut count = 0usize;
        let mut sum_p = Vec3::ZERO;
        let mut sum_m = 0.0f32;
        for y in rows {
            for x in 0..size as usize {
                let px = img[y * size as usize + x];
                if px[3] >= 0.0 {
                    count += 1;
                    sum_p += Vec3::new(px[0], px[1], px[2]);
                    sum_m += px[3];
                }
            }
        }
        assert!(count > 0, "Equal-depth prepass must keep full coverage (upper={upper})");
        (count, sum_p / count as f32, sum_m / count as f32)
    };

    // 1. Compare wind = 0 vs wind = 1.5 (with t_now = 2.0, t_prev = 1.6) on tree A.
    let still_a = render_case(0, 0.0, 0.0, 2.0, 1.6, 0);
    let windy_a = render_case(0, 0.0, 1.5, 2.0, 1.6, 0);
    let windy_a_always = render_case(0, 0.0, 1.5, 2.0, 1.6, 1);
    let frozen_a = render_case(0, 0.0, 1.5, 2.0, 2.0, 0);

    let (rc0, root0, rm0) = stats(&still_a, false);
    let (rc1, root1, rm1) = stats(&windy_a, false);
    let (_cc0, crown0, cm0) = stats(&still_a, true);
    let (cc1, crown1, cm1) = stats(&windy_a, true);
    let (cc1_always, _, _) = stats(&windy_a_always, true);
    let (_, _, cm_frozen) = stats(&frozen_a, true);

    // Anchored root stays completely rigid (same coverage, zero shift, zero wind motion vector).
    assert_eq!(rc0, rc1);
    assert!(root0.distance(root1) < 1e-4, "anchored root moved: {root0:?} -> {root1:?}");
    assert!(rm1 < 1e-4 && (rm1 - rm0).abs() < 1e-6, "anchored root motion changed under wind: {rm0} -> {rm1}");

    // Crown passes Equal depth prepass with EXACT same pixel count as no-depth-test (bit-identical depth),
    // visibly sways, and emits motion vectors.
    assert_eq!(cc1, cc1_always, "visual_depth and visual Equal-depth coverage must match pixel-for-pixel");
    let gpu_shift = crown1 - crown0;
    let packed_cfg = Wind::unpack(shading_bits).unwrap();
    let corners = [
        vec3(-0.8, 3.0, 0.),
        vec3(0.8, 3.0, 0.),
        vec3(0.8, 4.0, 0.),
        vec3(-0.8, 4.0, 0.),
    ];
    let cpu_shift = corners
        .iter()
        .map(|&c| displace(c, Vec3::ZERO, 1.0, packed_cfg, 1.5, 2.0))
        .sum::<Vec3>()
        / 4.0;
    assert!(gpu_shift.length() > 0.1, "expected clear GPU crown sway at wind=1.5, got {gpu_shift:?}");
    assert!(gpu_shift.distance(cpu_shift) < 0.08, "GPU shift {gpu_shift:?} diverged from CPU corner mean {cpu_shift:?}");
    assert!(cm0 < 1e-4 && cm_frozen < 1e-4, "still/frozen crown must have zero motion vector: {cm0}, {cm_frozen}");
    assert!(cm1 > 0.002, "swaying crown must emit nonzero motion vectors, got {cm1}");

    // 2. Spatial variation: tree B at x = 10 sways differently from tree A at x = 0.
    let still_b = render_case(1, 10.0, 0.0, 2.0, 1.6, 0);
    let windy_b = render_case(1, 10.0, 1.5, 2.0, 1.6, 0);
    let (_, crown_b0, _) = stats(&still_b, true);
    let (_, crown_b1, _) = stats(&windy_b, true);
    let shift_b = crown_b1 - crown_b0;
    assert!(gpu_shift.distance(shift_b) > 0.05, "neighboring trees must vary spatially: A={gpu_shift:?} B={shift_b:?}");

    // 3. Shadow map (`visual_near`): root shadow stays locked while crown shadow shifts under wind.
    let shad0 = render_case(0, 0.0, 0.0, 2.0, 1.6, 2);
    let shad1 = render_case(0, 0.0, 1.5, 2.0, 1.6, 2);
    let root_diff = ((size / 2) as usize..size as usize)
        .flat_map(|y| (0..size as usize).map(move |x| y * size as usize + x))
        .filter(|&i| (shad0[i][0] - shad1[i][0]).abs() > 0.5)
        .count();
    let crown_diff = (0..(size / 2) as usize)
        .flat_map(|y| (0..size as usize).map(move |x| y * size as usize + x))
        .filter(|&i| (shad0[i][0] - shad1[i][0]).abs() > 0.5)
        .count();
    assert_eq!(root_diff, 0, "anchored root shadow should not move");
    assert!(crown_diff > 0, "swaying crown shadow must shift under wind");
}

#[test]
fn per_material_and_instance_wetness_packs_cleanly_without_corrupting_tags() {
    let p = project(json!([
        {"id": "tree-default", "name": "tree-default", "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Visual": {"kind": "model", "asset": "tree"}
        }},
        {"id": "tree-override", "name": "tree-override", "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Visual": {"kind": "model", "asset": "tree", "wetness": 0.2}
        }},
        {"id": "dry-box", "name": "dry-box", "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Visual": {"kind": "box", "wetness": 0.0}
        }}
    ]));
    let mut g = Stream {
        vertices: vec![
            ModelVertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO),
            ModelVertex::new(Vec3::X, Vec3::Y, Vec2::X),
            ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::Y),
        ],
        indices: vec![0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2],
        ..Default::default()
    };
    let model = Model {
        source: "tree".into(),
        pieces: vec![
            Piece {
                first: 0,
                count: 3,
                min: [0.; 3],
                max: [1., 1., 1.],
                material: Finish { wetness: 0.0, ..Default::default() },
                ..Default::default()
            },
            Piece {
                first: 3,
                count: 3,
                min: [0.; 3],
                max: [1., 1., 1.],
                material: Finish { wetness: 0.35, ..Default::default() },
                ..Default::default()
            },
            Piece {
                first: 6,
                count: 3,
                min: [0.; 3],
                max: [1., 1., 1.],
                material: Finish { wetness: 1.0, ..Default::default() },
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let box_model = Model {
        source: "box".into(),
        pieces: vec![Piece {
            first: 9,
            count: 3,
            min: [0.; 3],
            max: [1., 1., 1.],
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut m = Manifest::default();
    m.visuals.models = vec![model, box_model];
    m.visuals.slots = vec![0, 0, 1];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    plan.extract(&m.visuals, &camera(), 0.0, true, false, 16, None, |_| None);

    let tag_default = plan.roots[0].tag;
    let tag_override = plan.roots[1].tag;
    let tag_box = plan.roots[2].tag;
    let unpack_wet = |word: u32| 1.0 - (word >> 24) as f32 / 255.0;

    let opaque_instances: Vec<&Object> = plan
        .opaque
        .draws
        .iter()
        .flat_map(|d| &plan.instances[d.instances.start as usize..d.instances.end as usize])
        .collect();

    // Default entity inherits each piece's authored material wetness (0.0, 0.35, 1.0) while preserving tag.
    let mut inherited: Vec<(u32, f32)> = opaque_instances
        .iter()
        .filter(|o| (o.meta[0] & TAG_MASK) == tag_default)
        .map(|o| (o.meta[0], unpack_wet(o.meta[0])))
        .collect();
    inherited.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(inherited.len(), 3);
    assert_eq!(inherited[0].1, 0.0);
    assert!((inherited[1].1 - 0.35).abs() <= 1.0 / 255.0);
    assert_eq!(inherited[2].1, 1.0);
    // Default wetness == 1.0 leaves upper byte 0, so meta[0] == tag bit-for-bit.
    assert_eq!(inherited[2].0, tag_default);

    // Instance override Visual.wetness = Some(0.2) overrides every piece on that entity.
    let overridden: Vec<f32> = opaque_instances
        .iter()
        .filter(|o| (o.meta[0] & TAG_MASK) == tag_override)
        .map(|o| unpack_wet(o.meta[0]))
        .collect();
    assert_eq!(overridden.len(), 3);
    assert!(overridden.iter().all(|&w| (w - 0.2).abs() <= 1.0 / 255.0));

    // Non-imported primitive Visual.wetness = Some(0.0) packs cleanly too.
    let box_inst = opaque_instances
        .iter()
        .find(|o| (o.meta[0] & TAG_MASK) == tag_box)
        .expect("box instance present");
    assert_eq!(unpack_wet(box_inst.meta[0]), 0.0);

    // Diagnostics observation still resolves every placement with clean uncorrupted tags.
    let draws: Vec<_> = plan
        .opaque
        .draws
        .iter()
        .map(|d| (d.indices.clone(), d.instances.clone()))
        .collect();
    let batches = plan.measurements(tag_default, tag_box, &draws).unwrap();
    let observed_tags: Vec<u32> = batches
        .iter()
        .flat_map(|b| b.placements.iter().map(|pl| pl.tag))
        .collect();
    assert_eq!(observed_tags.iter().filter(|&&t| t == tag_default).count(), 3);
    assert_eq!(observed_tags.iter().filter(|&&t| t == tag_override).count(), 3);
    assert_eq!(observed_tags.iter().filter(|&&t| t == tag_box).count(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_material_wetness_scales_rain_albedo_and_specular_independently() {
    use crate::gpu::{buf, group, sample, tex, upload};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;
    use wgpu as w;

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: std::future::Future>(d: Option<&w::Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    let Some((d, q)) = crate::test_card::device() else { return };

    // Compile the exact production `visual_depth`, `visual`, and `model_surface` (`shade_surface`) shaders.
    let src = crate::materials::link_virtual(
        crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
        false,
    );
    let linked = crate::gpu::shader_source::link(&src, true);
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("main.wgsl wetness test"),
        source: w::ShaderSource::Wgsl(linked.into()),
    });
    let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
    let depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
    let color_pipe = crate::gpu::forward_surface(
        &d,
        &module,
        "visual",
        "model_surface",
        &formats,
        crate::gpu::ForwardFeatures::default(),
    );

    let size = 32u32;
    let color_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("wetness color"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba32Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("wetness motion"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba16Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("wetness depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::DEPTH,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    // Helper to build minimal 1x1 dummy textures for unused lighting/shadow tables.
    let make_tex = |fmt: w::TextureFormat, layers: u32, fill: Option<&[u8]>| {
        let t = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: fmt,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        if let Some(bytes) = fill {
            for layer in 0..layers {
                q.write_texture(
                    w::TexelCopyTextureInfo {
                        texture: &t,
                        mip_level: 0,
                        origin: w::Origin3d { x: 0, y: 0, z: layer },
                        aspect: w::TextureAspect::All,
                    },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes.len() as u32), rows_per_image: Some(1) },
                    w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let dim = if layers > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 };
        t.create_view(&w::TextureViewDescriptor { dimension: Some(dim), ..Default::default() })
    };

    // Depth arrays initialized to 0.0 (Reverse-Z far / unoccluded sun).
    let sun_pair = make_tex(w::TextureFormat::Depth32Float, 4, None);
    let sun_distant = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let local_depth = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let white = [255u8, 255, 255, 255];
    let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
    let mat_rgb = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let mat_orm = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&[64, 96, 140, 255]));
    let local_rad = d
        .create_texture(&w::TextureDescriptor {
            label: Some("local_rad_cube"),
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
        })
        .create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::CubeArray),
            ..Default::default()
        });
    let light_profiles = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let cloud_shadow = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

    let tile_sampler = d.create_sampler(&w::SamplerDescriptor {
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        ..Default::default()
    });
    let shadow_sampler = d.create_sampler(&w::SamplerDescriptor {
        compare: Some(w::CompareFunction::GreaterEqual),
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        ..Default::default()
    });

    let storage_zero = |bytes: usize| empty(&d, "zero storage", B::STORAGE, bytes);
    let uniform_zero = |bytes: usize| empty(&d, "zero uniform", B::UNIFORM, bytes);
    let probes_buf = storage_zero(256);
    let lights_buf = storage_zero(256);
    let clusters_buf = storage_zero(256);
    let nodes_buf = storage_zero(256);
    let joints_buf = upload(&d, "joints", B::STORAGE, &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
    let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
    let surfaces_buf = uniform_zero(art::material::MAX_LAYERS * 16);
    let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
    let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
    let frame_buf = empty(&d, "frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

    // Quad in XY plane facing +Z, covering the viewport cleanly.
    let verts = [
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1., 0.)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0., 1.)),
    ];
    let vbuf = upload(&d, "quad verts", B::STORAGE, &art::visual::pack::vertices(&verts));
    let ibuf = empty(&d, "inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>());
    let inst_ids = upload(&d, "inst ids", B::VERTEX, &[0u32]);

    let bind_depth = group(&d, &depth_pipe, &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf), buf(60, &vbuf)]);
    let bind_color = group(
        &d,
        &color_pipe,
        &[
            buf(0, &frame_buf),
            tex(39, &sun_pair),
            sample(3, &shadow_sampler),
            tex(37, &sun_distant),
            buf(28, &lights_buf),
            buf(29, &clusters_buf),
            buf(6, &probes_buf),
            tex(8, &noise_view),
            sample(9, &tile_sampler),
            tex(10, &mat_rgb),
            tex(11, &mat_orm),
            buf(12, &surfaces_buf),
            buf(13, &nodes_buf),
            tex(22, &sky_view),
            sample(23, &tile_sampler),
            tex(32, &local_rad),
            tex(33, &local_depth),
            buf(44, &lamp_book_buf),
            tex(45, &light_profiles),
            buf(46, &lamp_tables_buf),
            tex(47, &cloud_shadow),
            sample(34, &shadow_sampler),
            buf(14, &joints_buf),
            buf(15, &ibuf),
            buf(26, &deltas_buf), buf(60, &vbuf),
        ],
    );

    let eye = vec3(0.0, 0.0, 4.0);
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
    let clip = proj * view;

    let render_center = |storm_wetness: f32, mat_wetness: f32, debug_mode: u32, tag: u32, shading: Option<world::shading::Shading>| -> [f32; 4] {
        let mut fr = crate::lighting::Frame::default();
        fr.clip = clip;
        fr.previous = clip;
        fr.eye = eye.extend(0.0);
        fr.view = vec4(0., 0., -1., 0.);
        fr.screen = vec4(size as f32, size as f32, 1.0, 0.0);
        fr.lens = vec4(size as f32, 0.1, 100.0, 1.0);
        // Sun aimed nearly along the viewing reflection direction so specular change is pronounced.
        let sun_dir = vec3(0.15, 0.15, 0.977).normalize();
        fr.sun = sun_dir.extend(1.0);
        fr.direct = vec4(6.0, 6.0, 6.0, 1.0);
        fr.zenith = vec4(0.25, 0.3, 0.4, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.storm = vec4(0.0, 0.0, storm_wetness, 0.0);
        // settings.z selects debug channel: 0 = final, 3 = spec, 7 = base, 12 = tag id.
        fr.settings = [0, 0, debug_mode, 0];
        // Place probe grid far away so outside >= 1 and environment_diffuse is used cleanly.
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];
        q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));

        let shading_bits = shading.map_or(0, |s| s.packed() << 8);
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, shading_bits, 0, 0);
        let inst = Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: vec4(0.5, 0.5, 0.5, 1.0),
            glow: Vec4::ZERO,
            // High-roughness nonmetal (like porous bark or matte cloth).
            response: vec4(0.92, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(tag, mat_wetness), 0, meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        };
        q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&inst));

        let color_view = color_tex.create_view(&Default::default());
        let motion_view = motion_tex.create_view(&Default::default());
        let depth_view = depth_tex.create_view(&Default::default());
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("wetness depth prepass"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                    Some(w::RenderPassColorAttachment {
                        view: &motion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&depth_pipe);
            pass.set_bind_group(0, &bind_depth, &[]);
            pass.set_vertex_buffer(0, inst_ids.slice(..));
            pass.draw(0..6, 0..1);
        }
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("wetness model_surface"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                    Some(w::RenderPassColorAttachment {
                        view: &motion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&color_pipe);
            pass.set_bind_group(0, &bind_color, &[]);
            pass.set_vertex_buffer(0, inst_ids.slice(..));
            pass.draw(0..6, 0..1);
        }
        let row_bytes = (size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&d, "readback", B::COPY_DST | B::MAP_READ, (row_bytes * size) as usize);
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: &color_tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(size) } },
            w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait(
            Some(&d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mid = (size / 2) as usize;
        let row: &[[f32; 4]] = bytemuck::cast_slice(&data[mid * row_bytes as usize..mid * row_bytes as usize + size as usize * 16]);
        let px = row[mid];
        drop(data);
        staging.unmap();
        px
    };

    // 1. Base albedo channel (mode 7): bark (wetness=0) in heavy rain matches dry weather identically;
    //    wet surface (wetness=1) darkens by 1 - 0.19 * 0.9 = 0.829; intermediate (0.5) sits in between.
    let dry_base = render_center(0.0, 1.0, 7, 2005, None);
    let rain_bark_base = render_center(0.9, 0.0, 7, 2005, None);
    let rain_mid_base = render_center(0.9, 0.5, 7, 2005, None);
    let rain_wet_base = render_center(0.9, 1.0, 7, 2005, None);
    assert!((dry_base[0] - 0.5).abs() < 1e-4, "dry base should be 0.5, got {dry_base:?}");
    assert!(
        (rain_bark_base[0] - dry_base[0]).abs() < 1e-5,
        "wetness=0 bark in rain must match dry base: dry={dry_base:?} rain_bark={rain_bark_base:?}"
    );
    assert!(
        rain_wet_base[0] < rain_mid_base[0] && rain_mid_base[0] < rain_bark_base[0],
        "expected monotonic rain darkening: wet={} < mid={} < bark={}",
        rain_wet_base[0], rain_mid_base[0], rain_bark_base[0]
    );
    assert!(
        (rain_wet_base[0] - 0.5 * (1.0 - 0.19 * 0.9)).abs() < 2e-3,
        "full rain wetness darkening mismatch: got {}", rain_wet_base[0]
    );

    // 2. Specular channel (mode 3): bark (wetness=0) stays completely matte (identical to dry);
    //    wet surface (wetness=1) gets dramatically stronger specular highlight; 0.5 sits strictly between.
    let dry_spec = render_center(0.0, 1.0, 3, 2005, None);
    let rain_bark_spec = render_center(0.9, 0.0, 3, 2005, None);
    let rain_mid_spec = render_center(0.9, 0.5, 3, 2005, None);
    let rain_wet_spec = render_center(0.9, 1.0, 3, 2005, None);
    assert!(
        (rain_bark_spec[0] - dry_spec[0]).abs() < 1e-5,
        "wetness=0 bark specular in rain must match dry: dry={dry_spec:?} rain_bark={rain_bark_spec:?}"
    );
    assert!(
        rain_wet_spec[0] > rain_mid_spec[0] * 1.4 && rain_mid_spec[0] > rain_bark_spec[0] * 1.4,
        "expected monotonic rain specular boost: bark={} < mid={} < wet={}",
        rain_bark_spec[0], rain_mid_spec[0], rain_wet_spec[0]
    );

    // 3. Full lit channel (mode 0): bark (wetness=0) in heavy rain matches dry lighting identically,
    //    while wet surface differs clearly.
    let dry_lit = render_center(0.0, 1.0, 0, 2005, None);
    let rain_bark_lit = render_center(0.9, 0.0, 0, 2005, None);
    let rain_wet_lit = render_center(0.9, 1.0, 0, 2005, None);
    assert!(
        (rain_bark_lit[0] - dry_lit[0]).abs() < 1e-4,
        "wetness=0 bark final shading must match dry: dry={dry_lit:?} rain_bark={rain_bark_lit:?}"
    );
    assert!(
        (rain_wet_lit[0] - rain_bark_lit[0]).abs() > 0.05,
        "wetness=1 surface must diverge visibly from dry bark: bark={rain_bark_lit:?} wet={rain_wet_lit:?}"
    );

    // 4. Foliage / organic shading family: wetness scales organic spec_scale + roughness too.
    let foliage = Some(world::shading::Shading {
        family: world::shading::Family::Foliage,
        weight: 1.0,
        ..Default::default()
    });
    let foliage_dry = render_center(0.0, 1.0, 3, 2006, foliage);
    let foliage_rain_dry = render_center(0.9, 0.0, 3, 2006, foliage);
    let foliage_rain_wet = render_center(0.9, 1.0, 3, 2006, foliage);
    assert!(
        (foliage_rain_dry[0] - foliage_dry[0]).abs() < 1e-5,
        "wetness=0 foliage in rain must match dry foliage: dry={foliage_dry:?} rain_dry={foliage_rain_dry:?}"
    );
    assert!(
        foliage_rain_wet[0] > foliage_rain_dry[0] * 4.0,
        "wetness=1 foliage must show strong rain specular jump vs matte needles: dry={} wet={}",
        foliage_rain_dry[0], foliage_rain_wet[0]
    );
}

#[test]
fn runtime_material_overrides_pack_meta1_without_corrupting_joints_and_update_gi_albedo() {
    let p = project(
        json!([{"id":"rig","name":"Rig","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig"}}}]),
    );
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "rig");
    m.visuals.slots = vec![0];
    let model = &mut m.visuals.models[0];
    model.pieces[0].skin = Some(0);
    model.pieces[0].material.roughness = 0.7;
    model.pieces[0].material.metallic = 0.1;
    model.pieces[0].material.color = [0.8, 0.8, 0.8, 1.0];
    model.pieces[0].material.average = [1.0, 1.0, 1.0];
    model.rig.nodes.push(Node::default());
    model.rig.skins.push(Skin {
        joints: vec![0],
        inverse: vec![Mat4::IDENTITY.to_cols_array()],
    });
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();

    // 1. Default presentation keeps upper 12 bits of meta[1] strictly zero (bit-identical to legacy).
    plan.extract(&m.visuals, &camera(), 0., true, false, 32, None, |_| {
        Some(Presentation::default())
    });
    assert_eq!(plan.instances[0].meta[1], 1);
    let base_gi_albedo = plan.proxies[0].albedo[0];

    // 2. Full override in direct weight mode packs all 12 upper bits without corrupting joint base 1,
    //    and applies metallic before GI proxy albedo computation.
    let weight_state = Presentation {
        roughness: Some(0.25),
        metallic: Some(1.0),
        wetness: Some(0.5),
        wetness_direct: Some(true),
        layer_blend: Some(0.5),
        ..Default::default()
    };
    plan.extract(&m.visuals, &camera(), 0., true, false, 32, None, |_| {
        Some(weight_state.clone())
    });
    let inst = plan.instances[0];
    assert_eq!(inst.meta[1] & JOINT_MASK, 1, "joint base must stay intact");
    let flags = inst.meta[1] >> 20;
    assert_eq!(flags & 0xff, 128, "layer_blend=0.5 encodes 1 + round(0.5*254) = 128");
    assert_ne!(flags & MAT_ROUGH_OVERRIDE, 0);
    assert_ne!(flags & MAT_METAL_OVERRIDE, 0);
    assert_ne!(flags & MAT_WETNESS_DIRECT, 0);
    assert_ne!(flags & MAT_LAYER_BLEND_WEIGHT, 0);
    assert!((inst.response.x - 0.25).abs() < 1e-6);
    assert!((inst.response.y - 1.0).abs() < 1e-6);
    assert_eq!(inst.meta[0] >> 24, 128);
    // Metallic 1.0 dims GI diffuse proxy albedo by (1 - 1.0 * 0.25) vs 0.1 -> (1 - 0.1 * 0.25).
    assert!(
        plan.proxies[0].albedo[0] < base_gi_albedo * 0.82,
        "expected metallic override to reduce GI proxy albedo: base={base_gi_albedo} now={}",
        plan.proxies[0].albedo[0]
    );

    // 3. Offset mode clears bit 31 and encodes signed [-1, +1] around 128.
    let offset_state = Presentation {
        layer_blend_offset: Some(-0.5),
        ..Default::default()
    };
    plan.extract(&m.visuals, &camera(), 0., true, false, 32, None, |_| {
        Some(offset_state.clone())
    });
    let off_flags = plan.instances[0].meta[1] >> 20;
    assert_eq!(plan.instances[0].meta[1] & JOINT_MASK, 1);
    assert_eq!(off_flags & MAT_LAYER_BLEND_WEIGHT, 0);
    assert_eq!(off_flags & 0xff, 65, "offset -0.5 encodes round(-0.5*127 + 128) = 65");

    // 4. High 20-bit joint indices survive bit packing intact.
    let high_packed = pack_joints_material(0x000a_bcde, 0x0fff);
    assert_eq!(high_packed & JOINT_MASK, 0x000a_bcde);
    assert_eq!(high_packed >> 20, 0x0fff);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_runtime_material_overrides_and_dynamic_custom_params() {
    use crate::gpu::{buf, group, sample, tex, upload};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;
    use wgpu as w;

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: std::future::Future>(d: Option<&w::Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    let Some((d, q)) = crate::test_card::device() else { return };

    // Compile production shaders with custom material #0 reading f.material_params[0].
    let custom_graph: world::graphics::Graph = serde_json::from_value(json!({
        "version": 1,
        "budget": {"width": 64, "height": 64, "bytes": 1048576, "operationsPerPixel": 128},
        "materials": [{
            "id": "dyn_mat",
            "entities": ["quad"],
            "params": [0.1, 0.2, 0.3, 0.4],
            "source": "return SurfaceOutput(p.params.rgb, p.params.w, p.metallic, vec3f(0.));"
        }]
    }))
    .unwrap();
    let src = crate::materials::link_virtual(
        crate::materials::link(custom_graph.apply_materials(include_str!("shaders/main.wgsl")), false),
        false,
    );
    let linked = crate::gpu::shader_source::link(&src, true);
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("main.wgsl runtime materials test"),
        source: w::ShaderSource::Wgsl(linked.into()),
    });
    let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
    let depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
    let model_pipe = crate::gpu::forward_surface(&d, &module, "visual", "model_surface", &formats, crate::gpu::ForwardFeatures::default());
    let deep_pipe = crate::gpu::forward_surface(&d, &module, "visual", "deep_surface", &formats, crate::gpu::ForwardFeatures::default());

    let size = 32u32;
    let color_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("rt mat color"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba32Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("rt mat motion"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba16Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("rt mat depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::DEPTH,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let make_tex = |fmt: w::TextureFormat, layers: &[[u8; 4]]| {
        let count = layers.len() as u32;
        let t = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: count },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: fmt,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        if fmt != w::TextureFormat::Depth32Float {
            for (layer, bytes) in layers.iter().enumerate() {
                q.write_texture(
                    w::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: w::Origin3d { x: 0, y: 0, z: layer as u32 }, aspect: w::TextureAspect::All },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
                    w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let dim = if count > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 };
        t.create_view(&w::TextureViewDescriptor { dimension: Some(dim), ..Default::default() })
    };

    let sun_pair = make_tex(w::TextureFormat::Depth32Float, &[[0; 4]; 4]);
    let sun_distant = make_tex(w::TextureFormat::Depth32Float, &[[0; 4]; 2]);
    let local_depth = make_tex(w::TextureFormat::Depth32Float, &[[0; 4]; 2]);
    let white = [255u8, 255, 255, 255];
    let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, &[white]);
    // Layer 0: base red surface (rough=0.8, metal=0.2 in ORM).
    // Layer 1: relief map (occ=1.0, mask g=181 -> 0.504 linear, height a=51 -> 0.2).
    // Layer 2: second layer blue surface (rough=0.5, metal=0.0).
    let mat_rgb = make_tex(w::TextureFormat::Rgba8Unorm, &[[255, 0, 0, 255], [255, 181, 255, 51], [0, 0, 255, 255]]);
    let mat_orm = make_tex(w::TextureFormat::Rgba8Unorm, &[[128, 128, 204, 51], [128, 128, 0, 0], [128, 128, 128, 0]]);
    let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, &[[64, 96, 140, 255]]);
    let local_rad = d
        .create_texture(&w::TextureDescriptor {
            label: Some("local_rad_cube"),
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
        })
        .create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::CubeArray),
            ..Default::default()
        });
    let light_profiles = make_tex(w::TextureFormat::Rgba8Unorm, &[white, white]);
    let cloud_shadow = make_tex(w::TextureFormat::Rgba8Unorm, &[white]);

    let tile_sampler = d.create_sampler(&w::SamplerDescriptor { mag_filter: w::FilterMode::Linear, min_filter: w::FilterMode::Linear, ..Default::default() });
    let shadow_sampler = d.create_sampler(&w::SamplerDescriptor { compare: Some(w::CompareFunction::GreaterEqual), mag_filter: w::FilterMode::Linear, min_filter: w::FilterMode::Linear, ..Default::default() });

    let storage_zero = |bytes: usize| empty(&d, "zero storage", B::STORAGE, bytes);
    let uniform_zero = |bytes: usize| empty(&d, "zero uniform", B::UNIFORM, bytes);
    let probes_buf = storage_zero(256);
    let lights_buf = storage_zero(256);
    let nodes_buf = storage_zero(256);
    // Cluster buffer holding 2-word relief link table for slot 0 -> relief slot 1, second layer slot 2.
    let mut cluster_words = vec![0u32; crate::lighting::clusters::WORDS + crate::decals::WORDS];
    let link_base = crate::lighting::clusters::WORDS + crate::decals::GRID_WORDS + crate::decals::MAX * crate::decals::ROW_WORDS;
    // relief=slot1(+1=2), second=slot2(+1=3); word 1: height=0, follow=15, sharpness=0.
    cluster_words[link_base] = 2u32 | (3u32 << 16);
    cluster_words[link_base + 1] = 15u32 << 8;
    let clusters_buf = upload(&d, "clusters", B::STORAGE, &cluster_words);

    let joints_buf = upload(&d, "joints", B::STORAGE, &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
    let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
    let mut surfaces_data = vec![[0f32; 4]; art::material::MAX_LAYERS];
    for slot in 0..3 {
        surfaces_data[slot] = [1.0, 0.0, 0.0, 1.0];
    }
    let surfaces_buf = upload(&d, "surfaces", B::UNIFORM, &surfaces_data);
    let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
    let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
    let frame_buf = empty(&d, "frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

    let verts = [
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1., 0.)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0., 1.)),
    ];
    let vbuf = upload(&d, "quad verts", B::STORAGE, &art::visual::pack::vertices(&verts));
    let id_buf = upload(&d, "inst ids", B::VERTEX, &[0u32]);
    let ibuf = empty(&d, "inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>());

    let bind_depth = group(&d, &depth_pipe, &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf), buf(60, &vbuf)]);
    let make_color_bg = |pipe: &w::RenderPipeline| {
        group(
            &d,
            pipe,
            &[
                buf(0, &frame_buf),
                tex(39, &sun_pair),
                sample(3, &shadow_sampler),
                tex(37, &sun_distant),
                buf(28, &lights_buf),
                buf(29, &clusters_buf),
                buf(6, &probes_buf),
                tex(8, &noise_view),
                sample(9, &tile_sampler),
                tex(10, &mat_rgb),
                tex(11, &mat_orm),
                buf(12, &surfaces_buf),
                buf(13, &nodes_buf),
                tex(22, &sky_view),
                sample(23, &tile_sampler),
                tex(32, &local_rad),
                tex(33, &local_depth),
                buf(44, &lamp_book_buf),
                tex(45, &light_profiles),
                buf(46, &lamp_tables_buf),
                tex(47, &cloud_shadow),
                sample(34, &shadow_sampler),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf), buf(60, &vbuf),
            ],
        )
    };
    let bind_model = make_color_bg(&model_pipe);
    let bind_deep = make_color_bg(&deep_pipe);

    let eye = vec3(0.0, 0.0, 4.0);
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
    let clip = proj * view;

    let render = |use_deep: bool, debug_mode: u32, inst: Object, mat_param0: Vec4, custom_tag: u32| -> [f32; 4] {
        let mut fr = crate::lighting::Frame::default();
        fr.clip = clip;
        fr.previous = clip;
        fr.eye = eye.extend(0.0);
        fr.view = vec4(0., 0., -1., 0.);
        fr.screen = vec4(size as f32, size as f32, 1.0, 0.0);
        fr.lens = vec4(size as f32, 0.1, 100.0, 1.0);
        fr.sun = vec3(0.15, 0.15, 0.977).normalize().extend(1.0);
        fr.direct = vec4(6.0, 6.0, 6.0, 1.0);
        fr.zenith = vec4(0.25, 0.3, 0.4, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.storm = Vec4::ZERO; // Dry weather (storm.z == 0)
        fr.shading = [crate::quality::LAYER_BLEND, 0, 0, 0];
        fr.decal = [
            crate::decals::LEVELS as u32,
            crate::lighting::clusters::WORDS as u32,
            (crate::lighting::clusters::WORDS + crate::decals::GRID_WORDS) as u32,
            0,
        ];
        fr.material_ids = [[u32::MAX; 4]; world::graphics::MAX_MATERIALS];
        fr.material_ids[0][0] = custom_tag;
        fr.material_params[0] = mat_param0;
        fr.settings = [0, 0, debug_mode, 0];
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];
        q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));
        q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&inst));

        let color_view = color_tex.create_view(&Default::default());
        let motion_view = motion_tex.create_view(&Default::default());
        let depth_view = depth_tex.create_view(&Default::default());
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("rt mat depth"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment { view: &color_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                    Some(w::RenderPassColorAttachment { view: &motion_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(&depth_pipe);
            pass.set_bind_group(0, &bind_depth, &[]);
            pass.set_vertex_buffer(0, id_buf.slice(..));
            pass.draw(0..6, 0..1);
        }
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("rt mat surface"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment { view: &color_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                    Some(w::RenderPassColorAttachment { view: &motion_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(if use_deep { &deep_pipe } else { &model_pipe });
            pass.set_bind_group(0, if use_deep { &bind_deep } else { &bind_model }, &[]);
            pass.set_vertex_buffer(0, id_buf.slice(..));
            pass.draw(0..6, 0..1);
        }
        let row_bytes = (size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&d, "readback", B::COPY_DST | B::MAP_READ, (row_bytes * size) as usize);
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: &color_tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(size) } },
            w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait(Some(&d), std::future::poll_fn(|_| match done.lock().unwrap().take() { Some(r) => Poll::Ready(r), None => Poll::Pending })).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mid = (size / 2) as usize;
        let row: &[[f32; 4]] = bytemuck::cast_slice(&data[mid * row_bytes as usize..mid * row_bytes as usize + size as usize * 16]);
        let px = row[mid];
        drop(data);
        staging.unmap();
        px
    };

    let make_inst = |tag: u32, rough: f32, metal: f32, wet: f32, mat_flags: u32, layer: u32| {
        let (meta2, meta3, cm2) = pack_material_slots(layer, NO_LAYER, 0, 0, 0);
        Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: vec4(1.0, 1.0, 1.0, 1.0),
            glow: Vec4::ZERO,
            response: vec4(rough, metal, 1.0, 0.0),
            meta: [pack_tag_wetness(tag, wet), pack_joints_material(0, mat_flags), meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        }
    };

    // 1. Roughness & metallic override replace ORM map (0.8 rough, 0.2 metal) instead of multiplying.
    let legacy_rm = render(false, 15, make_inst(2001, 0.5, 0.5, 1.0, 0, 0), Vec4::ZERO, 9999);
    assert!((legacy_rm[0] - 0.4).abs() < 0.02, "legacy rough=0.5*0.8=0.4, got {legacy_rm:?}");
    assert!((legacy_rm[1] - 0.1).abs() < 0.02, "legacy metal=0.5*0.2=0.1, got {legacy_rm:?}");

    let ov_flags = pack_material_flags(Some(0.15), Some(0.9), None, None, None);
    let override_rm = render(false, 15, make_inst(2001, 0.15, 0.9, 1.0, ov_flags, 0), Vec4::ZERO, 9999);
    assert!((override_rm[0] - 0.15).abs() < 0.02, "roughness override must replace ORM: got {override_rm:?}");
    assert!((override_rm[1] - 0.9).abs() < 0.02, "metallic override must replace ORM: got {override_rm:?}");

    // 2. wetnessDirect in dry weather (f.storm.z == 0) darkens albedo and lowers roughness directly.
    let dry_base = render(false, 7, make_inst(2001, 0.9, 0.0, 1.0, 0, NO_LAYER), Vec4::ZERO, 9999);
    let wd_flags = pack_material_flags(None, None, Some(true), None, None);
    let wet_direct_base = render(false, 7, make_inst(2001, 0.9, 0.0, 1.0, wd_flags, NO_LAYER), Vec4::ZERO, 9999);
    assert!((dry_base[0] - 1.0).abs() < 1e-3, "dry base expected 1.0, got {dry_base:?}");
    assert!((wet_direct_base[0] - 0.81).abs() < 0.02, "wetnessDirect=true in dry weather must darken by 0.81: got {wet_direct_base:?}");

    // 3. Layer blend weight mode and offset mode on deep_surface (layer 0 red -> layer 2 blue).
    let w0 = pack_material_flags(None, None, None, Some(0.0), None);
    let w1 = pack_material_flags(None, None, None, Some(1.0), None);
    let w_half = pack_material_flags(None, None, None, Some(0.5), None);
    let base_w0 = render(true, 7, make_inst(2001, 0.5, 0.0, 0.0, w0, 0), Vec4::ZERO, 9999);
    let base_w1 = render(true, 7, make_inst(2001, 0.5, 0.0, 0.0, w1, 0), Vec4::ZERO, 9999);
    let base_wh = render(true, 7, make_inst(2001, 0.5, 0.0, 0.0, w_half, 0), Vec4::ZERO, 9999);
    assert!(base_w0[0] > 0.95 && base_w0[2] < 0.05, "layerBlend=0 must show pure red: {base_w0:?}");
    assert!(base_w1[0] < 0.05 && base_w1[2] > 0.95, "layerBlend=1 must show pure blue: {base_w1:?}");
    assert!((base_wh[0] - 0.5).abs() < 0.04 && (base_wh[2] - 0.5).abs() < 0.04, "layerBlend=0.5 must mix 50/50: {base_wh:?}");

    let off_neg = pack_material_flags(None, None, None, None, Some(-1.0));
    let off_pos = pack_material_flags(None, None, None, None, Some(1.0));
    let base_off_neg = render(true, 7, make_inst(2001, 0.5, 0.0, 0.0, off_neg, 0), Vec4::ZERO, 9999);
    let base_off_pos = render(true, 7, make_inst(2001, 0.5, 0.0, 0.0, off_pos, 0), Vec4::ZERO, 9999);
    assert!(base_off_neg[0] > 0.95 && base_off_neg[2] < 0.05, "layerBlendOffset=-1 must clear second layer: {base_off_neg:?}");
    assert!(base_off_pos[0] < 0.05 && base_off_pos[2] > 0.95, "layerBlendOffset=+1 must fill second layer: {base_off_pos:?}");

    // 4. Dynamic f.material_params[0] updates custom WGSL material without recompiling shaders.
    let dyn_a = render(false, 7, make_inst(2000, 0.5, 0.0, 0.0, 0, NO_LAYER), vec4(0.1, 0.8, 0.2, 0.3), 2000);
    let dyn_a_rm = render(false, 15, make_inst(2000, 0.5, 0.0, 0.0, 0, NO_LAYER), vec4(0.1, 0.8, 0.2, 0.3), 2000);
    let dyn_b = render(false, 7, make_inst(2000, 0.5, 0.0, 0.0, 0, NO_LAYER), vec4(0.9, 0.2, 0.1, 0.7), 2000);
    let dyn_b_rm = render(false, 15, make_inst(2000, 0.5, 0.0, 0.0, 0, NO_LAYER), vec4(0.9, 0.2, 0.1, 0.7), 2000);
    assert!((dyn_a[0] - 0.1).abs() < 0.02 && (dyn_a[1] - 0.8).abs() < 0.02 && (dyn_a[2] - 0.2).abs() < 0.02, "dyn_a base: {dyn_a:?}");
    assert!((dyn_a_rm[0] - 0.3).abs() < 0.02, "dyn_a rough: {dyn_a_rm:?}");
    assert!((dyn_b[0] - 0.9).abs() < 0.02 && (dyn_b[1] - 0.2).abs() < 0.02 && (dyn_b[2] - 0.1).abs() < 0.02, "dyn_b base: {dyn_b:?}");
    assert!((dyn_b_rm[0] - 0.7).abs() < 0.02, "dyn_b rough: {dyn_b_rm:?}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_dynamic_runtime_decal_past_256_projects_with_zero_static_decals() {
    use crate::gpu::{buf, group, sample, tex, upload};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;
    use wgpu as w;

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: std::future::Future>(d: Option<&w::Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    let Some((d, q)) = crate::test_card::device() else { return };

    let src = crate::materials::link_virtual(
        crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
        false,
    );
    let linked = crate::gpu::shader_source::link(&src, true);
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("main.wgsl runtime decal test"),
        source: w::ShaderSource::Wgsl(linked.into()),
    });
    let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
    let depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
    let color_pipe = crate::gpu::forward_surface(&d, &module, "visual", "model_surface", &formats, crate::gpu::ForwardFeatures::default());

    let size = 32u32;
    let color_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("decal color"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba32Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("decal motion"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgba16Float,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("decal depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::DEPTH,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let make_tex = |fmt: w::TextureFormat, layers: u32, fill: Option<&[u8]>| {
        let t = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: fmt,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        if let Some(bytes) = fill {
            for layer in 0..layers {
                q.write_texture(
                    w::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: w::Origin3d { x: 0, y: 0, z: layer }, aspect: w::TextureAspect::All },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes.len() as u32), rows_per_image: Some(1) },
                    w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let dim = if layers > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 };
        t.create_view(&w::TextureViewDescriptor { dimension: Some(dim), ..Default::default() })
    };

    let sun_pair = make_tex(w::TextureFormat::Depth32Float, 4, None);
    let sun_distant = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let local_depth = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let white = [255u8, 255, 255, 255];
    let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
    let mat_rgb = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let mat_orm = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&[64, 96, 140, 255]));
    let local_rad = d
        .create_texture(&w::TextureDescriptor {
            label: Some("local_rad_cube"),
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
        })
        .create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::CubeArray),
            ..Default::default()
        });
    let light_profiles = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let cloud_shadow = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

    let tile_sampler = d.create_sampler(&w::SamplerDescriptor { mag_filter: w::FilterMode::Linear, min_filter: w::FilterMode::Linear, ..Default::default() });
    let shadow_sampler = d.create_sampler(&w::SamplerDescriptor { compare: Some(w::CompareFunction::GreaterEqual), mag_filter: w::FilterMode::Linear, min_filter: w::FilterMode::Linear, ..Default::default() });

    let storage_zero = |bytes: usize| empty(&d, "zero storage", B::STORAGE, bytes);
    let uniform_zero = |bytes: usize| empty(&d, "zero uniform", B::UNIFORM, bytes);
    let probes_buf = storage_zero(256);
    let lights_buf = storage_zero(256);
    let clusters_buf = empty(&d, "decal clusters", B::STORAGE | B::COPY_DST, (crate::lighting::clusters::WORDS + crate::decals::WORDS) * 4);
    let nodes_buf = storage_zero(256);
    let joints_buf = upload(&d, "joints", B::STORAGE, &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
    let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
    let surfaces_buf = uniform_zero(art::material::MAX_LAYERS * 16);
    let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
    let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
    let frame_buf = empty(&d, "frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

    // Floor quad in XZ plane facing +Y so decals projecting along local -Y hit dead-on.
    let verts = [
        ModelVertex::new(vec3(-2.0, 0.0, -2.0), Vec3::Y, vec2(0., 0.)),
        ModelVertex::new(vec3(-2.0, 0.0, 2.0), Vec3::Y, vec2(0., 1.)),
        ModelVertex::new(vec3(2.0, 0.0, 2.0), Vec3::Y, vec2(1., 1.)),
        ModelVertex::new(vec3(-2.0, 0.0, -2.0), Vec3::Y, vec2(0., 0.)),
        ModelVertex::new(vec3(2.0, 0.0, 2.0), Vec3::Y, vec2(1., 1.)),
        ModelVertex::new(vec3(2.0, 0.0, -2.0), Vec3::Y, vec2(1., 0.)),
    ];
    let vbuf = upload(&d, "floor verts", B::STORAGE, &art::visual::pack::vertices(&verts));
    let id_buf = upload(&d, "floor inst ids", B::VERTEX, &[0u32]);
    let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, 0, 0, 0);
    let inst = Object {
        current: rows(Mat4::IDENTITY),
        previous: rows(Mat4::IDENTITY),
        tint: vec4(1.0, 1.0, 1.0, 1.0),
        glow: Vec4::ZERO,
        response: vec4(0.9, 0.0, 1.0, 0.0),
        meta: [pack_tag_wetness(2000, 0.0), 0, meta2, meta3],
        uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
        custom_mat: [0, 0, cm2, 0],
    };
    let ibuf = upload(&d, "inst", B::STORAGE | B::COPY_DST, &[inst]);

    let bind_depth = group(&d, &depth_pipe, &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf), buf(60, &vbuf)]);
    let bind_color = group(
        &d,
        &color_pipe,
        &[
            buf(0, &frame_buf),
            tex(39, &sun_pair),
            sample(3, &shadow_sampler),
            tex(37, &sun_distant),
            buf(28, &lights_buf),
            buf(29, &clusters_buf),
            buf(6, &probes_buf),
            tex(8, &noise_view),
            sample(9, &tile_sampler),
            tex(10, &mat_rgb),
            tex(11, &mat_orm),
            buf(12, &surfaces_buf),
            buf(13, &nodes_buf),
            tex(22, &sky_view),
            sample(23, &tile_sampler),
            tex(32, &local_rad),
            tex(33, &local_depth),
            buf(44, &lamp_book_buf),
            tex(45, &light_profiles),
            buf(46, &lamp_tables_buf),
            tex(47, &cloud_shadow),
            sample(34, &shadow_sampler),
            buf(14, &joints_buf),
            buf(15, &ibuf),
            buf(26, &deltas_buf), buf(60, &vbuf),
        ],
    );

    let eye = vec3(0.0, 4.0, 0.01);
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::NEG_Z);
    let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
    let clip = proj * view;

    let render_with_decals = |decals: &crate::decals::Decals, debug_mode: u32| -> [f32; 4] {
        q.write_buffer(
            &clusters_buf,
            (crate::lighting::clusters::WORDS * 4) as u64,
            bytemuck::cast_slice(&decals.words()),
        );
        let mut fr = crate::lighting::Frame::default();
        fr.clip = clip;
        fr.previous = clip;
        fr.eye = eye.extend(0.0);
        fr.view = vec4(0., -1., 0., 0.);
        fr.screen = vec4(size as f32, size as f32, 1.0, 0.0);
        fr.lens = vec4(size as f32, 0.1, 100.0, 1.0);
        fr.sun = Vec3::Y.extend(1.0);
        fr.direct = vec4(4.0, 4.0, 4.0, 1.0);
        fr.zenith = vec4(0.25, 0.3, 0.4, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.decal = decals.header();
        fr.decal_grid = decals.grids();
        fr.settings = [0, 0, debug_mode, 0];
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];
        q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));

        let color_view = color_tex.create_view(&Default::default());
        let motion_view = motion_tex.create_view(&Default::default());
        let depth_view = depth_tex.create_view(&Default::default());
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("decal depth"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment { view: &color_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                    Some(w::RenderPassColorAttachment { view: &motion_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(&depth_pipe);
            pass.set_bind_group(0, &bind_depth, &[]);
            pass.set_vertex_buffer(0, id_buf.slice(..));
            pass.draw(0..6, 0..1);
        }
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("decal forward"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment { view: &color_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                    Some(w::RenderPassColorAttachment { view: &motion_view, depth_slice: None, resolve_target: None, ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store } }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(&color_pipe);
            pass.set_bind_group(0, &bind_color, &[]);
            pass.set_vertex_buffer(0, id_buf.slice(..));
            pass.draw(0..6, 0..1);
        }
        let row_bytes = (size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&d, "readback", B::COPY_DST | B::MAP_READ, (row_bytes * size) as usize);
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: &color_tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(size) } },
            w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait(Some(&d), std::future::poll_fn(|_| match done.lock().unwrap().take() { Some(r) => Poll::Ready(r), None => Poll::Pending })).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mid = (size / 2) as usize;
        let row: &[[f32; 4]] = bytemuck::cast_slice(&data[mid * row_bytes as usize..mid * row_bytes as usize + size as usize * 16]);
        let px = row[mid];
        drop(data);
        staging.unmap();
        px
    };

    // Scenario A: 0 static decals + 1 runtime decal painting vivid green + roughness 0.2.
    let empty_p = project(json!([]));
    let mut dec_zero = crate::decals::Decals::new(&empty_p, false);
    let mut rt_one = world::RuntimeDecals::default();
    rt_one.items.insert(
        "splat".into(),
        world::RuntimeDecal {
            translation: [0., 0., 0.],
            rotation: [0., 0., 0., 1.],
            size: [2., 2., 2.],
            color: [0., 1., 0.],
            opacity: 1.,
            shape: "box".into(),
            edge: 0.05,
            roughness: Some(0.2),
            metallic: None,
            normal: 1.,
            emission: 0.,
            texture: None,
            emissive: None,
            attach: None,
            bone: None,
            target_only: false,
            local_space: false,
            born_tick: 1,
            ttl_ticks: None,
            fade_ticks: None,
            serial: 0,
        },
    );
    assert!(dec_zero.update(true, true, [0., 0.], Some(&rt_one), 1., |_| None, |_| None));
    assert_eq!(dec_zero.header()[3], 1);
    let green_base = render_with_decals(&dec_zero, 7);
    let green_rm = render_with_decals(&dec_zero, 15);
    assert!(green_base[0] < 0.05 && green_base[1] > 0.95 && green_base[2] < 0.05, "0 static + 1 runtime green decal failed: {green_base:?}");
    assert!((green_rm[0] - 0.2).abs() < 0.02, "runtime decal roughness override failed: {green_rm:?}");

    // The same floor drawn as a piece that takes no decals keeps its own white and its own roughness.
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&Object { custom_mat: [0, 0, cm2 | NO_DECALS, 0], ..inst }));
    let bare_base = render_with_decals(&dec_zero, 7);
    let bare_rm = render_with_decals(&dec_zero, 15);
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&inst));
    assert!(bare_base[0] > 0.9 && bare_base[1] > 0.9 && bare_base[2] > 0.9, "receivesDecals:false was painted: {bare_base:?}");
    assert!((bare_rm[0] - 0.9).abs() < 0.02, "receivesDecals:false lost its roughness: {bare_rm:?}");

    // Scenario B: 256 static decals far away + runtime decal at global index 300 (> 256!) painting blue + roughness 0.35.
    let far_static: Vec<Value> = (0..256)
        .map(|i| json!({"id":format!("s{i}"),"name":"S","components":{"Transform":{"translation":[120.,0.,120.]},"Decal":{"size":[1.,1.,1.],"color":"#808080"}}}))
        .collect();
    let big_p = project(Value::Array(far_static));
    let mut dec_big = crate::decals::Decals::new(&big_p, false);
    let mut rt_many = world::RuntimeDecals::default();
    for i in 0..60u32 {
        let is_target = i == 44; // global row 256 + 44 = 300
        rt_many.items.insert(
            format!("d{i}"),
            world::RuntimeDecal {
                translation: if is_target { [0., 0., 0.] } else { [-120., 0., -120.] },
                rotation: [0., 0., 0., 1.],
                size: [2., 2., 2.],
                color: if is_target { [0., 0., 1.] } else { [1., 0., 0.] },
                opacity: 1.,
                shape: "box".into(),
                edge: 0.05,
                roughness: if is_target { Some(0.35) } else { None },
                metallic: None,
                normal: 1.,
                emission: 0.,
                texture: None,
                emissive: None,
                attach: None,
                bone: None,
                target_only: false,
                local_space: false,
                born_tick: 1,
                ttl_ticks: None,
                fade_ticks: None,
                serial: i,
            },
        );
    }
    assert!(dec_big.update(true, true, [0., 0.], Some(&rt_many), 1., |_| None, |_| None));
    assert_eq!(dec_big.header()[3], 316);
    let blue_base = render_with_decals(&dec_big, 7);
    let blue_rm = render_with_decals(&dec_big, 15);
    assert!(blue_base[0] < 0.05 && blue_base[1] < 0.05 && blue_base[2] > 0.95, "decal index 300 (>256) failed: {blue_base:?}");
    assert!((blue_rm[0] - 0.35).abs() < 0.02, "decal index 300 roughness failed: {blue_rm:?}");

    // Scenario C: entity-scoped (`targetOnly: true`) decal paints ONLY the matching entity tag
    // and never bleeds onto an overlapping entity with a different tag.
    let mut dec_scoped = crate::decals::Decals::new(&empty_p, false);
    let mut rt_scoped = world::RuntimeDecals::default();
    rt_scoped.items.insert(
        "wound".into(),
        world::RuntimeDecal {
            translation: [0., 0., 0.],
            rotation: [0., 0., 0., 1.],
            size: [2., 2., 2.],
            color: [1., 0., 0.],
            opacity: 1.,
            shape: "box".into(),
            edge: 0.05,
            roughness: Some(0.15),
            metallic: None,
            normal: 1.,
            emission: 0.,
            texture: None,
            emissive: None,
            attach: Some("target".into()),
            bone: None,
            target_only: true,
            local_space: false,
            born_tick: 1,
            ttl_ticks: None,
            fade_ticks: None,
            serial: 0,
        },
    );
    let att_scoped = |id: &str, _bone: Option<&str>| {
        (id == "target").then_some(crate::decals::Attachment {
            tag: 2055,
            mesh_world: Mat4::IDENTITY,
            bone_world: None,
            bone_delta: None,
            visible: true,
        })
    };
    assert!(dec_scoped.update_with_attachments(true, true, [0., 0.], Some(&rt_scoped), 1., |_| None, att_scoped, |_| None));
    // Instance with matching tag 2055 is painted red.
    let mut tagged_hit = inst;
    tagged_hit.meta[0] = (inst.meta[0] & 0xff00_0000) | 2055;
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&tagged_hit));
    let hit_base = render_with_decals(&dec_scoped, 7);
    assert!(hit_base[0] > 0.95 && hit_base[1] < 0.05 && hit_base[2] < 0.05, "targetOnly matching tag was not painted: {hit_base:?}");
    // Instance with non-matching tag 2099 stays clean white (zero bleed!).
    let mut tagged_miss = inst;
    tagged_miss.meta[0] = (inst.meta[0] & 0xff00_0000) | 2099;
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&tagged_miss));
    let miss_base = render_with_decals(&dec_scoped, 7);
    assert!(miss_base[0] > 0.9 && miss_base[1] > 0.9 && miss_base[2] > 0.9, "targetOnly bled onto non-matching tag: {miss_base:?}");

    // Scenario D: `localSpace: true` projects in the attached mesh's undeformed local vertex
    // space so a translated/deformed mesh carries the decal strictly in mesh-local coordinates.
    let mut dec_local = crate::decals::Decals::new(&empty_p, false);
    let mut rt_local = world::RuntimeDecals::default();
    rt_local.items.insert(
        "rune".into(),
        world::RuntimeDecal {
            translation: [-0.5, 0., 0.],
            rotation: [0., 0., 0., 1.],
            size: [0.4, 2.0, 0.4],
            color: [0., 1., 1.],
            opacity: 1.,
            shape: "box".into(),
            edge: 0.05,
            roughness: Some(0.25),
            metallic: None,
            normal: 1.,
            emission: 0.,
            texture: None,
            emissive: None,
            attach: Some("target".into()),
            bone: None,
            target_only: true,
            local_space: true,
            born_tick: 1,
            ttl_ticks: None,
            fade_ticks: None,
            serial: 0,
        },
    );
    // Mesh shifted +0.5 on X: world center (0, 0, 0) corresponds to mesh-local (-0.5, 0, 0) -> HIT cyan.
    let shift_pos = Mat4::from_translation(vec3(0.5, 0.0, 0.0));
    let att_pos = |id: &str, _bone: Option<&str>| {
        (id == "target").then_some(crate::decals::Attachment {
            tag: 2055,
            mesh_world: shift_pos,
            bone_world: None,
            bone_delta: None,
            visible: true,
        })
    };
    assert!(dec_local.update_with_attachments(true, true, [0., 0.], Some(&rt_local), 1., |_| None, att_pos, |_| None));
    let mut local_hit = tagged_hit;
    local_hit.current = rows(shift_pos);
    local_hit.previous = rows(shift_pos);
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&local_hit));
    let cyan_base = render_with_decals(&dec_local, 7);
    assert!(
        cyan_base[0] < 0.05 && cyan_base[1] > 0.95 && cyan_base[2] > 0.95,
        "localSpace decal missed mesh-local (-0.5,0,0) on +0.5 shifted mesh: {cyan_base:?}"
    );
    // Same decal at local (-0.5,0,0), now with mesh at identity: world center is mesh-local (0,0,0) -> MISS white.
    let att_ident = |id: &str, _bone: Option<&str>| {
        (id == "target").then_some(crate::decals::Attachment {
            tag: 2055,
            mesh_world: Mat4::IDENTITY,
            bone_world: None,
            bone_delta: None,
            visible: true,
        })
    };
    assert!(dec_local.update_with_attachments(true, true, [0., 0.], Some(&rt_local), 1., |_| None, att_ident, |_| None));
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&tagged_hit));
    let local_miss = render_with_decals(&dec_local, 7);
    assert!(
        local_miss[0] > 0.9 && local_miss[1] > 0.9 && local_miss[2] > 0.9,
        "localSpace decal erroneously hit mesh-local (0,0,0): {local_miss:?}"
    );
    q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&inst));
}

#[test]
fn surface_tables_and_camera_slots_match_packed_ids() {
    use crate::materials::{link, link_rtt, link_virtual};
    let main = include_str!("shaders/main.wgsl");
    let gather = include_str!("shaders/virtual_gather.wgsl");
    for src in [main, gather] {
        assert!(src.contains(&format!("const MATERIAL_COUNT={}u;", material::MAX_LAYERS)));
    }
    assert!(main.contains(&format!("const RTT_END=RTT_FIRST+{}u;", world::MAX_RENDER_TARGETS)));
    let full = link_rtt(link_virtual(link(main.to_owned(), true), true), true);
    for (name, code) in [("surface tables", crate::gpu::shader_source::link(&full, true)), ("virtual gather", gather.to_owned())] {
        let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&code)));
        let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
        validator.validate(&module).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&code)));
    }
}

#[test]
fn planner_extract_packs_rtt_slot_without_colliding_with_emissive_or_morph_row() {
    let last = material::MAX_LAYERS as u32 - 1;
    let mut p = world::fixtures::example();
    p.scene.entities = vec![
        serde_json::from_value(json!({
            "id": "cam_a",
            "name": "Cam A",
            "components": {
                "Transform": { "translation": [0., 2., 5.] },
                "RenderTarget": { "target": [0., 0., 0.] }
            }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "cam_b",
            "name": "Cam B",
            "components": {
                "Transform": { "translation": [4., 2., 5.] },
                "RenderTarget": { "target": [0., 0., 0.], "mode": "monitor" }
            }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "screen_b",
            "name": "Screen B",
            "components": {
                "Transform": { "translation": [0., 0., 0.] },
                "Driver": {},
                "Visual": { "kind": "model", "asset": "morph_monitor", "renderTarget": "cam_b" }
            }
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "emissive_prop",
            "name": "Emissive Prop",
            "components": {
                "Transform": { "translation": [2., 0., 0.] },
                "Visual": { "kind": "model", "asset": "morph_monitor" }
            }
        }))
        .unwrap(),
    ];
    let mut g = Stream {
        vertices: vec![
            ModelVertex::new(vec3(0., 0., 0.), Vec3::Y, vec2(0., 0.)),
            ModelVertex::new(vec3(1., 0., 0.), Vec3::Y, vec2(1., 0.)),
            ModelVertex::new(vec3(0., 1., 0.), Vec3::Y, vec2(0., 1.)),
        ],
        indices: vec![0, 1, 2],
        deltas: vec![MorphDelta::pack(Vec3::Y * 2., Vec3::ZERO, 2.); 3],
        ..Default::default()
    };
    let mut rig = Rig::default();
    rig.nodes.push(Node {
        name: "screen".into(),
        ..Default::default()
    });
    rig.morphs.insert(
        0,
        vec![MorphTarget {
            name: "flex".into(),
            weight: 0.,
            wrinkle: [0.; 4],
        }],
    );
    let model = Model {
        source: "morph_monitor".into(),
        rig,
        pieces: vec![Piece {
            first: 0,
            count: 3,
            min: [0.; 3],
            max: [1., 1., 1.],
            node: Some(0),
            morph: Some(MorphSpan {
                vertex: 0,
                vertices: 3,
                first: 0,
                scales: vec![2.],
                blocks: vec![],
                ends: vec![],
            }),
            material: Finish {
                emissive_map: Some(last),
                glow: [0.5, 0.5, 0.5],
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut m = Manifest::default();
    m.materials.push(material::Layer {
        id: "emissive".into(),
        slot: last,
        flags: material::MODEL,
        ..Default::default()
    });
    m.visuals.models = vec![model];
    m.visuals.slots = vec![0, 0];

    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    plan.extract(&m.visuals, &camera(), 0.0, true, false, 16, None, |id| {
        if id == "screen_b" {
            Some(world::Presentation {
                animation: Some(
                    serde_json::from_value(
                        json!({"morphs":[{"node":"screen","target":"flex","weight":0.5}]}),
                    )
                    .unwrap(),
                ),
                tint: [0.2, 1.0, 0.4],
                emission: 0.75,
                ..Default::default()
            })
        } else {
            None
        }
    });

    let tag_screen = plan.roots.iter().find(|r| r.id == "screen_b").unwrap().tag;
    let tag_emissive = plan.roots.iter().find(|r| r.id == "emissive_prop").unwrap().tag;
    let screen_obj = plan
        .instances
        .iter()
        .find(|o| (o.meta[0] & TAG_MASK) == tag_screen)
        .expect("screen_b instance extracted");
    let emissive_obj = plan
        .instances
        .iter()
        .find(|o| (o.meta[0] & TAG_MASK) == tag_emissive)
        .expect("emissive_prop instance extracted");

    // cam_b is slot 1 => 12-bit glow slot must be RTT_SLOT_BASE + 1.
    assert_eq!(unpack_glow_slot(screen_obj.meta[3], screen_obj.custom_mat[2]), RTT_SLOT_BASE + 1);
    // Morph row occupies upper 24 bits without touching low byte!
    assert_ne!(screen_obj.meta[3] >> 8, 0, "morph row must be preserved in upper 24 bits");
    // Default emission on RTT part is 1.0 * tint * state.emission.
    assert!((screen_obj.glow.x - 0.15).abs() < 1e-5);
    assert!((screen_obj.glow.y - 0.75).abs() < 1e-5);
    assert!((screen_obj.glow.z - 0.30).abs() < 1e-5);
    // Even the last emissive slot (2015) stays clear of the camera IDs.
    assert_eq!(unpack_glow_slot(emissive_obj.meta[3], emissive_obj.custom_mat[2]), last);
}

#[test]
fn viewmodel_rtt_scope_and_runtime_material_overrides_coexist_without_collision() {
    let p = project(json!([
        {
            "id": "scope_cam",
            "name": "Scope Cam",
            "components": {
                "Transform": { "translation": [0., 1.6, 0.] },
                "RenderTarget": { "target": [0., 1.6, -10.], "fov": 12.0, "mode": "optical" }
            }
        },
        {
            "id": "fp_rifle",
            "name": "First-Person Rifle",
            "components": {
                "Transform": { "translation": [0., 0., 0.] },
                "Driver": {},
                "Visual": {
                    "kind": "group",
                    "viewmodel": true,
                    "parts": [
                        { "kind": "box", "translation": [0., 0., 0.] },
                        { "kind": "box", "translation": [0., 0.1, 0.], "renderTarget": "scope_cam" }
                    ]
                }
            }
        }
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "box");
    m.visuals.slots = vec![0, 0];

    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    assert!(plan.has_viewmodels);
    plan.extract(&m.visuals, &camera(), 0.0, true, false, 16, None, |id| {
        (id == "fp_rifle").then(|| Presentation {
            roughness: Some(0.3),
            metallic: Some(0.9),
            wetness: Some(0.5),
            wetness_direct: Some(true),
            layer_blend: Some(0.6),
            ..Default::default()
        })
    });

    // Both rifle body and scope lens route strictly into viewmodel_opaque (never world opaque).
    assert!(plan.opaque.draws.is_empty());
    assert_eq!(plan.stats.viewmodel_opaque, 2);
    assert_eq!(plan.instances.len(), 2);

    let body = plan.instances[0];
    let lens = plan.instances[1];
    // Body has NO_LAYER; lens has RTT_SLOT_BASE + 0.
    assert_eq!(unpack_glow_slot(body.meta[3], body.custom_mat[2]), NO_LAYER);
    assert_eq!(unpack_glow_slot(lens.meta[3], lens.custom_mat[2]), RTT_SLOT_BASE);
    assert_eq!(unpack_primary_slot(body.meta[2], body.custom_mat[2]), NO_LAYER);
    assert_eq!(unpack_primary_slot(lens.meta[2], lens.custom_mat[2]), NO_LAYER);
    // Both carry runtime material override bits in meta[1] upper 12 bits AND wetness in meta[0] upper byte.
    for inst in [body, lens] {
        let flags = inst.meta[1] >> 20;
        assert_ne!(flags & MAT_ROUGH_OVERRIDE, 0);
        assert_ne!(flags & MAT_METAL_OVERRIDE, 0);
        assert_ne!(flags & MAT_WETNESS_DIRECT, 0);
        assert_ne!(flags & MAT_LAYER_BLEND_WEIGHT, 0);
        assert_eq!(inst.meta[0] >> 24, 128);
        assert!((inst.response.x - 0.3).abs() < 1e-6);
        assert!((inst.response.y - 0.9).abs() < 1e-6);
    }
}

#[test]
fn twelve_bit_slot_packing_round_trips_high_materials_and_sixteen_rtt_slots() {
    let last_mat = material::MAX_LAYERS as u32 - 1;
    let last_rtt = RTT_SLOT_BASE + (world::MAX_RENDER_TARGETS as u32 - 1);
    let shading_and_wind = 0xabcd_ef00u32;
    let morph_meta = 0x1234_5600u32;
    let custom_flags = 0x003fu32;
    for (primary, glow) in [(0, NO_LAYER), (500, 2015), (last_mat, last_rtt), (NO_LAYER, RTT_SLOT_BASE)] {
        let (meta2, meta3, cm2) = pack_material_slots(primary, glow, shading_and_wind, morph_meta, custom_flags);
        assert_eq!(unpack_primary_slot(meta2, cm2), primary);
        assert_eq!(unpack_glow_slot(meta3, cm2), glow);
        assert_eq!(meta2 & !0xff, shading_and_wind);
        assert_eq!(meta3 & !0xff, morph_meta);
        assert_eq!(cm2 & 0xffff, custom_flags);
    }

    // Verify Planner::extract preserves high primary/emissive slots (500, 2015) and
    // records translucent demand separately for alpha-blended virtual layers.
    let mut p = world::fixtures::example();
    p.scene.entities = vec![serde_json::from_value(json!({
        "id": "glass_high",
        "name": "Glass High",
        "components": {
            "Transform": { "translation": [0., 0., 0.] },
            "Visual": { "kind": "model", "asset": "panel_hi" }
        }
    }))
    .unwrap()];
    let mut g = Stream {
        vertices: vec![
            ModelVertex::new(vec3(-1., -1., 0.), Vec3::Z, vec2(0., 0.)),
            ModelVertex::new(vec3(1., -1., 0.), Vec3::Z, vec2(1., 0.)),
            ModelVertex::new(vec3(0., 1., 0.), Vec3::Z, vec2(0.5, 1.)),
        ],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let mut m = Manifest::default();
    m.materials.push(material::Layer {
        id: "blended_hi".into(),
        slot: 500,
        flags: material::ALPHA | material::MODEL,
        virtual_edge: Some(4096),
        ..Default::default()
    });
    m.materials.push(material::Layer {
        id: "emissive_hi".into(),
        slot: last_mat,
        flags: material::MODEL,
        ..Default::default()
    });
    m.visuals.models.push(Model {
        source: "panel_hi".into(),
        pieces: vec![Piece {
            first: 0,
            count: 3,
            min: [-1., -1., -0.1],
            max: [1., 1., 0.1],
            material: Finish {
                texture: Some(500),
                emissive_map: Some(last_mat),
                glow: [1., 1., 1.],
                blend: true,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    });
    m.visuals.slots = vec![0];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    plan.extract(&m.visuals, &camera(), 0.0, true, false, 16, None, |_| None);
    assert_eq!(plan.transparent.draws.len(), 1);
    let inst = plan.instances[plan.transparent.draws[0].instances.start as usize];
    assert_eq!(unpack_primary_slot(inst.meta[2], inst.custom_mat[2]), 500);
    assert_eq!(unpack_glow_slot(inst.meta[3], inst.custom_mat[2]), last_mat);
    assert!(plan.demand.scores[500] > 0.0);
    assert!(plan.demand.translucent_scores[500] > 0.0);
    assert!(plan.demand.translucent_scores[last_mat as usize] > 0.0);
}

#[test]
fn repeated_sections_fit_the_adapter_including_shadow_passes() {
    let pieces = MAX_PARTS + 1;
    for local in [false, true] {
        let passes = 1 + crate::cascades::CASCADES + usize::from(local);
        let count = pieces * passes;
        let bytes = (count * size_of::<Object>()) as u64;
        assert_eq!(instance_capacity(pieces, local, bytes), Ok(count));
        let problem = instance_capacity(pieces, local, bytes - 1).unwrap_err();
        assert!(problem.contains(&format!("{pieces} placed pieces")));
        assert!(problem.contains(&format!("{bytes} bytes")));
    }
    assert!(instance_capacity(usize::MAX, true, u64::MAX).is_err());
    assert_eq!(instance_capacity(0, true, size_of::<Object>() as u64), Ok(1));
}

#[test]
fn dynamic_substrate_slabs_are_not_dropped_when_morphs_exist() {
    let p = project(json!([
        {"id":"face","name":"Face","components":{"Driver":{},"Visual":{"kind":"model","asset":"face"}}},
        {"id":"armor","name":"Armor","components":{"Driver":{},"Visual":{"kind":"model","asset":"armor"}}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    triangle(&mut m, &mut g, "face");
    triangle(&mut m, &mut g, "armor");
    m.visuals.slots = vec![0, 1];
    {
        let face = &mut m.visuals.models[0];
        face.rig.nodes.push(Node {
            name: "head".into(),
            ..Default::default()
        });
        face.rig.morphs.insert(
            0,
            vec![MorphTarget {
                name: "smile".into(),
                weight: 0.,
                wrinkle: [0.; 4],
            }],
        );
        face.pieces[0].node = Some(0);
        face.pieces[0].morph = Some(MorphSpan {
            vertex: 0,
            vertices: 3,
            first: 0,
            scales: vec![1.],
            blocks: vec![],
            ends: vec![],
        });
    }
    m.visuals.models[1].pieces[0].material_name = Some("plate".into());
    g.deltas = vec![MorphDelta::pack(Vec3::Y, Vec3::ZERO, 1.); 3];

    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    // 2 morph rows for face + 2*2=4 dynamic slab headroom rows = 6.
    assert_eq!(plan.morphs.capacity, 6);

    let mut armor_mats = BTreeMap::new();
    armor_mats.insert(
        "plate".into(),
        world::MaterialOverride {
            coat_weight: Some(0.85),
            coat_roughness: Some(0.1),
            sheen_weight: Some(0.5),
            sheen_roughness: Some(0.4),
            ..Default::default()
        },
    );
    let mut face_mats = BTreeMap::new();
    face_mats.insert(
        "0".into(),
        world::MaterialOverride {
            coat_weight: Some(0.4),
            ..Default::default()
        },
    );
    plan.extract(&m.visuals, &camera(), 0., true, false, 16, None, |id| match id {
        "face" => Some(Presentation {
            animation: Some(
                serde_json::from_value(json!({"morphs":[{"node":"head","target":"smile","weight":0.75}]}))
                    .unwrap(),
            ),
            materials: face_mats.clone().into(),
            ..Default::default()
        }),
        "armor" => Some(Presentation {
            materials: armor_mats.clone().into(),
            ..Default::default()
        }),
        _ => None,
    });
    // Face uses 2 morph rows + 1 attached slab row; Armor uses 2 slab rows (header + slab).
    assert_eq!(plan.stats.morph_parts, 1);
    assert_eq!(plan.stats.slab_rows, 3);
    assert_eq!(plan.morphs.rows.len(), 5);
    // Morph delta offset stays cleanly aligned past the full descriptor prefix.
    assert_eq!(plan.morphs.rows[1][0], (plan.morphs.capacity * 4) as u32);
    // Both face's attached slab and armor's standalone slab are populated.
    let face_slab_tag = plan.morphs.rows[0][2];
    assert_ne!(face_slab_tag & 0x8000_0000, 0);
    let face_slab = plan.morphs.rows[((face_slab_tag & 0x7fff_ffff) - 1) as usize];
    assert_ne!(face_slab[0] & 255, 0, "morphed entity runtime coat slab must survive");

    let armor_slab_tag = plan.morphs.rows[3][2];
    assert_ne!(armor_slab_tag & 0x8000_0000, 0);
    let armor_slab = plan.morphs.rows[((armor_slab_tag & 0x7fff_ffff) - 1) as usize];
    assert_ne!(armor_slab[0] & 255, 0, "unmorphed entity runtime coat slab must survive when morphs exist");
    assert_ne!(armor_slab[1] & 255, 0, "unmorphed entity runtime sheen slab must survive when morphs exist");
}

#[test]
fn visual_geometry_budget_checks_fixed_plus_largest_clustered_page() {
    // 100 clustered pages totaling 5_000_000 vertices (50_000 each) with 20_000 fixed vertices
    // fit a 100_000 resident limit because resident floor = 20_000 + 50_000 = 70_000 <= 100_000.
    assert!(check_visual_geometry_budget(20_000, 60_000, (50_000, 150_000), 100_000, 300_000).is_ok());
    // Exceeding resident floor (fixed + largest clustered page) is rejected cleanly.
    assert!(check_visual_geometry_budget(60_000, 60_000, (50_000, 150_000), 100_000, 300_000).is_err());
    assert!(check_visual_geometry_budget(20_000, 200_000, (50_000, 150_000), 100_000, 300_000).is_err());
}

#[test]
fn a_part_moves_only_with_something_above_it_however_deep_it_lies() {
    for n in [3, 40, 4096] {
        let mut p = world::fixtures::example();
        p.scene.entities = (0..n).map(|i| {
            serde_json::from_value(serde_json::json!({"id": format!("n{i}"), "name": "Link", "components": {"Transform": {}}})).unwrap()
        }).collect();
        for i in 1..n {
            p.scene.entities[i].parent = Some(format!("n{}", i - 1));
        }
        let moves = |p: &Project| movable(p.scene.entities.last().unwrap(), |id| p.by_id(id));
        assert!(!moves(&p), "{n}");
        p.scene.entities[0].components.driver = Some(Default::default());
        assert!(moves(&p), "{n}");
    }
}

#[test]
fn broken_models_trace_rigid_pieces_dynamically_in_tlas() {
    use art::visual::{ModelVertex, Skin};
    let p = project(json!([
        {"id":"house","name":"House","components":{"Visual":{
            "kind":"model","asset":"house","form":"whole",
            "parts":[{"kind":"model","asset":"house.broken","form":"broken"}]
        }}}
    ]));
    let mut m = Manifest::default();
    let mut g = Stream::default();
    // Whole model (slot 0): 1 large rigid triangle.
    let v_whole = g.vertices.len() as u32;
    for pos in [[-2., 0., 0.], [2., 0., 0.], [0., 4., 0.]] {
        g.vertices.push(ModelVertex::new(pos.into(), Vec3::Z, glam::Vec2::ZERO));
    }
    let i_whole = g.indices.len() as u32;
    g.indices.extend([v_whole, v_whole + 1, v_whole + 2]);
    m.visuals.models.push(Model {
        source: "house".into(),
        pieces: vec![Piece { first: i_whole, count: 3, min: [-2., 0., -0.1], max: [2., 4., 0.1], ..Default::default() }],
        ..Default::default()
    });
    // Broken model (slot 1): 2 rigid skinned pieces (joint 0 and joint 1).
    let i_broken = g.indices.len() as u32;
    for (joint, x0) in [(0u16, -2.0f32), (1u16, 0.5f32)] {
        let base = g.vertices.len() as u32;
        for pos in [[x0, 0., 0.], [x0 + 1.5, 0., 0.], [x0 + 0.75, 2.0, 0.]] {
            let mut v = ModelVertex::new(pos.into(), Vec3::Z, glam::Vec2::ZERO);
            v.joints[0] = joint;
            g.vertices.push(v);
        }
        g.indices.extend([base, base + 1, base + 2]);
    }
    m.visuals.models.push(Model {
        source: "house.broken".into(),
        pieces: vec![Piece { first: i_broken, count: 6, min: [-2., 0., -0.1], max: [2., 2., 0.1], skin: Some(0), ..Default::default() }],
        rig: art::visual::Rig {
            nodes: (0..2).map(|i| Node { name: format!("piece{i}"), ..Default::default() }).collect(),
            skins: vec![Skin { joints: vec![0, 1], inverse: vec![Mat4::IDENTITY.to_cols_array(); 2] }],
            ..Default::default()
        },
        ..Default::default()
    });
    m.visuals.slots = vec![0, 1];
    let mut plan = Planner::new(&p, &m, &mut g).unwrap();
    let lib = plan.trace(&m.visuals, &m.traced, &g, 10_000);
    // Whole part has 1 active TLAS slot; broken part has 2 initially-inactive rigid piece slots.
    let whole_part = &plan.roots[0].parts[0];
    let broken_part = &plan.roots[0].parts[1];
    assert!(!whole_part.trees.is_empty());
    assert_eq!(broken_part.broken_traced.len(), 2);
    let mut mesh = crate::traced::assemble(&[&lib], 0);
    assert_eq!(mesh.placed.iter().filter(|p| p.active).count(), 1, "only whole model active while intact");

    // Break the house: piece 0 moves down, piece 1 crumbles to Mat4::ZERO.
    let broken_state = Presentation {
        pieces: Some(world::visual::Pieces {
            version: 101,
            joints: vec![Mat4::from_translation(Vec3::new(0., -1., 0.)), Mat4::ZERO].into(),
        }),
        ..Default::default()
    };
    plan.extract(&m.visuals, &camera(), 0.0, true, false, 16, None, |_| Some(broken_state.clone()));
    plan.traced_sent += 1;
    let updates = plan.traced_updates.clone();
    assert!(!updates.is_empty());
    let top = mesh.refit_instances(0, &updates).map(<[_]>::to_vec);
    assert!(top.is_some(), "breaking a building must refit TLAS");
    // Whole slot withdrew; piece 0 is active at new matrix; piece 1 (Mat4::ZERO) is inactive!
    assert_eq!(mesh.placed.iter().filter(|p| p.active).count(), 1);
    let active_p = mesh.placed.iter().find(|p| p.active).unwrap();
    assert!((active_p.world.w_axis.y - (-1.0)).abs() < 1e-4, "{:?}", active_p.world);

    // At rest (same pieces.version, advancing = false): zero redundant TLAS updates!
    plan.extract(&m.visuals, &camera(), 0.0, false, false, 16, None, |_| Some(broken_state.clone()));
    assert!(plan.traced_updates.is_empty(), "settled broken building must emit zero TLAS updates");
}
