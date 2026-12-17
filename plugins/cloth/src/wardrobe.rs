// Compact root snapshots for cosmetic clothing. Deformation and camera
// decisions stay on the GPU. No GPU state is available to gameplay.
use crate::{indexed::Tracked, key, math::*, psy};
const BATCH: u32 = key("Wardrobe");
const COUNT: usize = 200;
const CAPACITY: usize = 240;
const GARMENT: u32 = key("Garment");
const GROUP: u32 = key("GarmentSet");
const GROUPS: usize = 16;
pub type History = [Tracked; CAPACITY];
type Item = [[f32; 4]; 9];
static mut DATA: [Item; CAPACITY] = [[[0.; 4]; 9]; CAPACITY];

pub fn update(history: &mut History, tick: u32) -> Result<(), i32> {
    let mut ids = [0u32; 2];
    let n = psy::members(BATCH, 0, &mut ids);
    let out = unsafe { &mut *(&raw mut DATA) };
    let mut wearers = [0u32; CAPACITY + 1];
    let total = psy::members(GARMENT, 0, &mut wearers);
    if total > CAPACITY {
        return Err(65);
    }
    let mut owners = [0u32; GROUPS + 1];
    let count = psy::members(GROUP, 0, &mut owners);
    if count > GROUPS {
        return Err(69);
    }
    if n == 0 {
        if count > 0 {
            return mixed(history, tick, out, &wearers[..total], &owners[..count]);
        }
        individual(history, tick, &wearers[..total], out, None)?;
        return finish(history, out, total);
    }
    if n > 1 || total > 0 || count > 0 {
        return Err(61);
    }
    let owner = ids[0];
    macro_rules! input {
        ($field:literal,$zero:expr) => {{
            let mut x = $zero;
            psy::get(owner, BATCH, key($field), &mut x);
            x
        }};
    }
    let count = input!("count", 0u32) as usize;
    macro_rules! prefix {
        ($field:literal,$kind:ident,$empty:expr) => {{
            let mut dst = $empty;
            if !psy::get_range(owner, BATCH, key($field), psy::$kind, 0, &mut dst[..count]) {
                return Err(66);
            }
            dst
        }};
    }
    let actors = prefix!("actors", RANGE_ENTITY, [0u32; COUNT]);
    let offset = prefix!("offset", RANGE_VEC3, [[0f32; 3]; COUNT]);
    let shape = prefix!("dimensions", RANGE_VEC4, [[0f32; 4]; COUNT]);
    let tint = prefix!("tint", RANGE_VEC3, [[0f32; 3]; COUNT]);
    let trim = prefix!("trim", RANGE_VEC3, [[0f32; 3]; COUNT]);
    let motifs = prefix!("motif", RANGE_U32, [0u32; COUNT]);
    let damage = prefix!("damage", RANGE_U32, [0u32; COUNT]);
    let wind = input!("wind", [0f32; 3]);
    let near = input!("near", 0f32);
    let far = input!("far", 0f32);
    if far <= near {
        return Err(62);
    }
    let mut last = 0;
    let mut pose = psy::Pose::default();
    for i in 0..count {
        let id = actors[i];
        let [width, height, drop, hem] = shape[i];
        if id == 0
            || width <= 0.
            || height <= 0.
            || hem <= 0.
            || width.max(height).max(hem) > 10.
            || drop.abs() > 10.
            || motifs[i] > 3
            || damage[i] > 127
        {
            return Err(63);
        }
        if id != last {
            pose = psy::pose(id).ok_or(64)?;
            last = id;
        }
        let root = pivot(V::from(pose.translation), V::from(offset[i]), pose.rotation);
        emit(
            history,
            out,
            tick,
            i,
            id,
            root,
            pose.rotation,
            [width, height, drop, hem],
            tint[i],
            trim[i],
            wind,
            near,
            far,
            motifs[i],
            damage[i],
        );
    }
    finish(history, out, count)
}

fn finish(history: &mut History, out: &[Item; CAPACITY], count: usize) -> Result<(), i32> {
    // A temporarily removed item must never inherit an old interpolation
    // interval when it later comes back to the same slot.
    let tail = &mut history[count..];
    // Tracked is repr(C) word data (u32, positional f32 and a quaternion).
    // Zeroes are its default value and the slice owns exactly tail.len() records.
    unsafe {
        core::ptr::write_bytes(tail.as_mut_ptr(), 0, tail.len());
    }
    psy::publish(key("garments"), &out[..count]);
    Ok(())
}

#[inline(always)]
fn emit(
    history: &mut History,
    out: &mut [Item; CAPACITY],
    tick: u32,
    i: usize,
    id: u32,
    root: V,
    rotation: Quat,
    size: [f32; 4],
    tint: [f32; 3],
    trim: [f32; 3],
    wind: [f32; 3],
    near: f32,
    far: f32,
    motif: u32,
    damage: u32,
) {
    let [width, height, drop, hem] = size;
    let current = Tracked {
        id,
        center: root,
        rotation,
    };
    let continuous = history[i].id == id && (root - history[i].center).sq() < 9.;
    let previous = if continuous { history[i] } else { current };
    history[i] = current;
    out[i] = [
        root.packed(tick as f32),
        current.rotation,
        // Two exact halves avoid NaN payload and subnormal conversion in WGSL.
        previous.center.packed((id & 0xffff) as f32),
        previous.rotation,
        V::from(tint).packed(width),
        V::from(trim).packed(height),
        V::from(wind).packed(drop),
        [near, far, motif as f32, damage as f32],
        [
            hem,
            ((id ^ (i as u32).wrapping_mul(53)) % 128) as f32 * 0.049087385,
            (id >> 16) as f32,
            u8::from(continuous) as f32,
        ],
    ];
}

// Both representations share the same solved pivot and heading arithmetic.
#[inline(always)]
fn pivot(body: V, offset: V, [x, y, z, w]: Quat) -> V {
    body + offset.rotate_parts(V(x, y, z), w)
}

#[inline(always)]
fn rotation([x, y, z, w]: Quat, [a, b, c, d]: Quat) -> Quat {
    [
        w * a + x * d + y * c - z * b,
        w * b + y * d + z * a - x * c,
        w * c + z * d + x * b - y * a,
        w * d - x * a - y * b - z * c,
    ]
}

#[inline(always)]
fn anchor(
    tick: u32,
    id: u32,
    part: u32,
    asset: u32,
    node: u32,
    hash: [u32; 8],
) -> Result<Option<V>, i32> {
    let bone = psy::bone(id, part, asset, node, hash).map_err(|code| 70 + code as i32)?;
    if bone.tick != tick {
        return Err(79);
    }
    Ok((bone.flags & psy::BONE_VISIBLE != 0)
        .then(|| V(bone.current[12], bone.current[13], bone.current[14])))
}

// Read a set's immutable recipe once per hook. Host fields remain authoritative
// after edits and reloads. Nothing is cached across simulation revisions.
struct Fit {
    joint: [u32; 3],
    mesh: [u32; 8],
    near: f32,
    far: f32,
    size: [f32; 4],
    offset: V,
    local: Quat,
    trim: [f32; 3],
    wind: [f32; 3],
}

#[inline(always)]
fn field<T: psy::Words>(owner: u32, component: u32, key: u32, mut value: T) -> Result<T, i32> {
    if !psy::get(owner, component, key, &mut value) {
        return Err(66);
    }
    Ok(value)
}
impl Fit {
    #[inline(always)]
    fn read(owner: u32, component: u32) -> Result<Self, i32> {
        let joint = field(owner, component, key("joint"), [0u32; 3])?;
        let [near, far] = field(owner, component, key("distance"), [0f32; 2])?;
        let size = field(owner, component, key("dimensions"), [0f32; 4])?;
        if size[0] <= 0. || size[1] <= 0. || size[3] <= 0. {
            return Err(63);
        }
        if near <= 0. || far <= near {
            return Err(62);
        }
        let mesh = if joint == [0; 3] {
            [0; 8]
        } else {
            let hash = field(owner, component, key("mesh"), [0u32; 8])?;
            if joint[0] == 0 || joint[1] == 0 || hash == [0; 8] {
                return Err(46);
            }
            hash
        };
        Ok(Self {
            joint,
            mesh,
            near,
            far,
            size,
            offset: V::from(field(owner, component, key("offset"), [0f32; 3])?),
            local: field(owner, component, key("orientation"), [0f32; 4])?,
            trim: field(owner, component, key("trim"), [0f32; 3])?,
            wind: field(owner, component, key("wind"), [0f32; 3])?,
        })
    }

    #[inline(always)]
    fn place(
        &self,
        history: &mut History,
        tick: u32,
        out: &mut [Item; CAPACITY],
        slot: usize,
        id: u32,
        tint: [f32; 3],
        motif: u32,
        damage: u32,
    ) -> Result<(), i32> {
        let pose = psy::pose(id).ok_or(64)?;
        let [part, asset, node] = self.joint;
        let body = if asset != 0 {
            let Some(body) = anchor(tick, id, part, asset, node, self.mesh)? else {
                history[slot] = Tracked::default();
                out[slot] = [[0.; 4]; 9];
                return Ok(());
            };
            body
        } else {
            V::from(pose.translation)
        };
        let origin = pivot(body, self.offset, pose.rotation);
        let rotation = rotation(pose.rotation, self.local);
        emit(
            history, out, tick, slot, id, origin, rotation, self.size, tint, self.trim, self.wind,
            self.near, self.far, motif, damage,
        );
        Ok(())
    }
}

// Author independent garments directly on fixed-controller subjects or
// scene roots. A solved joint supplies the anchor, and the owner's heading
// isolates the drape from rapid twists around the bone's longitudinal axis.
fn individual(
    history: &mut History,
    tick: u32,
    ids: &[u32],
    out: &mut [Item; CAPACITY],
    mut mixed: Option<&mut Membership>,
) -> Result<(), i32> {
    let mut slot = 0;
    for &id in ids {
        if let Some(roster) = mixed.as_deref_mut() {
            while slot < CAPACITY && roster.assigned[slot] {
                slot += 1;
            }
            roster.enter(id, slot)?;
        }
        let i = slot;
        slot += 1;
        macro_rules! get {
            ($field:literal,$zero:expr) => {{
                let mut data = $zero;
                if !psy::get(id, GARMENT, key($field), &mut data) {
                    return Err(66);
                }
                data
            }};
        }
        let pose = psy::pose(id).ok_or(64)?;
        let [part, asset, node] = get!("joint", [0u32; 3]);
        let [near, far] = get!("distance", [0f32; 2]);
        let [width, height, drop, hem] = get!("dimensions", [0f32; 4]);
        if width <= 0. || height <= 0. || hem <= 0. {
            return Err(63);
        }
        if near <= 0. || far <= near {
            return Err(62);
        }
        let body = if asset != 0 || part != 0 || node != 0 {
            let hash = get!("mesh", [0u32; 8]);
            if asset == 0 || part == 0 || hash == [0; 8] {
                return Err(46);
            }
            let Some(body) = anchor(tick, id, part, asset, node, hash)? else {
                history[i] = Tracked::default();
                out[i] = [[0.; 4]; 9];
                continue;
            };
            body
        } else {
            V::from(pose.translation)
        };
        let root = pivot(body, V::from(get!("offset", [0f32; 3])), pose.rotation);
        let rotation = rotation(pose.rotation, get!("orientation", [0f32; 4]));
        emit(
            history,
            out,
            tick,
            i,
            id,
            root,
            rotation,
            [width, height, drop, hem],
            get!("tint", [0f32; 3]),
            get!("trim", [0f32; 3]),
            get!("wind", [0f32; 3]),
            near,
            far,
            get!("motif", 0u32),
            get!("damage", 0u32),
        );
    }
    Ok(())
}

// Keep the common path linear while checking duplicate subjects across all
// groups and independent records. The half-full bound guarantees an empty cell.
struct Membership {
    seen: [u32; 512],
    assigned: [bool; CAPACITY],
}
impl Membership {
    #[inline(always)]
    fn enter(&mut self, id: u32, slot: usize) -> Result<(), i32> {
        if slot >= CAPACITY || self.assigned[slot] || id == 0 {
            return Err(67);
        }
        let mut index = (id.wrapping_mul(0x9e37_79b9) >> 23) as usize;
        loop {
            if self.seen[index] == 0 {
                break;
            }
            if self.seen[index] == id {
                return Err(67);
            }
            index = (index + 1) & 511;
        }
        self.seen[index] = id;
        self.assigned[slot] = true;
        Ok(())
    }
}

#[inline(never)]
fn mixed(
    history: &mut History,
    tick: u32,
    out: &mut [Item; CAPACITY],
    individuals: &[u32],
    groups: &[u32],
) -> Result<(), i32> {
    let mut members = Membership {
        seen: [0; 512],
        assigned: [false; CAPACITY],
    };
    let mut total = individuals.len();
    macro_rules! members_prefix {
        ($owner:expr,$count:expr,$field:literal,$kind:ident,$empty:expr) => {{
            let mut dst = $empty;
            if !psy::get_range(
                $owner,
                GROUP,
                key($field),
                psy::$kind,
                0,
                &mut dst[..$count],
            ) {
                return Err(66);
            }
            dst
        }};
    }
    let mut counts = [0usize; GROUPS];
    for (index, &id) in groups.iter().enumerate() {
        let n = field(id, GROUP, key("count"), 0u32)? as usize;
        total += n;
        if n == 0 || total > CAPACITY {
            return Err(65);
        }
        counts[index] = n;
    }
    for (index, &owner) in groups.iter().enumerate() {
        let fit = Fit::read(owner, GROUP)?;
        let actors = members_prefix!(
            owner,
            counts[index],
            "actors",
            RANGE_ENTITY,
            [0u32; CAPACITY]
        );
        let slots = members_prefix!(owner, counts[index], "slots", RANGE_U32, [0u32; CAPACITY]);
        let dyes = members_prefix!(
            owner,
            counts[index],
            "tint",
            RANGE_VEC3,
            [[0f32; 3]; CAPACITY]
        );
        let motifs = members_prefix!(owner, counts[index], "motif", RANGE_U32, [0u32; CAPACITY]);
        let damage = members_prefix!(owner, counts[index], "damage", RANGE_U32, [0u32; CAPACITY]);
        for k in 0..counts[index] {
            let id = actors[k];
            let slot = slots[k] as usize;
            if slot >= total {
                return Err(68);
            }
            members.enter(id, slot)?;
            if motifs[k] > 3
                || damage[k] > 127
                || !(0.0..=4.).contains(&dyes[k][0])
                || !(0.0..=4.).contains(&dyes[k][1])
                || !(0.0..=4.).contains(&dyes[k][2])
            {
                return Err(63);
            }
            fit.place(history, tick, out, slot, id, dyes[k], motifs[k], damage[k])?;
        }
    }
    // The author assigns grouped slots from the sorted union. Independent
    // members arrive in the engine's stable entity order and take the gaps.
    individual(history, tick, individuals, out, Some(&mut members))?;
    finish(history, out, total)
}
