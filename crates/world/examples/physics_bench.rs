//! Rigid-body solver benchmark. Wall-clock time is read only by this harness,
//! never by the simulation. Every scene prints a digest of the final snapshot,
//! so a faster build can be checked against a slower one bit for bit.
//!
//!   cargo run --release -p world --example physics_bench            # suite
//!   cargo run --release -p world --example physics_bench boxes 4096 240
//!   PHYSICS_THREADS=1 cargo run --release -p world --example physics_bench
//!   PHYSICS_THREADS=1,2,4,8,16 PHYSICS_RUNS=6 cargo run ... boxes 4096
//!
//! On a computer that also runs other work, repeat each scene. Every tick does
//! the same work in every run, so the quickest run of each tick is close to a
//! quiet measurement. Thread counts take turns, forward and then backward.
//!
//! `awake` and `asleep` are the mean ticks that begin with a body that can move
//! awake and with none. A scene comes to rest after some seconds.
use std::time::Instant;
use world::{BodyKind, Terrain};

#[path = "support/physics_scenes.rs"]
mod scenes;
use scenes::{drive, scene};

struct Outcome {
    /// Milliseconds of every tick.
    times: Vec<f64>,
    /// Whether every body that can move slept before the tick.
    asleep: Vec<bool>,
    line: String,
    digest: String,
}

fn once(name: &str, n: usize, ticks: usize) -> Result<Outcome, String> {
    let mut w = scene(name, n);
    let terrain = Terrain::default();
    let mut times = Vec::with_capacity(ticks);
    let mut asleep = Vec::with_capacity(ticks);
    let dynamic = |id: &str| w.body(id).is_some_and(|b| b.kind == BodyKind::Dynamic);
    let movable = w.poses().map(|(id, _)| dynamic(id)).collect::<Vec<_>>();
    let mut peak_pairs = 0;
    for tick in 0..ticks {
        asleep.push(w.poses().zip(&movable).all(|((_, p), m)| p.sleeping || !m));
        let start = Instant::now();
        drive(name, n, tick, &mut w);
        w.step(&terrain, 0.).map_err(|e| format!("FAILED at tick {tick}: {e}"))?;
        times.push(start.elapsed().as_secs_f64() * 1000.);
        peak_pairs = peak_pairs.max(w.events().len());
    }
    let sleeping = w.poses().filter(|(_, p)| p.sleeping).count();
    let line = format!("joints={:5} peakPairs={peak_pairs:6} asleep={sleeping:6}", w.config().joints.len());
    Ok(Outcome { times, asleep, line, digest: world::fingerprint(&w)[..16].to_owned() })
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn middle(v: &[f64]) -> f64 {
    let mut sorted = v.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.)
}

fn run(name: &str, n: usize, ticks: usize, threads: &[usize], runs: usize) {
    // The quickest time of each tick, and the mean tick of each run.
    let mut best = vec![vec![f64::INFINITY; ticks]; threads.len()];
    let mut means = vec![vec![]; threads.len()];
    let mut last: Option<Outcome> = None;
    for round in 0..runs {
        for k in 0..threads.len() {
            let k = if round % 2 == 0 { k } else { threads.len() - 1 - k };
            world::physics::set_threads(threads[k]);
            let outcome = match once(name, n, ticks) {
                Ok(outcome) => outcome,
                Err(e) => {
                    println!("{name:9} n={n:6} {e}");
                    return;
                }
            };
            for (best, time) in best[k].iter_mut().zip(&outcome.times) {
                *best = best.min(*time);
            }
            means[k].push(mean(&outcome.times));
            if last.as_ref().is_some_and(|l| l.digest != outcome.digest) {
                println!("{name:9} n={n:6} DIGESTS DIFFER between runs or thread counts");
                std::process::exit(1);
            }
            last = Some(outcome);
        }
    }
    let Some(last) = last else { return };
    for (k, &count) in threads.iter().enumerate() {
        world::physics::set_threads(count);
        let times = &best[k];
        let part = |asleep: bool| {
            let part = times.iter().zip(&last.asleep).filter(|(_, a)| **a == asleep).map(|(t, _)| *t).collect::<Vec<_>>();
            if part.is_empty() { "none".into() } else { format!("{:.3}ms/{}", mean(&part), part.len()) }
        };
        let mut sorted = times.clone();
        sorted.sort_by(f64::total_cmp);
        println!(
            "{name:9} n={n:6} threads={:2} ticks={ticks} mean={:8.3}ms p50={:8.3} p95={:8.3} max={:8.3} first120={:8.3} last60={:8.3} awake={} asleep={} medianRun={:8.3} {} digest={}",
            world::physics::threads(),
            mean(times),
            sorted[sorted.len() / 2],
            sorted[sorted.len() * 95 / 100],
            sorted[sorted.len() - 1],
            mean(&times[..ticks.min(120)]),
            mean(&times[ticks.saturating_sub(60)..]),
            part(false),
            part(true),
            middle(&means[k]),
            last.line,
            last.digest,
        );
    }
}

fn main() {
    let threads = std::env::var("PHYSICS_THREADS")
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect::<Vec<usize>>())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec![0]);
    let runs = std::env::var("PHYSICS_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let [name, n, rest @ ..] = args.as_slice() {
        let ticks = rest.first().and_then(|t| t.parse().ok()).unwrap_or(240).max(1);
        run(name, n.parse().expect("body count"), ticks, &threads, runs);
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
            run(name, n, 240, &threads, runs);
        }
    }
}
