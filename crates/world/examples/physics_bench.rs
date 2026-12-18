//! Rigid-body solver benchmark. Wall-clock time is read only by this harness,
//! never by the simulation. Every scene prints a digest of the final snapshot,
//! so a faster build can be checked against a slower one bit for bit.
//!
//!   cargo run --release -p world --example physics_bench            # suite
//!   cargo run --release -p world --example physics_bench boxes 4096 240
//!   PHYSICS_THREADS=1 cargo run --release -p world --example physics_bench
use std::time::Instant;
use world::physics::{Joint, JointKind};
use world::{Body, BodyKind, Physics, PhysicsConfig, Shape, Terrain};

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];

struct Random(u64);
impl Random {
    /// A fixed 64-bit LCG. Scene layouts must not depend on the platform.
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) / 16777216.
    }
}

fn dynamic(shape: Shape) -> Body {
    Body { shape, ..Default::default() }
}
fn fixed(shape: Shape) -> Body {
    Body { kind: BodyKind::Static, shape, ..Default::default() }
}
fn world(joints: Vec<Joint>) -> Physics {
    Physics::new(PhysicsConfig { joints, ..Default::default() }).expect("valid config")
}

/// Four-high stacks of boxes on flat terrain, released just above rest.
fn boxes(n: usize) -> Physics {
    let mut w = world(vec![]);
    let side = (n as f32 / 4.).sqrt().ceil() as usize;
    for i in 0..n {
        let column = i / 4;
        let level = (i % 4) as f32;
        let x = (column % side) as f32 * 1.1;
        let z = (column / side) as f32 * 1.1;
        let shape = Shape::Box { half_extents: [0.25; 3] };
        w.insert(&format!("b{i:05}"), &dynamic(shape), [x, 0.26 + level * 0.52, z], IDENTITY).unwrap();
    }
    w
}

/// Spheres poured into a walled pit. Dense, constantly changing contacts.
/// The four walls count toward n.
fn spheres(n: usize) -> Physics {
    let n = n.saturating_sub(4);
    let mut w = world(vec![]);
    let side = ((n as f32).cbrt() * 0.45).max(2.);
    for (k, (x, z, hx, hz)) in [(-side, 0., 0.2, side), (side, 0., 0.2, side), (0., -side, side, 0.2), (0., side, side, 0.2)]
        .into_iter()
        .enumerate()
    {
        let shape = Shape::Box { half_extents: [hx + 0.2, 50., hz + 0.2] };
        w.insert(&format!("wall{k}"), &fixed(shape), [x, 50., z], IDENTITY).unwrap();
    }
    let mut r = Random(7);
    let per_layer = ((side - 0.5) * 2. / 0.62).floor().max(1.) as usize;
    for i in 0..n {
        let layer = i / (per_layer * per_layer);
        let cell = i % (per_layer * per_layer);
        let x = -side + 0.6 + (cell % per_layer) as f32 * 0.62 + r.unit() * 0.02;
        let z = -side + 0.6 + (cell / per_layer) as f32 * 0.62 + r.unit() * 0.02;
        let shape = Shape::Sphere { radius: 0.25 + r.unit() * 0.05 };
        w.insert(&format!("s{i:05}"), &dynamic(shape), [x, 0.5 + layer as f32 * 0.65, z], IDENTITY).unwrap();
    }
    w
}

/// Hanging chains of 16 capsules on ball joints, pushed sideways. Each
/// chain's static pin counts toward n.
fn chains(n: usize) -> Physics {
    const LINKS: usize = 16;
    let count = (n / (LINKS + 1)).max(1);
    let mut joints = vec![];
    for c in 0..count {
        for l in 0..LINKS {
            let a = format!("c{c:04}l{l:02}");
            let b = if l == 0 { format!("c{c:04}pin") } else { format!("c{c:04}l{:02}", l - 1) };
            joints.push(Joint {
                id: None,
                a,
                b,
                anchor_a: [0., 0.15, 0.],
                anchor_b: if l == 0 { [0.; 3] } else { [0., -0.15, 0.] },
                kind: JointKind::Ball,
                contacts: false,
            });
        }
    }
    let mut w = world(joints);
    let side = (count as f32).sqrt().ceil() as usize;
    for c in 0..count {
        let x = (c % side) as f32 * 0.8;
        let z = (c / side) as f32 * 0.8;
        let top = 8.;
        w.insert(&format!("c{c:04}pin"), &fixed(Shape::Sphere { radius: 0.05 }), [x, top, z], IDENTITY).unwrap();
        for l in 0..LINKS {
            let body = Body {
                velocity: [1.5, 0., 0.5],
                ..dynamic(Shape::Capsule { radius: 0.05, half_height: 0.1 })
            };
            w.insert(&format!("c{c:04}l{l:02}"), &body, [x, top - 0.15 - l as f32 * 0.3, z], IDENTITY).unwrap();
        }
    }
    w
}

fn scene(name: &str, n: usize) -> Physics {
    match name {
        "boxes" => boxes(n),
        "spheres" => spheres(n),
        "chains" => chains(n),
        other => panic!("unknown scene {other}. Expected boxes, spheres or chains"),
    }
}

fn run(name: &str, n: usize, ticks: usize) {
    let mut w = scene(name, n);
    let terrain = Terrain::default();
    let mut times = Vec::with_capacity(ticks);
    let mut peak_pairs = 0;
    for tick in 0..ticks {
        let start = Instant::now();
        if let Err(e) = w.step(&terrain, 0.) {
            println!("{name:8} n={n:6} FAILED at tick {tick}: {e}");
            return;
        }
        times.push(start.elapsed().as_secs_f64() * 1000.);
        peak_pairs = peak_pairs.max(w.events().len());
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let early = mean(&times[..ticks.min(120)]);
    let late = mean(&times[ticks.saturating_sub(60)..]);
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    let sleeping = w.poses().filter(|(_, p)| p.sleeping).count();
    println!(
        "{name:8} n={n:6} joints={:5} ticks={ticks} mean={:8.3}ms p50={:8.3} p95={:8.3} max={:8.3} first120={early:8.3} last60={late:8.3} peakPairs={peak_pairs:6} asleep={sleeping:6} digest={}",
        w.config().joints.len(),
        mean(&times),
        sorted[sorted.len() / 2],
        sorted[sorted.len() * 95 / 100],
        sorted[sorted.len() - 1],
        &world::fingerprint(&w)[..16],
    );
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let [name, n, rest @ ..] = args.as_slice() {
        let ticks = rest.first().and_then(|t| t.parse().ok()).unwrap_or(240);
        run(name, n.parse().expect("body count"), ticks);
        return;
    }
    for (name, sizes) in [
        ("boxes", &[1024usize, 4096][..]),
        ("spheres", &[1024, 4096]),
        ("chains", &[544, 1088]),
    ] {
        for &n in sizes {
            run(name, n, 240);
        }
    }
}
