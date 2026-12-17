//! Guard the layout before evaluating a user-provided configuration. The
//! authoring compiler is responsible for field-oriented diagnostics.
use super::*;
use plan::op;

pub(super) fn arity(kind: u32) -> usize {
    if kind >= 4 { 4 } else { 1 }
}
pub(super) fn acceptable(p: &plan::Param, x: Vec4) -> bool {
    let ok = match p.kind {
        0 | 4 | 5 => true,
        1 | 3 => x[0] == x[0] as i32 as f32,
        2 => x[0] == 0. || x[0] == 1.,
        _ => false,
    };
    ok && finite(x) && (0..arity(p.kind)).all(|j| p.min[j] <= x[j] && x[j] <= p.max[j])
}
pub fn valid(p: &Plan) -> bool {
    if p.version() == 0
        || p.emitter_count == 0
        || p.emitter_count as usize > EMITTERS
        || p.param_count > 16
        || p.curve_count > 32
        || p.program_count > 8
    {
        return false;
    }
    for (i, d) in p.params[..p.param_count as usize].iter().enumerate() {
        if !p.members[..p.emitter_count as usize].contains(&p.param_members[i]) || d.key == 0
            || p.params[..i].iter().any(|prev| prev.key == d.key)
            || !finite(d.min)
            || !finite(d.max)
            || !acceptable(d, d.default)
            || !d.smooth.is_finite()
            || d.smooth < 0.
            || d.binding > 5
            || d.binding != 0 && d.kind != if d.binding == 4 {4} else {0}
        {
            return false;
        }
    }
    for c in &p.curves[..p.curve_count as usize] {
        if c.count == 0 || c.count > 16 || c.mode > 7 {
            return false;
        }
        for j in 0..c.count as usize {
            if !c.x[j].is_finite() || (j > 0 && c.x[j - 1] >= c.x[j]) || !finite(c.y[j]) {
                return false;
            }
        }
    }
    if !p.programs[..p.program_count as usize]
        .iter()
        .all(ir::validate)
    {
        return false;
    }
    let mut reach = [0u32; EMITTERS];
    let mut outputs = [signals::Outputs::default(); 8];
    let mut native=false;
    let mut named = false;
    for (i, e) in emitters(p).iter().enumerate() {
        let light=p.lights[i];
        if e.flags & plan::NATIVE_LIGHT != 0 {
            native=true;
            if e.render & 16 == 0 || !(0.0..=200000.).contains(&light.lumens)
                || !(0.1..=100.).contains(&light.radius)
                || !(0.0..=4.).contains(&light.scattering) {return false}
        }else if light!=plan::NativeLight::default(){return false}
        let owner = p.members[i];
        if (owner == 0) != (p.members[0] == 0)
             || (owner != 0 && p.emitter_salts[i] == 0)
             || p.members[..i].iter().enumerate().any(|(j,k)| *k==owner && (p.member_seeds[j]!=p.member_seeds[i] ||
                  (p.emitters[j].flags ^ e.flags) & (plan::FIXED_SEED|plan::FIXED_QUALITY)!=0)) {
            return false;
        }
        let linked = |index:u32| index == 0 || index <= p.param_count && p.param_members[index as usize-1]==owner;
        let fallback=e.render>>16;
        if fallback!=0{
            let trail=e.flags>>24;
            if !matches!(fallback&63,1|4)||fallback & BREAK !=0||fallback>>12>5
                || ((e.flags>>5)&3)>2|| ((e.flags>>16)&255)>100
                || !(1..=100).contains(&trail)||trail<100 && fallback&4==0 {return false}
        }else if e.flags&(0xffff_0000|0x60)!=0{return false}
        let scale_slot = (e.flags >> 8) & 255;
        if ![scale_slot,e.rate_param,e.width_param,e.tint_param].into_iter().all(linked){return false}
        if scale_slot > p.param_count
            || scale_slot != 0 && p.params[scale_slot as usize - 1].kind > 1
        {
            return false;
        }
        if e.key == 0
            || e.capacity == 0
            || e.first >= SLOTS as u32
            || e.capacity > SLOTS as u32 - e.first
            || e.point_count > 32
            || e.shape > 8
            || e.burst_count > 8
            || e.event_count > 8
            || e.module_count > 16
            || e.rate_param > p.param_count
            || e.width_param > p.param_count
            || e.tint_param > p.param_count
            || !finite(e.a)
            || !finite(e.b)
            || !finite(e.velocity)
            || !finite(e.spread)
            || !finite(e.attributes)
            || !finite(e.tint)
            || !finite([
                e.life,
                e.per_metre,
                e.radius,
                e.rate,
                e.teleport,
                e.inherit,
                e.width,
                e.stretch,
            ])
            || e.life <= 0.
            || e.rate < 0.
            || e.per_metre < 0.
            || e.radius < 0.
            || e.width < 0.
            || e.stretch < 0.
        {
            return false;
        }
        if p.emitters[..i].iter().any(|r| {
            r.key == e.key || e.first < r.first + r.capacity && r.first < e.first + e.capacity
        }) {
            return false;
        }
        if (e.shape == 6 && e.point_count < 2)
            || (e.shape == 7 && e.point_count == 0)
            || (e.shape == 8 && (e.point_count < 3 || e.point_count % 3 != 0))
        {
            return false;
        }
        for j in 0..e.point_count as usize {
            let point = p.points[i][j];
            if !finite(point)
                || e.shape >= 6 && (point[3] < 0. || j > 0 && point[3] < p.points[i][j - 1][3])
            {
                return false;
            }
        }
        for m in &e.modules[..e.module_count as usize] {
            if !(op::GRAVITY..=op::TEMPERATURE).contains(&m.op)
                || !finite(m.a)
                || !finite(m.b)
                || !linked(m.param)
                || m.curve > p.curve_count
                || (m.op >= op::DRAG_CURVE && m.curve == 0)
            {
                return false;
            }
            if m.op == op::COLLIDE && !collision::valid(m,&p.points[i],e.point_count as usize) {
                return false;
            }
            if m.op == op::CUSTOM && m.mode >= p.program_count {
                return false;
            }
            if m.op == op::FOLLOW && e.point_count < 2 {
                return false;
            }
            if m.op == op::FIELD {
                let dims = [m.b[0], m.b[1], m.b[2]];
                if !dims
                    .iter()
                    .all(|&v| v >= 1. && v <= 32. && v as u32 as f32 == v)
                    || m.a[3] <= 0.
                {
                    return false;
                }
                let count = dims.iter().product::<f32>() as usize;
                let first = m.mode.saturating_sub(1) as usize;
                if m.mode == 0 {
                    // Legacy plans use the shape table itself.
                    if count > e.point_count as usize {return false}
                } else if first < e.point_count as usize || first > 32 || count > 32-first
                    || !p.points[i][first..first+count].iter().all(|v|finite(*v)) {
                    return false;
                }
            }
        }
        for (j, r) in e.events[..e.event_count as usize].iter().enumerate() {
            if r.target >= p.emitter_count || p.members[r.target as usize] != owner || !(1..=256).contains(&r.count) || !r.inherit.is_finite() {
                return false;
            }
            if r.on >= plan::MODULE_EVENT {
                if p.magic != plan::EVENT_MAGIC
                    || r.on != plan::MODULE_EVENT + j as u32
                    || !signals::valid(p, &mut outputs, i, j)
                {
                    return false;
                }
                named = true;
            }
            reach[i] |= 1 << r.target
        }
    }
    // Warshall closure on at most sixteen emitter masks. A self bit means
    // that child events could recur forever after a drain request.
    for k in 0..p.emitter_count as usize {
        for i in 0..p.emitter_count as usize {
            if reach[i] & (1 << k) != 0 {
                reach[i] |= reach[k]
            }
        }
    }
    named == (p.magic == plan::EVENT_MAGIC)
        && native == p.has_lights()
        && p.lights[p.emitter_count as usize..].iter().all(|x|*x==plan::NativeLight::default())
        && !reach.iter().enumerate().any(|(i, r)| r & (1 << i) != 0)
}
