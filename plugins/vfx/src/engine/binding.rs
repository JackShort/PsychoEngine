//! Resolve a skinned point against the same world matrices as the renderer.
//! Node keys and inverse binds come from the immutable cooked mesh tables.
use super::*;

pub const UNAVAILABLE: u32 = 8;
pub const POSE_MISMATCH: u32 = 9;
pub const INVALID_BINDING: u32 = 10;

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Skin {
    pub nodes: [u32; 4],
    pub weights: Vec4,
    /// Four column-major inverse bind transforms. A zero weight ignores the
    /// corresponding node and transform entirely.
    pub inverse_bind: [[f32; 16]; 4],
}

impl Skin {
    pub fn attached(&self) -> bool {
        self.weights.iter().any(|&v| v != 0.)
    }
    pub fn valid(&self) -> bool {
        if !finite(self.weights) || (self.weights.iter().sum::<f32>() - 1.).abs() > 0.0001 {
            return false;
        }
        for (i, &weight) in self.weights.iter().enumerate() {
            if weight == 0. {
                continue;
            }
            let m = self.inverse_bind[i];
            if !(0.0..=1.0).contains(&weight)
                || !finite(m)
                || m[3].abs() > 1e-5
                || m[7].abs() > 1e-5
                || m[11].abs() > 1e-5
                || (m[15] - 1.).abs() > 1e-5
            {
                return false;
            }
        }
        true
    }
}
fn matrix(m: [f32; 16]) -> Anchor {
    Anchor {
        position: [m[12], m[13], m[14]],
        axes: [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]],
    }
}

/// Return the sampled world basis and the fixed tick of that sample.
/// A live binding must resolve all active influences at the same tick.
pub fn sample(
    env: &mut impl Environment,
    owner: u32,
    socket: &Socket,
    skin: &Skin,
) -> Result<(Anchor, Option<u32>), u32> {
    if owner == 0 {
        return Ok((Anchor::WORLD, None));
    }
    if !skin.attached() {
        let a = env.anchor(owner, socket)?;
        return Ok((a, env.pose_tick()));
    }
    if !skin.valid() || socket.part == 0 {
        return Err(INVALID_BINDING);
    }
    let mut result = Anchor::default();
    let mut tick = None;
    let mut first = true;
    for j in 0..4 {
        let weight = skin.weights[j];
        if weight == 0. {
            continue;
        }
        let bone = env.anchor(
            owner,
            &Socket {
                node: skin.nodes[j],
                ..*socket
            },
        )?;
        let stamp = env.pose_tick();
        if !first && tick != stamp {
            return Err(POSE_MISMATCH);
        }
        first = false;
        tick = stamp;
        let bind = matrix(skin.inverse_bind[j]);
        let offset = bone.point(bind.position);
        result.position = add(result.position, scale(offset, weight));
        for axis in 0..3 {
            result.axes[axis] = add(
                result.axes[axis],
                scale(bone.vector(bind.axes[axis]), weight),
            );
        }
    }
    if !finite(result.position) || !result.axes.iter().all(|x| finite(*x)) {
        return Err(INVALID_BINDING);
    }
    Ok((result, tick))
}

impl State {
    pub fn skin(
        &mut self,
        handle: u32,
        owner: u32,
        socket: Socket,
        skin: Skin,
        position: Vec3,
    ) -> Reply {
        if !skin.valid() || socket.part == 0 {
            return reply(handle, REJECTED);
        }
        let result = self.socket(handle, owner, socket, position);
        if result.status == ACCEPTED {
            self.instances[index(handle)].skin = skin
        }
        result
    }
}
