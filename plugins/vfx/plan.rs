//! vfx.plan/2, /3 and /4. Little-endian 32-bit fields, no pointers or padding. Shared
//! by the validating cooker and the fixed-tick simulation. Indices are zero
//! based unless explicitly marked with +1 (zero then means unbound).
use crate::ir::Program;
pub const MAGIC: u32 = 0x32584656;
pub const LIGHT_MAGIC: u32 = 0x33584656;
pub const EVENT_MAGIC: u32 = 0x34584656;
pub const MODULE_EVENT: u32 = 4;
pub const NATIVE_LIGHT: u32 = 1 << 7; // Emitter.flags
pub const NATIVE_DRAW: u32 = 1 << 29; // Particle channel, never the screen-light bit
pub const LAMP_CAPACITY: usize = 16;
// Emitter flags shared by every row of a member.
pub const FIXED_SEED: u32 = 1 << 3;
pub const FIXED_QUALITY: u32 = 1 << 4;
// Collision qualifiers. Upper 16 bits encode an optional lifetime contact cap.
pub const SCENE: u32 = 1 << 7;
pub const SDF: u32 = 1 << 8;
pub const SENSORS: u32 = 1 << 9;
pub const IGNORE_OWNER: u32 = 1 << 10;
pub const GRID_SHIFT: u32 = 11;
pub const LIMIT_SHIFT: u32 = 16;
pub const PLANE_FALLBACK: u32 = 1 << 6; // collision mode
pub const EMITTERS: usize = 16;
pub const SLOTS: usize = 2048;
pub type Vec3 = [f32; 3];
pub type Vec4 = [f32; 4];

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Plan {
    pub magic: u32,
    pub seed: u32,
    pub key: u32,
    pub flags: u32,
    pub emitter_count: u32,
    pub param_count: u32,
    pub program_count: u32,
    pub curve_count: u32,
    pub params: [Param; 16],
    pub emitters: [Emitter; EMITTERS],
    pub programs: [Program; 8],
    pub curves: [Curve; 32],
    pub points: [[Vec4; 32]; 16],
    // Stable effect keys in a linked library. Zero selects the single-effect layout.
    pub members: [u32; EMITTERS],
    pub emitter_salts: [u32; EMITTERS],
    pub member_seeds: [u32; EMITTERS],
    pub param_members: [u32; 16],
    // Append only. V3 adds lamps, V4 adds named event subscriptions.
    pub lights: [NativeLight; EMITTERS],
    pub signals: [[Signal; 8]; EMITTERS],
}
impl Plan {
    pub fn has_lights(&self) -> bool {
        self.magic == LIGHT_MAGIC
            || self.magic == EVENT_MAGIC && self.lights.iter().any(|x| x.radius > 0.)
    }
    pub fn version(&self) -> u32 {
        match self.magic {
            MAGIC => 2,
            LIGHT_MAGIC => 3,
            EVENT_MAGIC => 4,
            _ => 0,
        }
    }
    pub fn encoded_len(&self) -> usize {
        match self.magic {
            MAGIC => core::mem::offset_of!(Plan, lights),
            LIGHT_MAGIC => core::mem::offset_of!(Plan, signals),
            _ => core::mem::size_of::<Self>(),
        }
    }
    pub fn encoded(&self) -> &[u8] {
        // The repr(C) plan contains only initialized 4-byte words and their
        // arrays, without implicit padding. Legacy versions omit later suffixes.
        unsafe { core::slice::from_raw_parts((self as *const Self).cast::<u8>(), self.encoded_len()) }
    }
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Signal {
    pub key: u32, // unique within the source emitter
    pub step: u32, // local update step, not the shared program slot
    pub lane: u32,
    pub falling: u32,
    pub threshold: f32,
    pub copy: [u32; 4], // destination lane -> source lane + 1, zero keeps initializer
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct NativeLight {
    pub lumens: f32,
    pub radius: f32,
    pub scattering: f32,
    pub priority: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Param {
    pub key: u32,
    pub default: Vec4,
    pub min: Vec4,
    pub max: Vec4,
    pub smooth: f32,  // seconds
    pub kind: u32,    // 0 number 1 integer 2 boolean 3 enum 4 vector 5 color
    pub binding: u32, // 0 manual, 1 instance age, 2 speed, 3 travelled distance
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Emitter {
    pub key: u32,
    pub first: u32,
    pub capacity: u32,
    pub flags: u32, // bit0 local, 1 replaceOldest, 2 bridge teleport
    pub start: u32,
    pub duration: u32,
    pub period: u32, // ticks, zero duration unlimited
    pub rate: f32,
    pub rate_param: u32, // multiplier param index + 1 (rate=scale when bound)
    pub per_metre: f32,
    pub teleport: f32,
    pub inherit: f32,
    pub burst_count: u32,
    pub bursts: [[u32; 2]; 8], // tick relative to start / count
    pub shape: u32,
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    pub point_count: u32,
    // shape 0 point a, 1 line a..b, 2 box a..b, 3 sphere at a, 4 disc at a, 5 cone a..b, 6 spline, 7 mask, 8 triangles
    pub life: f32,
    pub velocity: Vec3,
    pub spread: Vec3,
    pub tint: Vec4,
    pub width: f32,
    pub stretch: f32,
    pub render: u32, // bits 0..15 primary mask, 16..31 optional fallback mask
    // flags bits 5..6 last fallback tier, 8..15 scale slot, 16..23 rate floor %, 24..31 tail %
    pub width_param: u32,
    pub tint_param: u32, // index + 1
    pub attributes: Vec4,
    pub modules: [Module; 16],
    pub module_count: u32,
    pub events: [Event; 8],
    pub event_count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Module {
    pub op: u32,
    pub a: Vec4,
    pub b: Vec4,
    pub mode: u32,
    pub param: u32, // optional multiplier parameter +1
    pub curve: u32, // curve index +1
}
pub mod op {
    pub const GRAVITY: u32 = 1; // a.xyz acceleration
    pub const COLLIDE: u32 = 2; // a[0] planeY,a[1] radius,a[2] restitution,a[3] friction, mode = 0 expire 1 bounce 2 slide 3 stick | 16 water | 32 terrain
    pub const OPACITY: u32 = 3; // curve.y[][0], size etc same
    pub const SIZE: u32 = 4;
    pub const COLOR: u32 = 5;
    pub const DRAG: u32 = 6;
    pub const LIMIT: u32 = 7;
    pub const ATTRACT: u32 = 8; // a.xyz point, w signed strength
    pub const VORTEX: u32 = 9; // a.xyz point, w strength, b.xyz axis
    pub const NOISE: u32 = 10;
    pub const WIND: u32 = 11;
    pub const STRETCH: u32 = 12;
    pub const CUSTOM: u32 = 13; // mode=program index
    pub const ORBIT: u32 = 14;
    pub const FOLLOW: u32 = 15;
    pub const FIELD: u32 = 16; // mode is 1 + first point, 0 for legacy offset 0
    pub const DRAG_CURVE: u32 = 17;
    pub const ROTATION: u32 = 18;
    pub const TEMPERATURE: u32 = 19;
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Curve {
    pub count: u32,
    pub mode: u32, // 0 linear/clamp; bit0 step, bit1 repeat, bit2 mirror
    pub x: [f32; 16],
    pub y: [Vec4; 16],
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Event {
    pub on: u32,     // 0 first contact, 1 every contact, 2 death, 3 birth, 4 + rule for named
    pub target: u32, // emitter index
    pub count: u32,
    pub inherit: f32, // signed fraction of parent velocity
    pub flags: u32,   // bit0 tint bit1 follow
}
const _: () = assert!(core::mem::size_of::<Plan>() <= 256 * 1024);
