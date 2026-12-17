//! Read committed public bone matrices with a cooked-mesh identity guard.
//! A placed character reads JOINT_BASE on itself to avoid contact feedback.
use crate::{geometry::*, *};
const INPUT: u32 = key("PoseInput");
const ATTACH: u32 = key("Attachments");
const POSTURE: u32 = key("Posture");
type Matrix = [f32; 16];
fn point(m: &Matrix) -> V3 {
    [m[12], m[13], m[14]]
}
pub(crate) fn quat(m: &Matrix) -> V4 {
    let axis = |j| normalized([m[j], m[j + 1], m[j + 2]], [0.; 3]);
    let x = axis(0);
    let y = axis(4);
    let z = axis(8);
    let trace = x[0] + y[1] + z[2];
    let v = if trace > 0. {
        [y[2] - z[1], z[0] - x[2], x[1] - y[0], 1. + trace]
    } else if x[0] > y[1] && x[0] > z[2] {
        [
            1. + x[0] - y[1] - z[2],
            x[1] + y[0],
            z[0] + x[2],
            y[2] - z[1],
        ]
    } else if y[1] > z[2] {
        [
            x[1] + y[0],
            1. + y[1] - x[0] - z[2],
            y[2] + z[1],
            z[0] - x[2],
        ]
    } else {
        [
            z[0] + x[2],
            y[2] + z[1],
            1. + z[2] - x[0] - y[1],
            x[1] - y[0],
        ]
    };
    normalized(v, IDENTITY)
}
pub fn command(k: u32) -> bool {
    if k != key("sampleBone") {
        return false;
    }
    let answer = psy::bone(
        param("actor"),
        param("part"),
        param("asset"),
        param("node"),
        param("mesh"),
    );
    let code = answer.as_ref().err().copied().unwrap_or(psy::BONE_READY);
    let b = answer.unwrap_or_default();
    output("found", (code == psy::BONE_READY) as u32);
    output("status", code);
    output("tick", b.tick);
    output("previousTick", b.previous_tick);
    output("current", b.current);
    output("previous", b.previous);
    output("flags", b.flags);
    true
}

struct Binding {
    actor: u32,
    part: u32,
    asset: u32,
    mesh: [u32; 8],
    root: psy::Pose,
}
impl Binding {
    fn fetch(id: u32, c: u32) -> Result<Self, u32> {
        let actor = component(id, c, "source");
        if actor == 0 {
            return Err(psy::BONE_MISSING);
        }
        let root = psy::pose(actor).ok_or(psy::BONE_MISSING)?;
        Ok(Self {
            actor,
            part: component(id, c, "part"),
            asset: component(id, c, "asset"),
            mesh: component(id, c, "mesh"),
            root,
        })
    }
    fn node(&self, index: u32) -> Result<psy::BonePose, u32> {
        psy::bone(self.actor, self.part, self.asset, index, self.mesh)
    }
    fn transform(&self, m: &Matrix) -> (V3, V4) {
        (
            local(&self.root, point(m)),
            qmul(qinv(self.root.rotation), quat(m)),
        )
    }
}

fn sample(id: u32) -> Result<(), u32> {
    let binding = Binding::fetch(id, INPUT)?;
    let nodes: [u32; 48] = component(id, INPUT, "nodes");
    let feed = component::<u32>(id, INPUT, "feed") != 0;

    let rig = component::<u32>(id, POSTURE, "rig");
    let count = component::<u32>(rig, key("Rig"), "joints") as usize;
    if count == 0 {
        return Err(9);
    }
    let mut current = [[0.; 4]; 48];
    let mut prior = current;
    let mut rotations = [IDENTITY; 48];
    let mut local = [[0.; 4]; 48];
    let mut basis = rotations;
    let mut tick = 0u32;
    for (j, &index) in nodes[..count].iter().enumerate() {
        let b = psy::joint_read(
            binding.actor,
            binding.part,
            binding.asset,
            index,
            binding.mesh,
            if feed {
                psy::JOINT_BASE
            } else {
                psy::JOINT_SOLVED
            },
        )?;
        tick = b.tick;
        current[j] = row(point(&b.current), b.flags as f32);
        prior[j] = row(point(&b.previous), 0.);
        rotations[j] = quat(&b.current);
        let (p, q) = binding.transform(&b.current);
        local[j] = row(p, 0.);
        basis[j] = q;
    }
    write(id, INPUT, "observed", &tick);
    write(id, INPUT, "previousTick", &tick.saturating_sub(1));
    write(id, INPUT, "current", &current);
    write(id, INPUT, "prior", &prior);
    write(id, INPUT, "rotations", &rotations);
    if feed {
        write(id, POSTURE, "manualBase", &1u32);
        write(id, POSTURE, "base", &local);
        write(id, POSTURE, "basis", &basis);
    }
    Ok(())
}
fn attach(id: u32) -> Result<(), u32> {
    let src = Binding::fetch(id, ATTACH)?;
    let nodes: [u32; 12] = component(id, ATTACH, "nodes");
    let mask = component::<u32>(id, ATTACH, "mask");
    let role = component::<u32>(id, ATTACH, "role") != 0;
    let mut offsets = [[0.; 4]; 12];
    let mut rotations = [IDENTITY; 12];
    let mut tick = 0u32;
    for (j, index) in nodes.into_iter().enumerate() {
        if mask & (1 << j) == 0 {
            continue;
        }
        let pose = src.node(index)?;
        let (offset, orientation) = src.transform(&pose.current);
        offsets[j] = row(offset, 1.);
        rotations[j] = orientation;
        tick = pose.tick;
    }
    if role {
        if mask != 1 {
            return Err(10);
        }
        write(id, key("Role"), "socket", &xyz(offsets[0]));
        write(id, key("Role"), "socketOrientation", &rotations[0]);
    } else {
        write(id, POSTURE, "socket", &offsets);
        write(id, POSTURE, "socketRotation", &rotations);
    }
    write(id, ATTACH, "observed", &tick);
    Ok(())
}
pub fn update() -> i32 {
    let mut ids = [0; ACTORS + 1];
    for c in [INPUT, ATTACH] {
        let n = psy::members(c, 0, &mut ids);
        if n > ACTORS {
            return 26;
        }
        for &id in &ids[..n] {
            let code = if c == INPUT { sample(id) } else { attach(id) }
                .err()
                .unwrap_or(psy::BONE_READY);
            write(id, c, "status", &code);
            if code != psy::BONE_READY
                && (c == ATTACH || component::<u32>(id, INPUT, "strict") != 0)
            {
                return 40 + code as i32;
            }
        }
    }
    0
}

// Convert a global fitted pose back into authored local transforms. Account
// for the placement, unit conversion and any static intermediate parents by
// transforming deltas from the loaded pose. Reject unsupported affine shear.
fn apply_pose(id: u32, stage: u32) -> Result<(), u32> {
    let b = Binding::fetch(id, INPUT)?;
    if b.actor != id || component::<u32>(id, INPUT, "feed") == 0 {
        return Err(8);
    }
    let nodes: [u32; 48] = component(id, INPUT, "nodes");
    let weights: [f32; 48] = component(id, INPUT, "weights");
    let rig = component::<u32>(id, POSTURE, "rig");
    let count = component::<u32>(rig, key("Rig"), "joints") as usize;
    let base: [V4; 48] = component(id, POSTURE, "base");
    let basis: [V4; 48] = component(id, POSTURE, "basis");
    let mut p: [V4; 48] = component(id, POSTURE, "achieved");
    let mut q: [V4; 48] = component(id, POSTURE, "orientation");
    let driven = physical::project(id, &b.root, count, &mut p, &mut q)?;
    let mut n = 0u32;
    for j in 0..count {
        let gain = weights[j];
        if gain <= 0. {
            continue;
        }
        let pose = psy::joint_read(id, b.part, b.asset, nodes[j], b.mesh, psy::JOINT_BASE)?;
        if pose.flags & psy::JOINT_FIXED != 0 {
            return Err(11);
        }
        let mut unit = 0.;
        for k in 0..3 {
            let start = 4 * k;
            let direction = [
                pose.current[start],
                pose.current[start + 1],
                pose.current[start + 2],
            ];
            let size = length(direction) / (pose.scale[k] * b.root.scale[k]);
            if !(0.00001..=100000.).contains(&size) || k > 0 && (size - unit).abs() > size * 0.0005
            {
                return Err(12);
            }
            unit = size;
        }
        let mut local = xyz(p[j]);
        let mut qlocal = q[j];
        let parent = p[j][3] as usize;
        if parent > j {
            return Err(13);
        }
        if parent > 0 {
            let k = parent - 1;
            let undo = qmul(basis[k], qinv(q[k]));
            local = add(xyz(base[k]), rot(undo, sub(local, xyz(p[k]))));
            qlocal = qmul(undo, qlocal);
        }
        let inv = qmul(pose.rotation, qinv(basis[j]));
        let translation = add(
            pose.translation,
            scale(rot(inv, sub(local, xyz(base[j]))), 1. / unit),
        );
        let rotation = normalized(qmul(inv, qlocal), IDENTITY);
        psy::joint_write(
            id,
            b.part,
            b.asset,
            nodes[j],
            &psy::JointWrite {
                version: psy::JOINT_VERSION,
                stage,
                mesh_id: b.mesh,
                translation,
                rotation,
                weights: [gain, gain, 0.],
                ..Default::default()
            },
        );
        n += 1;
    }
    write(id, INPUT, "written", &n);
    write(id, INPUT, "controlled", &driven);
    Ok(())
}

pub fn apply() -> i32 {
    let mut ids = [0; ACTORS + 1];
    let n = psy::members(INPUT, 0, &mut ids);
    if n > ACTORS {
        return 26;
    }
    for &id in &ids[..n] {
        let stage = component(id, INPUT, "stage");
        if stage == 0 {
            continue;
        }
        let status = component::<u32>(id, INPUT, "status");
        if status != psy::BONE_READY {
            return 40 + status as i32;
        }
        if let Err(e) = apply_pose(id, stage) {
            return 40 + e as i32;
        }
    }
    0
}

// Optional per-tick capture of committed controls, including parent motion,
// core planting, look and chain passes. Bake this lane for exact replay.
pub fn capture() -> i32 {
    let mut ids = [0; ACTORS + 1];
    let n = psy::members(INPUT, 0, &mut ids);
    if n > ACTORS {
        return 26;
    }
    for &id in &ids[..n] {
        if component::<u32>(id, INPUT, "capture") == 0 {
            continue;
        }
        let Ok(b) = Binding::fetch(id, INPUT) else {
            return 40 + psy::BONE_MISSING as i32;
        };
        let nodes: [u32; 48] = component(id, INPUT, "nodes");
        let rig = component::<u32>(id, POSTURE, "rig");
        let count = component::<u32>(rig, key("Rig"), "joints") as usize;
        let mut p = [[0.; 4]; 48];
        let mut q = [IDENTITY; 48];
        let mut solved = 0u32;
        for j in 0..count {
            let sample = match b.node(nodes[j]) {
                Ok(v) => v,
                Err(e) => return 40 + e as i32,
            };
            let (v, r) = b.transform(&sample.current);
            p[j] = row(v, sample.flags as f32);
            q[j] = r;
            solved = sample.tick;
        }
        write(id, INPUT, "finalPose", &p);
        write(id, INPUT, "finalOrientation", &q);
        write(id, INPUT, "finalTick", &solved);
    }
    0
}

// Drive target from the staged authored skeleton, before this tick's
// integration. Read base to prevent body reactions feeding themselves.
pub fn driving_pose(id: u32, joint: usize) -> Option<(V3, V4)> {
    let b = Binding::fetch(id, INPUT).ok()?;
    if b.actor != id {
        return None;
    }
    let rig = component::<u32>(id, POSTURE, "rig");
    if joint >= component::<u32>(rig, key("Rig"), "joints") as usize {
        return None;
    }
    let nodes: [u32; 48] = component(id, INPUT, "nodes");
    let sample =
        psy::joint_read(id, b.part, b.asset, nodes[joint], b.mesh, psy::JOINT_BASE).ok()?;
    Some((point(&sample.current), quat(&sample.current)))
}
