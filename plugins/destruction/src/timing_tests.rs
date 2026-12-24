//! Prints what an idle and a breaking tick cost. Machines differ, so nothing is asserted about time.
//! Run it with `--release --nocapture` for numbers that mean something.

use crate::DestructionPlugin;
use crate::rig::{Rig, Wall, set};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use world::plugin::{SimPlugin, TickCtx};

/// Time in the plugin alone, without the physics step and the swap of bodies.
fn step(rig: &mut Rig) -> [Duration; 2] {
    let others = BTreeMap::new();
    let mut spent = [Duration::ZERO; 2];
    for (k, spent) in spent.iter_mut().enumerate() {
        let mut context = TickCtx {
            tick: rig.tick,
            dt: 1.0 / world::HZ as f32,
            seed: 7,
            stage: &rig.stage,
            physics: &mut rig.physics,
            poses: &mut rig.poses,
            other_states: &others,
            registry: &rig.registry,
        };
        let start = Instant::now();
        if k == 0 {
            DestructionPlugin
                .pre_physics(rig.state.as_mut(), &mut context)
                .unwrap();
        } else {
            DestructionPlugin
                .post_physics(rig.state.as_mut(), &mut context)
                .unwrap();
        }
        *spent = start.elapsed();
        if k == 0 {
            rig.physics
                .step_at(&rig.stage.terrain, rig.stage.water_y, rig.tick)
                .unwrap();
        }
    }
    spent
}

fn mean(rows: &[[Duration; 2]]) -> [f64; 2] {
    std::array::from_fn(|k| {
        rows.iter().map(|r| r[k].as_secs_f64() * 1e6).sum::<f64>() / rows.len() as f64
    })
}

pub fn measure(name: &str, wall: &Wall) {
    let n = wall.parts();
    let mut rig = wall.rig();
    let tick = |rig: &mut Rig| {
        rig.begin();
        step(rig)
    };
    for _ in 0..5 {
        tick(&mut rig);
    }
    let idle = mean(&(0..60).map(|_| tick(&mut rig)).collect::<Vec<_>>());
    // Knock a corner off, then break every bond at once and let everything fall.
    let mut order = vec![];
    let mut busy = vec![];
    for (request, args) in [
        ("detach", json!({"request": 1, "group": set([n - 1], n)})),
        ("apply", json!({"request": 2, "mode": 3})),
    ] {
        rig.begin();
        let start = Instant::now();
        let reply = rig.send(request, args);
        order.push(start.elapsed().as_secs_f64() * 1e6);
        assert_eq!(reply["accepted"], true, "{reply}");
        busy.push(step(&mut rig));
        for _ in 0..8 {
            busy.push(tick(&mut rig));
        }
    }
    let worst: [f64; 2] = std::array::from_fn(|k| {
        busy.iter()
            .map(|r| r[k].as_secs_f64() * 1e6)
            .fold(0.0, f64::max)
    });
    let falling = mean(&(0..60).map(|_| tick(&mut rig)).collect::<Vec<_>>());
    println!(
        "{name}: {n} parts, {} bonds, {} bodies | idle {:.1} + {:.1} us | command {:.1} and {:.1} us | \
         breaking at most {:.1} + {:.1} us | falling {:.1} + {:.1} us",
        wall.edges().len(),
        wall.pool().len(),
        idle[0],
        idle[1],
        order[0],
        order[1],
        worst[0],
        worst[1],
        falling[0],
        falling[1],
    );
}

#[test]
fn ticks_of_three_sizes() {
    for (cols, rows) in [(8, 4), (25, 12), (40, 25)] {
        let wall = Wall::new(cols, rows);
        let name = format!("{cols} by {rows}");
        measure(
            &name,
            &Wall {
                rate: wall.edges().len() as u32,
                split: wall.parts() > 32,
                ..wall
            },
        );
    }
}
