//! Rigid-body solver benchmark. Wall-clock time is read only by this harness,
//! never by the simulation. Every scene prints a digest of the final snapshot,
//! so a faster build can be checked against a slower one bit for bit.
//!
//!   cargo run --release -p world --example physics_bench            # suite
//!   cargo run --release -p world --example physics_bench boxes 4096 240
//!   PHYSICS_THREADS=1 cargo run --release -p world --example physics_bench
use std::time::Instant;
use world::Terrain;

#[path = "support/physics_scenes.rs"]
mod scenes;
use scenes::scene;

fn run(name: &str, n: usize, ticks: usize) {
    let mut w = scene(name, n);
    let terrain = Terrain::default();
    let mut times = Vec::with_capacity(ticks);
    let mut peak_pairs = 0;
    for tick in 0..ticks {
        let start = Instant::now();
        if let Err(e) = w.step(&terrain, 0.) {
            println!("{name:9} n={n:6} FAILED at tick {tick}: {e}");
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
        "{name:9} n={n:6} joints={:5} ticks={ticks} mean={:8.3}ms p50={:8.3} p95={:8.3} max={:8.3} first120={early:8.3} last60={late:8.3} peakPairs={peak_pairs:6} asleep={sleeping:6} digest={}",
        w.config().joints.len(),
        mean(&times),
        sorted[sorted.len() / 2],
        sorted[sorted.len() * 95 / 100],
        sorted[sorted.len() - 1],
        &world::fingerprint(&w)[..16],
    );
}

fn main() {
    if let Some(count) = std::env::var("PHYSICS_THREADS").ok().and_then(|v| v.parse().ok()) {
        world::physics::set_threads(count);
    }
    println!("threads={}", world::physics::threads());
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let [name, n, rest @ ..] = args.as_slice() {
        let ticks = rest.first().and_then(|t| t.parse().ok()).unwrap_or(240);
        run(name, n.parse().expect("body count"), ticks);
        return;
    }
    for (name, sizes) in [
        ("boxes", &[1024usize, 4096, 8192][..]),
        ("spheres", &[1024, 2048, 4096]),
        ("chains", &[1088, 4352]),
        ("ragdolls", &[516, 1028, 2052]),
        ("machines", &[1000, 5000]),
    ] {
        for &n in sizes {
            run(name, n, 240);
        }
    }
}
