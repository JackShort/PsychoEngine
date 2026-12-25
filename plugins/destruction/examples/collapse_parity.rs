//! A tower that is shot at and comes down. Its report must be byte-identical on every target.
//!
//! Native: `cargo run --locked -p pe-destruction --example collapse_parity`
//! WebAssembly: `scripts/animation-parity.sh collapse_parity pe-destruction` runs both and compares the reports.
use glam::Vec3;
use pe_destruction::DestructionPlugin;
use pe_destruction::sim::DestructionState;
use pe_destruction::wreck::{self, hull};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::physics::PhysicsConfig;
use world::plugin::{InitCtx, PluginRegistry, SimPlugin, TickCtx};
use world::{Entity, Physics, Presentation, Result, Stage, Terrain};

/// Blocks with thin walls. No two of them weigh the same or stand in line, because functions
/// that round differently on two systems do so for a few numbers in a hundred.
fn blocks(n: [i32; 3]) -> Value {
    let at = |i: i32, j: i32, k: i32| i + n[0] * (j + n[1] * k);
    let (mut parts, mut shells, mut joins) = (vec![], vec![], vec![]);
    for k in 0..n[2] {
        let mut foot = 0.;
        for j in 0..n[1] {
            let h = Vec3::new(1.9, 1.3 + 0.17 * j as f32, 2.1);
            for i in 0..n[0] {
                let odd = |step: i32| (at(i, j, k) * step % 101) as f32 / 101.;
                let c = Vec3::new((i as f32 - 1.5) * 3.8 + 0.2 * odd(37), foot + h.y, (k as f32 - 1.5) * 4.2 + 0.2 * odd(53));
                parts.push(json!([c.x, c.y, c.z, h.x, h.y, h.z, h.element_product() * (0.3 + 0.7 * odd(71)), u8::from(j == 0)]));
                let corners: Vec<Vec3> = (0..8).map(|b| c + h * Vec3::new([-1., 1.][b & 1], [-1., 1.][b >> 1 & 1], [-1., 1.][b >> 2])).collect();
                let shell = hull::around(&corners);
                shells.push(json!([shell.points, shell.triangles]));
                for (a, b, c) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
                    if i + a < n[0] && j + b < n[1] && k + c < n[2] {
                        joins.push(json!([at(i, j, k), at(i + a, j + b, k + c), 2.7 + 0.3 * j as f32]));
                    }
                }
            }
            foot += 2. * h.y;
        }
    }
    json!({"version": 1, "material": "concrete", "matter": [2320, 0.75, 0.12, 0.64], "fit": null, "parts": parts, "shells": shells, "joins": joins,
        "mounds": [[-3.1, 0., 1.7, 5.3, 31.], [2.9, 0., -2.3, 4.7, 27.]], "rubble": 0.5})
}

fn report() -> Result<String> {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(Terrain { form: world::Landform::Flat, water: world::Water::Dry, ..Default::default() });
    p.scene.entities.clear();
    let read = |v: Value| serde_json::from_value::<Entity>(v).map_err(|e| e.to_string());
    p.assets.insert(
        "house.broken".into(),
        serde_json::from_value(json!({"source": "assets/a", "digest": "0", "format": "model", "bytes": 1, "license": "own", "author": "own",
            "settings": {"breakable": blocks([4, 7, 4])}}))
        .map_err(|e| e.to_string())?,
    );
    // Turned, and stretched by another factor along each axis.
    let (at, turn, scale) = ([97.3, 0., 51.9], [0., 0.28, 0., 0.96], [1.07, 0.94, 1.13]);
    p.scene.entities.push(read(json!({"id": "house", "name": "house", "components": {
        "Transform": {"translation": at, "rotation": turn, "scale": scale},
        "Visual": {"kind": "model", "asset": "house", "form": "whole", "parts": [{"kind": "model", "asset": "house.broken", "form": "broken"}]},
        "Body": {"kind": "static", "layer": 4, "shape": {"type": "box", "halfExtents": [8, 13, 9]}}
    }}))?);
    p.scene.entities[0].components.plugin_data.insert("destruction.Breakable".into(), json!({"model": "house.broken", "collapse": 0.35}));
    p.game.plugin_configs.insert("destruction".into(), json!({}));
    let faults = DestructionPlugin.validate_project(&p);
    if !faults.is_empty() {
        return Err(format!("{faults:?}"));
    }
    let mut physics = Physics::new(PhysicsConfig::default())?;
    physics.insert("house", p.scene.entities[0].components.body.as_ref().ok_or("no body")?, at, turn)?;
    let stage = Stage::from_project(&p);
    let mut state = DestructionPlugin.init(&InitCtx { project: &p, config: &json!({}), seed: 7 })?;
    let mut poses: BTreeMap<String, Presentation> = [("house".to_owned(), Presentation { translation: at, rotation: turn, scale, ..Default::default() })].into();
    let (none, registry) = (BTreeMap::new(), PluginRegistry::new());

    let mut lines = vec![];
    for tick in 1..=600u32 {
        let mut ctx = TickCtx { tick, dt: 1. / world::HZ as f32, seed: 7, stage: &stage, physics: &mut physics, poses: &mut poses, other_states: &none, registry: &registry };
        let blow = match tick {
            10 => Some(json!({"point": [104.1, 7.7, 56.3], "radius": 4.1, "damage": 71})),
            40 => Some(json!({"point": [60, 11.3, 49.7], "to": [140, 12.9, 53.1], "radius": 1.3, "damage": 57})),
            90 => Some(json!({"point": [96.7, 1.1, 44.9], "radius": 13.2, "damage": 1144})),
            _ => None,
        };
        if let Some(blow) = blow {
            let own = state.as_any_mut().downcast_mut::<DestructionState>().ok_or("no state")?;
            let answer = wreck::command(&mut own.wrecks, "strike", &blow, &mut ctx)?.ok_or("no strike")?;
            lines.push(format!("tick {tick} strike {answer}"));
        }
        DestructionPlugin.pre_physics(state.as_mut(), &mut ctx)?;
        ctx.physics.step(&stage.terrain, -100.)?;
        DestructionPlugin.post_physics(state.as_mut(), &mut ctx)?;
        if tick % 10 == 0 {
            lines.push(format!("tick {tick} bodies {} physics {} destruction {}", physics.len(), world::fingerprint(&physics), state.digest()));
        }
    }
    Ok(lines.join("\n"))
}

static mut REPORT: Vec<u8> = Vec::new();

/// For a host with no standard output: build the report, return its length
/// and leave the bytes at `parity_report()`.
#[unsafe(no_mangle)]
pub extern "C" fn parity_run() -> usize {
    let text = report().unwrap_or_else(|e| format!("error {e}"));
    // SAFETY: the module is single threaded and this is its only writer.
    unsafe {
        let slot = &mut *(&raw mut REPORT);
        *slot = text.into_bytes();
        slot.len()
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn parity_report() -> *const u8 {
    // SAFETY: read after `parity_run` by the same single thread.
    unsafe { (*(&raw const REPORT)).as_ptr() }
}

fn main() -> Result<()> {
    println!("{}", report()?);
    Ok(())
}
