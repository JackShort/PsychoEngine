//! One character run whose report must be byte-identical on every target.
//! It drives a state machine, a 1D blend, graph events and a ragdoll with a
//! get-up through the same calls the simulation makes each tick. Every
//! checkpoint hashes the saved actor state and the skeleton the evaluator
//! builds from it, between ticks included. The run is then restored from a
//! saved snapshot and replayed, which must reach the same hashes.
//!
//! Native: `cargo run --locked -p world --example animation_parity`
//! WebAssembly: `scripts/animation-parity.sh` builds this file for
//! `wasm32-unknown-unknown`, runs it under Node and compares the reports.
use glam::Mat4;
use serde_json::{Value, json};
use world::visual::evaluator::{Channel, Clip, Curve, Key, Local, Node, Path, Playback, Pose, Rig};
use world::visual::graph::Compiled;
use world::visual::Motion;
use world::*;

fn text(e: serde_json::Error) -> String {
    e.to_string()
}
fn graph() -> Result<Compiled> {
    let graph = json!({
        "parameters":{"speed":{"type":"float"},"jump":{"type":"trigger"}},
        "entry":"idle",
        "states":{
            "idle":{"clip":"idle"},
            "move":{"blend":"gait","speedParameter":"speed"},
            "jump":{"clip":"jump","looping":false},
            "rise":{"clip":"jump","looping":false,"speed":0.75},
            "roll":{"clip":"walk","looping":false}
        },
        "blends":{"gait":{"kind":"1d","parameter":"speed","events":"all","children":[
            {"clip":"idle","at":0},{"clip":"walk","at":1},{"clip":"run","at":3}]}},
        "events":{"idle":[{"name":"breath","time":0.5}],"jump":[{"name":"push","time":0.05}]},
        "transitions":[
            {"from":"*","to":"jump","when":[{"parameter":"jump"}],"blend":0.1},
            {"from":"jump","to":"move","exit":0.8,"blend":0.15,"curve":"linear"},
            {"from":"rise","to":"idle","exit":1,"blend":0.2},
            {"from":"roll","to":"idle","exit":1,"blend":0.2},
            {"from":"idle","to":"move","when":[{"parameter":"speed","op":">","value":0.1}],"blend":0.25},
            {"from":"move","to":"idle","when":[{"parameter":"speed","op":"<=","value":0.1}],"blend":0.3,"offset":0.25}
        ]
    });
    Compiled::new(serde_json::from_value(graph).map_err(text)?)
}
fn motion() -> Result<Motion> {
    serde_json::from_value(json!({
        "idle":{"seconds":1.3},
        "walk":{"seconds":1.1,"root":[[0,0,0],[0.61,0,0],[1.27,0,0.02]],
            "markers":[{"name":"left","time":0.25},{"name":"right","time":0.8}]},
        "run":{"seconds":0.7,"root":[[0,0,0],[1.9,0,0]],
            "markers":[{"name":"left","time":0.1},{"name":"right","time":0.45}]},
        "jump":{"seconds":0.5,"markers":[{"name":"apex","time":0.25},{"name":"land","time":0.5}]}
    }))
    .map_err(text)
}

/// What gameplay asks for on each tick, as a script would return it.
fn request(tick: u32) -> Value {
    let t = tick as f64;
    let speed = match tick {
        0..30 => 0.,
        30..90 => 0.4 + 0.05 * (t - 30.),
        90..150 => 2.7,
        _ => 0.,
    };
    let fire: &[&str] = if tick == 60 { &["jump"] } else { &[] };
    let mut animation = json!({
        "rate":if (100..130).contains(&tick) { 1.37 } else { 1. },
        "graph":{"id":"hero","set":{"speed":speed},"fire":fire}
    });
    if (170..215).contains(&tick) {
        animation["ragdoll"] = json!({"active":true,"blendIn":0.15,"bones":[
            {"node":"hips","rotation":[-0.70710677,0,0,0.70710677],
                "translation":[0.031 * (t - 170.), 0.2 + 0.003 * (t - 170.), 1.5]},
            {"node":"spine","rotation":[-0.6427876,0.1,0,0.7594]}]});
    }
    if tick >= 215 {
        animation["ragdoll"] = json!({"active":false,"blendOut":0.35,
            "getUp":{"node":"hips","up":"rise","down":"roll"}});
    }
    animation
}

/// One simulation tick for one actor, in the order `script_tick` uses:
/// clocks, gameplay changes, then the graph.
fn tick(actor: &mut Presentation, graph: &Compiled, clips: &Motion, tick: u32) -> Result<()> {
    actor.advance_animation();
    let rest = actor
        .animation
        .as_ref()
        .and_then(|a| a.ragdoll.as_ref())
        .and_then(|r| r.recovery.as_ref())
        .and_then(|r| r.position);
    if let Some(at) = rest {
        actor.translation = [at[0], 0., at[2]];
    }
    actor.animate(None, None, Some(serde_json::from_value(request(tick)).map_err(text)?))?;
    let animation = actor.animation.as_mut().ok_or("no animation")?;
    let rate = animation.rate;
    let machine = animation.graph.as_deref_mut().ok_or("no graph")?;
    let lead = machine.step(graph, clips, tick, rate)?;
    for (at, moved) in actor.translation.iter_mut().zip(machine.root) {
        *at += moved;
    }
    actor.clip = Some(lead.clip);
    actor.seconds = lead.seconds;
    Ok(())
}

/// hips → spine → head with one translating and one rotating track per clip.
fn rig() -> (Rig, Vec<Key>) {
    let node = |name: &str, parent, y| Node {
        name: name.into(),
        parent,
        rest: Local {
            translation: [0., y, 0.],
            ..Default::default()
        },
        matrix: None,
    };
    let mut keys = vec![];
    let mut clips = vec![];
    for (i, (name, length)) in [("idle", 1.3), ("walk", 1.1), ("run", 0.7), ("jump", 0.5)]
        .into_iter()
        .enumerate()
    {
        let k = i as f32 + 1.;
        let first = keys.len() as u32;
        keys.push(Key { time: 0., value: [0., 1., 0., 0.] });
        keys.push(Key { time: length, value: [0.13 * k, 1. - 0.07 * k, 0.05, 0.] });
        for (time, angle) in [(0., 0.1 * k), (length * 0.4, -0.23 * k), (length, 0.31)] {
            let q = glam::Quat::from_euler(glam::EulerRot::XYZ, angle, 0.5 * angle, -0.3 * angle);
            keys.push(Key { time, value: q.to_array() });
        }
        let track = |node, path, first, count| Channel {
            node,
            path,
            curve: Curve::Linear,
            first,
            count,
        };
        clips.push(Clip {
            name: name.into(),
            length,
            channels: vec![
                track(0, Path::Translation, first, 2),
                track(1, Path::Rotation, first + 2, 3),
            ],
        });
    }
    let rig = Rig {
        nodes: vec![node("hips", None, 1.), node("spine", Some(0), 0.5), node("head", Some(1), 0.4)],
        clips,
        ..Default::default()
    };
    (rig, keys)
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash = (*hash ^ *b as u64).wrapping_mul(0x100_0000_01b3);
    }
}

/// Hash the skeleton at three points of the frame that ends on this tick.
fn skeleton(rig: &Rig, keys: &[Key], now: &Presentation, old: &Presentation) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for t in [0.25, 0.5, 1.] {
        let shown = now.sample(old, t);
        let model = Mat4::from_rotation_translation(
            glam::Quat::from_array(shown.rotation),
            glam::Vec3::from_array(shown.translation),
        );
        let mut pose = Pose::default();
        let stats = rig.controlled(
            keys,
            Playback {
                clip: shown.clip.as_deref().and_then(|c| rig.clip_index(c)),
                seconds: shown.seconds,
                speed: 1.,
                looping: true,
                animation: shown.animation.as_ref(),
                model,
            },
            &mut pose,
        );
        for m in &pose.world {
            for v in (model * *m).to_cols_array() {
                fnv(&mut hash, &v.to_bits().to_le_bytes());
            }
        }
        fnv(&mut hash, &[stats.fades as u8, stats.ragdoll as u8, stats.missing_clips as u8]);
    }
    format!("{hash:016x}")
}

const STOPS: [u32; 19] = [29, 31, 45, 61, 66, 75, 100, 117, 131, 152, 171, 176, 190, 215, 216, 225, 237, 260, 300];

fn report() -> Result<String> {
    let (graph, clips) = (graph()?, motion()?);
    graph.check(&clips)?;
    let (rig, keys) = rig();
    let mut lines = vec![];
    let mut actor = Presentation::default();
    let mut saved = vec![];
    let mut reached = std::collections::BTreeMap::new();
    let mut heard = 0usize;
    for now in 1..=300 {
        let old = actor.clone();
        tick(&mut actor, &graph, &clips, now)?;
        let machine = actor.animation.as_ref().and_then(|a| a.graph.as_ref()).ok_or("no graph")?;
        heard += machine.events.len();
        if STOPS.contains(&now) {
            let hashes = (fingerprint(&actor), skeleton(&rig, &keys, &actor, &old));
            lines.push(format!(
                "run tick {now} state {} skeleton {} in {} heard {heard}",
                hashes.0, hashes.1, machine.state
            ));
            reached.insert(now, hashes);
        }
        if [40, 95, 160, 200].contains(&now) {
            saved.push((now, serde_json::to_string(&actor).map_err(text)?));
        }
    }
    // Restore each snapshot from its saved text and replay to the end.
    for (from, snapshot) in saved {
        let mut actor: Presentation = serde_json::from_str(&snapshot).map_err(text)?;
        for now in from + 1..=300 {
            let old = actor.clone();
            tick(&mut actor, &graph, &clips, now)?;
            if now == 216 || now == 300 {
                let hashes = (fingerprint(&actor), skeleton(&rig, &keys, &actor, &old));
                if reached.get(&now) != Some(&hashes) {
                    return Err(format!("the replay from tick {from} diverged by tick {now}"));
                }
                lines.push(format!(
                    "replay from {from} tick {now} state {} skeleton {}",
                    hashes.0, hashes.1
                ));
            }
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
