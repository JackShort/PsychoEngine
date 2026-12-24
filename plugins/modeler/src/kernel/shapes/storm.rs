//! Random recipes. Each must give a sound solid or a fault, never a panic or
//! a damaged mesh.
use super::*;
use crate::kernel::{
    doc::Profile,
    profile::{self, TOLERANCE},
};
use serde_json::{Value, json};

/// Fixed seeds, so a failure can be repeated (Steele, Lea and Flood 2014).
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn up_to(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// Often a round number, because those line things up exactly.
    fn between(&mut self, a: f64, b: f64) -> f64 {
        let x = a + (b - a) * (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        if self.up_to(2) == 0 { (x * 20.).round() / 20. } else { x }
    }
    fn pick(&mut self, list: &[f64]) -> f64 {
        list[self.up_to(list.len() as u64) as usize]
    }
    fn profile(&mut self, depth: u32) -> Value {
        let size = self.between(0.1, 1.);
        match self.up_to(if depth == 0 { 8 } else { 14 }) {
            0 => json!({"kind":"rect","size":[size, self.between(0.1, 1.)],"round":self.between(0., 0.05)}),
            1 => json!({"kind":"circle","radius":size}),
            2 => json!({"kind":"ngon","sides":3 + self.up_to(7),"radius":size}),
            3 => json!({"kind":"star","points":3 + self.up_to(6),"outer":size,"inner":size * self.between(0.2, 0.95)}),
            4 => json!({"kind":"slot","length":size + 0.1,"width":size * 0.5}),
            5 => json!({"kind":"gear","teeth":5 + self.up_to(20),"radius":size,"depth":size * 0.2,"bore":size * 0.3}),
            6 => json!({"kind":"ellipse","radii":[size, self.between(0.1, 1.)]}),
            7 => {
                // A star-shaped scribble never crosses itself.
                let n = 3 + self.up_to(9);
                let points: Vec<_> = (0..n)
                    .map(|i| {
                        let v = profile::unit(i as u32, n as u32) * self.between(0.1, 1.);
                        [v.x, v.y]
                    })
                    .collect();
                json!({"kind":"polygon","points":points})
            }
            8 => json!({"kind":"union","items":[self.moved(depth), self.moved(depth), self.moved(depth)]}),
            9 | 10 => json!({"kind":"cut","from":self.moved(depth),"tools":[self.moved(depth), self.moved(depth)]}),
            11 => json!({"kind":"intersect","items":[self.moved(depth), self.moved(depth)]}),
            12 => json!({"kind":"offset","of":self.profile(depth - 1),"by":self.between(-0.1, 0.2),"round":self.up_to(2) == 0}),
            _ => json!({"kind":"rounded","of":self.profile(depth - 1),"radius":self.between(0.01, 0.3)}),
        }
    }
    fn moved(&mut self, depth: u32) -> Value {
        json!({"kind":"moved","of":self.profile(depth - 1),"by":[self.between(-0.6, 0.6), self.between(-0.6, 0.6)],
            "rotate":self.up_to(24) * 15,"scale":self.between(0.3, 1.5).max(0.1)})
    }
    fn point(&mut self) -> [f64; 3] {
        [0; 3].map(|_| self.between(-4., 4.))
    }
    fn op(&mut self) -> Value {
        let p = self.profile(2);
        match self.up_to(6) {
            0 | 1 => json!({"op":"extrude","profile":p,"height":self.between(0.05, 2.),
                "taper":self.pick(&[1., 1., 0.5, 0.]),"twist":self.pick(&[0., 0., 45., -200.])}),
            2 => {
                let by = self.between(0., 2.);
                json!({"op":"revolve","profile":{"kind":"moved","of":p,"by":[by, 0.]},"angle":self.pick(&[360., 90., 200.])})
            }
            3 => {
                let points: Vec<_> = (0..2 + self.up_to(4)).map(|_| self.point()).collect();
                let closed = self.up_to(3) == 0;
                let path = if self.up_to(2) == 0 {
                    json!({"kind":"line","points":points,"closed":closed,"round":self.pick(&[0., 0.5])})
                } else {
                    json!({"kind":"spline","points":points,"closed":closed})
                };
                let small = json!({"kind":"moved","of":p,"scale":self.between(0.05, 0.5).max(0.05)});
                json!({"op":"sweep","profile":small,"path":path,"twist":if closed { 360. } else { self.between(-90., 90.) },
                    "scale":if closed { json!([1., 0.5, 1.]) } else { json!([1., 1.5, 0.3]) }})
            }
            _ => {
                let mut y = 0.;
                let sections: Vec<_> = (0..2 + self.up_to(3))
                    .map(|_| {
                        y += self.between(0.2, 1.);
                        json!({"profile":self.profile(1),"at":[self.between(-0.2, 0.2), y, 0.],"rotate":[self.between(-8., 8.), 0., 0.]})
                    })
                    .collect();
                json!({"op":"loft","sections":sections,"smooth":self.up_to(2) == 0})
            }
        }
    }
}

/// Faults that only bad luck in the dice explains.
const EXPECTED: [&str; 15] = [
    "outline_empty", "outline_pinched", "offset_too_big", "revolve_crosses_axis", "bend_too_tight", "bend_too_big",
    "path_doubles_back", "path_points_repeat", "path_too_short", "loft_outlines_differ", "loft_crosses", "round_too_big",
    "bore_too_big", "slot_too_short", "twist_crosses",
];

fn storm(seeds: std::ops::Range<u64>) -> usize {
    let (mut good, mut bad) = (0, vec![]);
    for seed in seeds {
        let v = Dice(seed).op();
        match std::panic::catch_unwind(|| one(&v)) {
            Ok(Ok(solid)) => good += usize::from(solid),
            Ok(Err(why)) => bad.push(format!("seed {seed}: {why}\n{v}")),
            Err(_) => bad.push(format!("seed {seed} panicked\n{v}")),
        }
    }
    assert!(bad.is_empty(), "{} failures\n{}", bad.len(), bad[..bad.len().min(20)].join("\n"));
    good
}
/// True for a sound solid, false for a fair refusal.
fn one(v: &Value) -> std::result::Result<bool, String> {
    let op: Op = serde_json::from_value(v.clone()).unwrap();
    let s = match build(&op) {
        Ok(s) => s,
        Err(e) if EXPECTED.contains(&e.code.as_str()) => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    if !s.closure().is_closed() || s.volume() <= 0. {
        return Err("not closed".into());
    }
    if let Some(&([a, b], at)) = crate::kernel::csg::crossings(&s, 1).map_err(|e| e.to_string())?.first() {
        return Err(format!("passes through itself near {at}: {:?} and {:?}", s.corners(a), s.corners(b)));
    }
    if let Op::Extrude { profile, height, taper, twist, .. } = &op {
        let exact = area(profile) * height * (1. + taper + taper * taper) / 3.;
        let slack = if *twist == 0. { 1e-6 } else { 0.05 };
        if (s.volume() - exact).abs() > slack * exact.max(1e-3) {
            return Err(format!("volume {} against {exact}", s.volume()));
        }
    }
    Ok(true)
}
fn area(p: &Profile) -> f64 {
    profile::region(p, TOLERANCE).unwrap().area()
}

#[test]
fn random_recipes_give_sound_solids_or_faults() {
    let good = storm(0..400);
    assert!(good > 200, "only {good} of 400 made a solid");
}
/// `STORM=1000..60000 cargo test --release -p pe-modeler long_storm -- --ignored`
#[test]
#[ignore = "takes minutes"]
fn long_storm() {
    let range = std::env::var("STORM").unwrap_or("1000..60000".into());
    let (from, to) = range.split_once("..").unwrap();
    println!("{range}: {} solids", storm(from.parse().unwrap()..to.parse().unwrap()));
}
