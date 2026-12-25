//! Smoke of a plugin against what an even box of it must do to light.
use super::super::*;
use crate::{
    glass_tests::{Room, paint},
    plugin::{FrameView, GpuCtx, RenderPassCtx, RenderPluginInstance, RenderStage, TraceCtx, Traced, TracedInput, TracedMesh, TracedVolumes},
    render::native::wait,
};
use art::vec3;

/// Two boxes of the same even smoke, each with half of it, that overlap in
/// the span `low` to `high` and stick out where nothing looks.
#[derive(Clone, Copy)]
struct Fog {
    low: [f32; 3],
    high: [f32; 3],
    extinction: f32,
    albedo: f32,
    glow: f32,
    /// What each colour loses besides.
    absorption: [f32; 3],
    /// Above 0 the box has the skin of a liquid with this index of refraction.
    ior: f32,
    /// Then it is a rod along x, as thick as the box is high.
    round: bool,
}
struct Fogs(Option<Fog>);
/// The stretches are short and their bounds uneven, some of them far too high,
/// as the bricks of a real volume give them.
const CODE: &str = "
struct Fog{low:vec4f,high:vec4f,look:vec4f,absorption:vec4f}
@group(2) @binding(0) var<storage,read> fog:Fog;
fn fog_count()->u32{return 2u;}
fn fog_next(k:u32,o:vec3f,d:vec3f,start:f32,range:f32)->TracedSpan{
    let inv=1./select(vec3f(1e-9),d,abs(d)>vec3f(1e-9));
    let a=(fog.low.xyz-o)*inv;let b=(fog.high.xyz-o)*inv;
    let l=min(a,b);let h=max(a,b);
    let near=max(start,max(l.x,max(l.y,l.z)));
    let far=min(range,min(h.x,min(h.y,h.z)));
    if far<=near{return TracedSpan(0.,0.,0.,0.);}
    let i=u32(near/.23+1e-3);
    if fog.high.w>0.{return TracedSpan(near,min(far,(f32(i)+1.)*.23+1e-4),fog.look.x*.5+fog.absorption.w,.1);}
    return TracedSpan(near,min(far,(f32(i)+1.)*.23+1e-4),(fog.look.x+fog.absorption.w)*.5*(1.+f32((i+k)%3u)*2.),0.);
}
fn fog_at(k:u32,p:vec3f,straight:bool)->TracedPoint{
    let off=(p-.5*(fog.low.xyz+fog.high.xyz)).yz;
    if fog.low.w>0.&&length(off)>.5*(fog.high.y-fog.low.y){return TracedPoint(0.,vec3f(0.),vec3f(0.),vec3f(0.));}
    // Fire is uneven, in whole waves from one side of the box to the other.
    let wave=.5+.5*fog.high.w*cos(TAU*(p.z-fog.low.z)/.4);
    if fog.high.w>0.{return TracedPoint(fog.look.x*.5,vec3f(fog.look.y),fog.absorption.rgb*wave,vec3f(fog.look.z*wave));}
    return TracedPoint(fog.look.x*.5,vec3f(fog.look.y),fog.absorption.rgb*.5,vec3f(0.));
}
";
impl RenderPluginInstance for Fogs {
    fn id(&self) -> &'static str {
        "fog"
    }
    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::Translucent]
    }
    fn prepare(&mut self, _: &GpuCtx<'_>, _: Option<&dyn world::plugin::PluginState>, _: &FrameView<'_>) {}
    fn encode(&mut self, _: RenderStage, _: &mut w::CommandEncoder, _: &RenderPassCtx<'_>) {}
    fn trace(&self, gpu: &TraceCtx<'_>) -> Option<Traced> {
        let Fog { low, high, extinction, albedo, glow, absorption, ior, round } = self.0?;
        let [red, green, blue] = absorption;
        let rows = [
            [low[0], low[1], low[2], f32::from(round)],
            [high[0], high[1], high[2], f32::from(glow > 0.)],
            [extinction, albedo, glow, 0.],
            [red, green, blue, red.max(green).max(blue)],
        ];
        let rows = upload(gpu.device, "fog", w::BufferUsages::STORAGE, &rows);
        let mut corners: Vec<[[f32; 4]; 3]> = vec![];
        for axis in (0..3).filter(|_| ior > 0. && !round) {
            for (side, wall) in [(-1., low), (1., high)] {
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let corner = |i: usize| {
                    let mut p = wall;
                    // Counterclockwise from outside on both walls.
                    let (a, b) = [(0, 0), (1, 0), (1, 1), (0, 1)][if side > 0. { i } else { 3 - i }];
                    p[u] = [low[u], high[u]][a];
                    p[v] = [low[v], high[v]][b];
                    let mut n = [0., 0., 0., 0.02];
                    n[axis] = side;
                    [[p[0], p[1], p[2], ior], n, [0.; 4]]
                };
                corners.extend([0, 1, 2, 0, 2, 3].map(corner));
            }
        }
        // The rod's side, with smooth normals around it.
        const SIDES: u32 = 48;
        let radius = (high[1] - low[1]) / 2.;
        let side = |x: f32, i: u32| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / SIDES as f32).sin_cos();
            [[x, low[1] + radius * (1. + c), low[2] + radius * (1. + s), ior], [0., c, s, 0.02], [0.; 4]]
        };
        for i in (0..SIDES).filter(|_| round) {
            let (a, b, c, d) = (side(low[0], i), side(low[0], i + 1), side(high[0], i + 1), side(high[0], i));
            corners.extend([a, c, d, a, b, c]);
        }
        let most = corners.len() as u32 / 3;
        let meshes = Vec::from_iter((most > 0).then(|| TracedMesh {
            corners: upload(gpu.device, "skin", w::BufferUsages::STORAGE, &corners),
            count: upload(gpu.device, "skin", w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC, &[most]),
            most,
        }));
        Some(Traced { meshes, volumes: Some(TracedVolumes { code: CODE.into(), inputs: vec![TracedInput::Buffer(rows)] }), ..Default::default() })
    }
}

const SIZE: [u32; 2] = [64, 48];
/// The mean green light in the middle of a traced picture: all of it, and the
/// part that came straight from the sun.
fn trace(fog: Option<Fog>, wall: f32, eye: [f32; 3], target: [f32; 3]) -> ([f32; 2], Value) {
    let (light, report) = trace_colors(fog, wall, eye, target);
    (light.map(|rgb| rgb[1]), report)
}
fn trace_colors(fog: Option<Fog>, wall: f32, eye: [f32; 3], target: [f32; 3]) -> ([[f32; 3]; 2], Value) {
    let mut room = Room::default();
    room.boxes(paint([0.; 3], [wall; 3]), &[(vec3(0., 2., -4.), vec3(6., 6., 0.1))]);
    room.boxes(paint([0.8; 3], [0.; 3]), &[(vec3(0., -0.1, 0.), vec3(6., 0.1, 3.8))]);
    let (game, mut r) = room.open_in(SIZE, Some(json!({"sun": [0, 1, 0], "clouds": 0, "fog": 0})));
    r.native_plugins.push(Box::new(Fogs(fog)));
    let camera = json!({"eye": eye, "target": target, "fov": 30}).to_string();
    r.path_arm();
    assert!(r.draw(&game, &camera).unwrap());
    let device = r.device.clone();
    let mut report: Value = serde_json::from_str(&wait(Some(&device), r.path_start(&game, r#"{"samples":1024,"bounces":8,"passes":["direct"]}"#)).unwrap()).unwrap();
    while report["done"].is_null() {
        report = serde_json::from_str(&wait(Some(&device), r.path_step(400.)).unwrap()).unwrap();
    }
    let whole = wait(Some(&device), r.path_pixels()).unwrap();
    let direct: Vec<f32> = bytemuck::pod_collect_to_vec(&wait(Some(&device), r.path_pass("direct")).unwrap());
    let mean = |light: &[f32]| {
        let mut sum = [0.; 3];
        for y in 16..32 {
            for x in 24..40 {
                for (k, sum) in sum.iter_mut().enumerate() {
                    *sum += light[(y * SIZE[0] as usize + x) * 4 + k] / 256.;
                }
            }
        }
        sum
    };
    ([mean(&whole), mean(&direct)], report)
}
fn near(what: &str, got: f32, want: f32, slack: f32) {
    assert!((got / want - 1.).abs() < slack, "{what}: {got} and it should be {want}");
}
const AHEAD: ([f32; 3], [f32; 3]) = ([0., 2., 5.], [0., 2., 0.]);
const BOX: Fog = Fog { low: [-3., 0.5, -1.], high: [3., 3.5, 1.], extinction: 0.6, albedo: 0., glow: 0., absorption: [0.; 3], ior: 0., round: false };

#[test]
fn an_even_box_of_smoke_lets_through_what_beers_law_says() {
    let ([clear, _], report) = trace(None, 0.5, AHEAD.0, AHEAD.1);
    // A plugin that gives nothing is named in the report.
    assert!(report["notTraced"].to_string().contains("the plugin fog"), "{report}");
    let ([seen, _], report) = trace(Some(BOX), 0.5, AHEAD.0, AHEAD.1);
    assert!(!report["notTraced"].to_string().contains("fog"), "{report}");
    near("two metres of smoke", seen / clear, (-0.6f32 * 2.).exp(), 0.02);
    let ([seen, _], _) = trace(Some(Fog { absorption: [0., 0.5, 0.], ..BOX }), 0.5, AHEAD.0, AHEAD.1);
    near("the same smoke that swallows green", seen / clear, (-1.1f32 * 2.).exp(), 0.02);
}
#[test]
fn a_box_of_uneven_fire_shines_as_its_depth_says() {
    let ([dark, _], _) = trace_colors(None, 0., AHEAD.0, AHEAD.1);
    let soot = [0.2, 0.6, 1.8];
    for (extinction, what) in [(0., "fire"), (0.4, "smoking fire")] {
        let ([seen, _], _) = trace_colors(Some(Fog { extinction, glow: 0.9, absorption: soot, ..BOX }), 0., AHEAD.0, AHEAD.1);
        for k in 0..3 {
            if extinction > 0. {
                // Even smoke among uneven soot: the sum along the depth.
                let mut left = 1.;
                let mut want = 0.;
                for i in 0..20000 {
                    let wave = 0.5 + 0.5 * (std::f32::consts::TAU * (i as f32 + 0.5) * 1e-4 / 0.4).cos();
                    want += left * 0.9 * wave * 2. * 1e-4;
                    left *= (-(soot[k] * wave * 2. + extinction) * 1e-4f32).exp();
                }
                near(&format!("colour {k} of {what}"), seen[k] - dark[k] * left, want, 0.02);
            } else {
                let through = (-soot[k] * 2.).exp();
                near(&format!("colour {k} of {what}"), seen[k] - dark[k] * through, 0.9 / soot[k] * (1. - through), 0.02);
            }
        }
    }
}
#[test]
fn smoke_shades_the_ground_as_beers_law_says() {
    let look = ([0., 1., 3.5], [0., 0., 0.]);
    let ([_, clear], _) = trace(None, 0., look.0, look.1);
    let ([_, shaded], _) = trace(Some(Fog { low: [-6., 2., -4.], high: [6., 3.5, 5.], ..BOX }), 0., look.0, look.1);
    assert!(clear > 0.1, "no sun on the ground: {clear}");
    near("ground under 1.5 m of smoke", shaded / clear, (-0.6f32 * 1.5).exp(), 0.02);
    let ([_, shaded], _) = trace(Some(Fog { low: [-6., 2., -4.], high: [6., 3.5, 5.], absorption: [0., 0.4, 0.], ..BOX }), 0., look.0, look.1);
    near("ground under smoke that swallows green", shaded / clear, (-1.0f32 * 1.5).exp(), 0.02);
}
#[test]
fn a_liquid_lets_through_what_its_faces_and_its_depth_leave() {
    let pool = Fog { extinction: 0., absorption: [0., 0.4, 0.], ior: 1.333, ..BOX };
    let at = |wall| trace(Some(pool), wall, AHEAD.0, AHEAD.1);
    let ([dark, _], _) = at(0.);
    let ([seen, _], report) = at(0.5);
    assert_eq!(report["pluginTriangles"], 12);
    let ([empty, _], _) = trace(None, 0., AHEAD.0, AHEAD.1);
    let ([clear, _], _) = trace(None, 0.5, AHEAD.0, AHEAD.1);
    let (face, through) = ((0.333f32 / 2.333).powi(2), (-0.4f32 * 2.).exp());
    let want = (1. - face).powi(2) * through / (1. - (face * through).powi(2));
    near("two metres of a liquid", (seen - dark) / (clear - empty), want, 0.02);
}
#[test]
fn a_thin_rod_and_a_thick_slab_of_one_liquid_take_each_color_by_their_depth() {
    let liquid = Fog { extinction: 0., absorption: [4., 2., 1.], ior: 1.333, ..BOX };
    let rod = Fog { low: [-1., 1.95, -0.05], high: [1., 2.05, 0.05], round: true, ..liquid };
    let slab = Fog { low: [-3., 0.5, -0.25], high: [3., 3.5, 0.25], ..liquid };
    let face = (0.333f32 / 2.333).powi(2);
    // So near that the middle of the picture sees the middle of the rod alone.
    for (what, body, depth, eye) in [("rod", rod, 0.1, 0.15), ("slab", slab, 0.5, 2.)] {
        let at = |fog, wall| trace_colors(fog, wall, [0., 2., eye], [0., 2., 0.]).0[0];
        let (dark, seen) = (at(Some(body), 0.), at(Some(body), 0.5));
        let (empty, clear) = (at(None, 0.), at(None, 0.5));
        for k in 0..3 {
            let through = (-liquid.absorption[k] * depth).exp();
            let want = (1. - face).powi(2) * through / (1. - (face * through).powi(2));
            near(&format!("colour {k} through the {what}"), (seen[k] - dark[k]) / (clear[k] - empty[k]), want, 0.02);
        }
    }
}
