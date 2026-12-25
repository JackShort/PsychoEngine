//! What a probe may light, tested on the GPU with the shaders' own functions:
//! a probe in a closed room reaches every corner of it and nothing past a wall,
//! and one over a roof nothing below it, also near the roof's edge.
//! And what a point reads from the three grids together.
use super::field::Field;
use crate::gpu::{buf, empty, group, upload};
use glam::{Vec3, Vec4, vec3};
use std::task::{Context, Poll, Waker};
use wgpu::{self as w, BufferUsages as B};

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// The source between two marks.
fn part<'a>(source: &'a str, from: &str, to: &str) -> &'a str {
    let start = source.find(from).unwrap();
    &source[start..start + source[start..].find(to).unwrap()]
}

/// Run `main` once and read the first `count` numbers it wrote at binding 0.
fn run(d: &w::Device, q: &w::Queue, source: String, inputs: &[w::BindGroupEntry], count: usize) -> Vec<f32> {
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("probe light test"),
        source: w::ShaderSource::Wgsl(source.into()),
    });
    let pipe = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bytes = count * 4;
    let (out, back) = (empty(d, "out", B::STORAGE | B::COPY_SRC, bytes), empty(d, "back", B::MAP_READ | B::COPY_DST, bytes));
    let entries = [&[buf(0, &out)], inputs].concat();
    let bind = group(d, &pipe, &entries);
    let mut e = d.create_command_encoder(&Default::default());
    {
        let mut pass = e.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    e.copy_buffer_to_buffer(&out, 0, &back, 0, bytes as u64);
    q.submit([e.finish()]);
    back.map_async(w::MapMode::Read, .., |r| r.unwrap());
    d.poll(w::PollType::wait_indefinitely()).unwrap();
    bytemuck::pod_collect_to_vec(&back.get_mapped_range(..).unwrap())
}

/// The light that points with an upward normal read around `focus`, where
/// every probe of a level holds the same light and sees `reach` metres.
/// The sky's own estimate is 9, so that any use of it shows.
fn read(d: &w::Device, q: &w::Queue, focus: Vec3, levels: [(f32, f32); 3], points: &[Vec3]) -> Vec<f32> {
    let mut field = Field::new(false);
    field.follow(focus);
    let half = |a: f32, b: f32| u32::from(half::f16::from_f32(a).to_bits()) | u32::from(half::f16::from_f32(b).to_bits()) << 16;
    let mut probes: Vec<[u32; 16]> = vec![];
    let mut frame: Vec<Vec4> = vec![];
    let mut reach: Vec<Vec4> = vec![];
    for (k, level) in field.levels.iter().enumerate() {
        let (light, sees) = levels[k];
        let size = glam::ivec3(level.dims[0] as i32, level.dims[1] as i32, level.dims[2] as i32);
        for i in 0..level.dims[3] as i32 {
            let slot = glam::ivec3(i % size.x, i / (size.x * size.z), i / size.x % size.z);
            let p = level.place(field.first[k] + (slot - field.first[k]).rem_euclid(size));
            let (mean, square) = (half(sees, sees), half(sees * sees, sees * sees));
            let (l, none) = (half(light, light), 0);
            probes.push([
                p.x.to_bits(), p.y.to_bits(), p.z.to_bits(), 1,
                l, half(light, 0.), none, none,
                none, none, mean, mean,
                mean, square, square, square,
            ]);
        }
        frame.push(level.place(field.first[k]).extend(level.step.x));
        reach.push(level.centre(focus).extend(level.fade));
    }
    frame.push(Vec4::new(field.levels[0].step.y, field.levels[1].step.y, field.levels[2].step.y, 0.));
    frame.extend(reach);
    let mut words: Vec<u32> = bytemuck::cast_slice(&frame).to_vec();
    for level in &field.levels {
        words.extend(level.dims);
    }
    for (k, level) in field.levels.iter().enumerate() {
        let size = glam::ivec3(level.dims[0] as i32, level.dims[1] as i32, level.dims[2] as i32);
        let s = field.first[k].rem_euclid(size);
        words.extend([s.x as u32, s.y as u32, s.z as u32, 0]);
    }
    words.extend([0; 4]);
    let global = include_str!("../shaders/global.wgsl");
    let light = include_str!("../shaders/light.wgsl");
    let lookup = &light[light.find("var<private> grid_before").unwrap()..];
    let end = lookup.find("fn indirect(").unwrap();
    let end = end + lookup[end..].find("\n}\n").unwrap() + 3;
    let source = [
        "struct Frame{grid0:vec4f,grid1:vec4f,grid2:vec4f,grid_params:vec4f,grid_reach:array<vec4f,3>,dims0:vec4u,dims1:vec4u,dims2:vec4u,grid_shift:array<vec4u,3>,settings:vec4u}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
@group(0) @binding(1) var<storage,read> f:Frame;
@group(0) @binding(2) var<storage,read> field:array<Probe>;
@group(0) @binding(3) var<storage,read> points:array<vec4f>;
fn sq(x:f32)->f32{return x*x;}
fn sat(x:f32)->f32{return clamp(x,0.,1.);}
fn environment_diffuse(n:vec3f)->vec3f{return vec3f(9.);}
",
        part(light, "struct Probe {", "@group"),
        part(light, "fn probe_pos(", "fn probe_pack_pos("),
        part(global, "fn grid_dims(", "fn rgb("),
        // The frame before is only for the update of the probes.
        &lookup[..end].replace("f.grid_old[level]", "vec4f(0.)"),
        "@compute @workgroup_size(1) fn main(){
    for(var i=0u;i<arrayLength(&points);i++){out[i]=indirect(points[i].xyz,vec3f(0.,1.,0.)).x;}
}",
    ]
    .concat();
    let rows: Vec<Vec4> = points.iter().map(|p| p.extend(0.)).collect();
    let (f, probes, rows) = (upload(d, "frame", B::STORAGE, &words), upload(d, "probes", B::STORAGE, &probes), upload(d, "points", B::STORAGE, &rows));
    run(d, q, source, &[buf(1, &f), buf(2, &probes), buf(3, &rows)], points.len())
}

#[test]
fn light_on_open_ground_has_no_edge_where_the_probes_end() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let focus = vec3(103., 7., -41.);
    // Out to a kilometre, level, up a mountain and down into a valley.
    let points: Vec<Vec3> = (0..300)
        .map(|i| {
            let far = i as f32 * 3.4;
            focus + vec3(far * 0.8, [-1.5, far * 0.5, -far * 0.4][i % 3], far * 0.6)
        })
        .collect();
    for (p, light) in points.iter().zip(read(&d, &q, focus, [(0.2, 20.); 3], &points)) {
        assert!((light - 0.2).abs() < 0.004, "{light} at {:?} from the focus", *p - focus);
    }
}

#[test]
fn the_floor_of_a_room_in_a_hole_reads_the_probes_that_see_it() {
    let Some((d, q)) = crate::test_card::device() else { return };
    // The camera looks at the air 8 m above the floor. The wide probes all
    // stand outside in bright light and see none of the room.
    let focus = vec3(24., -3., 14.5);
    let points: Vec<Vec3> = (0..49).map(|i| vec3(21. + (i % 7) as f32, focus.y - 8., 12. + (i / 7) as f32)).collect();
    for light in read(&d, &q, focus, [(0.2, 20.), (0.2, 20.), (5., 0.05)], &points) {
        assert!((light - 0.2).abs() < 0.02, "{light}");
    }
}

#[test]
fn level_ground_under_a_bright_horizon_gets_the_light_that_falls_on_it() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let light = include_str!("../shaders/light.wgsl");
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        part(light, "struct Probe {", "@group"),
        part(light, "fn probe_balance(", "// `kind` is"),
        "fn sat(x:f32)->f32{return clamp(x,0.,1.);}\n",
        part(light, "fn grid_dir(", "
}
"),
        "
}
",
        part(trace, "fn probe_ray(", "fn probe_weights("),
        "const TAU=6.2831853;
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
fn sky(way:u32,r:vec3f)->f32{
    if way==0u{return select(.9,1.+2.5*exp(-4.*r.y),r.y>0.);}
    if way==1u{return 1.;}
    return select(.1,40.,r.y>.9);
}
@compute @workgroup_size(1) fn main(){
    let normals=array(vec3f(0.,1.,0.),vec3f(.5,.8660254,0.),vec3f(1.,0.,0.),vec3f(0.,-1.,0.));
    for(var way=0u;way<3u;way++){
        var mean=0.;var x=0.;var y=0.;var high=0.;
        var exact=vec4f(0.);
        for(var j=0u;j<4000u;j++){
            let r=probe_ray(j,4000u,.5,0.);
            let c=sky(way,r)/4000.;
            mean+=c;x+=c*r.x;y+=c*r.y;high+=c*(1.5*r.y*r.y-.5);
            for(var k=0u;k<4u;k++){exact[k]+=4.*c*max(0.,dot(r,normals[k]));}
        }
        var p:Probe;
        p.pos=probe_pack_pos(vec3f(1.,2.,3.),1.,.75,70000u,high/mean);
        p.sh0=vec4u(pack2x16float(vec2f(mean)),pack2x16float(vec2f(mean,0.)),pack2x16float(vec2f(PROBE_SLOPE.x*x)),pack2x16float(vec2f(PROBE_SLOPE.x*x,0.)));
        p.sh1=vec4u(pack2x16float(vec2f(PROBE_SLOPE.y*y)),pack2x16float(vec2f(PROBE_SLOPE.y*y,0.)),0u,0u);
        for(var k=0u;k<4u;k++){
            out[way*8u+k]=grid_dir(p,normals[k]).x;
            out[way*8u+4u+k]=exact[k];
        }
        out[24]=f32(p.pos.w&0xfffffu);
    }
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 25);
    for (way, room) in out[..24].chunks(8).enumerate() {
        let (read, exact) = room.split_at(4);
        // Up, a slope and a wall, then a ceiling.
        let far = if way == 2 { [0.06, 0.06, 0.25] } else { [0.04; 3] };
        for k in 0..3 {
            assert!((read[k] / exact[k] - 1.).abs() < far[k], "{way}: {read:?}, exact {exact:?}");
        }
        assert!(read[3] >= 0. && (way == 2 || read[3] < exact[3] * 1.08), "{way}: {read:?}, exact {exact:?}");
    }
    // The other two fields beside it.
    assert_eq!(out[24] as u32, 1 | 767 << 1 | (70000 % 512) << 11);
}

#[test]
fn a_probe_lights_its_room_up_to_the_corners_and_nothing_past_the_walls() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let light = include_str!("../shaders/light.wgsl");
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        part(light, "struct Probe {", "@group"),
        part(light, "fn probe_visibility(", "fn observed("),
        part(trace, "fn probe_ray(", "@compute"),
        "const TAU=6.2831853;
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
// The distances a probe of the fine grid at `o` keeps: in a room of 16 by 2.9
// by 16 m, or over a roof that ends .6 m beside it, 4.5 m above the ground.
fn seen(o:vec3f,roof:bool)->Probe{
    var a=vec3f(0.);var b=a;var mu=a;var mv=a;var su=a;var sv=a;
    for(var j=0u;j<3000u;j++){
        let r=probe_ray(j,3000u,.5,0.);
        let t=max((vec3f(-8.,0.,-8.)-o)/r,(vec3f(8.,2.9,8.)-o)/r);
        var hit=min(t.x,min(t.y,t.z));
        if roof{
            let top=select(1e9,(3.2-o.y)/r.y,r.y<0.);
            hit=select(select(1e9,(-1.3-o.y)/r.y,r.y<0.),top,o.x+top*r.x>-8.3);
        }
        let depth=min(vec3f(hit),1.5*vec3f(1.22,1.04,1.22));
        let k=probe_weights(r);
        a+=k[0];b+=k[1];mu+=depth*k[0];mv+=depth*k[1];su+=depth*depth*k[0];sv+=depth*depth*k[1];
    }
    mu/=a;su/=a;mv/=b;sv/=b;
    var p:Probe;
    p.sh1=vec4u(0u,0u,pack2x16float(mu.xy),pack2x16float(vec2f(mu.z,mv.x)));
    p.vis=vec4u(pack2x16float(mv.yz),pack2x16float(su.xy),pack2x16float(vec2f(su.z,sv.x)),pack2x16float(sv.yz));
    return p;
}
fn share(p:Probe,o:vec3f,at:vec3f)->f32{let d=at-o;return probe_visibility(p,normalize(d),length(d));}
@compute @workgroup_size(1) fn main(){
    // Lookups lean .14 m off the surface they light.
    let low=vec3f(-7.2,1.4,-7.2);let near=seen(low,false);
    let under=vec3f(.3,2.85,-2.);let high=seen(under,false);
    let above=vec3f(-7.7,3.7,-2.);let over=seen(above,true);
    var least=1.;var past=0.;
    for(var i=0u;i<=8u;i++){for(var j=0u;j<=8u;j++){
        let u=f32(i)/8.;let v=f32(j)/8.;
        // The floor, a wall and their corner within a cell of the probe.
        least=min(least,share(near,low,vec3f(mix(-7.86,-6.2,u),.14,mix(-7.86,-6.2,v))));
        least=min(least,share(near,low,vec3f(-7.86,mix(.14,2.4,u),mix(-7.86,-6.2,v))));
        // The next room, past a wall .3 m thick, and the floor above.
        past=max(past,share(near,low,vec3f(-8.44,mix(.14,2.4,u),mix(-7.86,-6.2,v))));
        past=max(past,share(high,under,vec3f(under.x+1.2*u,3.34,under.z+1.2*v)));
        // The room again, from over the edge of its roof.
        past=max(past,share(over,above,vec3f(mix(-7.86,-6.5,u),2.76,above.z+1.2*v)));
    }}
    out[0]=least;out[1]=past;
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 2);
    let [least, past] = out[..] else { unreachable!() };
    assert!(least > 0.99, "a point in the room keeps {least} of the light");
    assert!(past < 0.01, "{past} of the light passes a wall");
}

#[test]
fn a_probe_below_a_hill_stays_buried_from_update_to_update() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let light = include_str!("../shaders/light.wgsl");
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        part(light, "struct Probe {", "@group"),
        part(light, "fn probe_pos(", "// `kind` is"),
        part(trace, "const BURIED=", "fn probe_weights("),
        "const TAU=6.2831853;
fn sat(x:f32)->f32{return clamp(x,0.,1.);}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
// Rays that rise by more than `slope` meet the ground from below.
fn updates(slope:f32)->vec2f{
    let start=vec4f(1.,2.,3.,1.);
    let total=9u;let inv=1./9.;let here=true;
    var prev:Probe;
    var counted=0.;var alone=0.;
    for(var i=0u;i<400u;i++){
        var all=0u;
        for(var j=0u;j<total;j++){
            let r=probe_ray(j,total,fract(f32(i)*.7548777),fract(f32(i)*.5698403)*TAU);
            all+=select(0u,1u,r.y>slope);
        }
        let fresh=4./(min(f32(i),40.)+4.);
",
        &part(trace, "    let enclosed=mix(", "    // The balance is").replace("all.enclosed", "all"),
        "        prev.pos=probe_pack_pos(start.xyz,select(1.,0.,buried),enclosed,i,0.);
        if i>=20u{counted+=probe_valid(prev);alone+=select(1.,0.,f32(all)*inv>BURIED);}
    }
    return vec2f(counted,alone);
}
@compute @workgroup_size(1) fn main(){
    let below=updates(.35);let above=updates(.8);
    out[0]=below.x;out[1]=below.y;out[2]=above.x;
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 3);
    assert_eq!(out[0], 0., "a buried probe counts in some updates");
    assert!(out[1] > 0., "the rays of one update always told, so this tests nothing");
    assert_eq!(out[2], 380., "a probe in the open counts as buried");
}

#[test]
fn a_probe_inside_an_object_leaves_it_but_never_into_the_ground() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        "struct OESceneNode{lo:vec4f,hi:vec4f,reflectance:vec4f}
struct Frame{counts:vec4u,mesh:vec4u}
struct Meeting{t:f32,front:bool}
const MESH_PROBES=1u;
struct Hit{d:f32}
const f=Frame(vec4u(0u,2u,0u,0u),vec4u(0u));
var<private> nodes:array<OESceneNode,2>;
fn mesh_enabled(k:u32)->bool{return false;}
fn mesh_trace(o:vec3f,d:vec3f,near:f32,far:f32,visits:u32,any:bool)->Meeting{return Meeting(far,true);}
fn oe_leaf_basis(n:OESceneNode)->mat3x3f{return mat3x3f(1.,0.,0.,0.,1.,0.,0.,0.,1.);}
fn oe_leaf_extent(n:OESceneNode)->vec3f{return vec3f(1.);}
// The ground is at zero, and past x = 50 it has a hole.
fn floor_at(p:vec2f)->f32{return 0.;}
fn floor_open(p:vec2f)->bool{return p.x>50.;}
// The boxes of the case, and another one that stands at x from 82 to 84.
fn cast_ray(o:vec3f,d:vec3f,range:f32,ground:f32,model:f32)->Hit{
    var h=Hit(range);
    for(var i=0u;i<2u;i++){
        let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
        let a=(nodes[i].lo.xyz-o)*inv;let b=(nodes[i].hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);let entry=max(c.x,max(c.y,c.z));
        if entry>0.&&entry<=min(e.x,min(e.y,e.z)){h.d=min(h.d,entry);}
    }
    if abs(o.x-83.)<1.{h.d=.001;}
    return h;
}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
",
        part(trace, "fn box_model(", "fn box_albedo("),
        part(trace, "fn box_ground(", "\n"),
        "\n",
        part(trace, "struct Husk{", "fn bounce("),
        "fn put(k:u32,lo:vec3f,hi:vec3f,p:vec3f,step:f32){
    nodes[0]=OESceneNode(vec4f(lo,1.),vec4f(hi,1.),vec4f(.8,.1,.1,0.));
    // A ceiling, over the last one only.
    nodes[1]=OESceneNode(vec4f(-9.,select(90.,2.5,k==10u),-9.,2.),vec4f(9.,99.,9.,1.),vec4f(.8,.8,.8,0.));
    let q=relocate(p,step,husk_around(p,step));
    out[4u*k]=q.x;out[4u*k+1u]=q.y;out[4u*k+2u]=q.z;out[4u*k+3u]=q.w;
}
@compute @workgroup_size(1) fn main(){
    put(0u,vec3f(-2.,0.,-2.),vec3f(2.,2.,2.),vec3f(0.,-.23,0.),5.);     // a crate on the ground
    put(1u,vec3f(-1.,3.,-1.),vec3f(1.,5.,1.),vec3f(0.,3.3,0.),3.9);     // one that hangs
    put(2u,vec3f(-.15,-.3,-9.),vec3f(.15,3.,9.),vec3f(.05,-.23,0.),20.); // a wall
    put(3u,vec3f(59.,-1.,-1.),vec3f(61.,1.,1.),vec3f(60.,-.8,0.),3.9);  // a crate in a hole
    put(4u,vec3f(-1.,0.,-1.),vec3f(1.,3.,1.),vec3f(.6,1.4,0.),3.9);     // a pillar
    put(5u,vec3f(-1.,0.,-1.),vec3f(1.,3.,1.),vec3f(.6,1.4,0.),20.);     // which a wide probe sees past
    put(6u,vec3f(-1.,0.,-1.),vec3f(1.,2.,1.),vec3f(0.,-.23,0.),5.);     // and so does one in a smaller crate
    put(7u,vec3f(79.,-9.,-9.),vec3f(82.,20.,9.),vec3f(81.5,6.,0.),20.); // the way out leads into the next box
    put(8u,vec3f(84.,-9.,-9.),vec3f(87.,20.,9.),vec3f(86.5,6.,0.),20.); // and here into the open
    put(9u,vec3f(-2.,0.,-2.),vec3f(2.,2.,2.),vec3f(0.,2.1,0.),5.);      // right over a crate
    put(10u,vec3f(-2.,0.,-2.),vec3f(2.,2.,2.),vec3f(0.,2.1,0.),5.);     // and under a low ceiling
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 44);
    let near = |k: usize, want: [f32; 4]| {
        assert!(out[4 * k..4 * k + 4].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3), "{k}: {:?}, not {want:?}", &out[4 * k..4 * k + 4]);
    };
    assert_eq!(out[3], 0., "a probe under a crate counts");
    // Those that leave go on for three tenths of a step.
    near(1, [0., 1.789, 0., 1.]);
    near(2, [6.191, 0.191, 0., 1.]);
    near(3, [60., -2.211, 0., 1.]);
    near(4, [2.211, 1.4, 0., 1.]);
    near(5, [0.6, 1.4, 0., 1.]);
    near(6, [0., 0.191, 0., 1.]);
    assert_eq!(out[31], 0., "a probe that ends in another box counts");
    near(8, [93.041, 6., 0., 1.]);
    near(9, [0., 3.5, 0., 1.]);
    near(10, [0., 2.3, 0., 1.]);
}

/// Rays of a probe pass what is small and stands free. They never pass a part
/// of a wall, as the light behind it would come into the room.
#[test]
fn a_probe_sees_past_a_person_but_not_through_a_wall() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        "struct OESceneNode{lo:vec4f,hi:vec4f,reflectance:vec4f}
struct Frame{counts:vec4u,mesh:vec4u}
struct Meeting{t:f32,front:bool}
const MESH_PROBES=1u;
var<private> f:Frame;
var<private> nodes:array<OESceneNode,8>;
fn mesh_enabled(k:u32)->bool{return false;}
fn mesh_trace(o:vec3f,d:vec3f,near:f32,far:f32,visits:u32,any:bool)->Meeting{return Meeting(far,true);}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
",
        part(trace, "fn box_ground(", "\n"),
        "\n",
        part(trace, "struct Husk{", "// Where the rays of a probe start,"),
        "fn put(lo:vec3f,hi:vec3f,glow:f32){
    let i=f.counts.y;f.counts.y=i+1u;
    nodes[i]=OESceneNode(vec4f(lo,f32(i+1u)),vec4f(hi,1.),vec4f(.5,.5,.5,glow));
}
// How far a ray along x goes before it looks for anything.
fn far(k:u32,p:vec3f){out[k]=husk_exit(husk_around(p,1.2),p,vec3f(1.,0.,0.));f.counts.y=0u;}
fn floor_(){put(vec3f(-9.,-.2,-9.),vec3f(9.,0.,9.),0.);}
@compute @workgroup_size(1) fn main(){
    // Legs on the floor and a body on them. The probe is in the body, then beside it.
    for(var k=0u;k<2u;k++){
        floor_();put(vec3f(-.2,0.,-.1),vec3f(-.05,.8,.1),0.);put(vec3f(.05,0.,-.1),vec3f(.2,.8,.1),0.);put(vec3f(-.2,.8,-.1),vec3f(.2,1.5,.1),0.);
        far(k,vec3f(select(0.,-.3,k==1u),1.,0.));
    }
    // A lamp.
    put(vec3f(-.2,0.,-.1),vec3f(.2,1.5,.1),5.);far(2u,vec3f(0.,1.,0.));
    // One block of a wall, in it and before it.
    for(var k=3u;k<5u;k++){
        for(var i=0u;i<4u;i++){put(vec3f(-.2,0.,f32(i)*.5-1.),vec3f(.2,.5,f32(i)*.5-.5),0.);}
        far(k,vec3f(select(0.,-.3,k==4u),.3,-.2));
    }
    // A short piece between two long ones.
    put(vec3f(-.1,0.,-4.),vec3f(.1,3.,-.2),0.);put(vec3f(-.1,0.,-.2),vec3f(.1,3.,.2),0.);put(vec3f(-.1,0.,.2),vec3f(.1,3.,4.),0.);
    far(5u,vec3f(-.2,1.,0.));
    // Somebody with an arm in the wall, all in the box of a house.
    put(vec3f(-20.),vec3f(20.),0.);put(vec3f(-.2,0.,-.1),vec3f(.2,1.5,.1),0.);put(vec3f(.5,-1.,-9.),vec3f(.7,3.,9.),0.);
    far(6u,vec3f(0.,1.,0.));
    // Nothing near.
    floor_();far(7u,vec3f(0.,1.,0.));
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 8);
    for (k, (far, want)) in out.iter().zip([0.2, 0.5, 0., 0., 0., 0., 0.2, 0.]).enumerate() {
        assert!((far - want).abs() < 1e-3, "{k}: {far}, not {want}");
    }
}

/// Boxes have no inner side. So those of the ground carry a mark, and a ray that meets one from
/// below tells its probe that it is buried. The underside of a table does not. Rays also meet
/// the boxes of the ground past the reach that others have.
#[test]
fn a_ray_that_meets_the_ground_from_below_is_inside_it() {
    let Some((d, q)) = crate::test_card::device() else { return };
    let trace = include_str!("../shaders/probes.wgsl");
    let local = include_str!("../../../world/src/graphics/illumination/local.wgsl");
    let source = [
        "struct OESceneNode{lo:vec4f,hi:vec4f,reflectance:vec4f}
struct Frame{counts:vec4u,mesh:vec4u,trail:vec4f,ground_layers:array<vec4u,1>}
struct Hit{d:f32,n:vec3f,albedo:vec3f,emission:f32,inside:bool,mesh:bool,leafy:bool}
struct Meeting{t:f32,front:bool,n:vec3f,albedo:vec3f,emission:f32}
const MESH_PROBES=1u;
// No plain ground, only the box.
var<private> f:Frame=Frame(vec4u(0u,1u,0u,0u),vec4u(0u),vec4f(1.),array<vec4u,1>(vec4u(0u)));
var<private> nodes:array<OESceneNode,2>;
fn oe_occluder(i:u32)->OESceneNode{return nodes[i];}
fn oe_occluder_count()->u32{return 1u;}
fn mesh_enabled(k:u32)->bool{return false;}
fn mesh_trace(o:vec3f,d:vec3f,near:f32,far:f32,visits:u32,any:bool)->Meeting{return Meeting(far,true,d,d,0.);}
fn hash2(p:vec2f)->f32{return .5;}
fn floor_at(p:vec2f)->f32{return 0.;}
fn floor_open(p:vec2f)->bool{return true;}
fn floor_streamed()->bool{return false;}
fn plain_ground(p:vec3f)->vec3f{return p;}
fn ground_reflectance(p:vec2f)->vec3f{return p.xyx;}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
",
        part(local, "struct OEInterval", "// The broad test skips"),
        part(trace, "fn box_model(", "// Where the rays of a probe start"),
        "fn put(k:u32,solid:f32,y:f32){
    let slope=normalize(vec3f(-.5,1.,0.));
    nodes[0]=OESceneNode(vec4f(-4.,-1.,-4.,1.),vec4f(4.,1.,4.,solid),vec4f(.5,.5,.5,0.));
    nodes[1]=OESceneNode(vec4f(1.,0.,0.,4.),vec4f(slope,.2),vec4f(0.,0.,1.,4.));
    let h=cast_ray(vec3f(0.,y,0.),vec3f(0.,-sign(y),0.),80.,80.,0.);
    out[2u*k]=h.d;out[2u*k+1u]=f32(h.inside);
}
// One box under a branch of the tree, `x` away.
fn far(k:u32,solid:f32,x:f32,red:f32){
    f.counts.y=2u;
    nodes[0]=OESceneNode(vec4f(x,-4.,-4.,2.),vec4f(x+8.,4.,4.,0.),vec4f(red,0.,0.,0.));
    nodes[1]=OESceneNode(vec4f(x,-4.,-4.,2.),vec4f(x+8.,4.,4.,solid),vec4f(.5,.5,.5,0.));
    out[k]=cast_ray(vec3f(0.),vec3f(1.,0.,0.),80.,400.,0.).d;
}
@compute @workgroup_size(1) fn main(){
    put(0u,1.5,-9.);put(1u,1.5,9.); // level ground from below and above
    put(2u,2.5,-9.);put(3u,2.5,9.); // a slope
    put(4u,1.,-9.);put(5u,2.,-9.);  // things that are not ground
    far(12u,1.5,200.,1.);far(13u,1.,200.,1.);far(14u,1.,40.,0.);
    far(15u,1.5,200.,0.); // a branch that names no ground is not entered
    // A box of leaves has a negative green, which is a mark and no colour.
    f.counts.y=1u;
    nodes[0]=OESceneNode(vec4f(-4.,-1.,-4.,1.),vec4f(4.,1.,4.,1.),vec4f(.5,-.25,.5,0.));
    let h=cast_ray(vec3f(0.,9.,0.),vec3f(0.,-1.,0.),80.,80.,0.);
    out[16]=f32(h.leafy);out[17]=h.albedo.y;
    nodes[0].reflectance.y=.25;
    out[18]=f32(cast_ray(vec3f(0.,9.,0.),vec3f(0.,-1.,0.),80.,80.,0.).leafy);
}",
    ]
    .concat();
    let out = run(&d, &q, source, &[], 19);
    assert_eq!([1, 3, 5, 7, 9, 11].map(|i| out[i]), [1., 0., 1., 0., 0., 0.]);
    assert!([0, 2, 8].iter().all(|&i| (out[i] - 8.).abs() < 1e-3), "{out:?}");
    assert_eq!(out[12..], [200., 400., 40., 400., 1., 0.25, 0.]);
    // The slope is 20 cm thick to either side, along its normal.
    assert!([4, 6, 10].iter().all(|&i| (out[i] - 9. + 0.2 * 1.25f32.sqrt()).abs() < 1e-3), "{out:?}");
}

/// The light that gets out of a house with a window and an open door, against
/// rays from its lamp: what a lamp of a distant cell reads from its table.
#[test]
fn a_distant_lamp_shines_out_of_the_window_and_not_through_the_walls() {
    use crate::lamps::reach::{Wall, WORDS, table};
    use glam::Mat4;
    let Some((d, q)) = crate::test_card::device() else { return };
    let turn = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(0.4), vec3(3., 1., -2.));
    // The ground is at the feet of the walls.
    let wall = |lo: [f32; 3], hi: [f32; 3]| Wall::new(turn, lo.into(), hi.into()).unwrap().rooted(|_, _| 1.);
    let walls = [
        wall([-3., 0., -3.2], [3., 3., -3.]),
        wall([-3.2, 0., -3.2], [-3., 3., 3.2]),
        // Around a window of 2 m by 1.4 m.
        wall([3., 0., -3.2], [3.2, 0.9, 3.2]),
        wall([3., 2.3, -3.2], [3.2, 3., 3.2]),
        wall([3., 0.9, -3.2], [3.2, 2.3, -1.]),
        wall([3., 0.9, 1.], [3.2, 2.3, 3.2]),
        // Beside a door.
        wall([-3., 0., 3.], [-0.7, 3., 3.2]),
        wall([0.7, 0., 3.], [3., 3., 3.2]),
        wall([-3.2, 3., -3.2], [3.2, 3.2, 3.2]),
        // Its own holder and a hollow thing around it let its light out.
        wall([-0.1, 1.75, -0.1], [0.1, 1.95, 0.1]),
        wall([-0.5, 1.2, -0.5], [0.5, 1.9, 0.5]),
    ];
    let at = turn.transform_point3(vec3(0., 1.6, 0.));
    let reach = 14.;
    let words = table(at, reach, &walls).unwrap();
    assert_eq!(words.len(), WORDS);
    assert!(table(at, 1.3, &walls).is_none(), "nothing stands within 1.3 m");
    // Directions all around, near and past the walls. Then the floor before
    // the two closed walls, and the ground behind them.
    let (count, floor) = (6000, 2000);
    let rays = (0..count).map(|i| {
        let y = 1. - 2. * (i as f32 + 0.5) / count as f32;
        let (s, c) = (i as f32 * 2.399_963).sin_cos();
        let r = (1. - y * y).sqrt();
        vec3(c * r, y, s * r).extend([1.5, 6., 12.][i % 3])
    });
    let ground = (0..floor).map(|i| {
        let along = ((i / 4) as f32 * 0.618_034).fract() * 5.6 - 2.8;
        let out = -[2.9 - (i / 4) as f32 * 0.005, 3.3 + (i / 4) as f32 * 0.01][i % 2];
        let p = if i & 2 == 0 { vec3(along, 0., out) } else { vec3(out, 0., along) };
        let ray = turn.transform_point3(p) - at;
        ray.normalize().extend(ray.length())
    });
    let rays = rays.chain(ground).collect::<Vec<_>>();
    let source = include_str!("../shaders/sources.wgsl");
    let source = format!(
        "struct Frame{{shadow_book:vec4u}}
        @group(0) @binding(0) var<storage,read_write> out:array<f32>;
        @group(0) @binding(1) var<storage,read> clusters:array<u32>;
        @group(0) @binding(2) var<storage,read> rays:array<vec4f>;
        const f=Frame(vec4u(0u,0u,0u,5u));
        {}
        @compute @workgroup_size(1) fn main(){{
            for(var i=0u;i<arrayLength(&rays);i++){{out[i]=lamp_reach(1u,rays[i].xyz*rays[i].w,{reach:?});}}
        }}",
        part(source, "fn lamp_reach(", "fn lamp_unshaded("),
    );
    let mut held = vec![!0u32; 5 + WORDS];
    held.extend_from_slice(&words[..]);
    let got = run(&d, &q, source, &[buf(1, &upload(&d, "words", B::STORAGE, &held)), buf(2, &upload(&d, "rays", B::STORAGE, &rays))], count + floor);
    let mean = |k: usize| got[count..].iter().skip(k).step_by(2).sum::<f32>() / (floor / 2) as f32;
    let worst = got[count..].iter().skip(1).step_by(2).copied().fold(0., f32::max);
    println!("floor {} of the light, ground behind the walls {} and {worst} at most", mean(0), mean(1));
    assert!(mean(0) > 0.95 && mean(1) < 0.002 && worst < 0.1, "{} {} {worst}", mean(0), mean(1));
    let clear = |ray: Vec3, far: f32| !walls[..9].iter().any(|w| w.meets(at, ray).is_some_and(|t| t < far));
    let (mut lit, mut dark, mut lost, mut leaks) = (0, 0, 0., 0.);
    let (mut light, mut exact) = (0., 0.);
    for (ray, got) in rays.iter().zip(got).take(count) {
        let (dir, far) = (ray.truncate(), ray.w);
        // A direction is up to 15 degrees wide, and half of the next one counts.
        let (a, b) = dir.any_orthonormal_pair();
        let around = (0..60).map(|k| {
            let (s, c) = (k as f32 * 2.399_963).sin_cos();
            (dir + (a * c + b * s) * 0.42 * (k % 6) as f32 / 5.).normalize()
        });
        let open = around.filter(|&d| clear(d, far)).count();
        if open == 60 {
            lit += 1;
            lost += 1. - got;
            assert!(got > 0.9, "{dir} at {far} m gets {got}");
        } else if open == 0 {
            dark += 1;
            leaks += got;
            assert!(got < 0.1, "{dir} at {far} m gets {got}");
        }
        if far == 12. {
            light += got;
            exact += f32::from(clear(dir, far));
        }
    }
    assert!(lit > 1500 && dark > 2000 && lost + leaks < 0.001 * (lit + dark) as f32, "{lit} {dark} {lost} {leaks}");
    // As much gets out in all as through the real openings.
    assert!((light / exact - 1.).abs() < 0.08, "{light} {exact}");
}
