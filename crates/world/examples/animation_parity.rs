//! One character run whose report must be byte-identical on every target.
//! It drives a state machine with both crossfade and velocity-preserving
//! inertialization transitions, a 1D blend, graph events, multi-effector FBIK
//! with pelvis shift/twist and bone limits, all five post-pose rig constraints,
//! corrective and arc-preserving facial expressions, and an active partial-body
//! ragdoll with drive profiles, impact triggers and get-up recovery.
//!
//! Every checkpoint hashes the saved actor state, the evaluated skeleton and
//! morph weights at three points of the frame (between ticks included), and
//! evaluator stats. Saved snapshots at ticks 40, 95, 160 and 200 are then
//! restored and replayed, and must reach identical hashes. The skeleton is
//! evaluated a second time from the same clips in packed form.
//!
//! Native: `cargo run --locked -p world --example animation_parity`
//! WebAssembly: `scripts/animation-parity.sh` builds this file for
//! `wasm32-unknown-unknown`, runs it under Node and compares the reports.
use glam::{Mat4, Quat};
use serde_json::{Value, json};
use world::visual::evaluator::{
    Channel, Clip, CombineOp, Curve, ExpressionInput, ExpressionRule, JointDrive, Key, Keys, Local,
    MorphDrive, MorphGroups, MorphTarget, Node, Path, Playback, Pose, PoseStats, Rig,
};
use world::visual::evaluator::packed::{Draft, Moving};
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
            {"from":"*","to":"jump","when":[{"parameter":"jump"}],"blend":0.15,"mode":"inertialize"},
            {"from":"jump","to":"move","exit":0.8,"blend":0.15,"curve":"linear"},
            {"from":"rise","to":"idle","exit":1,"blend":0.2},
            {"from":"roll","to":"idle","exit":1,"blend":0.2},
            {"from":"idle","to":"move","when":[{"parameter":"speed","op":">","value":0.1}],"blend":0.25,"mode":"inertialize"},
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

    // Corrective & arc-preserving facial expressions throughout the middle of the run.
    if (10..260).contains(&tick) {
        let u = ((tick - 10) % 60) as f64 / 60.;
        let smile = (u * 1.4).min(1.0);
        let blink = ((1.0 - u) * 1.2).min(1.0);
        let jaw = (0.2 + 0.6 * u).min(1.0);
        animation["morphs"] = json!([
            {"node":"head","target":"smileL","weight":smile,"mix":1.0},
            {"node":"head","target":"blinkL","weight":blink,"mix":1.0}
        ]);
        animation["expressions"] = json!({
            "controls":{"jawOpen":jaw},
            "rules":[{
                "name":"runtime_squint_combo",
                "inputs":[{"source":"smileL","from":0.2,"to":1.0},{"source":"jawOpen","from":0.1,"to":0.9}],
                "combine":"min",
                "morphs":[{"node":"head","target":"smileL_blinkL_corrective","weight":0.25,"additive":true}]
            }]
        });
    } else if tick == 260 {
        animation["morphs"] = json!([]);
        animation["expressions"] = json!({"enabled":false});
    }

    // Multi-effector FBIK with pelvis shift/twist and bone limits (ticks 70..120).
    if (70..120).contains(&tick) {
        let phase = (tick - 70) as f64 / 50.;
        animation["fbik"] = json!({
            "root":"hips",
            "iterations":8,
            "damping":0.65,
            "pelvisShift":0.35,
            "pelvisTwist":0.45,
            "effectors":[
                {"node":"hand_l","chainRoot":"hips","target":[-0.35, 1.45 + 0.15 * phase, 0.45],"pole":[-0.4, 1.2, -0.3],"weight":1.0},
                {"node":"hand_r","chainRoot":"hips","target":[0.35, 1.45 + 0.10 * phase, 0.45],"pole":[0.4, 1.2, -0.3],"weight":0.9}
            ],
            "limits":[
                {"node":"spine","swing":0.5,"twistAxis":[0,1,0],"twist":[-0.4,0.4],"stiffness":0.3},
                {"node":"elbow_l","hingeAxis":[0,1,0],"hinge":[-0.05,2.2]},
                {"node":"elbow_r","hingeAxis":[0,1,0],"hinge":[-2.2,0.05]}
            ]
        });
    } else if tick == 120 {
        animation["fbik"] = json!({"enabled":false});
    }

    // Declarative post-pose rig constraints stack (ticks 90..150).
    if (90..150).contains(&tick) {
        let phase = (tick - 90) as f64 / 60.;
        animation["constraints"] = json!([
            {"type":"aim","node":"head","target":[0.4 * phase, 1.9, 2.0],"axis":[0,0,1],"upAxis":[0,1,0],"worldUp":[0,1,0],"limit":1.0,"weight":0.85},
            {"type":"parentSpace","node":"prop","parent":"hand_r","offsetTranslation":[0.05,0.0,0.08],"weight":1.0},
            {"type":"twist","node":"twist_l","source":"hand_l","axis":[1,0,0],"factor":0.5,"additive":true,"weight":1.0},
            {"type":"copyTransform","node":"follower","source":"hand_r","space":"model","translate":false,"rotate":true,"weight":0.5},
            {"type":"clamp","node":"head","maxSwing":0.75,"twistAxis":[0,1,0],"twist":[-0.6,0.6],"weight":1.0}
        ]);
    } else if tick == 150 {
        animation["constraints"] = json!([]);
    }

    // Armed ragdoll with powered drive profile, partial-body weights and impactTrigger (ticks 155..170).
    let drive = json!({
        "frequency":10.0,
        "dampingRatio":0.85,
        "maxAcceleration":80.0,
        "regions":{"upperArm":{"frequency":4.0,"dampingRatio":0.6}}
    });
    let weights = json!({
        "default":0.25,
        "regions":{"spine":1.0,"chest":1.0,"upperArm":0.85},
        "bones":{"head":0.6}
    });
    let impact_trigger = json!({
        "impulse":8.0,
        "regions":["chest","head"],
        "blendIn":0.1,
        "impulseScale":0.5
    });
    if (155..170).contains(&tick) {
        animation["ragdoll"] = json!({
            "drive":drive,
            "weights":weights,
            "impactTrigger":impact_trigger
        });
    }
    if (170..215).contains(&tick) {
        animation["ragdoll"] = json!({
            "active":true,
            "blendIn":0.15,
            "drive":drive,
            "weights":weights,
            "impactTrigger":impact_trigger,
            "bones":[
                {"node":"hips","rotation":[-0.70710677,0,0,0.70710677],
                    "translation":[0.031 * (t - 170.), 0.2 + 0.003 * (t - 170.), 1.5]},
                {"node":"spine","rotation":[-0.6427876,0.1,0,0.7594]},
                {"node":"chest","rotation":[-0.58,0.12,0,0.80572947]},
                {"node":"head","rotation":[-0.45,0.08,0,0.889438]},
                {"node":"shoulder_l","rotation":[-0.35,-0.25,0.1,0.8972179]}
            ]
        });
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

/// Full test rig covering spine, arms, twist/prop/follower bones, jaw arc,
/// facial morphs and rig-baked corrective expressions.
fn rig() -> (Rig, Vec<Key>) {
    let node = |name: &str, parent, translation| Node {
        name: name.into(),
        parent,
        rest: Local {
            translation,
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
            let q = Quat::from_euler(glam::EulerRot::XYZ, angle, 0.5 * angle, -0.3 * angle);
            keys.push(Key { time, value: q.to_array() });
        }
        let hand_first = keys.len() as u32;
        for (time, angle) in [(0., 0.2 * k), (length, -0.35 * k)] {
            let q = Quat::from_rotation_x(angle);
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
                track(8, Path::Rotation, hand_first, 2),
            ],
        });
    }
    let mut morphs = MorphGroups::new();
    morphs.insert(
        3,
        vec![
            MorphTarget { name: "smileL".into(), weight: 0., wrinkle: [0.; 4] },
            MorphTarget { name: "blinkL".into(), weight: 0., wrinkle: [0.; 4] },
            MorphTarget { name: "smileL_blinkL_corrective".into(), weight: 0., wrinkle: [0.; 4] },
            MorphTarget { name: "jawOpen_corrective".into(), weight: 0., wrinkle: [0.; 4] },
        ],
    );
    let expressions = vec![
        ExpressionRule {
            name: "psd_smile_blink".into(),
            inputs: vec![
                ExpressionInput { source: "smileL".into(), ..Default::default() },
                ExpressionInput { source: "blinkL".into(), ..Default::default() },
            ],
            combine: CombineOp::Multiply,
            morphs: vec![MorphDrive {
                node: Some("head".into()),
                target: "smileL_blinkL_corrective".into(),
                weight: 1.,
                additive: true,
            }],
            ..Default::default()
        },
        ExpressionRule {
            name: "jaw_open_combo".into(),
            inputs: vec![ExpressionInput { source: "jawOpen".into(), ..Default::default() }],
            morphs: vec![MorphDrive {
                node: Some("head".into()),
                target: "jawOpen_corrective".into(),
                weight: 0.8,
                additive: true,
            }],
            joints: vec![JointDrive {
                node: "FACIAL_C_Jaw".into(),
                rotation: Quat::from_rotation_x(0.45).to_array(),
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    let rig = Rig {
        nodes: vec![
            node("hips", None, [0., 1.0, 0.]),
            node("spine", Some(0), [0., 0.3, 0.]),
            node("chest", Some(1), [0., 0.3, 0.]),
            node("head", Some(2), [0., 0.25, 0.]),
            node("FACIAL_C_Jaw", Some(3), [0., -0.05, 0.02]),
            node("chin_tip", Some(4), [0., 0., 0.1]),
            node("shoulder_l", Some(2), [-0.2, 0.15, 0.]),
            node("elbow_l", Some(6), [-0.3, 0., 0.]),
            node("hand_l", Some(7), [-0.28, 0., 0.]),
            node("twist_l", Some(7), [-0.14, 0., 0.]),
            node("shoulder_r", Some(2), [0.2, 0.15, 0.]),
            node("elbow_r", Some(10), [0.3, 0., 0.]),
            node("hand_r", Some(11), [0.28, 0., 0.]),
            node("prop", Some(0), [0., 0.2, 0.4]),
            node("follower", Some(2), [0., 0.1, 0.1]),
        ],
        clips,
        morphs,
        expressions,
        ..Default::default()
    };
    (rig, keys)
}

/// The same rig with every clip sampled 30 times a second at 13 bits.
fn packed(keys: &[Key]) -> (Rig, Vec<u32>) {
    let (mut rig, _) = rig();
    let mut words = vec![];
    for clip in &mut rig.clips {
        let steps = (clip.length * 30.).round() as usize;
        let mut draft = Draft { steps, ..Default::default() };
        for c in clip.channels.drain(..) {
            let own = &keys[c.first as usize..][..c.count as usize];
            let samples = (0..=steps).map(|k| {
                let t = k as f32 / steps as f32 * clip.length;
                let i = own.partition_point(|k| k.time <= t).clamp(1, own.len() - 1);
                let (a, b) = (own[i - 1], own[i]);
                let f = ((t - a.time) / (b.time - a.time)).clamp(0., 1.);
                if c.path == Path::Rotation {
                    let [a, b] = [a.value, b.value].map(Quat::from_array);
                    return a.slerp(b, f).normalize().to_array();
                }
                glam::Vec4::from_array(a.value).lerp(glam::Vec4::from_array(b.value), f).to_array()
            });
            draft.moving.push(Moving::new(c.node, c.path, samples.collect()));
        }
        draft.sort();
        let block = draft.write(&vec![13; draft.moving.len() * draft.segments()]);
        rig.packed.push([words.len() as u32, block.len() as u32]);
        words.extend(block);
    }
    (rig, words)
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash = (*hash ^ *b as u64).wrapping_mul(0x100_0000_01b3);
    }
}

/// Hash the skeleton, morph weights and evaluator stats at three points of the
/// frame that ends on this tick.
fn skeleton(rig: &Rig, keys: Keys<'_>, now: &Presentation, old: &Presentation) -> (String, PoseStats) {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut end_stats = PoseStats::default();
    for t in [0.25, 0.5, 1.] {
        let shown = now.sample(old, t);
        let model = Mat4::from_rotation_translation(
            Quat::from_array(shown.rotation),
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
        if t == 1. {
            end_stats = stats;
        }
        for m in &pose.world {
            for v in (model * *m).to_cols_array() {
                fnv(&mut hash, &v.to_bits().to_le_bytes());
            }
        }
        for (&node, weights) in &pose.morphs {
            fnv(&mut hash, &(node as u32).to_le_bytes());
            for w in weights {
                fnv(&mut hash, &w.to_bits().to_le_bytes());
            }
        }
        fnv(
            &mut hash,
            &[
                stats.fades as u8,
                stats.inertialized as u8,
                stats.fbik as u8,
                stats.constraints as u8,
                stats.expressions as u8,
                stats.ragdoll as u8,
                stats.missing_clips as u8,
                stats.unresolved as u8,
            ],
        );
    }
    (format!("{hash:016x}"), end_stats)
}

const STOPS: [u32; 19] = [29, 31, 45, 61, 66, 75, 100, 117, 131, 152, 171, 176, 190, 215, 216, 225, 237, 260, 300];

fn report() -> Result<String> {
    let (graph, clips) = (graph()?, motion()?);
    graph.check(&clips)?;
    let (rig, keys) = rig();
    rig.validate(&keys)?;
    let (small, words) = packed(&keys);
    let words = Keys { exact: &[], packed: &words };
    small.validate(words)?;
    let keys = Keys::from(&keys);
    let mut lines = vec![];
    let mut actor = Presentation::default();
    let mut saved = vec![];
    let mut reached = std::collections::BTreeMap::new();
    let mut heard = 0usize;
    let mut saw_inertialize = false;
    let mut saw_fbik = false;
    let mut saw_constraints = false;
    let mut saw_expressions = false;
    let mut saw_ragdoll = false;
    for now in 1..=300 {
        let old = actor.clone();
        tick(&mut actor, &graph, &clips, now)?;
        let machine = actor.animation.as_ref().and_then(|a| a.graph.as_ref()).ok_or("no graph")?;
        heard += machine.events.len();
        if STOPS.contains(&now) {
            let (skel, stats) = skeleton(&rig, keys, &actor, &old);
            if stats.unresolved > 0 || stats.missing_clips > 0 {
                return Err(format!("tick {now} had unresolved={} missing_clips={}", stats.unresolved, stats.missing_clips));
            }
            if now == 31 || now == 61 {
                let single_clip = now == 61;
                if stats.inertialized == 0
                    || !machine.fades.is_empty()
                    || (single_clip && stats.fades != 0)
                {
                    return Err(format!(
                        "tick {now} expected inertialize without crossfade, got fades={} state_fades={} inertialized={}",
                        stats.fades,
                        machine.fades.len(),
                        stats.inertialized
                    ));
                }
                saw_inertialize = true;
            }
            if stats.fbik > 0 { saw_fbik = true; }
            if stats.constraints > 0 { saw_constraints = true; }
            if stats.expressions > 0 { saw_expressions = true; }
            if stats.ragdoll > 0 { saw_ragdoll = true; }
            let hashes = (fingerprint(&actor), skel);
            lines.push(format!(
                "run tick {now} state {} skeleton {} packed {} in {} heard {heard}",
                hashes.0, hashes.1, skeleton(&small, words, &actor, &old).0, machine.state
            ));
            reached.insert(now, hashes);
        }
        if [40, 95, 160, 200].contains(&now) {
            saved.push((now, serde_json::to_string(&actor).map_err(text)?));
        }
    }
    if !(saw_inertialize && saw_fbik && saw_constraints && saw_expressions && saw_ragdoll) {
        return Err(format!(
            "missing Area 3 coverage: inertialize={saw_inertialize} fbik={saw_fbik} constraints={saw_constraints} expressions={saw_expressions} ragdoll={saw_ragdoll}"
        ));
    }
    // Restore each snapshot from its saved text and replay to the end.
    for (from, snapshot) in saved {
        let mut actor: Presentation = serde_json::from_str(&snapshot).map_err(text)?;
        for now in from + 1..=300 {
            let old = actor.clone();
            tick(&mut actor, &graph, &clips, now)?;
            if now == 216 || now == 300 {
                let (skel, _) = skeleton(&rig, keys, &actor, &old);
                let hashes = (fingerprint(&actor), skel);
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
