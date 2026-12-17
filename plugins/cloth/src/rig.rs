// Skeletal pose contract. Every pin explicitly identifies a bound visual,
// asset and rig node. An entity pose is never substituted for a joint.
use crate::{math::*, psy, records::Anchors};
pub fn sample(a: &Anchors, k: usize, body: u32, space: u32) -> Result<psy::BonePose, i32> {
    if !(2..=3).contains(&space) || a.assets[k] == 0 || a.parts[k] == 0 {
        return Err(46);
    }
    let mut hash = [0; 8];
    hash.copy_from_slice(&a.mesh_words[8 * k..8 * k + 8]);
    let pose = psy::bone(body, a.parts[k], a.assets[k], a.nodes[k], hash)
        .map_err(|code| 70 + code as i32)?;
    let want = if space == 2 {
        psy::BONE_SOCKET
    } else {
        psy::BONE_JOINT
    };
    if pose.flags & want == 0 {
        return Err(78);
    }
    Ok(pose)
}
fn axes(m: &[f32; 16]) -> [V; 3] {
    [
        V(m[0], m[1], m[2]),
        V(m[4], m[5], m[6]),
        V(m[8], m[9], m[10]),
    ]
}
pub fn point(m: &[f32; 16], point: V) -> V {
    let [x, y, z] = axes(m);
    x * point.0 + y * point.1 + z * point.2 + V(m[12], m[13], m[14])
}
pub fn normal(m: &[f32; 16], n: V) -> V {
    // Cofactors transform the orientation through non-uniform model scale.
    let [x, y, z] = axes(m);
    let sign = 1f32.copysign(x.dot(y.cross(z)));
    (y.cross(z) * n.0 + z.cross(x) * n.1 + x.cross(y) * n.2) * sign
}

// A compact recording of the actual joint inputs to each committed solve.
// ABI 1. Eight routing words, mesh identity, tick flags and two matrices.
#[repr(C)]
#[derive(Copy, Clone, Default)]
struct Sample {
    routing: [u32; 4], // owner, attachment, target entity, space
    address: [u32; 4], // version, part, asset, node
    pose: psy::BonePose,
}
const _: () = assert!(core::mem::size_of::<Sample>() == 208);
static mut RECORDS: [Sample; 64] = [unsafe { core::mem::zeroed() }; 64];
static mut COUNT: usize = 0;

pub fn record(
    owner: u32,
    anchor: &Anchors,
    index: usize,
    body: u32,
    space: u32,
    pose: psy::BonePose,
) {
    // Each hook begins in a new store. At most 4 sheets × 16 mounts.
    unsafe {
        RECORDS[COUNT] = Sample {
            routing: [owner, anchor.ids[index], body, space],
            address: [1, anchor.parts[index], anchor.assets[index], pose.node],
            pose,
        };
        COUNT += 1;
    }
}

pub fn publish() {
    unsafe {
        let records = &*(&raw const RECORDS);
        // repr(C), all scalar words, compile-time zero padding check above.
        let bytes = core::slice::from_raw_parts(records.as_ptr().cast::<u8>(), COUNT * 208);
        psy::publish_bytes(crate::key("poses"), bytes);
    }
}
