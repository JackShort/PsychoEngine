//! Light on the walls around a person who stands in the corner of a room, on
//! this computer's graphics card.
use super::*;
use art::{Vec3, vec3};

const SIZE: [u32; 2] = [160, 160];
/// A house in the sun: a door to the south, a red wall to the west and a lamp.
fn house(person: Option<Vec3>) -> (Game, Renderer) {
    let mut project = world::fixtures::example();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = Some(serde_json::from_value(json!({"form": "void"})).unwrap());
    project.game.play = Some(world::Play::default());
    project.game.environment = serde_json::from_value(json!({"clouds": 0, "fog": 0, "sun": [-0.35, 0.55, 0.75], "sunStrength": 1, "vegetation": 0, "wind": 0})).unwrap();
    let mut entities = vec![
        json!({"id": "camera", "name": "Camera", "components": {"Transform": {"translation": [0, 1.7, 2.4]}, "Camera": {"target": [0, 1.2, -3], "fov": 70}}}),
        json!({"id": "lamp", "name": "Lamp", "components": {"Transform": {"translation": [-1.8, 2.4, -1.6]}, "Light": {"color": "#ffd9a0", "lumens": 900, "radius": 9}}}),
    ];
    let walls = [
        ([0., -0.15, 0.], [24., 0.3, 24.], "#8a8578"),
        ([0., 0.05, 0.], [6.4, 0.1, 6.4], "#b9a88e"),
        ([0., 3.1, 0.], [6.8, 0.2, 6.8], "#d8d4cc"),
        ([-3.1, 1.5, 0.], [0.2, 3., 6.4], "#b03020"),
        ([3.1, 1.5, 0.], [0.2, 3., 6.4], "#d8d4cc"),
        ([0., 1.5, -3.1], [6.4, 3., 0.2], "#d8d4cc"),
        ([-1.9, 1.5, 3.1], [2.6, 3., 0.2], "#d8d4cc"),
        ([1.9, 1.5, 3.1], [2.6, 3., 0.2], "#d8d4cc"),
        ([0., 2.6, 3.1], [1.2, 0.8, 0.2], "#d8d4cc"),
    ];
    for (i, (at, size, color)) in walls.into_iter().enumerate() {
        entities.push(json!({"id": format!("wall_{i}"), "name": "Wall", "components": {"Transform": {"translation": at}, "Visual": {"kind": "box", "size": size, "color": color, "roughness": 0.95}}}));
    }
    if let Some(at) = person {
        let part = |kind: &str, size: [f32; 3], at: [f32; 3]| json!({"kind": kind, "size": size, "translation": at, "color": "#404040", "roughness": 0.8});
        let limb = |x: f32| [part("cylinder", [0.15, 0.82, 0.17], [x * 0.1, 0.41, 0.]), part("cylinder", [0.1, 0.62, 0.1], [x * 0.25, 1.1, 0.])];
        let mut parts = vec![part("sphere", [0.24, 0.28, 0.24], [0., 1.61, 0.]), part("cylinder", [0.38, 0.62, 0.26], [0., 1.13, 0.])];
        parts.extend(limb(1.).into_iter().chain(limb(-1.)));
        entities.push(json!({"id": "person", "name": "Person", "components": {"Transform": {"translation": at.to_array()}, "Driver": {"data": {}}, "Visual": {"kind": "group", "parts": parts}}}));
    }
    project.scene = serde_json::from_value(json!({"schema": 1, "scene": project.game.scene, "entities": entities})).unwrap();
    let rules = "return {step(f){return {state:{t:f.tick}}}}";
    project.scripts.insert(project.game.rules.clone(), rules.into());
    let made = art::props::cook(&project, &Default::default()).unwrap();
    let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
    let level = Level { base: made.pages[0].clone(), coarse: None };
    let manifest = serde_json::to_string(&made.index).unwrap();
    let r = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless");
    (game, r)
}
/// The light from around that falls on each pixel, after it has come to rest.
fn light(person: Option<Vec3>) -> Vec<Vec3> {
    let (game, mut r) = house(person);
    let camera = json!({"eye": [0.75, 1.3, 0.95], "target": [2.45, 1, 2.35], "fov": 55}).to_string();
    for _ in 0..64 {
        assert!(r.draw(&game, &camera).unwrap());
    }
    let frame = r.diagnostic_frame_now(&game, r#"{"passes":["indirect"]}"#).unwrap();
    let half = |b: &[u8]| half::f16::from_le_bytes([b[0], b[1]]).to_f32();
    let out: Vec<Vec3> = frame.buffers["indirect"].chunks_exact(8).map(|p| vec3(half(p), half(&p[2..]), half(&p[4..]))).collect();
    if let Ok(dir) = std::env::var("CORNER_PICTURES") {
        let name = person.map_or("nobody".into(), |p| format!("{:.2}-{:.2}-{:.2}", p.x, p.y, p.z));
        let rgb: Vec<u8> = out.iter().flat_map(|c| c.to_array().map(|v| ((v * 2.).clamp(0., 1.).sqrt() * 255.) as u8)).collect();
        std::fs::write(format!("{dir}/{name}.ppm"), [format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).as_bytes(), &rgb].concat()).unwrap();
    }
    out
}

/// A person who gives no light can only take some away. The probe of this
/// corner stands in the head, the chest or beside the legs. It once held no
/// light then, and daylight from behind the wall drew a pale line at its
/// height, or it held that of the person's back and the corner went dark.
#[test]
fn a_person_in_a_corner_neither_lights_nor_darkens_its_walls() {
    let bare = light(None);
    let mean = |l: &[Vec3]| l.iter().map(|c| c.element_sum()).sum::<f32>() / l.len() as f32;
    assert!(mean(&bare) > 0.1, "nothing to compare with: {}", mean(&bare));
    for (x, z) in [(2.45, 2.35), (2.7, 2.7), (2.2, 2.75)] {
        for y in [0.1, 0.35, 0.85] {
            let with = light(Some(vec3(x, y, z)));
            // `f32::max` would pass over what is not a number.
            assert!(with.iter().all(|c| c.is_finite()), "not a number at {x} {y} {z}");
            let more = with.iter().zip(&bare).map(|(a, b)| (*a - *b).max_element()).fold(f32::MIN, f32::max);
            let left = mean(&with) / mean(&bare);
            assert!(more <= 0.004 && left >= 0.8, "at {x} {y} {z} {more} brighter at most, and {left} of the light left");
        }
    }
}
