//! Guard the layout before evaluating a user-provided configuration. The
//! authoring compiler is responsible for field-oriented diagnostics.
use super::*;
use plan::op;

pub(super) fn arity(kind: u32) -> usize {
    if matches!(kind,4|5) { 4 } else { 1 }
}
pub(super) fn acceptable(p: &plan::Param, x: Vec4) -> bool {
    let ok = match p.kind {
        0 | 4 | 5 => true,
        1 | 3 | plan::CURVE..=plan::DISTANCE_FIELD => x[0] == x[0] as i32 as f32,
        2 => x[0] == 0. || x[0] == 1.,
        _ => false,
    };
    ok && finite(x) && (0..arity(p.kind)).all(|j| p.min[j] <= x[j] && x[j] <= p.max[j])
}
fn choices(p:&Plan,slot:u32,owner:u32,kind:u32)->Option<usize>{
    if slot==0{return Some(1)}
    if p.magic!=plan::CHOICE_MAGIC||slot>p.param_count{return None}
    let i=slot as usize-1;
    (p.params[i].kind==kind && p.param_members[i]==owner).then(||p.names(i).len())
}
pub fn valid(p: &Plan) -> bool {
    if p.version() == 0
        || p.emitter_count == 0
        || p.emitter_count as usize > EMITTERS
        || p.param_count > 16
        || p.curve_count > plan::CURVES as u32
        || p.program_count > plan::PROGRAMS as u32
    {
        return false;
    }
    let v5=p.magic==plan::CHOICE_MAGIC;
    let mut next=0;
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
        if v5 && plan::named(d.kind){
            let [first,count]=p.choices.ranges[i];
            if first!=next || !(1..=256).contains(&count) || d.min[0]!=0.
                || d.max[0]!=(count-1) as f32 || d.smooth!=0. || d.binding!=0
                || p.names(i).iter().any(|label|label[0]==0){return false}
            next+=count;
        }else if d.kind>=plan::CURVE || (v5 && p.choices.ranges[i]!=[0,0]){return false}
    }
    if v5 && (next==0||p.choices.used!=next){return false}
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
    let mut context=[false;plan::PROGRAMS];
    for (i,program) in p.programs[..p.program_count as usize].iter().enumerate(){
        if !ir::validate_inputs(program,&mut context[i]){return false}
    }
    let mut reach = [0u32; EMITTERS];
    let mut needs_parent = 0u32;
    let mut outputs = [signals::Outputs::default(); plan::PROGRAMS];
    let mut native=false;
    let mut named = false;
    let max_credits = spawn_credits(p);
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
        if ![scale_slot,e.rate_param,e.width_param,e.tint_param,e.shape_scale_param].into_iter().all(linked){return false}
        if scale_slot > p.param_count
            || scale_slot != 0 && p.params[scale_slot as usize - 1].kind > 1
            || e.shape_scale_param != 0 && (p.params[e.shape_scale_param as usize - 1].kind > 3
                || p.params[e.shape_scale_param as usize - 1].min[0] < 0.)
        {
            return false;
        }
        if e.key == 0
            || e.capacity == 0
            || e.first >= plan::MAX_SLOTS
            || e.capacity > plan::MAX_SLOTS - e.first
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
                e.shape_scale,
                e.soft_fade_distance,
            ])
            || e.life <= 0.
            || e.rate < 0.
            || e.per_metre < 0.
            || e.radius < 0.
            || e.width < 0.
            || e.stretch < 0.
            || e.shape_scale < 0.
            || e.soft_fade_distance < 0.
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
        let shape_slot=if v5{p.choices.shapes[i]}else{0};
        if shape_slot!=0 && e.shape<6{return false}
        let Some(shape_count)=choices(p,shape_slot,owner,e.shape+2) else{return false};
        let shape_end=shape_count*e.point_count as usize;
        if shape_end>32{return false}
        for j in 0..shape_end {
            let point = p.points[i][j];
            if !finite(point)
                || e.shape >= 6 && (point[3] < 0. || j%e.point_count as usize>0 && point[3] < p.points[i][j - 1][3])
            {
                return false;
            }
        }
        let mut in_birth = false;
        let mut charge = 0;
        for (j,m) in e.modules[..e.module_count as usize].iter().enumerate() {
            if op::initializer(m.op) {
                if m.op==op::RESPONSE {
                    if e.rate!=0. || e.per_metre!=0. || e.burst_count!=0 {return false}
                    needs_parent |= 1<<i;
                }
                if e.modules[..j].iter().any(|prior|op::initializer(prior.op) && prior.param==m.param){return false}
                if m.mode>=p.program_count{return false}
                charge+=8+p.programs[m.mode as usize].words[1];
                if charge>max_credits{return false}
                in_birth=true;
            }else if in_birth{return false}
            if !(op::GRAVITY..=op::INSTANCE_ORBIT).contains(&m.op)
                || !finite(m.a)
                || !finite(m.b)
                || if op::initializer(m.op) { m.param==0 || m.curve!=0 } else { !linked(m.param) }
                || m.curve > p.curve_count
                || ((op::DRAG_CURVE..=op::TEMPERATURE).contains(&m.op) && m.curve == 0)
            {
                return false;
            }
            if m.op>=op::INSTANCE_GRAVITY {
                if m.mode!=0 || m.curve!=0 { return false }
                if matches!(m.op,op::INSTANCE_ORBIT|op::INSTANCE_VORTEX)
                    && dot(xyz(m.b),xyz(m.b))<=1e-16 { return false }
            }
            if v5 && m.curve!=0{
                let k=m.curve as usize-1;
                let kind=if m.op==op::COLOR{plan::GRADIENT}else{plan::CURVE};
                let Some(count)=choices(p,p.choices.curves[k],owner,kind) else{return false};
                if k+count>p.curve_count as usize{return false}
            }
            if m.op == op::COLLIDE {
                if !collision::valid(m,&p.points[i],shape_end){return false}
                if v5 && m.mode&plan::SDF!=0 {
                    let first=((m.mode>>plan::GRID_SHIFT)&31) as usize;
                    let Some(count)=choices(p,p.choices.fields[i][first],owner,plan::DISTANCE_FIELD) else{return false};
                    let dims=p.points[i][first];
                    let stride=1+((dims[0]*dims[1]*dims[2]) as usize).div_ceil(4);
                    if first+stride*count>32{return false}
                    for index in 1..count{
                        let mut sample=*m;
                        sample.mode+=(index as u32*stride as u32)<<plan::GRID_SHIFT;
                        if p.points[i][first+index*stride]!=dims || !collision::valid(&sample,&p.points[i],shape_end){return false}
                    }
                }
            }
            if matches!(m.op,op::CUSTOM|op::BIRTH) && (m.mode >= p.program_count || context[m.mode as usize]) {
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
                } else if first < shape_end || first > 32 || count > 32-first
                    || !p.points[i][first..first+count].iter().all(|v|finite(*v)) {
                    return false;
                }
                if v5 {
                    let Some(total)=choices(p,p.choices.fields[i][first],owner,plan::VECTOR_FIELD) else{return false};
                    if first+count*total>32||!p.points[i][first..first+count*total].iter().all(|v|finite(*v)){return false}
                }
            }
        }
        for (j, r) in e.events[..e.event_count as usize].iter().enumerate() {
            if r.target >= p.emitter_count || p.members[r.target as usize] != owner || !(1..=256).contains(&r.count) || !r.inherit.is_finite() {
                return false;
            }
            if r.on >= plan::MODULE_EVENT {
                if !matches!(p.magic,plan::EVENT_MAGIC|plan::CHOICE_MAGIC)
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
    if needs_parent & !reach.iter().fold(0,|a,&mask|a|mask)!=0{return false}
    for k in 0..p.emitter_count as usize {
        for i in 0..p.emitter_count as usize {
            if reach[i] & (1 << k) != 0 {
                reach[i] |= reach[k]
            }
        }
    }
    named == p.has_events()
        && native == p.has_lights()
        && p.lights[p.emitter_count as usize..].iter().all(|x|*x==plan::NativeLight::default())
        && !reach.iter().enumerate().any(|(i, r)| r & (1 << i) != 0)
}
