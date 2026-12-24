use crate::{Game, Level, Renderer, render::native::Image8};
use art::{Vec3, vec2, vec3};
use serde_json::{Value, json};
use world::shading::{Family, Shading};

const SIZE: [u32; 2] = [480, 360];

#[derive(Default)]
struct Room {
    stream: art::visual::Stream,
    pieces: Vec<art::visual::Piece>,
}
impl Room {
    /// One piece of boxes, each given by its middle and its half size.
    fn boxes(&mut self, finish: art::visual::Finish, boxes: &[(Vec3, Vec3)]) {
        self.ring(finish, boxes, 1);
    }
    /// The same boxes `times` around the upright axis, as one piece.
    fn ring(&mut self, finish: art::visual::Finish, boxes: &[(Vec3, Vec3)], times: u32) {
        let first = self.stream.indices.len();
        for (turn, &(middle, half)) in (0..times).flat_map(|k| boxes.iter().map(move |b| (k, b))) {
            let turn = art::Quat::from_rotation_y(turn as f32 * std::f32::consts::TAU / times as f32);
            for axis in 0..3 {
                for side in [-1f32, 1.] {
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
    fn open(self) -> (Game, Renderer) {
        let geometry = art::scene::Geometry { visuals: self.stream, ..Default::default() };
        let (page, base) = geometry.encode(0, "base.bin", 0);
        let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
        manifest.pages.push(page);
        manifest.visuals.models.push(art::visual::Model { source: "room".into(), pieces: self.pieces, ..Default::default() });
        manifest.visuals.slots.push(0);
        manifest.labels.insert(2000, "camera".into());
        manifest.labels.insert(2001, "room".into());
        let mut project = world::fixtures::example();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        let asset = json!({"format":"model","digest":"abc","source":"room.glb","license":"fixture"});
        project.assets.insert("room".into(), serde_json::from_value(asset).unwrap());
        project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":[
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,2,5]},"Camera":{"target":[0,1,0],"fov":50}}},
            {"id":"room","name":"Room","components":{"Transform":{"translation":[0,0,0]},"Visual":{"kind":"model","asset":"room"}}}
        ]}))
        .unwrap();
        let rules = "return {step(f){return {state:{t:f.tick}}}}";
        project.scripts.insert(project.game.rules.clone(), rules.into());
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
        let level = Level { base, coarse: None };
        let manifest = serde_json::to_string(&manifest).unwrap();
        let r = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless");
        (game, r)
    }
}
fn paint(color: [f32; 3], glow: [f32; 3]) -> art::visual::Finish {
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
    let (game, mut r) = room.open();
    let mut options = json!({"eye":eye,"target":target,"fov":40});
    options.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let options = options.to_string();
    for _ in 0..24 {
        assert!(r.draw(&game, &options).unwrap());
    }
    r.request_capture();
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
