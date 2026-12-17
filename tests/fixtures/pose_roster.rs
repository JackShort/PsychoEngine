//! Generic, portable crowd attachment test. The host supplies component rows,
//! clip profiles and placement keys. No privileged cast or camera access.
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const BIND: u32 = key("Profile");
const PART: u32 = key("Cast");
const LIMIT: usize = 256;
const STRIDE: usize = 24;

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    let tick = frame().tick;
    let mut ids = [0u32; LIMIT];
    let count = members(BIND, 0, &mut ids);
    if count == 0 || count == LIMIT {
        return 51;
    }
    let mut rows = [[0u32; STRIDE]; LIMIT];
    for (slot, &id) in ids[..count].iter().enumerate() {
        let mut meta = [0u32; 5];
        let mut mesh = [0u32; 8];
        if !get(id, BIND, key("meta"), &mut meta) || !get(id, BIND, key("mesh"), &mut mesh) {
            return 52;
        }
        let [asset, tag, node, joints, detail] = meta;
        let read = |index, stage| joint_read(id, PART, asset, index, mesh, stage).unwrap();
        match token {
            PRE_PHYSICS => {
                if slot == 0 {
                    let v = match joint_read(id, PART, asset, node, mesh, JOINT_SOLVED) {
                        Ok(v) => v,
                        Err(status) => return 60 + status as i32,
                    };
                    if v.tick != tick.saturating_sub(1) || v.observed_tick != tick {
                        return 53;
                    }
                    if tick > 1 && v.after_owner != key("cast-probe") {
                        return 54;
                    }
                }
            }
            ANIMATION => {
                let core = match joint_read(id, PART, asset, node, mesh, JOINT_CORE) {
                    Ok(core) => core,
                    Err(status) => return 60 + status as i32,
                };
                if core.tick != tick || core.after_owner != 0 {
                    return 55;
                }
                let mut translation = core.translation;
                translation[1] += 0.025 + (tick % 11) as f32 * 0.001;
                joint_write(
                    id,
                    PART,
                    asset,
                    node,
                    &JointWrite {
                        version: JOINT_VERSION,
                        stage: AFTER_IK,
                        mesh_id: mesh,
                        translation,
                        weights: [0.5, 0., 0.],
                        ..Default::default()
                    },
                );
            }
            POST_PHYSICS => {
                let end = read(node, JOINT_SOLVED);
                let root = if node == 0 {
                    end
                } else {
                    read(0, JOINT_SOLVED)
                };
                let owner = end.after_owner;
                if end.tick != tick
                    || end.source_tick != tick
                    || owner != key("cast-probe")
                    || end.flags & (BONE_JOINT | JOINT_OVERRIDDEN)
                        != (BONE_JOINT | JOINT_OVERRIDDEN)
                {
                    return 56;
                }
                let mut observed = if node == 0 { 1 } else { 2 };
                let mut hash = 0u32;
                // The opening tick covers every retained node. Subsequent
                // authored detail levels never depend on camera distance.
                let stride = if detail == 2 || tick == 1 {
                    1
                } else if detail == 1 {
                    6
                } else {
                    joints
                };
                let mut index = 1;
                while index < joints {
                    if index != node && (index % stride == 0) {
                        let v = read(index, JOINT_SOLVED);
                        if v.tick != tick || v.node != index {
                            return 57;
                        }
                        for axis in 12..15 {
                            hash = hash.rotate_left(7) ^ v.current[axis].to_bits();
                            hash = hash.wrapping_mul(16777619);
                        }
                        observed += 1;
                    }
                    index += 1;
                }
                let row = &mut rows[slot];
                row[..8].copy_from_slice(&[
                    tag,
                    id,
                    asset,
                    node,
                    tick,
                    end.previous_tick,
                    end.source_tick,
                    owner,
                ]);
                for i in 0..3 {
                    row[8 + i] = root.current[12 + i].to_bits();
                    row[11 + i] = end.current[12 + i].to_bits();
                    row[14 + i] = end.previous[12 + i].to_bits();
                    row[17 + i] = root.previous[12 + i].to_bits();
                }
                row[20..].copy_from_slice(&[end.flags, detail, hash, observed]);
            }
            _ => return 58,
        }
    }
    if token == POST_PHYSICS {
        let packet =
            unsafe { core::slice::from_raw_parts(rows.as_ptr().cast::<u8>(), count * STRIDE * 4) };
        publish_bytes(key("attachments"), packet);
    }
    0
}
