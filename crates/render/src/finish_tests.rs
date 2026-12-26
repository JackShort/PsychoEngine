//! The end of a frame: the glow that comes from the picture before.
use crate::{
    Game, Renderer,
    glass_tests::{Room, paint},
};
use art::vec3;
use serde_json::json;

const SIZE: [u32; 2] = [480, 360];

/// A small bright box over a dark floor, which moves `speed` metres a tick.
fn lamp(speed: f32) -> Room {
    let mut room = Room::default();
    room.speed = speed;
    room.boxes(paint([0.02; 3], [0.; 3]), &[(vec3(0., -0.05, 0.), vec3(20., 0.05, 20.))]);
    room.boxes(paint([1., 0.6, 0.2], [60., 36., 12.]), &[(vec3(0., 1., 0.), vec3(0.06, 0.06, 0.06))]);
    room
}
fn view(more: serde_json::Value) -> String {
    let mut options = json!({"eye": [0, 1.2, 5], "target": [0, 1, 0], "fov": 40,
        "grade": {"curve": "linear", "bloom": 1, "bloomThreshold": 1, "sharpen": 0, "vignette": 0, "grain": 0}});
    options.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    options.to_string()
}
fn night() -> serde_json::Value {
    json!({"sun": [0, 1, 0], "sunStrength": 0, "clouds": 0, "fog": 0, "sky": {"tint": "#000000", "brightness": 0, "ambient": 0}})
}
fn shoot(r: &mut Renderer, game: &Game, options: &str) -> Vec<f32> {
    r.request_capture();
    assert!(r.draw(game, options).unwrap());
    let picture = r.take_capture().unwrap().unwrap();
    if let Ok(file) = std::env::var("FINISH_PICTURE") {
        let mut out = format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).into_bytes();
        out.extend(picture.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
        std::fs::write(file, out).unwrap();
    }
    picture.rgba.chunks_exact(4).map(|p| p[0] as f32).collect()
}
/// The glow without the lamp itself, which edge smoothing draws a little
/// differently in every frame.
fn around(picture: &[f32], middle: [f32; 2]) -> Vec<f32> {
    let far = |i: usize| {
        let at = [(i as u32 % SIZE[0]) as f32, (i as u32 / SIZE[0]) as f32];
        let away = (at[0] - middle[0]).hypot(at[1] - middle[1]);
        (14. ..70.).contains(&away)
    };
    (0..picture.len()).filter(|&i| far(i)).map(|i| picture[i]).collect()
}
fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}
/// The middle of what is brighter than `over`.
fn middle(picture: &[f32], over: f32) -> [f32; 2] {
    let lit: Vec<_> = (0..picture.len()).filter(|&i| picture[i] > over).map(|i| [(i as u32 % SIZE[0]) as f32, (i as u32 / SIZE[0]) as f32]).collect();
    assert!(!lit.is_empty(), "nothing over {over}: at most {}", picture.iter().copied().fold(0., f32::max));
    [0, 1].map(|k| lit.iter().map(|p| p[k]).sum::<f32>() / lit.len() as f32)
}
#[test]
fn a_glow_from_the_last_picture_is_that_of_the_picture() {
    let (game, mut r) = lamp(0.).open_in(SIZE, Some(night()));
    let options = view(json!({}));
    // The first picture has none before it, and has its glow all the same.
    let first = shoot(&mut r, &game, &options);
    let at = middle(&first, 250.);
    let without = shoot(&mut r, &game, &view(json!({"grade": {"curve": "linear", "bloom": 0, "sharpen": 0, "vignette": 0, "grain": 0}})));
    for _ in 0..16 {
        assert!(r.draw(&game, &options).unwrap());
    }
    let later = shoot(&mut r, &game, &options);
    let [first, later, without] = [&first, &later, &without].map(|p| mean(&around(p, at)));
    println!("around the lamp: {first} at first, {later} later, {without} without a glow");
    assert!(first > without + 4., "no glow in the first picture");
    assert!((first - later).abs() < 0.08 * (first - without), "another glow later: {later} instead of {first}");
}
#[test]
fn a_glow_stays_with_a_light_that_moves() {
    let (mut game, mut r) = lamp(0.03).open_in(SIZE, Some(night()));
    let options = view(json!({}));
    let mut picture = vec![];
    for _ in 0..70 {
        game.advance(1).unwrap();
        picture = shoot(&mut r, &game, &options);
    }
    // The widest levels of the glow are coarse and lie where their texels do.
    let (lamp, glow) = (middle(&picture, 250.), middle(&picture, 110.));
    println!("the lamp at {lamp:?}, its glow at {glow:?}");
    // It moves by about three pixels a frame.
    assert!((lamp[0] - glow[0]).abs() < 1.5 && (lamp[1] - glow[1]).abs() < 1.5, "the glow at {glow:?} has left the lamp at {lamp:?}");
}
