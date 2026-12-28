use crate::{Game, Level, Renderer, render::native::Image8};
use art::{Vec3, vec2, vec3};
use serde_json::{Value, json};
use world::shading::{Family, Shading};

const SIZE: [u32; 2] = [480, 360];
#[path="gas_tests.rs"]
mod volume_tests;

#[derive(Default)]
pub(crate) struct Room {
    stream: art::visual::Stream,
    pieces: Vec<art::visual::Piece>,
    /// How many of the pieces, from the last, fly along X at a metre a second.
    flying: usize,
    /// Lists the faces of a box that look along an axis before those that look
    /// against it. Both sides of a pane draw in the order of the mesh, and
    /// only the far one first is right.
    far_first: bool,
    /// The scene's `Visual` says so.
    shadowless: bool,
    /// Pieces from this one on are a model of their own, which may cast no shadow.
    panes: Option<(usize, bool)>,
    /// A light at a place in the scene.
    pub(crate) lamp: Option<Value>,
    /// Metres that both models move in a tick.
    pub(crate) speed: f32,
    compact: bool,
    gas: Option<Vec<u8>>,
}
impl Room {
    /// One piece of boxes, each given by its middle and its half size.
    pub(crate) fn boxes(&mut self, finish: art::visual::Finish, boxes: &[(Vec3, Vec3)]) {
        if boxes.is_empty() {
            return;
        }
        self.ring(finish, boxes, 1);
    }
    /// The same boxes `times` around the upright axis, as one piece.
    fn ring(&mut self, finish: art::visual::Finish, boxes: &[(Vec3, Vec3)], times: u32) {
        let first = self.stream.indices.len();
        for (turn, &(middle, half)) in (0..times).flat_map(|k| boxes.iter().map(move |b| (k, b))) {
            let turn = art::Quat::from_rotation_y(turn as f32 * std::f32::consts::TAU / times as f32);
            for axis in 0..3 {
                for side in if self.far_first { [1., -1f32] } else { [-1., 1.] } {
                    let mut normal = Vec3::ZERO;
                    normal[axis] = side;
                    let (mut across, mut up) = (Vec3::ZERO, Vec3::ZERO);
                    across[(axis + 1) % 3] = side;
                    up[(axis + 2) % 3] = 1.;
                    let v = self.stream.vertices.len() as u32;
                    for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                        let at = middle + (normal + across * a + up * b) * half;
                        self.stream.vertices.push(art::visual::ModelVertex::new(turn * at, turn * normal, vec2(a * 0.5 + 0.5, b * 0.5 + 0.5)));
                    }
                    self.stream.indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
                }
            }
        }
        let mut piece = art::visual::Piece::measure(&self.stream, first).unwrap();
        piece.material = finish;
        self.pieces.push(piece);
    }
    /// As an asset for the cook.
    pub(crate) fn imported(self) -> art::visual::Imported {
        let model = art::visual::Model { source: "room".into(), pieces: self.pieces, ..Default::default() };
        art::visual::Imported { model, stream: self.stream, ..Default::default() }
    }
    fn open(self) -> (Game, Renderer) {
        self.open_in(SIZE, None)
    }
    /// At a size, and under a sky of its own.
    pub(crate) fn open_in(mut self, size: [u32; 2], environment: Option<Value>) -> (Game, Renderer) {
        let panes = self.panes.map(|(first, casts)| (self.pieces.split_off(first), casts));
        let mut geometry = art::scene::Geometry { visuals: self.stream, ..Default::default() };
        let volume = self.gas.map(|data| {
            let asset = json!({"format":"volume","digest":world::digest(&data),"source":"smoke.volume","license":"fixture","bytes":data.len()});
            geometry.gas.insert("smoke".into(), data);
            asset
        });
        let (page, base) = geometry.encode(0, "base.bin", 0);
        let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
        manifest.pages.push(page);
        let mut still = self.pieces;
        let flying = still.split_off(still.len() - self.flying);
        manifest.visuals.models.push(art::visual::Model { source: "room".into(), pieces: still, ..Default::default() });
        manifest.visuals.slots.push(0);
        let mut project = world::fixtures::example();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        if let Some(sky) = environment {
            project.game.environment = serde_json::from_value(sky).unwrap();
        }
        let asset = json!({"format":"model","digest":"abc","source":"room.glb","license":"fixture"});
        project.assets.insert("room".into(), serde_json::from_value(asset).unwrap());
        let mut entities = json!([
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,2,5]},"Camera":{"target":[0,1,0],"fov":50}}},
            {"id":"room","name":"Room","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"room","castsShadow":!self.shadowless}}}
        ]);
        let list = entities.as_array_mut().unwrap();
        if let Some(asset) = volume {
            project.assets.insert("smoke".into(), serde_json::from_value(asset).unwrap());
            list.push(json!({"id":"plume","name":"Plume","components":{"Transform":{},"Gas":{"asset":"smoke"}}}));
        }
        if let Some((pieces, casts)) = panes {
            manifest.visuals.models.push(art::visual::Model { source: "panes".into(), pieces, ..Default::default() });
            manifest.visuals.slots.push(1);
            let asset = json!({"format":"model","digest":"abd","source":"panes.glb","license":"fixture"});
            project.assets.insert("panes".into(), serde_json::from_value(asset).unwrap());
            list.push(json!({"id":"panes","name":"Panes","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"panes","castsShadow":casts}}}));
        }
        if self.speed != 0. {
            for entity in &mut list[1..] {
                entity["components"]["Driver"] = json!({});
            }
        }
        if let Some(lamp) = self.lamp {
            list.push(json!({"id":"lamp","name":"Lamp","components":lamp}));
        }
        if !flying.is_empty() {
            manifest.visuals.slots.push(manifest.visuals.models.len() as u32);
            manifest.visuals.models.push(art::visual::Model { source: "flying".into(), pieces: flying, ..Default::default() });
            project.game.play = Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0]}})).unwrap());
            let asset = json!({"format":"model","digest":"abe","source":"flying.glb","license":"fixture"});
            project.assets.insert("flying".into(), serde_json::from_value(asset).unwrap());
            list.push(json!({"id":"flying","name":"Flying","components":{"Transform":{"translation":[0,0,0]},
                "Body":{"velocity":[1,0,0],"linearDamping":0,"shape":{"type":"sphere","radius":0.05}},"Visual":{"kind":"model","asset":"flying"}}}));
        }
        for (tag, entity) in (2000..).zip(&*list) {
            manifest.labels.insert(tag, entity["id"].as_str().unwrap().into());
        }
        project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":entities})).unwrap();
        let rules = if self.speed == 0. {
            "return {step(f){return {state:{t:f.tick}}}}".into()
        } else {
            let panes = if self.panes.is_some() { ",panes:at" } else { "" };
            format!("return {{step(f){{const at={{translation:[(f.tick-60)*{},0,0]}};return {{state:{{t:f.tick}},actors:{{room:at{panes}}}}}}}}}", self.speed)
        };
        project.scripts.insert(project.game.rules.clone(), rules.clone());
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(&rules).unwrap()).unwrap();
        let level = Level { base, coarse: None };
        let manifest = serde_json::to_string(&manifest).unwrap();
        let r = Renderer::open_headless(&game, &manifest, self.compact, size[0], size[1], 1., false, None, None, None, level).expect("open_headless");
        (game, r)
    }
}
pub(crate) fn paint(color: [f32; 3], glow: [f32; 3]) -> art::visual::Finish {
    art::visual::Finish { color: [color[0], color[1], color[2], 1.], roughness: 0.9, glow, ..Default::default() }
}
fn glass(color: [f32; 3], roughness: f32) -> art::visual::Finish {
    let shading = Shading { family: Family::Glass, roughness, ..Default::default() };
    art::visual::Finish { color: [color[0], color[1], color[2], 1.], roughness: 0.05, shading: Some(shading), ..Default::default() }
}
struct Shot {
    picture: Image8,
    /// Linear light before the tone curve.
    light: Vec<f32>,
}
impl Shot {
    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        let at = ((y * SIZE[0] + x) * 4) as usize;
        [0, 1, 2].map(|c| self.light[at + c])
    }
    /// How far a pixel is from the mean of its neighbours, on average.
    fn grain(&self, from: [u32; 2], to: [u32; 2]) -> f32 {
        let level = |x: u32, y: u32| self.picture.rgba[((y * SIZE[0] + x) * 4) as usize] as f32;
        let (mut sum, mut n) = (0., 0.);
        for y in from[1]..to[1] {
            for x in from[0]..to[0] {
                let around = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].map(|(x, y)| level(x, y));
                sum += (level(x, y) - around.iter().sum::<f32>() / 4.).abs();
                n += 1.;
            }
        }
        sum / n
    }
    /// The middle of the pixels that the flame lights, and how many there are.
    fn flame(&self) -> ([f32; 2], usize) {
        let lit: Vec<_> = (0..SIZE[0] * SIZE[1]).map(|i| [i % SIZE[0], i / SIZE[0]]).filter(|&[x, y]| self.at(x, y)[0] > 2.).collect();
        ([0, 1].map(|k| lit.iter().map(|p| p[k] as f32).sum::<f32>() / lit.len() as f32), lit.len())
    }
}
fn shoot(room: Room, eye: [f32; 3], target: [f32; 3], more: Value, name: &str) -> Shot {
    let (moving, lit) = (room.speed != 0., room.lamp.is_some());
    let (mut game, mut r) = room.open();
    // The rules bring a moving room to its place in the 60th picture. Light that
    // a lamp bounces off the walls takes a second to settle.
    let frames = if moving { 59 } else if lit { 72 } else { 24 };
    let mut options = json!({"eye":eye,"target":target,"fov":40});
    options.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let options = options.to_string();
    for _ in 0..frames {
        if moving {
            game.advance(1).unwrap();
        }
        assert!(r.draw(&game, &options).unwrap());
        r.catch_up();
    }
    r.request_capture();
    if moving {
        game.advance(1).unwrap();
    }
    assert!(r.draw(&game, &options).unwrap());
    let picture = r.take_capture().unwrap().unwrap();
    // Set this to a folder to look at what the tests see.
    if let Ok(dir) = std::env::var("GLASS_PICTURES") {
        let mut out = format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).into_bytes();
        out.extend(picture.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
        std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
    }
    Shot { picture, light: r.resolved_now() }
}
/// A small lantern: a flame between four thin panes and four posts.
fn lantern(panes: Option<[f32; 3]>) -> Room {
    let mut room = Room::default();
    room.boxes(paint([0.25, 0.22, 0.2], [0.; 3]), &[(vec3(0., 0.95, 0.), vec3(3., 0.05, 3.))]);
    let post = |x: f32, z: f32| (vec3(x * 0.09, 1.12, z * 0.09), vec3(0.006, 0.12, 0.006));
    room.boxes(paint([0.05, 0.04, 0.03], [0.; 3]), &[post(-1., -1.), post(1., -1.), post(1., 1.), post(-1., 1.), (vec3(0., 1.25, 0.), vec3(0.1, 0.01, 0.1))]);
    room.boxes(paint([0.8, 0.75, 0.6], [0.; 3]), &[(vec3(0., 1.04, 0.), vec3(0.02, 0.04, 0.02))]);
    room.boxes(paint([1., 0.5, 0.1], [6., 2.5, 0.4]), &[(vec3(0., 1.11, 0.), vec3(0.008, 0.02, 0.008))]);
    if let Some(color) = panes {
        let wide = vec3(0.083, 0.115, 0.0015);
        let deep = vec3(0.0015, 0.115, 0.083);
        let y = 1.12;
        room.boxes(glass(color, 0.05), &[(vec3(0., y, 0.09), wide), (vec3(0., y, -0.09), wide), (vec3(0.09, y, 0.), deep), (vec3(-0.09, y, 0.), deep)]);
    }
    room
}
/// A lantern of six panes with a candle, 0.17 m wide, in front of a wall.
fn hexagon() -> Room {
    let mut room = Room::default();
    room.boxes(paint([0.25, 0.22, 0.2], [0.; 3]), &[(vec3(0., 0.95, 0.), vec3(3., 0.05, 3.)), (vec3(0., 2., 2.), vec3(3., 1.5, 0.05))]);
    let iron = paint([0.05, 0.04, 0.03], [0.; 3]);
    let turned = art::Quat::from_rotation_y(std::f32::consts::TAU / 12.);
    let corner = turned * vec3(0., 0., 0.085);
    room.ring(iron, &[(vec3(corner.x, 1.11, corner.z), vec3(0.0045, 0.11, 0.0045)), (vec3(0., 1.132, 0.0736), vec3(0.0425, 0.0025, 0.0025)), (vec3(0., 1.23, 0.045), vec3(0.055, 0.01, 0.055))], 6);
    room.ring(paint([0.86, 0.77, 0.54], [0.; 3]), &[(vec3(0., 1.046, 0.), vec3(0.017, 0.046, 0.017))], 4);
    room.ring(paint([1., 0.56, 0.15], [4., 1.8, 0.27]), &[(vec3(0., 1.115, 0.), vec3(0.008, 0.018, 0.008))], 3);
    let mut pane = glass(AMBER, 0.15);
    pane.shading.as_mut().unwrap().weight = 0.65;
    room.ring(pane, &[(vec3(0., 1.11, 0.0736), vec3(0.0425, 0.11, 0.001))], 6);
    room
}
/// Panes behind each other in front of a wall that glows evenly.
fn window(panes: usize, color: [f32; 3]) -> Room {
    let mut room = Room::default();
    room.boxes(paint([0.; 3], [0.5; 3]), &[(vec3(0., 2., -2.), vec3(4., 4., 0.05))]);
    for k in 0..panes {
        room.boxes(glass(color, 0.05), &[(vec3(0., 2., k as f32 * 0.8 - 0.4), vec3(0.5, 0.5, 0.003))]);
    }
    room
}
const EYE: [f32; 3] = [0.28, 1.28, 0.62];
const FLAME: [f32; 3] = [0., 1.11, 0.];
const AMBER: [f32; 3] = [0.8, 0.69, 0.39];

/// The four panes are one piece as wide as the lantern. They used to bend the
/// view like a block of glass that wide, and each took the flame it did not
/// show away from the one behind it.
#[test]
fn a_flame_between_thin_panes_shows_once_and_in_its_place() {
    let bare = shoot(lantern(None), EYE, FLAME, json!({}), "lantern-open");
    let shot = shoot(lantern(Some(AMBER)), EYE, FLAME, json!({}), "lantern");
    let ((there, many), (here, found)) = (bare.flame(), shot.flame());
    assert!(many > 100, "the flame covers {many} pixels");
    for k in 0..2 {
        assert!((there[k] - here[k]).abs() < 1., "the flame moved from {there:?} to {here:?}");
    }
    assert!((found as f32 / many as f32 - 1.).abs() < 0.15, "{many} pixels of flame became {found}");
    let least = shot.light.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).fold(f32::MAX, f32::min);
    assert!(least >= 0., "light of {least}");
}
/// Reflections in the pane at the left used to be a screen of dots that no
/// number of frames filled in: neighbours disagreed on whether they meet the
/// flame, which is thinner than a step of the search was long. A long lens far
/// away sees the same lantern as large, so the steps must follow the lens too.
#[test]
fn a_reflection_in_a_small_pane_settles() {
    let near = shoot(lantern(Some(AMBER)), EYE, FLAME, json!({}), "settled-near");
    assert!(near.grain([168, 110], [206, 205]) < 0.8, "neighbours differ by {} of 255", near.grain([168, 110], [206, 205]));
    let far = 4.7f32;
    let options = json!({"fov": 2. * (0.16 / far).atan().to_degrees(), "nearMeters": 0.1});
    let shot = shoot(hexagon(), [0., 1.12, -far], [0., 1.12, 0.], options, "settled-far");
    let grain = shot.grain([173, 176], [191, 200]);
    println!("{grain}");
    assert!(grain < 2., "neighbours differ by {grain} of 255");
}
#[test]
fn panes_behind_each_other_multiply_their_tint() {
    let color = [0.3, 0.5, 0.6];
    let [none, one, two] = [0, 1, 2].map(|n| shoot(window(n, color), [0., 2., 2.5], [0., 2., 0.], json!({}), &format!("window-{n}")).at(SIZE[0] / 2, SIZE[1] / 2));
    println!("no pane {none:?}, one {one:?}, two {two:?}");
    for c in 0..3 {
        let right = one[c] * one[c] / none[c];
        assert!(two[c] > right * 0.9 && two[c] < right * 1.35, "channel {c}: {} instead of {right}", two[c]);
        assert!(two[c] < one[c] && one[c] < none[c]);
    }
}
/// A model of a few pixels shows the scene behind its glass without a copy of the picture.
#[test]
fn glass_keeps_its_tint_far_away() {
    let color = [0.3, 0.5, 0.6];
    let [near, far] = [2.5, 14.].map(|z| {
        let [none, one] = [0, 1].map(|n| shoot(window(n, color), [0., 2., z], [0., 2., 0.], json!({}), &format!("tint-{n}-{z}")).at(SIZE[0] / 2, SIZE[1] / 2));
        [0, 1, 2].map(|c| one[c] / none[c])
    });
    println!("near {near:?}, far {far:?}");
    for c in 0..3 {
        assert!((far[c] / near[c] - 1.).abs() < 0.08, "channel {c}: {} instead of {}", far[c], near[c]);
    }
}
/// Before a black wall, the sun's and the bounced light on matter are that of
/// the pane alone. A polished one used to hold some, like a thin coat of paint.
/// Frosted glass and glass that is only part clear do.
#[test]
fn polished_glass_scatters_no_light() {
    let scattered = |weight: f32, roughness: f32| {
        let mut room = Room::default();
        room.boxes(paint([0.; 3], [0.; 3]), &[(vec3(0., 2., -2.), vec3(4., 4., 0.05))]);
        let mut pane = glass([1.; 3], roughness);
        pane.shading.as_mut().unwrap().weight = weight;
        room.boxes(pane, &[(vec3(0., 2., -0.4), vec3(0.5, 0.5, 0.003))]);
        let (game, mut r) = room.open();
        [1, 2].map(|view| {
            let options = json!({"eye":[0.4,2.1,3.],"target":[0,2,-0.4],"fov":14,"sun":[0.45,0.3,0.84],"strength":1,"debug":view}).to_string();
            for _ in 0..24 {
                assert!(r.draw(&game, &options).unwrap());
            }
            let light = crate::render::native::wait(Some(&r.device), r.linear_pixels(210, 150, 60, 60)).unwrap();
            assert!(light.iter().all(|v| v.is_finite()), "not a number at {weight} {roughness}");
            light.iter().sum::<f32>() / light.len() as f32
        })
    };
    let [clear, frosted, part] = [(1., 0.), (1., 0.5), (0.65, 0.)].map(|(weight, roughness)| scattered(weight, roughness));
    for k in 0..2 {
        assert!(clear[k].abs() < 0.0005, "polished glass scatters {clear:?}");
        assert!(frosted[k] > 0.005 && part[k] > 0.005, "frosted glass scatters {frosted:?}, part-clear glass {part:?}");
    }
}

/// A block as deep as it is wide still bends the line it stands in front of.
#[test]
fn a_solid_block_still_bends_the_view() {
    let block = |solid: bool| {
        let mut room = Room::default();
        room.boxes(paint([0.; 3], [0.02; 3]), &[(vec3(0., 2., -2.), vec3(6., 6., 0.05))]);
        room.boxes(paint([0.; 3], [4.; 3]), &[(vec3(-1.38, 2., -1.9), vec3(0.05, 4., 0.01))]);
        if solid {
            room.boxes(glass([1.; 3], 0.05), &[(vec3(0., 2., 0.), vec3(0.3, 0.3, 0.3))]);
        }
        room
    };
    let eye = [1.6, 2., 2.2];
    let row = |solid: bool| {
        let shot = shoot(block(solid), eye, [0., 2., -0.4], json!({}), if solid { "block" } else { "no-block" });
        (0..SIZE[0]).map(|x| shot.at(x, SIZE[1] / 2)[0]).collect::<Vec<_>>()
    };
    let line = |row: &[f32]| (0..row.len()).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap();
    let (without, with) = (row(false), row(true));
    let (straight, bent) = (line(&without), line(&with));
    assert!(straight.abs_diff(bent) > 10, "the line behind the block went from {straight} to {bent}");
    // It leaves no dark ghost where it would be without the block.
    let (ghost, wall) = (with[straight], with[straight + 24]);
    assert!(ghost > wall * 0.5, "{ghost} where the line was, {wall} beside it");
}

/// The far faces of a solid used to cover the near ones where the mesh lists
/// them last, and so did the panes of a lantern that is one piece.
#[test]
fn the_order_of_a_mesh_does_not_show_in_glass() {
    let mut milky = glass(AMBER, 0.15);
    milky.shading.as_mut().unwrap().weight = 0.65;
    let shown = |shot: &Shot, bare: &Shot| (0..shot.light.len()).filter(|&i| i % 4 < 3 && (shot.light[i] - bare.light[i]).abs() > 0.02 * bare.light[i].max(0.01)).collect::<Vec<_>>();
    let off = |a: &Shot, b: &Shot, at: &[usize]| at.iter().map(|&i| (a.light[i] - b.light[i]).abs()).sum::<f32>() / at.iter().map(|&i| b.light[i]).sum::<f32>();

    for (name, finish) in [("frosted", glass([0.9, 0.8, 0.6], 0.5)), ("milky", milky.clone())] {
        let picture = |far_first: bool, solid: bool| {
            let boxes = [(vec3(0., 2., 0.), vec3(0.5, 0.4, 0.3))];
            shoot(pane_room(finish.clone(), if solid { &boxes } else { &[] }, far_first), [1.4, 2.7, 1.8], [0., 2., 0.], json!({}), &format!("solid-{name}-{far_first}-{solid}"))
        };
        let [bare, one, other] = [(true, false), (true, true), (false, true)].map(|(far_first, solid)| picture(far_first, solid));
        let at = shown(&one, &bare);
        assert!(at.len() > 3000, "{name}: the glass changes {} values", at.len());
        // In the order of the mesh they were up to 1.3 percent apart.
        assert!(off(&one, &other, &at) < 1e-3, "{name}: {}", off(&one, &other, &at));
    }

    let (y, wide, deep) = (1.12, vec3(0.083, 0.115, 0.0015), vec3(0.0015, 0.115, 0.083));
    let panes = [(vec3(0., y, 0.09), wide), (vec3(0., y, -0.09), wide), (vec3(0.09, y, 0.), deep), (vec3(-0.09, y, 0.), deep)];
    let [bare, single, one, turned] = [0, 1, 2, 3].map(|kind| {
        let mut room = lantern(None);
        room.boxes(paint([0.5, 0.45, 0.4], [0.3; 3]), &[(vec3(0., 1.5, -1.5), vec3(3., 1., 0.05)), (vec3(-1.5, 1.5, 0.), vec3(0.05, 1., 3.))]);
        match kind {
            0 => (),
            1 => panes.iter().for_each(|&p| room.boxes(milky.clone(), &[p])),
            2 => room.boxes(milky.clone(), &panes),
            _ => room.boxes(milky.clone(), &[panes[3], panes[2], panes[1], panes[0]]),
        }
        shoot(room, EYE, FLAME, json!({}), &format!("lantern-of-{kind}"))
    });
    let at = shown(&single, &bare);
    let apart = [&one, &turned].map(|s| off(s, &single, &at));
    println!("a lantern of one piece is off by {:.2} % and {:.2} %", apart[0] * 100., apart[1] * 100.);
    // It was 8 and 5 percent.
    assert!(at.len() > 3000 && apart.iter().all(|&a| a < 0.003), "{} values, {apart:?}", at.len());
}

/// A pane between a room with a bright post and lamps on both sides.
fn pane_room(finish: art::visual::Finish, panes: &[(Vec3, Vec3)], from_behind: bool) -> Room {
    let mut room = Room { far_first: from_behind, ..Default::default() };
    room.boxes(paint([0.4, 0.38, 0.35], [0.; 3]), &[(vec3(0., 0.95, 0.), vec3(6., 0.05, 6.))]);
    room.boxes(paint([0.5, 0.2, 0.15], [0.02; 3]), &[(vec3(0., 3., -4.), vec3(6., 2., 0.05))]);
    room.boxes(paint([0.15, 0.3, 0.5], [0.02; 3]), &[(vec3(0., 3., 4.), vec3(6., 2., 0.05))]);
    room.boxes(paint([1.; 3], [3., 2.4, 1.6]), &[(vec3(-0.35, 2., -1.5), vec3(0.04, 1., 0.04)), (vec3(0.5, 2., 1.5), vec3(0.04, 1., 0.04))]);
    for pane in panes {
        room.boxes(finish.clone(), &[*pane]);
    }
    room
}
/// The same view with one face for a pane and with both, and how far apart
/// they are over the pixels that the glass changes: the mean, and the share of
/// pixels off by more than a twentieth.
fn compare(make: &dyn Fn(bool) -> Room, eye: [f32; 3], target: [f32; 3], more: Value, name: &str) -> [f32; 2] {
    let [bare, one, two] = [(false, false), (true, false), (true, true)].map(|(glass, both)| {
        crate::visual::BOTH_SIDES.set(both);
        let shot = shoot(make(glass), eye, target, more.clone(), &format!("pane-{name}-{}", if !glass { "none" } else if both { "two" } else { "one" }));
        crate::visual::BOTH_SIDES.set(false);
        shot
    });
    assert!(one.light != two.light, "{name}: no pane was found");
    let (mut seen, mut off, mut sum, mut far) = (0, 0., 0., 0);
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let [none, one, two] = [&bare, &one, &two].map(|s| s.at(x, y).iter().sum::<f32>() / 3.);
            if (two - none).abs() > 0.02 * none.max(0.01) || (one - none).abs() > 0.02 * none.max(0.01) {
                seen += 1;
                off += (one - two).abs();
                sum += two;
                far += ((one - two).abs() > 0.05 * two.max(0.02)) as u32;
            }
        }
    }
    assert!(seen > 200, "{name}: the glass changes {seen} pixels");
    let result = [off / sum, far as f32 / seen as f32];
    println!("{name}: {seen} pixels, off by {:.2} %, {:.2} % of them by more than 5 %", result[0] * 100., result[1] * 100.);
    result
}
const WINDOW: (Vec3, Vec3) = (vec3(0., 2., 0.), vec3(0.9, 0.7, 0.015));

#[test]
fn one_face_of_a_pane_draws_what_its_two_sides_add_up_to() {
    let faint = || {
        let mut finish = glass(AMBER, 0.05);
        finish.color[3] = 0.4;
        finish
    };
    let part = || {
        let mut finish = glass([0.9, 0.8, 0.6], 0.05);
        finish.shading.as_mut().unwrap().weight = 0.65;
        finish
    };
    let cases: [(&str, art::visual::Finish, &[(Vec3, Vec3)], [f32; 3]); 10] = [
        ("aslant", glass([1.; 3], 0.05), &[WINDOW], [2., 2.2, 0.5]),
        ("past its edge", glass([1.; 3], 0.05), &[WINDOW], [2.39, 2.1, -0.22]),
        ("edge on", glass([1.; 3], 0.05), &[WINDOW], [2.4, 2., 0.05]),
        ("near its rim", glass([1.; 3], 0.05), &[WINDOW], [1.15, 2.3, 0.3]),
        ("tinted", glass([0.3, 0.6, 0.5], 0.05), &[WINDOW], [0.8, 2., 2.]),
        ("frosted", glass([0.9, 0.8, 0.6], 0.3), &[WINDOW], [0.8, 2., 2.]),
        ("fading", faint(), &[WINDOW], [0.8, 2., 2.]),
        ("part clear", part(), &[WINDOW], [0.8, 2., 2.]),
        ("three in a row", glass(AMBER, 0.05), &[(vec3(0., 2., -0.5), WINDOW.1), WINDOW, (vec3(0., 2., 0.5), WINDOW.1)], [0.8, 2.1, 2.4]),
        ("close", glass([1.; 3], 0.05), &[WINDOW], [0.1, 2., 0.4]),
    ];
    let mut wrong = vec![];
    for (name, finish, panes, eye) in cases {
        let make = |glass: bool| pane_room(finish.clone(), if glass { panes } else { &[] }, eye[2] < 0.);
        let [mean, far] = compare(&make, eye, [0., 2., 0.], json!({}), name);
        if mean > 0.01 || far > 0.05 {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Most see-through pieces draw with a program of their own, which holds no
/// skin, hair or coat. It has to show what the full one shows.
#[test]
fn the_lean_program_of_see_through_pieces_leaves_nothing_out() {
    let faded = |roughness, metallic| art::visual::Finish { color: [0.9, 0.7, 0.5, 0.5], roughness, metallic, ..Default::default() };
    let block = (vec3(0., 2., 0.), vec3(0.6, 0.6, 0.3));
    for (name, finish) in [("polished", faded(0.05, 1.)), ("brushed", faded(0.3, 1.)), ("painted", faded(0.2, 0.)), ("frosted", glass(AMBER, 0.3))] {
        let [bare, full, lean] = [(false, true), (true, true), (true, false)].map(|(there, full)| {
            crate::surfaces::ONE_BLEND.set(full);
            let blocks = [block];
            let room = pane_room(finish.clone(), if there { &blocks } else { &[] }, false);
            let shot = shoot(room, [1.2, 2.5, 2.4], [0., 2., 0.], json!({}), &format!("lean-{name}-{there}-{full}"));
            crate::surfaces::ONE_BLEND.set(false);
            shot
        });
        let gap = |a: &Shot, b: &Shot| a.light.iter().zip(&b.light).map(|(a, b)| (a - b).abs() as f64).sum::<f64>();
        let share = gap(&lean, &full) / gap(&full, &bare);
        println!("{name}: {:.3} % of what the piece changes", share * 100.);
        assert!(share < 0.002, "{name}: {share}");
    }
}

/// Light of the glass from frame to frame, while the camera circles from
/// before or behind the pane until it stands nearly edge on, or while a bright
/// post flies past behind it.
fn film(both: bool, glass_there: bool, orbit: Option<bool>) -> Vec<Vec<f32>> {
    crate::visual::BOTH_SIDES.set(both);
    let mut room = pane_room(glass([1.; 3], 0.05), if glass_there { &[WINDOW] } else { &[] }, orbit == Some(true));
    if orbit.is_none() {
        room.boxes(paint([1.; 3], [1., 2., 3.]), &[(vec3(-0.6, 2., -0.8), vec3(0.05, 0.5, 0.05))]);
        room.flying = 1;
    }
    let (mut game, mut r) = room.open();
    let mut film = vec![];
    for k in -16..32 {
        let on = k.max(0) as f32 / 32.;
        let turn = orbit.map_or(0.3, |behind| if behind { std::f32::consts::PI - 1.2 - on * 0.36 } else { 1.2 + on * 0.36 });
        let eye = [turn.sin() * 2.4, 2.1, turn.cos() * 2.4];
        if k >= 0 {
            game.advance(1).unwrap();
        }
        assert!(r.draw(&game, &json!({"eye":eye,"target":[0,2,0],"fov":40,"jitter":true}).to_string()).unwrap());
        r.catch_up();
        if k >= 0 {
            film.push(r.resolved_now().chunks_exact(4).map(|p| (p[0] + p[1] + p[2]) / 3.).collect());
        }
    }
    crate::visual::BOTH_SIDES.set(false);
    film
}
#[test]
fn one_face_of_a_pane_moves_like_its_two_sides() {
    for orbit in [Some(false), Some(true), None] {
        let [none, two, one] = [(false, false), (true, true), (true, false)].map(|(there, both)| film(both, there, orbit));
        let off: Vec<f32> = (0..two.len())
            .map(|k| {
                let seen: Vec<_> = (0..two[k].len()).filter(|&i| (two[k][i] - none[k][i]).abs() > 0.02 * none[k][i].max(0.01)).collect();
                assert!(seen.len() > 200, "the glass changes {} pixels", seen.len());
                seen.iter().map(|&i| (one[k][i] - two[k][i]).abs()).sum::<f32>() / seen.iter().map(|&i| two[k][i]).sum::<f32>()
            })
            .collect();
        let worst = off.iter().copied().fold(0., f32::max);
        let jump = off.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        let moved = two.windows(2).map(|w| w[0].iter().zip(&w[1]).filter(|(a, b)| (*a - *b).abs() > 0.1).count()).max().unwrap();
        println!("orbit {orbit:?}: off by {:.2} % at worst, {:.2} % between two frames; {moved} pixels move", worst * 100., jump * 100.);
        assert!(moved > 50, "nothing moves");
        assert!(one != two && worst < 0.01 && jump < 0.004, "orbit {orbit:?}: {off:?}");
    }
}

/// The short sun shadow looks for blockers in the depth of the picture.
#[test]
fn a_box_without_a_shadow_leaves_the_ground_lit() {
    let ground = |shadowless| {
        let mut room = Room { shadowless, ..Default::default() };
        room.boxes(paint([0.5; 3], [0.; 3]), &[(vec3(0., 0.4, 0.), vec3(6., 0.1, 6.)), (vec3(0., 0.8, 0.), Vec3::splat(0.3))]);
        // The sun is behind the box, so its marks are in front.
        let more = json!({"sun":[-0.8,0.6,0.],"shading":{"ambientOcclusion":false}});
        let shot = shoot(room, [2.6, 1.7, 0.4], [0.4, 0.5, 0.], more, if shadowless { "shadowless" } else { "shadow" });
        (0..SIZE[1]).rev().step_by(2).map(|y| shot.at(SIZE[0] / 2, y)[1]).collect::<Vec<_>>()
    };
    let (dark, lit) = (ground(false), ground(true));
    // From the camera to the foot of the box, whose own shade follows.
    let foot = lit.iter().position(|&v| v < 0.5 * lit[0]).unwrap();
    let least = |v: &[f32]| v[..foot - 1].iter().copied().fold(f32::MAX, f32::min) / v[0];
    assert!(foot > 40 && least(&dark) < 0.4, "{foot} {dark:?}");
    assert!(least(&lit) > 0.93, "{lit:?}");
}

/// A closed car: a seat behind four panes, which may cast no shadow.
fn car(glass: art::visual::Finish, casts: bool) -> Room {
    let mut room = Room::default();
    room.boxes(paint([0.4, 0.4, 0.4], [0.; 3]), &[(vec3(0., 0.95, 0.), vec3(12., 0.05, 12.))]);
    let mut body = vec![(vec3(0., 1.2, 0.), vec3(0.9, 0.03, 1.5)), (vec3(0., 2.47, 0.), vec3(0.92, 0.03, 1.45))];
    for k in [-1f32, 1.] {
        body.extend([(vec3(k * 0.9, 1.5, 0.), vec3(0.04, 0.35, 1.5)), (vec3(0., 1.5, k * 1.5), vec3(0.9, 0.35, 0.04))]);
        body.extend([-1f32, 1.].map(|z| (vec3(k * 0.88, 2.15, z * 1.4), vec3(0.04, 0.3, 0.04))));
    }
    room.boxes(paint([0.1, 0.12, 0.2], [0.; 3]), &body);
    room.boxes(paint([0.5, 0.45, 0.4], [0.; 3]), &[(vec3(0., 1.6, -0.3), vec3(0.7, 0.08, 0.5)), (vec3(0., 1.95, -0.8), vec3(0.7, 0.35, 0.08))]);
    room.panes = Some((room.pieces.len(), casts));
    for k in [-1f32, 1.] {
        room.boxes(glass.clone(), &[(vec3(k * 0.88, 2.15, 0.), vec3(0.003, 0.3, 1.36))]);
        room.boxes(glass.clone(), &[(vec3(0., 2.15, k * 1.4), vec3(0.84, 0.3, 0.003))]);
    }
    room
}
/// What the shadow of the panes leaves of the light on the seat, and how uneven
/// it makes the view through them, against panes that cast none.
fn through(finish: art::visual::Finish, night: bool, speed: f32, compact: bool, name: &str) -> (f32, f32) {
    let lamp = json!({"Transform":{"translation":[2.2,3.4,3.4]},"Light":{"color":"#ffffff","lumens":4000,"radius":14,"shadow":"map"}});
    let more = json!({"fov":24,"sun":[0.45,0.3,0.84],"strength":if night { 0. } else { 1. }});
    let [with, without] = [true, false].map(|casts| {
        let room = Room { lamp: night.then(|| lamp.clone()), speed, compact, ..car(finish.clone(), casts) };
        shoot(room, [2.6, 3., 5.2], [0., 2., 0.], more.clone(), &format!("{name}-{casts}"))
    });
    let light = |s: &Shot, x: u32, y: u32| s.at(x, y).iter().sum::<f32>();
    let seat = |s: &Shot| (165..195).flat_map(|y| (292..350).map(move |x| (x, y))).map(|(x, y)| light(s, x, y)).sum::<f32>();
    let kept = |x: u32, y: u32| light(&with, x, y) / light(&without, x, y).max(1e-5);
    let panes: Vec<_> = (150..200).flat_map(|y| (100..255).chain(292..350).map(move |x| (x, y))).collect();
    let uneven = panes.iter().map(|&(x, y)| (kept(x, y) - (kept(x - 1, y) + kept(x + 1, y) + kept(x, y - 1) + kept(x, y + 1)) / 4.).powi(2));
    let result = (seat(&with) / seat(&without), (uneven.sum::<f32>() / panes.len() as f32).sqrt());
    println!("{name}: light {}, unevenness {}", result.0, result.1);
    result
}
/// Clear panes used to shade the seat like a painted sheet, at night the most,
/// and the dots of their shadow stayed as speckles on the glass.
#[test]
fn the_sun_and_a_lamp_reach_the_seat_of_a_closed_car() {
    let tinted = || glass([0.25, 0.3, 0.3], 0.1);
    // The compact profile rounds the shadow of this tint down to none.
    for (finish, night, compact, name) in [(glass([1.; 3], 0.05), false, false, "car-day"), (glass([1.; 3], 0.05), true, false, "car-night"), (tinted(), true, true, "car-compact")] {
        let (light, uneven) = through(finish, night, 0., compact, name);
        assert!((light - 1.).abs() < 0.005 && uneven < 0.0005, "{name}: {light} of the light, unevenness {uneven}");
    }
    // The grain is a share of the light that the panes show, a quarter less since
    // they lost their veil.
    let (light, uneven) = through(tinted(), true, 0., false, "car-tinted");
    assert!(light > 0.55 && light < 0.85 && uneven < 0.008, "tinted: {light} of the light, unevenness {uneven}");
    let mut half = glass([1.; 3], 0.05);
    half.shading.as_mut().unwrap().weight = 0.65;
    let (light, uneven) = through(half, false, 0.1, false, "car-driving");
    assert!(light > 0.8 && light < 0.97 && uneven < 0.009, "half glass: {light} of the light, unevenness {uneven}");
}

/// A scene without lamps draws with programs that hold no code for them. One
/// that a request brings has to light the room as it does where the scene has
/// a lamp: in a still at once, and in a running game soon.
#[test]
fn a_lamp_brought_along_lights_a_scene_without_any() {
    let at = json!({"Transform":{"translation":[0.,3.5,-1.]}});
    let mut own = at.clone();
    own["Light"] = json!({"color":"#ffffff","lumens":1,"radius":1,"source":{"kind":"sphere","radius":0.1}});
    let light = json!({"color":"#ffd0a0","lumens":3000,"radius":12,"source":{"kind":"tube","length":1.5,"radius":0.05}});
    let tube = art::scene::Radiance::local(&serde_json::from_value(light).unwrap(), art::Mat4::from_translation(vec3(-1., 3.5, 1.)));
    let pane = art::visual::Finish { color: [0.9, 0.7, 0.5, 0.5], roughness: 0.2, metallic: 1., ..Default::default() };
    let room = |lamp: &Value| Room { lamp: Some(lamp.clone()), ..pane_room(pane.clone(), &[WINDOW], false) };
    let (eye, target) = ([1.2, 2.5, 2.4], [0., 2., 0.]);
    let look = json!({"lights":[tube],"strength":0});
    let [with, without, dark] = [(&own, look.clone()), (&at, look.clone()), (&at, json!({"strength":0}))]
        .map(|(lamp, more)| shoot(room(lamp), eye, target, more, "brought"));
    let gap = |a: &Shot, b: &Shot| a.light.iter().zip(&b.light).map(|(a, b)| (a - b).abs() as f64).sum::<f64>();
    let share = gap(&with, &without) / gap(&with, &dark);
    println!("off by {:.3} % of the lamp's light", share * 100.);
    assert!(share < 0.002, "{share}");

    let (game, mut r) = room(&at).open();
    r.exact = false;
    let lamps = |r: &Renderer| {
        let report: Value = serde_json::from_str(&r.report()).unwrap();
        (report["forwardFeatures"]["lamps"] == true, report["forwardFeatures"]["lampShapes"] == true)
    };
    let mut look = json!({"eye":eye,"target":target,"fov":40,"live":true});
    for _ in 0..8 {
        assert!(r.draw(&game, &look.to_string()).unwrap());
    }
    assert_eq!(lamps(&r), (false, false));
    look["lights"] = json!([tube]);
    let begun = std::time::Instant::now();
    while lamps(&r) != (true, true) {
        assert!(begun.elapsed().as_secs() < 600, "the programs never came");
        assert!(r.draw(&game, &look.to_string()).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}
