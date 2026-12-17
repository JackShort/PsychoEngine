//! Optional wheel construction, surface overrides and secondary controls.
use crate::{
    N, Report, key,
    math::*,
    psy, result,
    signals::{GROUND, ground, has, set},
};
pub struct Ground {
    pub present: bool,
    pub active: u32,
    pub ids: [u32; N],
    pub width: [f32; N],
    pub axes: [V; N],
    pub groups: [u32; N],
    pub inputs: V,
    pub axle: [u32; N],
    pub curve: [Q; N],
    pub drive: [f32; N],
    pub wet: [f32; N],
    pub stamp: [u32; N],
    pub source: [u32; N],
    pub wind: V,
    pub ambient: V,
    pub point: V,
    pub area: V,
    pub air: u32,
}
impl Ground {
    pub fn load(id: u32, tick: u32) -> Self {
        if !has(id, GROUND, key("active")) {
            return Self {
                present: false,
                active: u32::MAX,
                ids: core::array::from_fn(|j| j as u32 + 1),
                width: [0.; N],
                axes: [[0., -1., 0.]; N],
                groups: [0; N],
                inputs: [0.; 3],
                axle: core::array::from_fn(|j| j as u32 / 2 + 1),
                curve: [[0.1, 0.75, 1., 0.1]; N],
                drive: [1.; N],
                wet: [0.; N],
                stamp: [0; N],
                source: [0; N],
                wind: [0.; 3],
                ambient: [0.; 3],
                point: [0.; 3],
                area: [0.; 3],
                air: 0,
            };
        }
        let fresh = tick.saturating_sub(ground::<u32>(id, key("windStamp"))) <= 3;
        Self {
            present: true,
            active: ground(id, key("active")),
            ids: ground(id, key("ids")),
            width: ground(id, key("widths")),
            axes: ground(id, key("axes")),
            groups: ground(id, key("groups")),
            inputs: ground(id, key("groupInputs")),
            axle: ground(id, key("axle")),
            curve: ground(id, key("curve")),
            drive: ground(id, key("driveScale")),
            wet: ground(id, key("surfaceWet")),
            stamp: ground(id, key("wetStamp")),
            source: ground(id, key("wetSource")),
            wind: ground(id, key("wind")),
            ambient: ground(id, key("ambient")),
            point: ground(id, key("aeroPoint")),
            area: ground(id, key("normalArea")),
            air: if fresh {
                ground(id, key("windSource"))
            } else {
                0
            },
        }
    }
    pub fn valid(&self, count: usize) -> bool {
        for i in 0..count {
            if self.ids[i] == 0
                || self.ids[..i].contains(&self.ids[i])
                || norm(self.axes[i]) < 0.01
                || self.axes[i][1] >= -0.1
                || self.curve[i][1] <= self.curve[i][0]
                || self.curve[i][2] > 1.
            {
                return false;
            }
        }
        true
    }
    pub fn store(&self, id: u32, out: &Report) {
        if self.present {
            set(id, GROUND, key("assistance"), &out.aids);
            set(id, GROUND, key("condition"), &out.wet);
            set(id, GROUND, key("contactLimit"), &out.contact_limit);
        }
    }
}
pub fn sample(id: u32) -> i32 {
    use crate::{ack, arg};
    if !has(id, GROUND, key("active")) {
        return ack(1);
    }
    let part = arg::<u32>(key("id"));
    let stamp = arg::<u32>(key("stamp"));
    let provider = arg::<u32>(key("provider"));
    if stamp > psy::frame().tick || provider == 3 || provider == 4 {
        return ack(4);
    }
    let ids = ground::<[u32; N]>(id, key("ids"));
    let mut wet = ground::<[f32; N]>(id, key("surfaceWet"));
    let mut stamps = ground::<[u32; N]>(id, key("wetStamp"));
    let mut source = ground::<[u32; N]>(id, key("wetSource"));
    let mut changed = false;
    for i in 0..crate::read::<u32>(id, key("count")) as usize {
        if part == 0 || part == ids[i] {
            if stamp < stamps[i] && source[i] != 0 {
                return ack(4);
            }
            source[i] = provider;
            stamps[i] = stamp;
            wet[i] = arg(key("wetness"));
            changed = true;
        }
    }
    if !changed && part != 0 {
        return ack(1);
    }
    set(id, GROUND, key("surfaceWet"), &wet);
    set(id, GROUND, key("wetSource"), &source);
    set(id, GROUND, key("wetStamp"), &stamps);
    if part == 0 {
        set(id, GROUND, key("wind"), &arg::<V>(key("velocity")));
        set(id, GROUND, key("windStamp"), &stamp);
        set(id, GROUND, key("windSource"), &provider);
    }
    ack(0)
}
pub fn wheel(id: u32, i: usize) {
    let present = has(id, GROUND, key("active"));
    let name = if present {
        ground::<[u32; N]>(id, key("ids"))[i]
    } else {
        i as u32 + 1
    };
    result(key("id"), name);
    result(key("tick"), crate::read::<u32>(id, key("tick")));
    let active = !present || ground::<u32>(id, key("active")) & (1 << i) != 0;
    result(key("active"), active as u32);
    let contact = crate::read::<[u32; N]>(id, key("support"))[i] != 0;
    result(key("airborne"), (!contact) as u32);
    let wet = if present {
        ground::<[f32; N]>(id, key("condition"))[i]
    } else {
        crate::read::<Q>(id, key("previous"))[3]
    };
    result(key("wetness"), wet);
    let tick = crate::read::<u32>(id, key("tick"));
    let stamp = ground::<[u32; N]>(id, key("wetStamp"))[i];
    let source = ground::<[u32; N]>(id, key("wetSource"))[i];
    let fresh = source != 0 && stamp <= tick && tick.saturating_sub(stamp) <= 3;
    result(key("provider"), if fresh { source } else { 0u32 });
    result(key("stamp"), if fresh { stamp } else { tick });
    let [_, _, load, limit] = crate::read::<[Q; N]>(id, key("forces"))[i];
    result(key("loaded"), (load > 0.) as u32);
    result(key("grip"), if load > 0. { limit / load } else { 0. });
    result(
        key("assist"),
        ground::<[[f32; 2]; N]>(id, key("assistance"))[i],
    );
    result(
        key("contactLimit"),
        ground::<[u32; N]>(id, key("contactLimit"))[i],
    );
}
