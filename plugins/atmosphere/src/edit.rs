//! Atomic validated commands, field descriptors, smooth transitions, and
//! config/entity-component ingestion into the GPU storm packet.

use crate::field::{
    Row, Vec3, add, at, hash, id_at, key, length, row, scale, shortest, smooth, sub, xyz,
};
use crate::schema::{
    AtmosphereConfig, CAP, CLOUD, CloudConfig, CloudVolumeComponent, EVENT, FlowConfig,
    GlobalRegionConfig, LightningAnchorComponent, MAX_GRID_AXIS, MAX_GRID_CELLS, PrecipConfig,
    REGION, RegionConfig, STRIDE, SURFACE, StrikeConfig, SurfaceConfig, SurfaceReceiverComponent,
    U24, WeatherRegionComponent, effect_bits, lane_bits, read_entity_component_raw, region_bits,
};
use crate::sim::AtmosphereState;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Physics, Project, arcade::Presentation};

pub type Ack = Result<(), (u32, u32, u32)>;

pub const ERR_UNINIT: u32 = 1;
pub const BAD: u32 = 2;
pub const MISSING: u32 = 3;
pub const FULL: u32 = 4;
pub const DUP: u32 = 5;
pub const TICK: u32 = 6;
pub const UNSUP: u32 = 7;

pub fn err(code: u32, s: &str, limit: u32) -> Ack {
    Err((code, key(s), limit))
}

pub fn receipt(res: Ack) -> Value {
    let (code, field, limit) = res.err().unwrap_or((0, 0, 0));
    json!({
        "accepted": code == 0,
        "code": code,
        "field": field,
        "limit": limit,
    })
}

pub const FLOAT: u32 = 0;
pub const VEC: u32 = 1;
pub const QUAT: u32 = 2;
pub const UINT: u32 = 3;
pub const INT: u32 = 4;
pub const BOOL: u32 = 5;

#[derive(Clone, Copy)]
pub struct Def {
    pub name: &'static str,
    pub k: u32,
    pub r: usize,
    pub c: usize,
    pub t: u32,
    pub lo: f32,
    pub hi: f32,
    pub default: [f32; 4],
}

const fn spec(
    name: &'static str,
    r: usize,
    c: usize,
    t: u32,
    lo: f32,
    hi: f32,
    default: [f32; 4],
) -> Def {
    Def {
        name,
        k: key(name),
        r,
        c,
        t,
        lo,
        hi,
        default,
    }
}

pub const REGION_FIELDS: &[Def] = &[
    spec("density", 9, 0, FLOAT, 0.0, 4.0, [1.0, 0.0, 0.0, 0.0]),
    spec("extinction", 9, 1, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("wind", 4, 0, VEC, -120.0, 120.0, [0.0; 4]),
    spec("coverage", 8, 3, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("rain", 8, 0, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("snow", 8, 1, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("direct", 9, 2, FLOAT, 0.0, 4.0, [1.0, 0.0, 0.0, 0.0]),
    spec("ambient", 9, 3, FLOAT, 0.0, 4.0, [1.0, 0.0, 0.0, 0.0]),
    spec("hail", 8, 2, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("gust", 5, 0, VEC, -120.0, 120.0, [0.0; 4]),
    spec("turbulence", 5, 3, FLOAT, 0.0, 120.0, [0.0; 4]),
    spec("scale", 6, 0, FLOAT, 0.1, 100_000.0, [50.0, 0.0, 0.0, 0.0]),
    spec("period", 4, 3, FLOAT, 0.05, 3600.0, [6.0, 0.0, 0.0, 0.0]),
    spec("center", 1, 0, VEC, -100_000.0, 100_000.0, [0.0; 4]),
    spec("radii", 2, 0, VEC, 0.001, 100_000.0, [50.0, 50.0, 50.0, 0.0]),
    spec("shape", 0, 1, UINT, 1.0, 3.0, [1.0, 0.0, 0.0, 0.0]),
    spec("rotation", 3, 0, QUAT, -1.0, 1.0, [0.0, 0.0, 0.0, 1.0]),
    spec("priority", 0, 3, INT, -32768.0, 32767.0, [0.0; 4]),
    spec("fade", 1, 3, FLOAT, 0.0, 100_000.0, [0.0; 4]),
];

pub const CLOUD_FIELDS: &[Def] = &[
    spec("center", 1, 0, VEC, -100_000.0, 100_000.0, [0.0; 4]),
    spec("extent", 2, 0, VEC, 0.001, 100_000.0, [100.0, 40.0, 100.0, 0.0]),
    spec("shape", 0, 1, UINT, 1.0, 4.0, [3.0, 0.0, 0.0, 0.0]),
    spec("seed", 5, 1, UINT, 0.0, U24 as f32, [9.0, 0.0, 0.0, 0.0]),
    spec("coverage", 1, 3, FLOAT, 0.0, 1.0, [0.85, 0.0, 0.0, 0.0]),
    spec("density", 2, 3, FLOAT, 0.0, 4.0, [1.0, 0.0, 0.0, 0.0]),
    spec("anvil", 3, 0, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("erosion", 3, 1, FLOAT, 0.0, 1.0, [0.25, 0.0, 0.0, 0.0]),
    spec("softness", 3, 2, FLOAT, 0.0, 1.0, [0.2, 0.0, 0.0, 0.0]),
    spec("deformation", 3, 3, FLOAT, 0.0, 1.0, [0.1, 0.0, 0.0, 0.0]),
    spec("drift", 4, 0, VEC, -120.0, 120.0, [0.0; 4]),
    spec("shadow", 4, 3, FLOAT, 0.0, 1.0, [0.55, 0.0, 0.0, 0.0]),
    spec("procedural", 5, 0, BOOL, 0.0, 1.0, [0.0; 4]),
    spec("layer", 0, 3, UINT, 1.0, 2.0, [1.0, 0.0, 0.0, 0.0]),
];

pub const SURFACE_FIELDS: &[Def] = &[
    spec("center", 0, 0, VEC, -100_000.0, 100_000.0, [0.0; 4]),
    spec("radii", 1, 0, VEC, 0.001, 100_000.0, [50.0, 50.0, 50.0, 0.0]),
    spec("rotation", 2, 0, QUAT, -1.0, 1.0, [0.0, 0.0, 0.0, 1.0]),
    spec("wetness", 3, 0, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("standing", 3, 1, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("snowCover", 3, 2, FLOAT, 0.0, 1.0, [0.0; 4]),
    spec("shelter", 1, 3, BOOL, 0.0, 1.0, [0.0; 4]),
];

pub const FLOW: &[Def] = &[
    spec("axis", 7, 0, VEC, -1.0, 1.0, [0.0, 1.0, 0.0, 0.0]),
    spec("radius", 6, 3, FLOAT, 0.001, 100_000.0, [50.0, 0.0, 0.0, 0.0]),
    spec("radial", 6, 1, FLOAT, -120.0, 120.0, [0.0; 4]),
    spec("swirl", 6, 2, FLOAT, -120.0, 120.0, [0.0; 4]),
    spec("falloff", 7, 3, FLOAT, 0.05, 20.0, [1.0, 0.0, 0.0, 0.0]),
];

pub const PRECIP: &[Def] = &[
    spec("size", 10, 0, VEC, 0.0001, 2.0, [0.025, 0.05, 0.04, 0.0]),
    spec("speed", 11, 0, VEC, 0.01, 200.0, [8.0, 2.0, 12.0, 0.0]),
    spec("response", 12, 0, VEC, 0.0, 4.0, [0.8, 1.0, 0.35, 0.0]),
    spec("impact", 10, 3, FLOAT, 0.0, 1.0, [1.0, 0.0, 0.0, 0.0]),
    spec("splash", 11, 3, FLOAT, 0.0, 1.0, [1.0, 0.0, 0.0, 0.0]),
];

pub const FIELDS: [&[Def]; 3] = [REGION_FIELDS, CLOUD_FIELDS, SURFACE_FIELDS];

// ============================================================================
// JSON Argument Readers
// ============================================================================

pub fn arg_f32(args: &Value, name: &str, default: f32) -> f32 {
    args.get(name)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(default)
}

pub fn arg_u32(args: &Value, name: &str, default: u32) -> u32 {
    match args.get(name) {
        Some(Value::Number(n)) => n
            .as_u64()
            .map(|v| v.min(u32::MAX as u64) as u32)
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u32))
            .unwrap_or(default),
        Some(Value::Bool(b)) => u32::from(*b),
        _ => default,
    }
}

pub fn arg_i32(args: &Value, name: &str, default: i32) -> i32 {
    match args.get(name) {
        Some(Value::Number(n)) => n
            .as_i64()
            .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
            .or_else(|| n.as_f64().map(|f| f as i32))
            .unwrap_or(default),
        _ => default,
    }
}

pub fn arg_bool(args: &Value, name: &str, default: bool) -> bool {
    match args.get(name) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        _ => default,
    }
}

pub fn arg_vec3(args: &Value, name: &str, default: Vec3) -> Vec3 {
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    let mut out = default;
    for i in 0..3 {
        if let Some(v) = arr[i].as_f64() {
            out[i] = v as f32;
        }
    }
    out
}

pub fn arg_quat(args: &Value, name: &str, default: Row) -> Row {
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return default;
    };
    if arr.len() < 4 {
        return default;
    }
    let mut out = default;
    for i in 0..4 {
        if let Some(v) = arr[i].as_f64() {
            out[i] = v as f32;
        }
    }
    out
}

fn read_checked_f32(args: &Value, name: &str, default: f32, lo: f32, hi: f32) -> Result<f32, (u32, u32, u32)> {
    let v = match args.get(name) {
        None | Some(Value::Null) => default,
        Some(val) => val
            .as_f64()
            .map(|x| x as f32)
            .ok_or_else(|| (BAD, key(name), hi.max(0.0) as u32))?,
    };
    if !v.is_finite() || v < lo || v > hi {
        return Err((BAD, key(name), hi.max(0.0) as u32));
    }
    Ok(v)
}

fn read_checked_u32(args: &Value, name: &str, default: u32, lo: u32, hi: u32) -> Result<u32, (u32, u32, u32)> {
    let v = match args.get(name) {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => u32::from(*b),
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                if u > u32::MAX as u64 {
                    return Err((BAD, key(name), hi));
                }
                u as u32
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() || f < 0.0 || f.fract() != 0.0 || f > u32::MAX as f64 {
                    return Err((BAD, key(name), hi));
                }
                f as u32
            } else {
                return Err((BAD, key(name), hi));
            }
        }
        _ => return Err((BAD, key(name), hi)),
    };
    if v < lo || v > hi {
        return Err((BAD, key(name), hi));
    }
    Ok(v)
}

fn read_checked_vec3(args: &Value, name: &str, default: Vec3, lo: f32, hi: f32) -> Result<Vec3, (u32, u32, u32)> {
    let v = match args.get(name) {
        None | Some(Value::Null) => default,
        Some(Value::Array(arr)) if arr.len() == 3 => {
            let mut out = [0.0f32; 3];
            for i in 0..3 {
                out[i] = arr[i]
                    .as_f64()
                    .map(|x| x as f32)
                    .ok_or_else(|| (BAD, key(name), hi.max(0.0) as u32))?;
            }
            out
        }
        _ => return Err((BAD, key(name), hi.max(0.0) as u32)),
    };
    if v.iter().any(|&c| !c.is_finite() || c < lo || c > hi) {
        return Err((BAD, key(name), hi.max(0.0) as u32));
    }
    Ok(v)
}

impl Def {
    pub fn get(&self, r: &[Row]) -> Vec3 {
        if self.t == VEC {
            xyz(r[self.r])
        } else {
            [r[self.r][self.c], 0.0, 0.0]
        }
    }

    pub fn write(&self, r: &mut [Row], v: Vec3) {
        if self.t == VEC {
            r[self.r][..3].copy_from_slice(&v);
        } else {
            r[self.r][self.c] = v[0];
        }
    }

    pub fn patch_from_json(&self, r: &mut [Row], args: &Value) -> Ack {
        let name = self.name;
        match self.t {
            QUAT => {
                let q = match args.get(name) {
                    None | Some(Value::Null) => self.default,
                    Some(Value::Array(arr)) if arr.len() == 4 => {
                        let mut out = [0.0f32; 4];
                        for i in 0..4 {
                            out[i] = arr[i]
                                .as_f64()
                                .map(|x| x as f32)
                                .ok_or((BAD, self.k, 1))?;
                        }
                        out
                    }
                    _ => return Err((BAD, self.k, 1)),
                };
                if !crate::schema::valid_unit_quat(q) {
                    return Err((BAD, self.k, 1));
                }
                r[self.r] = q;
            }
            VEC => {
                let v = read_checked_vec3(args, name, xyz(self.default), self.lo, self.hi)?;
                self.write(r, v);
            }
            INT => {
                let v = match args.get(name) {
                    None | Some(Value::Null) => self.default[0] as i32,
                    Some(Value::Number(n)) => {
                        if let Some(i) = n.as_i64() {
                            if i < self.lo as i64 || i > self.hi as i64 {
                                return Err((BAD, self.k, self.hi as u32));
                            }
                            i as i32
                        } else if let Some(f) = n.as_f64() {
                            if !f.is_finite() || f.fract() != 0.0 || f < self.lo as f64 || f > self.hi as f64 {
                                return Err((BAD, self.k, self.hi as u32));
                            }
                            f as i32
                        } else {
                            return Err((BAD, self.k, self.hi as u32));
                        }
                    }
                    _ => return Err((BAD, self.k, self.hi as u32)),
                };
                r[self.r][self.c] = v as f32;
            }
            UINT => {
                let v = read_checked_u32(
                    args,
                    name,
                    self.default[0] as u32,
                    self.lo as u32,
                    self.hi as u32,
                )?;
                r[self.r][self.c] = v as f32;
            }
            BOOL => {
                let b = match args.get(name) {
                    None | Some(Value::Null) => self.default[0] != 0.0,
                    Some(Value::Bool(b)) => *b,
                    Some(Value::Number(n)) => match n.as_u64() {
                        Some(0) => false,
                        Some(1) => true,
                        _ => return Err((BAD, self.k, 1)),
                    },
                    _ => return Err((BAD, self.k, 1)),
                };
                r[self.r][self.c] = if b { 1.0 } else { 0.0 };
            }
            _ => {
                let v = read_checked_f32(args, name, self.default[0], self.lo, self.hi)?;
                r[self.r][self.c] = v;
            }
        }
        Ok(())
    }

    pub fn inspect_to_map(&self, r: &[Row], map: &mut serde_json::Map<String, Value>) {
        let v = r[self.r][self.c];
        let val = match self.t {
            QUAT => json!(r[self.r]),
            VEC => json!(xyz(r[self.r])),
            INT => json!(v as i32),
            UINT => json!(v as u32),
            BOOL => json!(v != 0.0),
            _ => json!(v),
        };
        map.insert(self.name.to_owned(), val);
    }
}

fn default_precip_rows(r: &mut [Row]) {
    r[10] = [0.025, 0.05, 0.04, 1.0];
    r[11] = [8.0, 2.0, 12.0, 1.0];
    r[12] = [0.8, 1.0, 0.35, 0.0];
}

const ROT: Row = [0.0, 0.0, 0.0, 1.0];

pub fn init_row(g: usize, r: &mut [Row], item_id: u32) {
    r.fill([0.0; 4]);
    r[0][id_at(g)] = item_id as f32;
    match g {
        REGION => {
            r[0][1] = if item_id == 0 { 0.0 } else { 1.0 };
            r[2] = [50.0, 50.0, 50.0, 0.0];
            r[3] = ROT;
            r[4][3] = 6.0;
            r[6] = [50.0, 0.0, 0.0, 50.0];
            r[7] = [0.0, 1.0, 0.0, 1.0];
            r[9] = [1.0, 0.0, 1.0, 1.0];
            default_precip_rows(r);
        }
        CLOUD => {
            r[0][1] = 3.0;
            r[0][3] = 1.0;
            r[1][3] = 0.85;
            r[2] = [100.0, 40.0, 100.0, 1.0];
            r[3] = [0.0, 0.25, 0.2, 0.1];
            r[4][3] = 0.55;
            r[5][1] = 9.0;
        }
        _ => {
            r[1] = [50.0, 50.0, 50.0, 0.0];
            r[2] = ROT;
        }
    }
}

fn valid_row(g: usize, r: &[Row]) -> Ack {
    if g == REGION {
        if shortest(xyz(r[2])) < 0.001 {
            return err(BAD, "radii", 0);
        }
        let f = if r[0][1] == 2.0 {
            r[2][0]
        } else {
            shortest(xyz(r[2]))
        };
        if r[1][3] > f {
            return err(BAD, "fade", f as u32);
        }
    } else if g == CLOUD {
        if shortest(xyz(r[2])) < 0.001 {
            return err(BAD, "extent", 0);
        }
    } else if shortest(xyz(r[1])) < 0.001 {
        return err(BAD, "radii", 0);
    }
    Ok(())
}

fn order(g: usize, r: &[Row]) -> (i32, u32) {
    let priority = match g {
        REGION => r[0][3],
        EVENT => r[1][0],
        _ => 0.0,
    };
    (priority as i32, r[0][id_at(g)] as u32)
}

const REBUILD: u32 = 2 | 4 | 8 | 64 | 128 | 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tween {
    pub field: u32,
    pub g: u32,
    pub id: u32,
    pub start: u32,
    pub end: u32,
    pub switch: u32,
    pub ease: u32,
    pub from: Vec3,
    pub to: Vec3,
}

impl Tween {
    pub fn value(&self, tick: u32) -> Vec3 {
        if self.switch != 0 {
            return if tick >= self.switch {
                self.to
            } else {
                self.from
            };
        }
        if tick >= self.end || self.end <= self.start {
            return self.to;
        }
        let f = (tick.saturating_sub(self.start)) as f32 / (self.end - self.start) as f32;
        add(
            self.from,
            scale(
                sub(self.to, self.from),
                if self.ease != 0 { smooth(f) } else { f },
            ),
        )
    }
}

impl AtmosphereState {
    pub fn configure_raw(
        &mut self,
        seed: u32,
        center: Vec3,
        span: Vec3,
        resolution: [u32; 3],
        fade: f32,
        lanes: u32,
        axis: Vec3,
        effects: u32,
        flash_gain: f32,
        layers: u32,
    ) -> Ack {
        if seed > U24 {
            return err(BAD, "seed", U24);
        }
        if !crate::schema::valid_vec3(center, -100_000.0, 100_000.0) {
            return err(BAD, "center", 100_000);
        }
        if !crate::schema::valid_vec3(span, 0.01, 200_000.0) {
            return err(BAD, "span", 200_000);
        }
        if resolution.iter().any(|&v| !(1..=MAX_GRID_AXIS).contains(&v))
            || resolution[0]
                .saturating_mul(resolution[1])
                .saturating_mul(resolution[2])
                > MAX_GRID_CELLS
        {
            return err(BAD, "resolution", MAX_GRID_CELLS);
        }
        if !fade.is_finite() || fade < 0.0 || fade > shortest(span) * 0.5 {
            return err(BAD, "fade", (shortest(span) * 0.5).max(0.0) as u32);
        }
        for i in 0..3 {
            let lo = center[i] - span[i] * 0.5;
            let hi = center[i] + span[i] * 0.5;
            if hi > 1e5 || lo < -1e5 || hi - lo < 0.01 || fade > (hi - lo) * 0.5 {
                return err(BAD, "span", 100_000);
            }
        }
        if !(1..=lane_bits::ALL).contains(&lanes) {
            return err(BAD, "lanes", lane_bits::ALL);
        }
        if !crate::schema::valid_vec3(axis, -1.0, 1.0) {
            return err(BAD, "windAxis", 1);
        }
        let l = length(axis);
        if (lanes & 4) != 0 && l < 0.00001 {
            return err(BAD, "windAxis", 1);
        }
        if effects > effect_bits::ALL {
            return err(BAD, "effects", effect_bits::ALL);
        }
        if !flash_gain.is_finite() || !(0.0..=1.0).contains(&flash_gain) {
            return err(BAD, "flashGain", 1);
        }
        if !(1..=2).contains(&layers) {
            return err(BAD, "layers", 2);
        }

        let rev = self.revision;
        let previous_count = self.light_count;
        let baseline_weather = self.baseline_weather.clone();
        let optics = self.optics;
        let sky_clouds = self.sky_clouds;
        *self = Self::default();
        self.baseline_weather = baseline_weather;
        self.optics = optics;
        self.sky_clouds = sky_clouds;
        self.light_count = previous_count;
        self.revision = rev;
        self.initialized = true;
        self.active = true;
        self.dirty = true;
        self.p[0] = row(center, 0.0);
        self.p[1] = row(span, seed as f32);
        self.p[5] = row(resolution.map(|v| v as f32), fade);
        self.requested = resolution;
        self.resolution = resolution;
        self.mask = lanes;
        self.axis = if l > 0.0 {
            scale(axis, 1.0 / l)
        } else {
            [0.0; 3]
        };
        self.n[REGION] = 1;
        init_row(REGION, &mut self.p[12..25], 0);
        self.p[14][3] = self.feature(0, 0) as f32;
        self.p[3] = [effects as f32, flash_gain, 0.0, layers as f32];
        Ok(())
    }

    fn configure_cmd(&mut self, args: &Value) -> Ack {
        let seed = read_checked_u32(args, "seed", 73, 0, U24)?;
        let center = read_checked_vec3(args, "center", [0.0, 40.0, 0.0], -100_000.0, 100_000.0)?;
        let span = read_checked_vec3(args, "span", [800.0, 240.0, 600.0], 0.01, 200_000.0)?;
        let res_f = read_checked_vec3(
            args,
            "resolution",
            [7.0, 5.0, 7.0],
            1.0,
            MAX_GRID_AXIS as f32,
        )?;
        let res_u = res_f.map(|v| v as u32);
        if res_u.map(|v| v as f32) != res_f {
            return err(BAD, "resolution", MAX_GRID_CELLS);
        }
        let fade = read_checked_f32(args, "fade", 0.0, 0.0, 100_000.0)?;
        let lanes = read_checked_u32(args, "lanes", 251, 1, 255)?;
        let axis = read_checked_vec3(args, "windAxis", [0.0; 3], -1.0, 1.0)?;
        let effects = read_checked_u32(args, "effects", 63, 0, 63)?;
        let flash_gain = read_checked_f32(args, "flashGain", 1.0, 0.0, 1.0)?;
        let layers = read_checked_u32(args, "layers", 1, 1, 2)?;
        self.configure_raw(
            seed, center, span, res_u, fade, lanes, axis, effects, flash_gain, layers,
        )
    }

    fn effects_cmd(&mut self, args: &Value) -> Ack {
        let effects = read_checked_u32(args, "effects", 63, 0, 63)?;
        let flash_gain = read_checked_f32(args, "flashGain", 1.0, 0.0, 1.0)?;
        let layers = read_checked_u32(args, "layers", 1, 1, 2)?;
        self.p[3] = [effects as f32, flash_gain, self.p[3][2], layers as f32];
        Ok(())
    }

    pub fn delete_row(&mut self, g: usize, i: usize) {
        let len = self.n[g] as usize;
        let dst = at(&self.p, g, i);
        let src = at(&self.p, g, i + 1);
        let end = at(&self.p, g, len);
        let last = at(&self.p, g, len - 1);
        self.p.copy_within(src..end, dst);
        self.p[last..end].fill([0.0; 4]);
        self.n[g] -= 1;
    }

    pub fn insert_row(&mut self, g: usize, r: &[Row]) {
        let len = self.n[g] as usize;
        self.ensure_group_capacity(g, len + 1);
        let ord = order(g, r);
        let mut i = if g == REGION { 1 } else { 0 };
        while i < len && order(g, &self.p[at(&self.p, g, i)..]) < ord {
            i += 1;
        }
        let start = at(&self.p, g, i);
        let end = at(&self.p, g, len);
        let dst = at(&self.p, g, i + 1);
        self.p.copy_within(start..end, dst);
        self.p[start..dst].copy_from_slice(r);
        self.n[g] += 1;
    }

    pub fn cancel(&mut self, g: usize, item_id: u32, mask: u32) {
        for t in &mut self.transitions {
            if t.id == item_id && t.g == g as u32 && (t.field & mask) != 0 {
                *t = Tween::default();
            }
        }
    }

    fn remove_cmd(&mut self, g: usize, args: &Value) -> Ack {
        let k = read_checked_u32(args, "id", 0, 1, U24)?;
        let Some(i) = self.find(g, k) else {
            return err(MISSING, "id", k);
        };
        self.delete_row(g, i);
        self.cancel(g, k, u32::MAX);
        self.detach(g, k);
        Ok(())
    }

    fn path_valid(&self, g: usize, k: u32, selected: u32, r: &[Row]) -> Ack {
        valid_row(g, r)?;
        if g != REGION {
            return Ok(());
        }
        let mut only_sphere = r[0][1] == 2.0;
        let mut fade = r[1][3];
        let mut radii = xyz(r[2]);
        for t in &self.transitions {
            if t.id != k || t.g != 0 || (t.field & selected) != 0 {
                continue;
            }
            match t.field {
                16384 => {
                    for i in 0..3 {
                        radii[i] = radii[i].min(t.to[i]);
                    }
                }
                32768 => only_sphere &= t.to[0] == 2.0,
                262144 => fade = fade.max(t.to[0]),
                _ => {}
            }
        }
        let bound = if only_sphere {
            radii[0]
        } else {
            shortest(radii)
        };
        if fade > bound {
            return err(BAD, "fade", bound as u32);
        }
        Ok(())
    }

    fn patch_cmd(&mut self, g: usize, args: &Value, current_tick: u32) -> Ack {
        let min_id = if g == REGION { 0 } else { 1 };
        let k = read_checked_u32(args, "id", 0, min_id, U24)?;
        let max_mask = match g {
            REGION => region_bits::LOCAL_MAX,
            CLOUD => 16_383,
            _ => 127,
        };
        let m = read_checked_u32(args, "mask", 0, 0, max_mask)?;
        let clear = if g == REGION {
            read_checked_u32(args, "clear", 0, 0, region_bits::GLOBAL_MAX)?
        } else {
            0
        };
        if (k == 0 && m > region_bits::GLOBAL_MAX) || (m & clear) != 0 {
            return err(BAD, "mask", region_bits::GLOBAL_MAX);
        }
        if (self.controlled(g, k) & m) != 0 {
            return err(BAD, "target", self.controlled(g, k));
        }
        let prev = self.find(g, k);
        if prev.is_none() && clear != 0 {
            return err(MISSING, "id", k);
        }
        if prev.is_none() && self.n[g] as usize >= CAP.saturating_add(usize::from(g == REGION)) {
            return err(FULL, "id", CAP as u32);
        }
        let mut candidate = [[0.0; 4]; 13];
        let r = &mut candidate[..STRIDE[g]];
        if let Some(i) = prev {
            let start = at(&self.p, g, i);
            let end = at(&self.p, g, i + 1);
            r.copy_from_slice(&self.p[start..end]);
        } else {
            init_row(g, r, k);
        }
        let mut changed = 0u32;
        for (i, d) in FIELDS[g].iter().enumerate() {
            let bit = 1u32 << i;
            if (bit & m) != 0 {
                let before = r[d.r];
                d.patch_from_json(r, args)?;
                if r[d.r] != before {
                    changed |= bit;
                }
            }
        }
        if g == REGION {
            r[0][2] = ((((r[0][2] as u32) | m) & region_bits::GLOBAL_MAX) & !clear) as f32;
            r[2][3] = self.feature(k, 0) as f32;
            if clear != 0 {
                let mut base = [[0.0; 4]; 13];
                init_row(REGION, &mut base, k);
                for (i, d) in REGION_FIELDS.iter().enumerate() {
                    if (clear & (1 << i)) != 0 {
                        d.write(r, d.get(&base));
                    }
                }
            }
        }
        self.path_valid(g, k, m, r)?;
        if g == CLOUD {
            r[0][2] = self.feature(k, r[5][1] as u32) as f32;
            if (m & 1) != 0 || prev.is_none() {
                r[5][3] = current_tick as f32;
            }
            if prev.is_none() || (changed & REBUILD) != 0 {
                self.rebuilds = self.rebuilds.saturating_add(1);
                r[5][2] += 1.0;
            }
        }
        self.cancel(g, k, m | clear);
        if k == 0 {
            self.p[12..25].copy_from_slice(r);
        } else {
            if let Some(i) = prev {
                self.delete_row(g, i);
            }
            self.insert_row(g, r);
        }
        Ok(())
    }

    fn profile_cmd(&mut self, is_flow: bool, args: &Value) -> Ack {
        let min_id = if is_flow { 1 } else { 0 };
        let k = read_checked_u32(args, "id", 0, min_id, U24)?;
        let Some(i) = self.find(REGION, k) else {
            return err(MISSING, "id", k);
        };
        let b = at(&self.p, REGION, i);
        let mut r = [[0.0; 4]; 13];
        r.copy_from_slice(&self.p[b..b + 13]);
        for f in if is_flow { FLOW } else { PRECIP } {
            f.patch_from_json(&mut r, args)?;
        }
        if is_flow {
            let a = xyz(r[7]);
            let l = length(a);
            if l < 0.00001 {
                return err(BAD, "axis", 1);
            }
            if r[6][3] < 0.001 {
                return err(BAD, "radius", 0);
            }
            r[7] = row(scale(a, 1.0 / l), r[7][3]);
        } else {
            r[12][3] = 1.0;
        }
        self.p[b..b + 13].copy_from_slice(&r);
        Ok(())
    }

    fn transition_cmd(&mut self, args: &Value, now: u32) -> Ack {
        let is_cloud = arg_bool(args, "cloud", false);
        let g = usize::from(is_cloud);
        let min_id = if is_cloud { 1 } else { 0 };
        let k = read_checked_u32(args, "id", 0, min_id, U24)?;
        let Some(i) = self.find(g, k) else {
            return err(MISSING, "id", k);
        };
        let f = read_checked_u32(args, "field", 0, 1, u32::MAX)?;
        if (self.controlled(g, k) & f) != 0 {
            return err(BAD, "target", self.controlled(g, k));
        }
        let idx = f.trailing_zeros() as usize;
        if !f.is_power_of_two() || idx >= FIELDS[g].len() || (k == 0 && f > 4096) {
            return err(UNSUP, "field", f);
        }
        let d = FIELDS[g][idx];
        if d.t == QUAT {
            return err(UNSUP, "rotation", 4);
        }
        let target = match args.get("value") {
            Some(Value::Number(n)) if d.t != VEC => [n.as_f64().unwrap_or(0.0) as f32, 0.0, 0.0],
            Some(Value::Bool(b)) if d.t == BOOL => [if *b { 1.0 } else { 0.0 }, 0.0, 0.0],
            _ => arg_vec3(args, "value", [0.0; 3]),
        };
        let dim = if d.t == VEC { 3 } else { 1 };
        if target[..dim]
            .iter()
            .any(|&v| !v.is_finite() || v < d.lo || v > d.hi || (d.t >= UINT && v != (v as i32) as f32))
        {
            return Err((BAD, d.k, d.hi as u32));
        }
        let duration = read_checked_u32(args, "duration", 0, 0, U24)?;
        let end = now.saturating_add(duration);
        let switch = read_checked_u32(args, "switchTick", 0, 0, U24)?;
        if end > U24 || (switch != 0 && (switch < now || switch > end || d.t < UINT)) {
            return err(TICK, "switchTick", end);
        }
        let b = at(&self.p, g, i);
        let stride = STRIDE[g];
        let mut trial = [[0.0; 4]; 13];
        trial[..stride].copy_from_slice(&self.p[b..b + stride]);
        d.write(&mut trial, target);
        self.path_valid(g, k, f, &trial)?;

        let mut from = d.get(&self.p[b..]);
        let mut slot = None;
        for (j, t) in self.transitions.iter().enumerate() {
            if t.field == f && t.g == g as u32 && t.id == k {
                from = t.value(now);
                slot = Some(j);
                break;
            }
            if t.field == 0 || t.end < now {
                slot = Some(j);
            }
        }
        let switch = if d.t < UINT {
            0
        } else if switch == 0 {
            end
        } else {
            switch
        };
        let easing = read_checked_u32(args, "easing", 0, 0, 1)?;
        let tween = Tween {
            field: f,
            g: g as u32,
            id: k,
            start: now,
            end,
            switch,
            ease: easing,
            from,
            to: target,
        };
        if let Some(slot) = slot {
            self.transitions[slot] = tween;
        } else if self.transitions.len() < CAP {
            self.transitions.push(tween);
        } else {
            return err(FULL, "duration", CAP as u32);
        }
        Ok(())
    }

    pub fn advance(&mut self, tick: u32) {
        let mut anchored = vec![false; self.n[CLOUD] as usize];
        for j in 0..self.transitions.len() {
            let t = self.transitions[j];
            if t.field == 0 {
                continue;
            }
            let g = t.g as usize;
            if let Some(i) = self.find(g, t.id) {
                let b = at(&self.p, g, i);
                let d = FIELDS[g][t.field.trailing_zeros() as usize];
                let r = &mut self.p[b..b + STRIDE[g]];
                let value = t.value(tick);
                if g == CLOUD {
                    if (t.field & REBUILD) != 0 && d.get(r) != value {
                        r[5][2] += 1.0;
                        self.rebuilds = self.rebuilds.saturating_add(1);
                    }
                    if t.field == 1 && i < anchored.len() {
                        anchored[i] = true;
                    }
                } else if t.field <= 4096 {
                    r[0][2] = ((r[0][2] as u32) | t.field) as f32;
                }
                d.write(r, value);
                if g == CLOUD && t.field == 8 {
                    self.p[b][2] = self.feature(t.id, value[0] as u32) as f32;
                }
                if g == REGION && t.field == 131_072 {
                    let mut tmp = [[0.0; 4]; 13];
                    tmp.copy_from_slice(&self.p[b..b + 13]);
                    self.delete_row(g, i);
                    self.insert_row(g, &tmp);
                }
                self.dirty = true;
            }
            if tick >= t.end {
                self.transitions[j] = Tween::default();
            }
        }
        for j in 0..self.n[CLOUD] as usize {
            let b = at(&self.p, CLOUD, j);
            let drift = xyz(self.p[b + 4]);
            if self.controlled(CLOUD, self.p[b][0] as u32) == 0
                && !anchored[j]
                && drift != [0.0; 3]
                && tick as f32 != self.p[b + 5][3]
            {
                let x = add(xyz(self.p[b + 1]), scale(drift, 1.0 / 60.0));
                self.p[b + 1] = row(x, self.p[b + 1][3]);
                self.dirty = true;
            }
        }
    }

    pub fn strike_raw(
        &mut self,
        k: u32,
        start_req: u32,
        point: Vec3,
        height: f32,
        intensity: f32,
        attack: u32,
        decay: u32,
        seed: u32,
        listener: Vec3,
        speed: f32,
        cue: u32,
        lumens: f32,
        light_radius: f32,
        now: u32,
    ) -> Ack {
        if k == 0 || k > U24 {
            return err(BAD, "id", U24);
        }
        if self.find(EVENT, k).is_some() {
            return err(DUP, "id", k);
        }
        let start = if start_req == 0 { now } else { start_req };
        if start < now || start > U24 {
            return err(TICK, "startTick", now);
        }
        if !crate::schema::valid_vec3(point, -100_000.0, 100_000.0) {
            return err(BAD, "point", 100_000);
        }
        if lumens > 0.0 && point.iter().any(|x| x.abs() > 10_000.0) {
            return err(BAD, "point", 10_000);
        }
        let distance = length(sub(listener, point));
        let thunder = start.saturating_add((distance * 60.0 / speed + 0.5) as u32);
        if thunder > U24 {
            return err(TICK, "listener", U24);
        }
        let base = self.feature(k, seed);
        let event_id = |tag: u32| ((hash(base ^ tag) & U24).max(1)) as f32;
        let mut r = [[0.0; 4]; 5];
        r[0] = row(point, k as f32);
        r[1] = [start as f32, seed as f32, height, 0.0];
        r[2] = [intensity, attack as f32, decay as f32, thunder as f32];
        r[3] = [event_id(0), event_id(8), event_id(9), cue as f32];
        r[4] = [base as f32, lumens, light_radius, 0.0];
        if self.n[EVENT] as usize >= CAP {
            let ev_len = self.n[EVENT] as usize;
            let expire = (0..ev_len).find(|&i| {
                let b = at(&self.p, EVENT, i);
                let [_, a, d, th] = self.p[b + 2];
                (self.p[b + 1][0] + a + d).max(th) < now as f32
            });
            if let Some(i) = expire {
                self.delete_row(EVENT, i);
            } else {
                return err(FULL, "id", CAP as u32);
            }
        }
        self.insert_row(EVENT, &r);
        Ok(())
    }

    fn strike_cmd(&mut self, args: &Value, now: u32) -> Ack {
        let k = read_checked_u32(args, "id", 0, 1, U24)?;
        let start = read_checked_u32(args, "startTick", 0, 0, U24)?;
        let point = read_checked_vec3(args, "point", [0.0; 3], -100_000.0, 100_000.0)?;
        let height = read_checked_f32(args, "height", 80.0, 0.01, 100_000.0)?;
        let intensity = read_checked_f32(args, "intensity", 1.0, 0.0, 1.0)?;
        let attack = read_checked_u32(args, "attack", 1, 0, 3600)?;
        let decay = read_checked_u32(args, "decay", 15, 1, 3600)?;
        let seed = read_checked_u32(args, "seed", 9, 0, U24)?;
        let listener = read_checked_vec3(args, "listener", [0.0; 3], -100_000.0, 100_000.0)?;
        let speed = read_checked_f32(args, "speed", 343.0, 1.0, 10_000.0)?;
        let cue = read_checked_u32(args, "cue", 0, 0, U24)?;
        let lumens = read_checked_f32(args, "lightLumens", 0.0, 0.0, 200_000.0)?;
        let radius = read_checked_f32(args, "lightRadius", 32.0, 0.1, 100.0)?;
        self.strike_raw(
            k, start, point, height, intensity, attack, decay, seed, listener, speed, cue, lumens,
            radius, now,
        )
    }

    /// Execute any of the 14 Psychoscript commands and return the receipt JSON.
    pub fn execute_command(
        &mut self,
        method: &str,
        args: &Value,
        tick: u32,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) -> Value {
        let res = self.dispatch_command(method, args, tick, physics, poses);
        if res.is_ok() {
            self.revision = self.revision.saturating_add(1);
            self.dirty = true;
        }
        receipt(res)
    }

    fn dispatch_command(
        &mut self,
        method: &str,
        args: &Value,
        tick: u32,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) -> Ack {
        if method == "configure" {
            return self.configure_cmd(args);
        }
        if !self.initialized {
            return err(ERR_UNINIT, "configure", 0);
        }
        match method {
            "attach" => self.attach_cmd(args, physics, poses),
            "enabled" => {
                self.active = arg_bool(args, "active", false);
                Ok(())
            }
            "effects" => self.effects_cmd(args),
            "setRegion" => self.patch_cmd(REGION, args, tick),
            "setCloud" => self.patch_cmd(CLOUD, args, tick),
            "setSurface" => self.patch_cmd(SURFACE, args, tick),
            "removeRegion" => self.remove_cmd(REGION, args),
            "removeCloud" => self.remove_cmd(CLOUD, args),
            "removeSurface" => self.remove_cmd(SURFACE, args),
            "setFlow" => self.profile_cmd(true, args),
            "setPrecip" => self.profile_cmd(false, args),
            "transition" => self.transition_cmd(args, tick),
            "strike" => self.strike_cmd(args, tick),
            _ => err(UNSUP, "method", 0),
        }
    }

    // ========================================================================
    // Declarative Config & Entity Component Ingestion (`init()`)
    // ========================================================================

    pub fn apply_global_region(&mut self, g: &GlobalRegionConfig) {
        let b = at(&self.p, REGION, 0);
        let mut mask = self.p[b][2] as u32;
        if let Some(v) = g.density {
            self.p[b + 9][0] = v;
            mask |= region_bits::DENSITY;
        }
        if let Some(v) = g.extinction {
            self.p[b + 9][1] = v;
            mask |= region_bits::EXTINCTION;
        }
        if let Some(v) = g.wind {
            self.p[b + 4][0..3].copy_from_slice(&v);
            mask |= region_bits::WIND;
        }
        if let Some(v) = g.coverage {
            self.p[b + 8][3] = v;
            mask |= region_bits::COVERAGE;
        }
        if let Some(v) = g.rain {
            self.p[b + 8][0] = v;
            mask |= region_bits::RAIN;
        }
        if let Some(v) = g.snow {
            self.p[b + 8][1] = v;
            mask |= region_bits::SNOW;
        }
        if let Some(v) = g.direct {
            self.p[b + 9][2] = v;
            mask |= region_bits::DIRECT;
        }
        if let Some(v) = g.ambient {
            self.p[b + 9][3] = v;
            mask |= region_bits::AMBIENT;
        }
        if let Some(v) = g.hail {
            self.p[b + 8][2] = v;
            mask |= region_bits::HAIL;
        }
        if let Some(v) = g.gust {
            self.p[b + 5][0..3].copy_from_slice(&v);
            mask |= region_bits::GUST;
        }
        if let Some(v) = g.turbulence {
            self.p[b + 5][3] = v;
            mask |= region_bits::TURBULENCE;
        }
        if let Some(v) = g.scale {
            self.p[b + 6][0] = v;
            mask |= region_bits::SCALE;
        }
        if let Some(v) = g.period {
            self.p[b + 4][3] = v;
            mask |= region_bits::PERIOD;
        }
        self.p[b][2] = mask as f32;
        if let Some(p) = &g.precip {
            self.apply_precip_to_row(b, p);
        }
    }

    fn apply_flow_to_row(&mut self, b: usize, f: &FlowConfig) {
        let l = length(f.axis);
        let axis = if l >= 0.00001 {
            scale(f.axis, 1.0 / l)
        } else {
            [0.0, 1.0, 0.0]
        };
        self.p[b + 6][1] = f.radial;
        self.p[b + 6][2] = f.swirl;
        self.p[b + 6][3] = f.radius;
        self.p[b + 7] = row(axis, f.falloff);
    }

    fn apply_precip_to_row(&mut self, b: usize, p: &PrecipConfig) {
        self.p[b + 10] = row(p.size, p.impact);
        self.p[b + 11] = row(p.speed, p.splash);
        self.p[b + 12] = row(p.response, 1.0);
    }

    pub fn apply_region_config(&mut self, cfg: &RegionConfig) -> world::Result<()> {
        if self.n[REGION] as usize >= CAP.saturating_add(1) && self.find(REGION, cfg.id).is_none() {
            return Err(format!("atmosphere supports at most {CAP} local regions"));
        }
        let mut r = [[0.0; 4]; 13];
        init_row(REGION, &mut r, cfg.id);
        r[0][1] = cfg.shape as f32;
        r[0][3] = cfg.priority as f32;
        r[1] = row(cfg.center, cfg.fade);
        r[2] = row(cfg.radii, self.feature(cfg.id, 0) as f32);
        r[3] = cfg.rotation;
        let mut mask = 0u32;
        if let Some(v) = cfg.density {
            r[9][0] = v;
            mask |= region_bits::DENSITY;
        }
        if let Some(v) = cfg.extinction {
            r[9][1] = v;
            mask |= region_bits::EXTINCTION;
        }
        if let Some(v) = cfg.wind {
            r[4][0..3].copy_from_slice(&v);
            mask |= region_bits::WIND;
        }
        if let Some(v) = cfg.coverage {
            r[8][3] = v;
            mask |= region_bits::COVERAGE;
        }
        if let Some(v) = cfg.rain {
            r[8][0] = v;
            mask |= region_bits::RAIN;
        }
        if let Some(v) = cfg.snow {
            r[8][1] = v;
            mask |= region_bits::SNOW;
        }
        if let Some(v) = cfg.direct {
            r[9][2] = v;
            mask |= region_bits::DIRECT;
        }
        if let Some(v) = cfg.ambient {
            r[9][3] = v;
            mask |= region_bits::AMBIENT;
        }
        if let Some(v) = cfg.hail {
            r[8][2] = v;
            mask |= region_bits::HAIL;
        }
        if let Some(v) = cfg.gust {
            r[5][0..3].copy_from_slice(&v);
            mask |= region_bits::GUST;
        }
        if let Some(v) = cfg.turbulence {
            r[5][3] = v;
            mask |= region_bits::TURBULENCE;
        }
        if let Some(v) = cfg.scale {
            r[6][0] = v;
            mask |= region_bits::SCALE;
        }
        if let Some(v) = cfg.period {
            r[4][3] = v;
            mask |= region_bits::PERIOD;
        }
        r[0][2] = mask as f32;
        if let Some(prev) = self.find(REGION, cfg.id) {
            self.delete_row(REGION, prev);
        }
        self.insert_row(REGION, &r);
        if let Some(slot) = self.find(REGION, cfg.id) {
            let b = at(&self.p, REGION, slot);
            if let Some(f) = &cfg.flow {
                self.apply_flow_to_row(b, f);
            }
            if let Some(p) = &cfg.precip {
                self.apply_precip_to_row(b, p);
            }
        }
        if let Some(target) = &cfg.attach {
            let _ = self.attach_direct(
                REGION,
                cfg.id,
                Some(target.clone()),
                cfg.attach_offset,
                cfg.attach_orient,
                true,
            );
        }
        Ok(())
    }

    pub fn apply_cloud_config(&mut self, cfg: &CloudConfig) -> world::Result<()> {
        if self.n[CLOUD] as usize >= CAP && self.find(CLOUD, cfg.id).is_none() {
            return Err(format!("atmosphere supports at most {CAP} cloud volumes"));
        }
        let mut r = [[0.0; 4]; 6];
        init_row(CLOUD, &mut r, cfg.id);
        r[0][1] = cfg.shape as f32;
        r[0][2] = self.feature(cfg.id, cfg.seed) as f32;
        r[0][3] = cfg.layer as f32;
        r[1] = row(cfg.center, cfg.coverage);
        r[2] = row(cfg.extent, cfg.density);
        r[3] = [cfg.anvil, cfg.erosion, cfg.softness, cfg.deformation];
        r[4] = row(cfg.drift, cfg.shadow);
        r[5] = [if cfg.procedural { 1.0 } else { 0.0 }, cfg.seed as f32, 1.0, 0.0];
        if let Some(prev) = self.find(CLOUD, cfg.id) {
            self.delete_row(CLOUD, prev);
        }
        self.insert_row(CLOUD, &r);
        self.rebuilds = self.rebuilds.saturating_add(1);
        if let Some(target) = &cfg.attach {
            let _ = self.attach_direct(
                CLOUD,
                cfg.id,
                Some(target.clone()),
                cfg.attach_offset,
                false,
                true,
            );
        }
        Ok(())
    }

    pub fn apply_surface_config(&mut self, cfg: &SurfaceConfig) -> world::Result<()> {
        if self.n[SURFACE] as usize >= CAP && self.find(SURFACE, cfg.id).is_none() {
            return Err(format!("atmosphere supports at most {CAP} surface receivers"));
        }
        let mut r = [[0.0; 4]; 4];
        init_row(SURFACE, &mut r, cfg.id);
        r[0] = row(cfg.center, cfg.id as f32);
        r[1] = row(cfg.radii, if cfg.shelter { 1.0 } else { 0.0 });
        r[2] = cfg.rotation;
        r[3] = [cfg.wetness, cfg.standing, cfg.snow_cover, 0.0];
        if let Some(prev) = self.find(SURFACE, cfg.id) {
            self.delete_row(SURFACE, prev);
        }
        self.insert_row(SURFACE, &r);
        if let Some(target) = &cfg.attach {
            let _ = self.attach_direct(
                SURFACE,
                cfg.id,
                Some(target.clone()),
                cfg.attach_offset,
                cfg.attach_orient,
                true,
            );
        }
        Ok(())
    }

    pub fn apply_strike_config(&mut self, cfg: &StrikeConfig) -> world::Result<()> {
        self.strike_raw(
            cfg.id,
            cfg.start_tick,
            cfg.point,
            cfg.height,
            cfg.intensity,
            cfg.attack,
            cfg.decay,
            cfg.seed,
            cfg.listener,
            cfg.speed,
            cfg.cue,
            cfg.light_lumens,
            cfg.light_radius,
            0,
        )
        .map_err(|(code, field, limit)| {
            format!("invalid atmosphere strike {} (code={code}, field={field}, limit={limit})", cfg.id)
        })
    }

    /// Populate state from an `AtmosphereConfig` (and optional preset deck) + scene entity components.
    pub fn apply_config_and_entities(
        &mut self,
        cfg: &AtmosphereConfig,
        project: &Project,
    ) -> world::Result<()> {
        self.optics = cfg.optics;
        self.sky_clouds = cfg.sky_clouds;
        self.configure_raw(
            cfg.seed,
            cfg.center,
            cfg.span,
            cfg.resolution,
            cfg.fade,
            cfg.lanes,
            cfg.wind_axis,
            cfg.effects,
            cfg.flash_gain,
            cfg.layers,
        )
        .map_err(|(code, field, limit)| {
            format!("atmosphere.configure failed (code={code}, field={field}, limit={limit})")
        })?;
        self.active = cfg.active;

        if let Some(preset_name) = &cfg.preset {
            self.apply_builtin_preset(preset_name)?;
            // Re-apply explicit config overrides when preset was combined with custom settings.
            self.active = cfg.active;
            self.p[3] = [cfg.effects as f32, cfg.flash_gain, 0.0, cfg.layers as f32];
        }

        if let Some(g) = &cfg.global {
            self.apply_global_region(g);
        }
        for r in &cfg.regions {
            self.apply_region_config(r)?;
        }
        for c in &cfg.clouds {
            self.apply_cloud_config(c)?;
        }
        for s in &cfg.surfaces {
            self.apply_surface_config(s)?;
        }
        for e in &cfg.strikes {
            self.apply_strike_config(e)?;
        }

        // Ingest entity components (`pluginData["atmosphere.*"]` with `extensions["atmosphere"]` fallback).
        for entity in &project.scene.entities {
            let t = (
                entity.components.transform.translation,
                entity.components.transform.rotation,
            );
            if let Some(raw) = read_entity_component_raw(entity, "WeatherRegion") {
                let comp: WeatherRegionComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} atmosphere.WeatherRegion: {e}", entity.id))?;
                comp.validate()?;
                let center = add(
                    t.0,
                    if comp.orient {
                        crate::field::rotate_by(comp.offset, t.1)
                    } else {
                        comp.offset
                    },
                );
                let rcfg = RegionConfig {
                    id: comp.id,
                    center,
                    radii: comp.radii,
                    rotation: if comp.orient { t.1 } else { ROT },
                    shape: comp.shape,
                    priority: comp.priority,
                    fade: comp.fade,
                    density: comp.density,
                    extinction: comp.extinction,
                    wind: comp.wind,
                    coverage: comp.coverage,
                    rain: comp.rain,
                    snow: comp.snow,
                    direct: comp.direct,
                    ambient: comp.ambient,
                    hail: comp.hail,
                    gust: comp.gust,
                    turbulence: comp.turbulence,
                    scale: comp.scale,
                    period: comp.period,
                    flow: comp.flow,
                    precip: comp.precip,
                    attach: comp.follow.then(|| entity.id.clone()),
                    attach_offset: comp.offset,
                    attach_orient: comp.orient,
                };
                self.apply_region_config(&rcfg)?;
            }
            if let Some(raw) = read_entity_component_raw(entity, "CloudVolume") {
                let comp: CloudVolumeComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} atmosphere.CloudVolume: {e}", entity.id))?;
                comp.validate()?;
                let ccfg = CloudConfig {
                    id: comp.id,
                    center: add(t.0, comp.offset),
                    extent: comp.extent,
                    shape: comp.shape,
                    seed: comp.seed,
                    coverage: comp.coverage,
                    density: comp.density,
                    anvil: comp.anvil,
                    erosion: comp.erosion,
                    softness: comp.softness,
                    deformation: comp.deformation,
                    drift: comp.drift,
                    shadow: comp.shadow,
                    procedural: comp.procedural,
                    layer: comp.layer,
                    attach: comp.follow.then(|| entity.id.clone()),
                    attach_offset: comp.offset,
                };
                self.apply_cloud_config(&ccfg)?;
            }
            if let Some(raw) = read_entity_component_raw(entity, "SurfaceReceiver") {
                let comp: SurfaceReceiverComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} atmosphere.SurfaceReceiver: {e}", entity.id))?;
                comp.validate()?;
                let center = add(
                    t.0,
                    if comp.orient {
                        crate::field::rotate_by(comp.offset, t.1)
                    } else {
                        comp.offset
                    },
                );
                let scfg = SurfaceConfig {
                    id: comp.id,
                    center,
                    radii: comp.radii,
                    rotation: if comp.orient { t.1 } else { ROT },
                    wetness: comp.wetness,
                    standing: comp.standing,
                    snow_cover: comp.snow_cover,
                    shelter: comp.shelter,
                    attach: comp.follow.then(|| entity.id.clone()),
                    attach_offset: comp.offset,
                    attach_orient: comp.orient,
                };
                self.apply_surface_config(&scfg)?;
            }
            if let Some(raw) = read_entity_component_raw(entity, "LightningAnchor") {
                let comp: LightningAnchorComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} atmosphere.LightningAnchor: {e}", entity.id))?;
                comp.validate()?;
                let ecfg = StrikeConfig {
                    id: comp.id,
                    start_tick: comp.start_tick,
                    point: add(t.0, comp.offset),
                    height: comp.height,
                    intensity: comp.intensity,
                    attack: comp.attack,
                    decay: comp.decay,
                    seed: comp.seed,
                    listener: [0.0; 3],
                    speed: comp.speed,
                    cue: comp.cue,
                    light_lumens: comp.light_lumens,
                    light_radius: comp.light_radius,
                };
                self.apply_strike_config(&ecfg)?;
            }
        }
        Ok(())
    }

    /// Load a built-in embedded preset JSON (`"harbour"` or `"mountain"`) directly into state.
    pub fn apply_builtin_preset(&mut self, name: &str) -> world::Result<()> {
        let raw = match name {
            "harbour" => include_str!("../presets/harbour.json"),
            "mountain" => include_str!("../presets/mountain.json"),
            _ => return Err(format!("unknown atmosphere preset {name:?} (expected harbour or mountain)")),
        };
        let doc: Value = serde_json::from_str(raw)
            .map_err(|e| format!("failed to parse atmosphere preset {name}: {e}"))?;
        let physics = Physics::new(Default::default())?;
        let poses = BTreeMap::new();
        if let Some(cfg) = doc.get("configure") {
            let ack = self.dispatch_command("configure", cfg, 0, &physics, &poses);
            if ack.is_err() {
                return Err(format!("preset {name} configure rejected: {ack:?}"));
            }
        }
        if let Some(reg) = doc.get("region")
            && reg.get("active").and_then(Value::as_bool).unwrap_or(true)
        {
            let mut r = reg.clone();
            let mask = compute_mask(&r, REGION_FIELDS);
            r["mask"] = json!(mask);
            let _ = self.dispatch_command("setRegion", &r, 0, &physics, &poses);
            if let Some(precip) = doc.get("precip") {
                let mut p = precip.clone();
                p["id"] = reg["id"].clone();
                let _ = self.dispatch_command("setPrecip", &p, 0, &physics, &poses);
            }
            if let Some(flow) = doc.get("flow") {
                let mut f = flow.clone();
                f["id"] = reg["id"].clone();
                let _ = self.dispatch_command("setFlow", &f, 0, &physics, &poses);
            }
        }
        for ckey in ["cloud", "upper"] {
            if let Some(cl) = doc.get(ckey)
                && cl.get("active").and_then(Value::as_bool).unwrap_or(true)
            {
                let mut c = cl.clone();
                let mask = compute_mask(&c, CLOUD_FIELDS);
                c["mask"] = json!(mask);
                let _ = self.dispatch_command("setCloud", &c, 0, &physics, &poses);
            }
        }
        for skey in ["open", "shed", "covered"] {
            if let Some(sf) = doc.get(skey) {
                let mut s = sf.clone();
                let mask = compute_mask(&s, SURFACE_FIELDS);
                s["mask"] = json!(mask);
                let _ = self.dispatch_command("setSurface", &s, 0, &physics, &poses);
            }
        }
        Ok(())
    }
}

fn compute_mask(obj: &Value, defs: &[Def]) -> u32 {
    let mut mask = 0u32;
    for (i, d) in defs.iter().enumerate() {
        if obj.get(d.name).is_some() {
            mask |= 1 << i;
        }
    }
    mask
}
