//! Public SDK consumer. Authored layers, both insertion stages and a fixed
//! socket share a single placed rig. No private playback or rendering code.
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const SUBJECT: u32 = key("pilot");
const PART: u32 = key("Visual");
const MODEL: u32 = key("guide");
const CONTROL: u32 = key("Control");

fn diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0f32, |e, (x, y)| e.max((x - y).abs()))
}
#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    let mut words = [0u32; 8];
    let mut nodes = [0u32; 4];
    let mut fault = 0u32;
    if !get(SUBJECT, CONTROL, key("mesh"), &mut words)
        || !get(SUBJECT, CONTROL, key("nodes"), &mut nodes)
        || !get(SUBJECT, CONTROL, key("fault"), &mut fault)
    {
        return 30;
    }
    let [hip, arm, wrist, socket] = nodes;
    let read = |node, stage| joint_read(SUBJECT, PART, MODEL, node, words, stage).unwrap();
    let write = |node, row| joint_write(SUBJECT, PART, MODEL, node, &row);
    let tick = frame().tick;
    let live = !(70..=95).contains(&tick);
    let offset = 0.04 + (tick % 61) as f32 * 0.002;
    let pelvis = read(hip, JOINT_BASE);
    let mut before = JointWrite {
        version: JOINT_VERSION,
        stage: BEFORE_IK,
        mesh_id: words,
        translation: pelvis.translation,
        rotation: [0., 0.28, 0., 0.96],
        scale: [1.1, 1., 0.97],
        weights: [0.5, 0.45, 0.4],
    };
    before.translation[0] += offset;
    before.translation[1] += 0.12;
    let after = JointWrite {
        version: JOINT_VERSION,
        stage: AFTER_IK,
        mesh_id: words,
        rotation: [0.6, 0., 0., 0.8],
        weights: [0., 1., 0.],
        ..Default::default()
    };
    if token == key("details") {
        if fault == 10 && tick == 3 {
            write(wrist, after)
        }
        let solved = read(hip, JOINT_SOLVED);
        let grip = read(socket, JOINT_SOLVED);
        result(key("source"), &solved.source_tick);
        result(key("tick"), &solved.observed_tick);
        result(key("owner"), &solved.before_owner);
        result(key("base"), &pelvis.translation);
        result(key("applied"), &solved.translation);
        result(key("grip"), &grip.current);
        return 0;
    }
    if token == ANIMATION {
        if !live {
            return 0;
        }
        if tick == 1 {
            let mut wrong = words;
            wrong[0] ^= 1;
            if joint_read(SUBJECT, PART, MODEL, hip, wrong, JOINT_SOLVED).err() != Some(BONE_STALE)
            {
                return 42;
            }
        }
        write(hip, before);
        let entry = read(hip, JOINT_SOLVED);
        if entry.before_owner != 0 || entry.current != read(hip, JOINT_CORE).current {
            return 31;
        }
        if tick == 3 {
            match fault {
                1 => write(hip, before),
                2 => {
                    before.weights[0] = 1.2;
                    write(hip, before)
                }
                3 => {
                    before.mesh_id[4] ^= 1;
                    write(wrist, before)
                }
                4 => write(socket, after),
                5 => write(999_999, after),
                6 => {
                    before.scale[1] = 0.;
                    write(wrist, before)
                }
                7 => {
                    before.rotation = [0.; 4];
                    write(wrist, before)
                }
                8 => {
                    before.version = 2;
                    write(wrist, before)
                }
                9 => {
                    before.stage = 88;
                    write(wrist, before)
                }
                11 => joint_write(
                    key("nested"),
                    key("Visual.parts.0.parts.0"),
                    MODEL,
                    wrist,
                    &after,
                ),
                12 => return 32,
                14 => {
                    for _ in 0..8 {
                        write(wrist, after)
                    }
                }
                15 => {
                    let _ = read(hip, 91);
                }
                16 => {
                    before.translation[0] = f32::NAN;
                    write(wrist, before)
                }
                _ => {}
            }
        }
        write(wrist, after);
        return 0;
    }
    if token != POST_PHYSICS {
        return 33;
    }
    if tick == 3 && fault == 13 {
        write(wrist, after)
    }
    let mut rows = [JointRead::default(); 12];
    for (i, &node) in nodes.iter().enumerate() {
        for (j, &stage) in [JOINT_BASE, JOINT_CORE, JOINT_SOLVED].iter().enumerate() {
            let r = read(node, stage);
            if r.tick != tick
                || r.observed_tick != tick
                || r.source_tick != tick
                || r.node != node
                || r.stage != stage
                || r.version != 1
                || r.mesh_id != words
                || r.previous_tick + 1 != tick
                || r.flags & BONE_VISIBLE == 0
            {
                return 34;
            }
            if stage != JOINT_SOLVED || !live {
                if r.before_owner | r.after_owner | (r.flags & JOINT_OVERRIDDEN) != 0 {
                    return 35;
                }
            }
            rows[i * 3 + j] = r;
        }
    }
    let solved = rows[2];
    let end = rows[8];
    let grip = rows[11];
    if rows[3].node != arm || diff(&rows[3].rotation, &rows[4].rotation) < 0.001 {
        return 36;
    }
    if grip.flags & (JOINT_FIXED | BONE_SOCKET) != (JOINT_FIXED | BONE_SOCKET) {
        return 37;
    }
    if live {
        if solved.before_owner != key("control")
            || end.after_owner != key("control")
            || solved.flags & JOINT_OVERRIDDEN == 0
            || end.flags & JOINT_OVERRIDDEN == 0
        {
            return 38;
        }
        if (solved.translation[0] - pelvis.translation[0] - 0.5 * offset).abs() > 1.0e-5
            || (solved.translation[1] - pelvis.translation[1] - 0.06).abs() > 1.0e-5
            || (solved.scale[0] - (pelvis.scale[0] * 0.6 + 0.44)).abs() > 1.0e-5
        {
            return 39;
        }
        if diff(&end.rotation, &after.rotation) > 1.0e-5
            || diff(&grip.current, &rows[10].current) < 0.01
        {
            return 40;
        }
    } else if nodes
        .iter()
        .enumerate()
        .any(|(i, _)| rows[3 * i + 1].current != rows[3 * i + 2].current)
    {
        return 41;
    }
    let data = unsafe {
        core::slice::from_raw_parts(rows.as_ptr().cast::<u8>(), core::mem::size_of_val(&rows))
    };
    publish_bytes(key("stages"), data);
    0
}
