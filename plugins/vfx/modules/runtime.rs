//! Portable particle inputs, register program and interpreter. Core only.
//! Preserve family boundaries in the metered Wasm build. A large jump
//! table in the instruction loop can charge for many unused operations.
//! The host fuel limit and opcode definitions remain the same.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Program {
    pub words: [u32; 1024],
}
impl Default for Program {
    fn default() -> Self {
        Self { words: [0; 1024] }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Particle {
    pub position: [f32; 3],
    pub previous: [f32; 3],
    pub velocity: [f32; 3],
    pub age: f32,
    pub life: f32,
    pub size: f32,
    pub rotation: f32,
    pub tint: [f32; 4],
    pub attrs: [f32; 4],
}

pub const MAX_OPS: usize = 96;
pub const HEADER: usize = 4;
pub const FORMAT: u32 = 0x31524956; // "VIR1"
pub const BOOL: u32 = 5;
pub type Vec4 = [f32; 4];
/// Rows for event position, normal, velocity, tint, group and source clock.
pub type EventInputs = [Vec4; 6];
const _: () = assert!(core::mem::size_of::<Program>() == 4096);
pub mod op {
    pub const LITERAL: u32 = 1;
    pub const GET: u32 = 2;
    pub const PUT: u32 = 3;
    pub const PARAM: u32 = 4;
    pub const SWIZZLE: u32 = 5;
    pub const PACK: u32 = 6;
    pub const BROADCAST: u32 = 7;
    pub const ADD: u32 = 8;
    pub const SUB: u32 = 9;
    pub const MUL: u32 = 10;
    pub const DIV: u32 = 11;
    pub const MIN: u32 = 12;
    pub const MAX: u32 = 13;
    pub const MIX: u32 = 14;
    pub const CLAMP: u32 = 15;
    pub const NEG: u32 = 16;
    pub const ABS: u32 = 17;
    pub const SATURATE: u32 = 18;
    pub const SQRT: u32 = 19;
    pub const FLOOR: u32 = 20;
    pub const FRACT: u32 = 21;
    pub const CEIL: u32 = 22;
    pub const SIGN: u32 = 23;
    pub const SIN: u32 = 24;
    pub const COS: u32 = 25;
    pub const DOT: u32 = 26;
    pub const LENGTH: u32 = 27;
    pub const NORMALIZE: u32 = 28;
    pub const CROSS: u32 = 29;
    pub const LESS: u32 = 30;
    pub const GREATER: u32 = 31;
    pub const EQ: u32 = 32;
    pub const LE: u32 = 33;
    pub const GE: u32 = 34;
    pub const NE: u32 = 35;
    pub const NOT: u32 = 36;
    pub const AND: u32 = 37;
    pub const OR: u32 = 38;

    pub const SELECT: u32 = 39;
    pub const CURVE: u32 = 40;
    pub const GRADIENT: u32 = 41;
    pub const TEXTURE: u32 = 42;
    pub const FIELD: u32 = 43;
    pub const STEP: u32 = 44;
    pub const SMOOTH: u32 = 45;
}
pub mod field {
    pub const DT: u32 = 0;
    pub const AGE: u32 = 1;
    pub const LIFE: u32 = 2;
    pub const NORMALIZED: u32 = 3;
    pub const ORDINAL: u32 = 4;
    pub const POSITION: u32 = 5;
    pub const PREVIOUS: u32 = 6;
    pub const VELOCITY: u32 = 7;
    pub const SIZE: u32 = 8;
    pub const ROTATION: u32 = 9;
    pub const TINT: u32 = 10;
    pub const BIRTH_RANDOM: u32 = 11;
    pub const CUSTOM: u32 = 16;
    pub const EVENT_POSITION: u32 = 20;
    pub const EVENT_NORMAL: u32 = 21;
    pub const EVENT_VELOCITY: u32 = 22;
    pub const EVENT_TINT: u32 = 23;
    pub const EVENT_KIND: u32 = 24;
    pub const EVENT_INDEX: u32 = 25;
    pub const EVENT_COUNT: u32 = 26;
    pub const EVENT_PARENT: u32 = 27;
    pub const EVENT_TICK: u32 = 28;
    pub const EVENT_ORDINAL: u32 = 29;
}
/// Each instruction yields a register with one to four floating lanes or
/// a boolean. The next two words store four source registers and the
/// literal/table length. Unused fields are always zero in compiled data.
#[derive(Clone, Copy)]
pub struct Inst<'a> {
    pub op: u32,
    pub ty: u32,
    pub arg: u32,
    pub ids: [usize; 4],
    pub payload: &'a [u32],
}
pub fn decode<'a>(program: &'a Program, pc: &mut usize) -> Option<Inst<'a>> {
    let code = &program.words;
    let header = code.get(*pc..)?.get(..3)?;
    let end = *pc + 3 + header[2].min(1025) as usize;
    let payload = code.get(*pc + 3..end)?;
    *pc = end;
    Some(Inst {
        op: header[0] & 255,
        ty: header[0] >> 8 & 255,
        arg: header[0] >> 16,
        ids: header[1].to_le_bytes().map(usize::from),
        payload,
    })
}
pub const fn lanes(ty: u32) -> usize {
    if ty == BOOL { 1 } else { ty as usize }
}
#[inline]
fn f(v: u32) -> f32 {
    f32::from_bits(v)
}

fn attr(arg: u32, ty: u32, write: bool) -> bool {
    use field::*;
    match arg {
        DT | AGE | NORMALIZED | ORDINAL => !write && ty == 1,
        LIFE | SIZE | ROTATION => ty == 1,
        PREVIOUS => !write && ty == 3,
        BIRTH_RANDOM => !write && ty == 4,
        POSITION | VELOCITY => ty == 3,
        TINT => ty == 4,
        CUSTOM..=19 => arg - CUSTOM + lanes(ty) as u32 <= 4,
        EVENT_POSITION..=EVENT_VELOCITY => !write && ty == 3,
        EVENT_TINT => !write && ty == 4,
        EVENT_KIND..=EVENT_ORDINAL => !write && ty == 1,
        _ => false,
    }
}
pub fn validate(program: &Program) -> bool {
    validate_inputs(program,&mut false)
}
/// Validate the full instruction stream and classify its context once
/// per program, even if several emitters reference the same program.
pub fn validate_inputs(program:&Program, event:&mut bool)->bool {
    use op::*;
    *event=false;
    let w = &program.words;
    let count = w[1] as usize;
    if w[0] != FORMAT
        || !(1..=MAX_OPS).contains(&count)
        || w[2] as usize > w.len()
        || !(1..=12).contains(&w[3])
    {
        return false;
    }
    let mut types = [0u32; MAX_OPS];
    let mut pc = HEADER;
    let mut written = 0u32;
    let mut outputs = 0;
    for i in 0..count {
        let Some(ins) = decode(program, &mut pc) else {
            return false;
        };
        let Inst {
            op,
            ty,
            arg,
            ids,
            payload: data,
        } = ins;
        if !(1..=BOOL).contains(&ty) || ids.iter().any(|&v| v >= MAX_OPS) {
            return false;
        }
        let n = lanes(ty);
        let [a, b, c, _] = ids.map(|id| types[id]);
        let numeric = ty <= 4;
        if !matches!(
            op,
            LITERAL | PARAM | PUT | CURVE | GRADIENT | TEXTURE | FIELD
        ) && !data.is_empty()
        {
            return false;
        }
        if !matches!(
            op,
            GET | PUT | PARAM | SWIZZLE | CURVE | GRADIENT | TEXTURE | FIELD | DOT | LENGTH
        ) && arg != 0
        {
            return false;
        }
        if !data.iter().all(|&v| f(v).is_finite()) {
            return false;
        }
        let valid = match op {
            LITERAL | PARAM => {
                data.len() == n && arg < 16 && (numeric || f(data[0]) == 1. || f(data[0]) == 0.)
            }
            GET => {
                *event |= arg>=field::EVENT_POSITION;
                attr(arg, ty, false)
            },

            PUT => {
                if !attr(arg, ty, true) || a != ty || data.len() != 2 * n {
                    return false;
                }
                let mask = if arg >= field::CUSTOM {
                    ((1u32 << n) - 1) << arg
                } else {
                    1u32 << arg
                };
                if written & mask != 0 {
                    return false;
                }
                written |= mask;
                outputs += 1;
                (0..n).all(|k| f(data[k]) <= f(data[n + k]))
            }
            SWIZZLE => numeric && (2..=4).contains(&a) && (0..n).all(|k| (arg >> (2 * k) & 3) < a),
            PACK => numeric && (2..=4).contains(&ty) && ids[..n].iter().all(|&v| types[v] == 1),
            BROADCAST => a == 1 && (2..=4).contains(&ty),
            ADD | SUB | MUL | DIV | MIN | MAX | STEP => numeric && a == ty && b == ty,
            MIX | CLAMP | SMOOTH => numeric && a == ty && b == ty && c == ty,
            NEG | ABS | SATURATE | SQRT | FLOOR | FRACT | CEIL | SIGN | SIN | COS => {
                numeric && a == ty
            }
            DOT => ty == 1 && a == arg && a == b && (2..=4).contains(&a),
            LENGTH => ty == 1 && a == arg && (2..=4).contains(&a),
            NORMALIZE => a == ty && (2..=4).contains(&a),
            CROSS => ty == 3 && a == 3 && b == 3,
            LESS | GREATER | LE | GE => ty == BOOL && a == 1 && b == 1,
            EQ | NE => ty == BOOL && (a == 1 || a == BOOL) && b == a,
            NOT => ty == BOOL && a == BOOL,
            AND | OR => ty == BOOL && a == BOOL && b == BOOL,
            SELECT => a == BOOL && b == ty && c == ty,

            CURVE | GRADIENT => {
                let stride = n + 1;
                let count = data.len() / stride;
                arg < 6
                    && a == 1
                    && ty == if op == CURVE { 1 } else { 4 }
                    && (2..=16).contains(&count)
                    && count * stride == data.len()
                    && (1..count).all(|j| f(data[j * stride]) > f(data[(j - 1) * stride]))
            }
            TEXTURE | FIELD => {
                if data.len() < 3 || arg > 1 {
                    return false;
                }
                let dims = [data[0], data[1], data[2]].map(f);
                if !dims
                    .iter()
                    .all(|&x| x >= 1. && x <= 64. && x as u32 as f32 == x)
                {
                    return false;
                }
                let cells = (dims[0] * dims[1] * dims[2]) as usize;
                cells <= 128
                    && data.len() == 3 + n * cells
                    && if op == TEXTURE {
                        a == 2 && ty == 4 && dims[2] == 1.
                    } else {
                        a == 3 && ty == 3
                    }
            }
            _ => false,
        };
        if !valid {
            return false;
        }
        types[i] = ty;
    }
    outputs == w[3] && pc == w[2] as usize
}

fn floor(x: f32) -> f32 {
    if x.abs() >= 8_388_608. {
        return x;
    }
    let y = x as i32 as f32;
    if y > x { y - 1. } else { y }
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn root(x: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    // Exponent estimate and four Newton refinements. No libm imports in the guest.
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..4 {
        y = (y + x / y) * 0.5
    }
    y
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn sine(x: f32) -> f32 {
    use core::f32::consts::{FRAC_PI_2, PI, TAU};
    let mut t = x - TAU * floor(x / TAU + 0.5);
    if t > FRAC_PI_2 {
        t = PI - t
    } else if t < -FRAC_PI_2 {
        t = -PI - t
    }

    let a = t * t;
    t * (1.
        + a * (-1. / 6. + a * (1. / 120. + a * (-1. / 5040. + a * (1. / 362880. - a / 39916800.)))))
}
fn divide(x: f32, y: f32) -> f32 {
    if y.abs() < 1e-12 { 0. } else { x / y }
}
fn mix(x: f32, y: f32, t: f32) -> f32 {
    x + (y - x) * t
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn curve(ins: Inst<'_>, mut x: f32) -> Vec4 {
    let data = ins.payload;
    let n = lanes(ins.ty);
    let stride = n + 1;
    let count = data.len() / stride;
    let (lo, hi) = (f(data[0]), f(data[(count - 1) * stride]));
    if ins.arg >= 2 {
        let a = (x - lo) / (hi - lo);
        let r = if ins.arg >= 4 {
            1. - ((a - 2. * floor(a * 0.5)) - 1.).abs()
        } else {
            a - floor(a)
        };
        x = mix(lo, hi, r)
    }
    let mut i = 0;
    while i + 1 < count && x >= f(data[(i + 1) * stride]) {
        i += 1
    }
    let a = i * stride;
    let b = if ins.arg & 1 != 0 || i + 1 == count {
        a
    } else {
        a + stride
    };
    let u = if a == b {
        0.
    } else {
        ((x - f(data[a])) / (f(data[b]) - f(data[a]))).clamp(0., 1.)
    };
    let mut out = [0.; 4];
    for k in 0..n {
        out[k] = mix(f(data[a + k + 1]), f(data[b + k + 1]), u)
    }
    out
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn grid(ins: Inst<'_>, coord: Vec4) -> Vec4 {
    let data = ins.payload;
    let n = lanes(ins.ty);
    let dims = [data[0], data[1], data[2]].map(|v| f(v) as usize);
    let mut lo = [0usize; 3];
    let mut hi = lo;
    let mut frac = [0.; 3];

    for i in 0..3 {
        let q = coord[i].clamp(0., 1.) * (dims[i] - 1) as f32;
        let k = (q + if ins.arg == 1 { 0.5 } else { 0. }) as usize;
        lo[i] = k.min(dims[i] - 1);
        hi[i] = (lo[i] + 1).min(dims[i] - 1);
        frac[i] = if ins.arg == 1 { 0. } else { q - lo[i] as f32 };
    }
    let mut out = [0.; 4];
    for k in 0..n {
        let row = |y, z| {
            let base = 3 + k + n * dims[0] * (y + dims[1] * z);
            mix(
                f(data[base + n * lo[0]]),
                f(data[base + n * hi[0]]),
                frac[0],
            )
        };
        let plane = |z| mix(row(lo[1], z), row(hi[1], z), frac[1]);
        out[k] = mix(plane(lo[2]), plane(hi[2]), frac[2])
    }
    out
}
fn vec3(a: [f32; 3]) -> Vec4 {
    [a[0], a[1], a[2], 0.]
}
fn triple(a: Vec4) -> [f32; 3] {
    [a[0], a[1], a[2]]
}
fn scalar(a: f32) -> Vec4 {
    [a, 0., 0., 0.]
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn get(p: &Particle, ins: Inst<'_>, dt: f32, ordinal: u32) -> Vec4 {
    use field::*;
    match ins.arg {
        DT => scalar(dt),
        AGE => scalar(p.age),
        LIFE => scalar(p.life),
        NORMALIZED => scalar(divide(p.age, p.life).clamp(0., 1.)),
        ORDINAL => scalar((ordinal & 0xffffff) as f32),
        POSITION => vec3(p.position),
        PREVIOUS => vec3(p.previous),
        VELOCITY => vec3(p.velocity),
        SIZE => scalar(p.size),
        ROTATION => scalar(p.rotation),
        TINT => p.tint,

        _ => {
            let start = (ins.arg - CUSTOM) as usize;
            let mut out = [0.; 4];
            let n = lanes(ins.ty);
            out[..n].copy_from_slice(&p.attrs[start..start + n]);
            out
        }
    }
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn put(p: &mut Particle, ins: Inst<'_>, mut v: Vec4) -> Vec4 {
    use field::*;
    let n = lanes(ins.ty);
    for k in 0..n {
        v[k] = v[k].clamp(f(ins.payload[k]), f(ins.payload[k + n]))
    }
    match ins.arg {
        LIFE => p.life = v[0],
        POSITION => p.position = triple(v),
        VELOCITY => p.velocity = triple(v),
        SIZE => p.size = v[0],
        ROTATION => p.rotation = v[0],
        TINT => p.tint = v,
        _ => {
            let start = (ins.arg - CUSTOM) as usize;
            p.attrs[start..start + n].copy_from_slice(&v[..n])
        }
    }
    v
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn dot(a: Vec4, b: Vec4, n: usize) -> f32 {
    let mut sum = 0.;
    for k in 0..n {
        sum += a[k] * b[k]
    }
    sum
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn math(op: u32, x: f32, y: f32, z: f32) -> f32 {
    use op::*;
    match op {
        MIN => x.min(y),
        MAX => x.max(y),
        MIX => mix(x, y, z),
        CLAMP => x.max(y).min(z),
        STEP => (y >= x) as u8 as f32,
        SMOOTH => {
            let t = divide(z - x, y - x).clamp(0., 1.);
            t * t * (3. - 2. * t)
        }
        NEG => -x,
        ABS => x.abs(),
        SATURATE => x.clamp(0., 1.),
        SQRT => root(x),
        FLOOR => floor(x),
        FRACT => x - floor(x),
        CEIL => -floor(-x),
        SIGN => {
            if x > 0. {
                1.
            } else if x < 0. {
                -1.
            } else {
                0.
            }
        }

        SIN => sine(x),
        COS => sine(x + core::f32::consts::FRAC_PI_2),
        _ => u8::from(match op {
            LESS => x < y,
            GREATER => x > y,
            EQ => x == y,
            NE => x != y,
            LE => x <= y,
            GE => x >= y,
            AND => x != 0. && y != 0.,
            OR => x != 0. || y != 0.,
            NOT => x == 0.,
            _ => false,
        }) as f32,
    }
}
/// Evaluate a standalone module. Reject malformed input transactionally.
pub fn evaluate(program: &Program, p: &mut Particle, dt: f32) -> bool {
    validate(program) && evaluate_bound(program, p, dt, 0, &[])
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn load(ins: Inst<'_>, params: &[Vec4]) -> Vec4 {
    use op::*;
    let Inst {
        op,
        arg,
        payload: data,
        ..
    } = ins;
    let n = lanes(ins.ty);
    let mut v = [0.; 4];
    if let Some(param) = params.get(arg as usize).filter(|_| op == PARAM) {
        v[..n].copy_from_slice(&param[..n]);
    } else {
        for k in 0..n {
            v[k] = f(data[k])
        }
    }
    v
}
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn extended(ins: Inst<'_>, regs: &[Vec4; MAX_OPS]) -> Vec4 {
    use op::*;
    let Inst {
        op, ty, arg, ids, ..
    } = ins;
    let [x, y, z, _] = ids;
    let [a, b, c] = [regs[x], regs[y], regs[z]];
    let n = lanes(ty);
    match op {
        SWIZZLE => core::array::from_fn(|k| a[(arg as usize >> (2 * k)) & 3]),
        PACK => ids.map(|v| regs[v][0]),

        DOT => scalar(dot(a, b, arg as usize)),
        LENGTH => scalar(root(dot(a, a, arg as usize))),
        NORMALIZE => {
            let norm = root(dot(a, a, n));
            a.map(|x| divide(x, norm))
        }
        CROSS => [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
            0.,
        ],
        SELECT => {
            if a[0] != 0. {
                b
            } else {
                c
            }
        }
        CURVE | GRADIENT => curve(ins, a[0]),
        TEXTURE | FIELD => grid(ins, a),
        _ => {
            let mut out = [0.; 4];
            for k in 0..n {
                out[k] = math(op, a[k], b[k], c[k]);
            }
            out
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn arithmetic(op: u32, a: Vec4, b: Vec4, n: usize) -> Vec4 {
    use op::*;
    let mut out = [0.; 4];
    for k in 0..n {
        out[k] = match op {
            ADD => a[k] + b[k],
            SUB => a[k] - b[k],
            MUL => a[k] * b[k],
            DIV => divide(a[k], b[k]),
            _ => unreachable!(),
        };
    }
    out
}
/// Fast path for plans validated at activation. All GET instructions see
/// the incoming snapshot. PUT targets the private candidate, committed once.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn evaluate_bound(
    program: &Program,
    p: &mut Particle,
    dt: f32,
    ordinal: u32,
    params: &[Vec4],
) -> bool {
    evaluate_row(program, p, dt, ordinal, params, [0.;4])
}

/// The four independent values are derived outside the interpreter, once
/// per birth and local step. They never advance a shared random cursor.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn evaluate_row(
    program: &Program,
    p: &mut Particle,
    dt: f32,
    ordinal: u32,
    params: &[Vec4],
    birth_random: Vec4,
) -> bool {
    evaluate_input(program,p,dt,ordinal,params,birth_random,None)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub fn evaluate_input(
    program: &Program,
    p: &mut Particle,
    dt: f32,
    ordinal: u32,
    params: &[Vec4],
    birth_random: Vec4,
    event: Option<&EventInputs>,
) -> bool {
    use op::*;
    if program.words[0] != FORMAT || !dt.is_finite() || dt < 0. {
        return false;
    }
    let mut pc = HEADER;
    let mut regs = [[0.; 4]; MAX_OPS];
    let mut candidate = *p;
    for i in 0..program.words[1] as usize {
        let Some(ins) = decode(program, &mut pc) else {
            return false;
        };
        let n = lanes(ins.ty);
        let v = match ins.op {
            LITERAL | PARAM => load(ins, params),
            GET if ins.arg == field::BIRTH_RANDOM => birth_random,
            GET if ins.arg >= field::EVENT_POSITION => {
                let Some(input)=event else {return false};
                if ins.arg<=field::EVENT_TINT {
                    input[(ins.arg-field::EVENT_POSITION) as usize]
                }else{
                    let i=(ins.arg-field::EVENT_KIND) as usize;
                    scalar(input[4+i/4][i%4])
                }
            }
            GET => get(p, ins, dt, ordinal),
            PUT => put(&mut candidate, ins, regs[ins.ids[0]]),
            BROADCAST => [regs[ins.ids[0]][0]; 4],
            ADD | SUB | MUL | DIV => arithmetic(ins.op, regs[ins.ids[0]], regs[ins.ids[1]], n),
            _ => extended(ins, &regs),
        };
        if v[..n].iter().any(|x| !x.is_finite()) {
            return false;
        }
        regs[i] = v;
    }
    *p = candidate;
    true
}
