//! Shapes that run into themselves are joined or refused, never passed on.
use super::*;
use crate::kernel::csg;
use serde_json::{Value, json};

fn made(v: &Value) -> Result<(Solid, Option<String>)> {
    let out = build_noted(&serde_json::from_value(v.clone()).unwrap());
    if let Ok((s, _)) = &out {
        assert!(s.closure().is_closed() && s.volume() > 0., "{v}");
        assert!(csg::crossings(s, 1).unwrap().is_empty(), "{v}");
    }
    out
}
fn sweep(radius: f64, path: Value) -> Value {
    json!({ "op": "sweep", "profile": { "kind": "circle", "radius": radius }, "path": path })
}
fn refused(v: &Value) -> Box<Fault> {
    made(v).expect_err(&v.to_string())
}

#[test]
fn a_bend_tighter_than_the_outline_says_which_radius_works() {
    let path = |round: f64| json!({ "kind": "line", "points": [[0, 0, 0], [0, 1, 0], [1, 1, 0]], "round": round });
    let e = refused(&sweep(0.1, path(0.05)));
    assert_eq!(e.code, "bend_too_tight");
    let works: f64 = e.fix.split(['`', ' ', ',']).find_map(|w| w.parse().ok()).unwrap();
    assert_eq!(made(&sweep(0.1, path(works))).unwrap().1, None);
}
#[test]
fn a_pipe_that_comes_back_to_itself_is_joined() {
    // The last run crosses the first one at a right angle.
    let v = sweep(0.05, json!({ "kind": "line", "points": [[0, 0, 0], [2, 0, 0], [2, 1, 0], [1, 1, 0], [1, -1, 0]], "round": 0.1 }));
    let (s, note) = made(&v).unwrap();
    let note = note.unwrap();
    assert!(note.contains("passes through itself") || note.contains("run into each other"), "{note}");
    // Each run alone is a round bar. They share two crossed cylinders at most.
    let area = std::f64::consts::PI * 0.05f64.powi(2);
    let length = 2. + 1. + 1. + 2. - 3. * (2. - std::f64::consts::FRAC_PI_2) * 0.1;
    let shared = 16. / 3. * 0.05f64.powi(3);
    assert!((s.volume() - (area * length - shared)).abs() < 0.02 * area * length, "{}", s.volume());
}
#[test]
fn a_ring_that_does_not_quite_close_is_joined_at_its_ends() {
    let v = sweep(0.05, json!({ "kind": "line", "points": [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0], [0, 0.03, 0]], "round": 0.1 }));
    assert!(made(&v).unwrap().1.unwrap().contains("two ends"));
}
#[test]
fn a_loft_turned_too_far_names_the_sections() {
    let star = |turn: f64, at: f64| json!({ "profile": { "kind": "star", "points": 5, "outer": 1, "inner": 0.3 }, "at": [0, at, 0], "rotate": [0, turn, 0] });
    let e = refused(&json!({ "op": "loft", "sections": [star(0., 0.), star(170., 0.2)] }));
    assert_eq!(e.code, "loft_crosses");
    assert!(e.message.contains("`sections[0]` and `sections[1]`"), "{e}");
    assert_eq!(made(&json!({ "op": "loft", "sections": [star(0., 0.), star(10., 0.2)] })).unwrap().1, None);
}
/// A seed of the long storm. The corner between the parts of the last outline
/// pulls a notch into the skin below the middle section, where it closes up.
#[test]
fn a_smooth_loft_that_closes_up_names_the_sections_and_a_way_out() {
    let part = |of: Value, by: [f64; 2], rotate: f64, scale: f64| json!({ "kind": "moved", "of": of, "by": by, "rotate": rotate, "scale": scale });
    let last = json!({ "kind": "union", "items": [
        part(json!({ "kind": "rect", "size": [0.819008479623625, 0.7], "round": 0.05 }), [-0.4, -0.15], 330., 0.3983958403186865),
        part(json!({ "kind": "circle", "radius": 0.85 }), [-0.5, -0.6], 30., 0.39619970922849956),
        part(json!({ "kind": "star", "points": 4, "outer": 0.4461253034345457, "inner": 0.20075638654554556 }), [-0.15, -0.15], 180., 0.85),
    ] });
    let mut v = json!({ "op": "loft", "smooth": true, "sections": [
        { "profile": { "kind": "slot", "length": 0.23194352587619785, "width": 0.06597176293809892 }, "at": [0.03811512024821612, 0.25, 0], "rotate": [5.5, 0, 0] },
        { "profile": { "kind": "rounded", "of": { "kind": "slot", "length": 0.25, "width": 0.075 }, "radius": 0.1 }, "at": [-0.18650855030207053, 0.9, 0], "rotate": [5.45, 0, 0] },
        { "profile": last, "at": [-0.05, 1.2, 0], "rotate": [-2.2, 0, 0] },
    ] });
    let e = refused(&v);
    assert_eq!(e.code, "loft_crosses", "{e}");
    assert!(e.message.contains("`sections[0]` and `sections[1]`") && e.fix.starts_with("`smooth: false`"), "{e}");
    v["smooth"] = json!(false);
    assert_eq!(made(&v).unwrap().1, None);
}
/// The facets on the round of this outline are 20 micrometres wide and half a
/// metre long. Where two of them meet end to end nothing passes through.
#[test]
fn needles_that_meet_at_their_tips_do_not_cross() {
    let outline = json!({ "kind": "rounded", "of": { "kind": "rect", "size": [0.9760337132765018, 0.55], "round": 0.0003752891205520248 }, "radius": 0.026863755058224664 });
    let v = json!({ "op": "sweep", "profile": { "kind": "moved", "of": outline, "scale": 0.11649379937965383 }, "twist": 360, "scale": [1, 0.5, 1],
        "path": { "kind": "spline", "closed": true, "points": [[1.3433237149501256, -3.884653224294687, -2.65], [-2.75, -2.2, -0.2], [-0.2453988337428452, -3.520480135434296, 3.6]] } });
    assert_eq!(made(&v).unwrap().1, None);
}
#[test]
fn a_twist_too_coarse_for_its_steps_is_refused() {
    let star = |segments: u32| json!({ "op": "extrude", "profile": { "kind": "star", "points": 5, "outer": 1, "inner": 0.2 }, "height": 1, "twist": 300, "segments": segments });
    assert_eq!(refused(&star(3)).code, "twist_crosses");
    assert_eq!(made(&star(40)).unwrap().1, None);
}
fn tetra(at: f64) -> [[f64; 3]; 4] {
    [[at, 0., 0.], [at + 1., 0., 0.], [at, 1., 0.], [at, 0., 1.]]
}
const TETRA: [[u32; 3]; 4] = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
#[test]
fn a_mesh_that_folds_through_itself_names_the_faces() {
    // A square column whose top is pushed down through its floor on one side.
    let points = [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.], [0., 1., 0.], [1., 1., 0.], [1., -1., 1.], [0., 1., 1.]];
    let quads = [[0, 1, 2, 3], [7, 6, 5, 4], [0, 4, 5, 1], [1, 5, 6, 2], [2, 6, 7, 3], [3, 7, 4, 0]];
    let faces: Vec<[usize; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    let e = refused(&json!({ "op": "mesh", "points": points, "faces": faces }));
    assert!(e.code == "mesh_crosses" && e.message.contains("faces["), "{e}");
}
#[test]
fn separate_pieces_of_a_mesh_may_overlap() {
    let points: Vec<[f64; 3]> = tetra(0.).into_iter().chain(tetra(0.2)).collect();
    let faces: Vec<[u32; 3]> = TETRA.into_iter().chain(TETRA.map(|f| f.map(|i| i + 4))).collect();
    let (s, note) = made(&json!({ "op": "mesh", "points": points, "faces": faces })).unwrap();
    assert!(note.unwrap().contains("Two pieces"));
    // They share a copy of themselves at 0.8 of the size.
    assert!((s.volume() - (2. - 0.8f64.powi(3)) / 6.).abs() < 1e-6, "{}", s.volume());
}
