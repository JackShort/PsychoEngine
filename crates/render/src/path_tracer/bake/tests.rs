//! Baked light against rooms whose light is known.
use super::*;
use crate::{
    Level,
    glass_tests::{Room, paint},
    render::native::wait,
};
use art::{
    Vec3,
    props::{Package, cook_lit},
    vec3,
    visual::{
        light::{Air, Light, Mirror, More, PROBE},
        room::Ask,
    },
};

/// What a bake found, for a level to be laid out with.
#[derive(Default)]
pub(crate) struct Lit {
    pub texels: Vec<u32>,
    pub layers: u32,
    pub sun: [f32; 4],
    pub more: More,
}
/// A level of one entity for each room, cooked with room for light.
pub(crate) struct Stage {
    pub project: world::Project,
    pub models: BTreeMap<String, art::visual::Imported>,
}
impl Stage {
    pub fn new(environment: Value) -> Self {
        let mut project = world::fixtures::example();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        project.game.environment = serde_json::from_value(environment).unwrap();
        project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":[
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,21.5,1.5]},"Camera":{"target":[0,21.5,0],"fov":60}}},
        ]}))
        .unwrap();
        Self { project, models: BTreeMap::new() }
    }
    pub fn add(&mut self, id: &str, room: Room) -> &mut Self {
        let asset = json!({"format":"model","digest":"abc","source":"room.glb","license":"fixture"});
        self.project.assets.insert(id.into(), serde_json::from_value(asset).unwrap());
        self.entity(json!({"id": id, "name": id, "components": {"Visual": {"kind": "model", "asset": id}}}));
        let mut data = room.imported();
        data.model.source = id.into();
        self.models.insert(id.into(), data);
        self
    }
    pub fn entity(&mut self, entity: Value) -> &mut Self {
        let mut entity = entity;
        let components = entity["components"].as_object_mut().unwrap();
        components.entry("Transform").or_insert(json!({"translation": [0, 0, 0]}));
        self.project.scene.entities.push(serde_json::from_value(entity).unwrap());
        self
    }
    pub fn cook(&self, ask: &Ask, light: Option<Lit>) -> Package {
        let mut made = cook_lit(&self.project, &BTreeMap::new(), self.models_again(), None, usize::MAX, &art::work::Bare, Some(ask)).unwrap();
        let Lit { texels, layers, sun, more } = light.unwrap_or_default();
        made.fill(texels, layers, sun, more).unwrap();
        made
    }
    fn models_again(&self) -> BTreeMap<String, art::visual::Imported> {
        self.models.iter().map(|(k, m)| (k.clone(), again(m))).collect()
    }
    pub fn open(&self, made: &Package, size: [u32; 2]) -> (Game, Renderer) {
        let mut project = self.project.clone();
        let rules = "return {step(f){return {state:{t:f.tick}}}}";
        project.scripts.insert(project.game.rules.clone(), rules.into());
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
        let manifest = serde_json::to_string(&made.index).unwrap();
        let level = Level { base: made.pages[0].clone(), coarse: None };
        let mut r = Renderer::open_headless(&game, &manifest, false, size[0], size[1], 1., false, None, None, None, level).expect("open_headless");
        // Pages of clustered models have tests of their own.
        assert!(made.index.pages.iter().skip(1).all(|p| p.name == "baked-light"));
        for (page, bytes) in made.index.pages.iter().zip(&made.pages).skip(1) {
            r.page(page.id, bytes).unwrap();
        }
        (game, r)
    }
    /// Bake its surfaces, and give the atlas and the report.
    pub fn bake(&self, ask: &Ask, mut options: Value) -> (Package, Vec<u32>, Value) {
        options["probeSpacing"] = json!(0);
        let (made, lit, report) = self.bake_all(ask, options);
        (made, lit.texels, report)
    }
    /// The same with the probes of the air.
    pub fn bake_all(&self, ask: &Ask, options: Value) -> (Package, Lit, Value) {
        let (made, lit, report, _) = self.bake_after(ask, options, &BTreeMap::new());
        (made, lit, report)
    }
    /// The same after an earlier bake, given as this returns it at the end:
    /// by the digest of a part, or the number of what is no part.
    pub fn bake_after(&self, ask: &Ask, options: Value, known: &BTreeMap<String, Finished>) -> (Package, Lit, Value, BTreeMap<String, Finished>) {
        let made = self.cook(ask, None);
        let names: BTreeMap<u32, String> = made.room.blocks.iter().map(|b| (b.place, b.digest.clone())).collect();
        let numbered = known.iter().filter_map(|(k, f)| Some((k.parse().ok()?, f.size, f.texels.clone())));
        let known = names.iter().filter_map(|(place, name)| known.get(name).map(|f| (*place, f.size, f.texels.clone()))).chain(numbered).collect();
        let mut parts = BTreeMap::new();
        let (game, mut r) = self.open(&made, [64, 48]);
        r.path_arm();
        assert!(r.draw(&game, "{}").unwrap());
        let device = r.device.clone();
        let mut report: Value = serde_json::from_str(&wait(Some(&device), r.bake_start(&game, &options.to_string(), known)).unwrap()).unwrap();
        while report["done"] != true {
            report = serde_json::from_str(&wait(Some(&device), r.bake_step(400.)).unwrap()).unwrap();
        }
        let light = Light { layers: report["layers"].as_u64().unwrap() as u32, ..made.index.visuals.light.clone().unwrap() };
        let mut lit = Lit { texels: vec![0; light.texels()], layers: light.layers, sun: serde_json::from_value(report["sun"].clone()).unwrap(), more: More::default() };
        for f in r.bake_take().unwrap() {
            parts.insert(names.get(&f.place).cloned().unwrap_or(f.place.to_string()), f.clone());
            if f.place == 0 {
                let air: Air = serde_json::from_value(report["air"].clone()).unwrap();
                assert_eq!((f.size, f.texels.len()), ([PROBE as u32, air.count() as u32], air.count() * PROBE));
                lit.more.air = Some((air, f.texels));
            } else if f.place >> 28 == 0 {
                let mirror: Mirror = serde_json::from_value(report["mirror"].clone()).unwrap();
                lit.more.mirror.get_or_insert((mirror, vec![])).1.extend(f.texels);
            } else {
                light.put(&mut lit.texels, f.place, f.size, &f.texels);
            }
        }
        r.bake_stop();
        (made, lit, report, parts)
    }
}
fn again(m: &art::visual::Imported) -> art::visual::Imported {
    let pieces = m.model.pieces.iter().map(|p| {
        let mut out = art::visual::Piece::measure(&m.stream, 0).unwrap();
        (out.first, out.count, out.material) = (p.first, p.count, p.material.clone());
        out
    });
    let stream = art::visual::Stream { vertices: m.stream.vertices.clone(), indices: m.stream.indices.clone(), ..Default::default() };
    art::visual::Imported { model: art::visual::Model { source: m.model.source.clone(), pieces: pieces.collect(), ..Default::default() }, stream, ..Default::default() }
}
/// The floor of the rooms, high above the ground of the level.
pub(crate) const UP: f32 = 20.;
/// Walls, floor and ceiling around a room of the given half size, each a
/// slab of its own that reaches past its neighbours.
pub(crate) fn shell(half: Vec3, thick: f32) -> Vec<(Vec3, Vec3)> {
    let mut out = vec![];
    for axis in 0..3 {
        for side in [-1., 1.] {
            let (mut at, mut size) = (vec3(0., UP + half.y, 0.), half + thick * 2.);
            at[axis] += side * (half[axis] + thick);
            size[axis] = thick;
            out.push((at, size));
        }
    }
    out
}
/// The light at places in the world, for a surface that looks along `n`: from
/// the lit triangle there.
pub(crate) fn light_at(made: &Package, atlas: &[u32], layers: usize, p: Vec3, n: Vec3) -> Option<[f32; 3]> {
    let light = made.index.visuals.light.as_ref().unwrap();
    let stream = art::scene::Geometry::decode(&made.index.pages[0], &made.pages[0]).unwrap().visuals;
    let sheet = light.read(made.pages.last().unwrap()).unwrap();
    let [w, h] = light.size;
    for (slot, &place) in made.index.visuals.slots.iter().zip(&light.places).filter(|(_, p)| **p != 0) {
        for piece in &made.index.visuals.models[*slot as usize].pieces {
            for tri in stream.indices[piece.first as usize..(piece.first + piece.count) as usize].chunks_exact(3) {
                let v = [0, 1, 2].map(|k| &stream.vertices[tri[k] as usize]);
                let q = v.map(|v| Vec3::from_array(v.pos));
                let (e1, e2) = (q[1] - q[0], q[2] - q[0]);
                let face = e1.cross(e2);
                if face.normalize().dot(n) < 0.99 || (p - q[0]).dot(face.normalize()).abs() > 1e-3 {
                    continue;
                }
                let d = face.length_squared();
                let (u, s) = ((p - q[0]).cross(e2).dot(face) / d, e1.cross(p - q[0]).dot(face) / d);
                if u < -1e-4 || s < -1e-4 || u + s > 1.0001 {
                    continue;
                }
                let uv = [0, 1, 2].map(|k| sheet.coordinates[(tri[k] - light.first) as usize]).map(|c| [c & 0xffff, c >> 16].map(|x| x as f32 / 16.));
                let (page, corner) = light::corner(place);
                let at = [0, 1].map(|k| uv[0][k] * (1. - u - s) + uv[1][k] * u + uv[2][k] * s - 0.5);
                let mut sum = [0.; 3];
                for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let low = at.map(f32::floor);
                    let part = [at[0] - low[0], at[1] - low[1]];
                    let share = (if a == 1 { part[0] } else { 1. - part[0] }) * (if b == 1 { part[1] } else { 1. - part[1] });
                    if share <= 0. {
                        continue;
                    }
                    let (x, y) = (corner[0] + low[0] as u32 + a, corner[1] + low[1] as u32 + b);
                    let words: Vec<u32> = (0..layers).map(|l| atlas[((page as usize * layers + l) * h as usize + y as usize) * w as usize + x as usize]).collect();
                    let got = Field::unpack(&words, n);
                    (0..3).for_each(|k| sum[k] += got[k] * share);
                }
                return Some(sum);
            }
        }
    }
    None
}

/// A driver can refuse a shader that every check of ours accepts. This opens
/// all pipelines of the path tracer and of the light baker, and traces nothing.
#[test]
fn every_pipeline_opens() {
    let mut room = Room::default();
    room.boxes(paint([0.5; 3], [0.; 3]), &shell(vec3(1.5, 1.25, 2.), 0.1));
    let mut stage = Stage::new(json!({}));
    stage.add("room", room);
    let (_, r) = stage.open(&stage.cook(&Ask::default(), None), [64, 48]);
    let report: Value = serde_json::from_str(&r.report()).unwrap();
    println!("{} with {}", report["device"]["name"], report["device"]["backend"]);
    let d = &r.device;
    let open = |what: &str, make: &dyn Fn()| {
        let scopes = [w::ErrorFilter::Validation, w::ErrorFilter::Internal, w::ErrorFilter::OutOfMemory].map(|f| d.push_error_scope(f));
        make();
        for scope in scopes.into_iter().rev() {
            if let Some(e) = wait(Some(d), scope.pop()) {
                panic!("{what} with {}: {e}", report["device"]["backend"]);
            }
        }
    };
    open("what every trace needs", &|| drop(r.path_kernels(&stage.project, &[]).unwrap()));
    let kernels = r.path_kernels(&stage.project, &[]).unwrap();
    open("path_trace", &|| drop(kernels.trace(d).clone()));
    open("the noise filter", &|| drop(kernels.filter(d)));
    for entry in ["path_bake", "path_air", "path_mirror"] {
        open(entry, &|| drop(kernels.baker(d, entry).clone()));
    }
}

#[test]
fn a_furnace_fills_every_texel_with_the_known_light() {
    // Walls that give 1 and reflect about half: the light is their glow over
    // what they swallow, everywhere and in the corners too.
    let mut room = Room::default();
    room.boxes(paint([0.5; 3], [1.; 3]), &shell(vec3(1.5, 1.25, 2.), 0.1));
    let mut stage = Stage::new(json!({"clouds": 0, "fog": 0}));
    stage.add("room", room);
    let (made, atlas, report) = stage.bake(&Ask { texels_per_meter: 8., ..Default::default() }, json!({"samples": 1024, "bounces": 24}));
    println!("{report:#}");
    let mut all = vec![];
    for (n, far) in [(Vec3::X, 1.5f32), (Vec3::NEG_X, 1.5), (Vec3::Z, 2.), (Vec3::NEG_Z, 2.)] {
        for up in [0.001f32, 0.3, 1.25, 2.2, 2.499] {
            for along in [-0.999f32, -0.5, 0., 0.7, 0.999] {
                let side = if n.x != 0. { 2. } else { 1.5 };
                let p = -n * far + Vec3::Y * (UP + up) + n.cross(Vec3::Y) * along * side;
                all.push((p, light_at(&made, &atlas, 4, p, n).expect("a lit wall")[1]));
            }
        }
    }
    for p in [vec3(0., UP, 0.), vec3(1.499, UP, 1.999), vec3(-1.499, UP, 0.3)] {
        all.push((p, light_at(&made, &atlas, 4, p, Vec3::Y).expect("a lit floor")[1]));
    }
    let mean = all.iter().map(|a| a.1).sum::<f32>() / all.len() as f32;
    let worst = all.iter().max_by(|a, b| (a.1 - mean).abs().total_cmp(&(b.1 - mean).abs())).unwrap();
    println!("mean {mean}, worst {worst:?} of {:.2?}", all.iter().map(|a| a.1).collect::<Vec<_>>());
    assert!((2.0..2.12).contains(&mean), "{mean}");
    assert!((worst.1 / mean - 1.).abs() < 0.025, "{worst:?} beside {mean}");
}
#[test]
fn a_closed_room_in_the_sun_stays_dark_along_its_walls() {
    // One floor reaches from the dark room out into the sun. The walls stand
    // on it, a little more than two texels thick.
    let (half, thick) = (vec3(1.5, 1.25, 2.), 0.1);
    let walls: Vec<_> = shell(half, thick).into_iter().filter(|(at, _)| at.y > UP).collect();
    let mut stage = Stage::new(json!({"clouds": 0, "fog": 0, "sun": [0.6, 0.7, 0.4]}));
    let mut room = Room::default();
    room.boxes(paint([0.7; 3], [0.; 3]), &walls);
    let mut floor = Room::default();
    floor.boxes(paint([0.7; 3], [0.; 3]), &[(vec3(0., UP - 0.1, 0.), vec3(5., 0.1, 5.))]);
    stage.add("room", room).add("floor", floor);
    let (made, atlas, report) = stage.bake(&Ask { texels_per_meter: 12., ..Default::default() }, json!({"samples": 128, "bounces": 6}));
    let at = |p: Vec3, n: Vec3| light_at(&made, &atlas, 4, p, n).expect("a lit place")[1];
    let (east, south) = (at(vec3(1.9, UP, 0.), Vec3::Y), at(vec3(0., UP, 2.5), Vec3::Y));
    assert!(east.is_finite() && south.is_finite());
    let out = east.min(south);
    let mut worst = (0f32, Vec3::ZERO);
    for i in 0..=40 {
        let t = i as f32 / 20. - 1.;
        let edge = 0.9999;
        for p in [vec3(half.x * edge, UP, half.z * t * edge), vec3(-half.x * edge, UP, half.z * t * edge), vec3(half.x * t * edge, UP, half.z * edge), vec3(half.x * t * edge, UP, -half.z * edge), vec3(half.x * t * 0.5, UP, 0.)] {
            let v = at(p, Vec3::Y);
            worst = if v > worst.0 || v.is_nan() { (v, p) } else { worst };
        }
        for up in [0.0002, 0.05, 1.] {
            let v = at(vec3(-half.x, UP + up, half.z * t * edge), Vec3::X);
            worst = if v > worst.0 || v.is_nan() { (v, vec3(-half.x, UP + up, half.z * t)) } else { worst };
        }
    }
    println!("outside {out}, inside at most {worst:?}, {} of {} texels inside of walls", report["filled"], report["texels"]);
    assert!(out > 0.1);
    assert!(worst.0 < out * 1e-3, "{worst:?} beside {out}");
}
