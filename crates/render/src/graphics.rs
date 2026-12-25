//! Programmable linear-color passes, shared by game and cinematic frames.
//! Scene -> named scratch textures -> result. Reading and writing the same
//! texture in one dispatch is deliberately impossible.
use super::*;
use crate::timing::Timer;
use serde_json::{Value, json};
use world::graphics::{Graph, Stage};

const SCRATCH_NAMES: [&str; world::graphics::MAX_SCREEN_PASSES] = [
    "scratch 0", "scratch 1", "scratch 2", "scratch 3", "scratch 4", "scratch 5", "scratch 6", "scratch 7",
    "scratch 8", "scratch 9", "scratch 10", "scratch 11", "scratch 12", "scratch 13", "scratch 14", "scratch 15",
    "scratch 16", "scratch 17", "scratch 18", "scratch 19", "scratch 20", "scratch 21", "scratch 22", "scratch 23",
    "scratch 24", "scratch 25", "scratch 26", "scratch 27", "scratch 28", "scratch 29", "scratch 30", "scratch 31",
    "scratch 32", "scratch 33", "scratch 34", "scratch 35", "scratch 36", "scratch 37", "scratch 38", "scratch 39",
    "scratch 40", "scratch 41", "scratch 42", "scratch 43", "scratch 44", "scratch 45", "scratch 46", "scratch 47",
    "scratch 48", "scratch 49", "scratch 50", "scratch 51", "scratch 52", "scratch 53", "scratch 54", "scratch 55",
    "scratch 56", "scratch 57", "scratch 58", "scratch 59", "scratch 60", "scratch 61", "scratch 62", "scratch 63",
];

fn scratch_name(index: usize) -> &'static str {
    SCRATCH_NAMES.get(index).copied().unwrap_or("scratch")
}

enum Pipeline {
    Kernel(ComputePipeline),
    Pixel(RenderPipeline),
}
pub(super) struct Modules {
    pub spec: Option<Graph>,
    items: Vec<Pipeline>,
}
pub(super) fn forward(
    graph: Option<&Graph>,
    detail: bool,
    tiles: bool,
    rtt: bool,
) -> String {
    let src = world::wgsl!("shaders/main.wgsl");
    let with_graph = graph.map_or_else(|| src.to_owned(), |g| g.apply_materials(src));
    let linked = crate::materials::link(with_graph, detail);
    let linked = crate::materials::link_virtual(linked, tiles);
    crate::materials::link_rtt(linked, rtt)
}

/// Lean lighting-free thin G-buffer shader host for Phase 3 deferred opaque
/// and masked custom Master Materials (zero RTT, zero lighting).
pub(super) fn custom_gbuf(graph: Option<&Graph>, detail: bool, tiles: bool) -> String {
    let src = crate::gpu::shader_source::CUSTOM_GBUF;
    let with_graph = graph.map_or_else(|| src.to_owned(), |g| g.apply_materials(src));
    let linked = crate::materials::link(with_graph, detail);
    crate::materials::link_virtual(linked, tiles)
}

/// Deterministic BLAKE3 digest of the `world::graphics::Graph::materials`
/// declarations baked into `main.wgsl` (excluding runtime `params` and screen
/// `passes` which do not alter `main.wgsl`).
pub(super) fn graph_materials_digest(graph: Option<&Graph>) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    if let Some(g) = graph {
        h.update(&(g.materials.len() as u32).to_le_bytes());
        for m in &g.materials {
            h.update(&(m.id.len() as u32).to_le_bytes());
            h.update(m.id.as_bytes());
            h.update(&[u8::from(m.terrain)]);
            h.update(&(m.source.len() as u32).to_le_bytes());
            h.update(m.source.as_bytes());
        }
    } else {
        h.update(&0u32.to_le_bytes());
    }
    *h.finalize().as_bytes()
}

/// Returns `true` when the shader-affecting parts of `world::graphics::Graph`
/// changed (material count/terrain/source or screen pass stages/inputs/outputs/source).
/// Changing only default `params` or entity targets does NOT require recompiling shaders.
pub(super) fn graph_shader_changed(old: Option<&Graph>, new: Option<&Graph>) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => true,
        (Some(a), Some(b)) => {
            if a.materials.len() != b.materials.len() || a.passes.len() != b.passes.len() {
                return true;
            }
            for (ma, mb) in a.materials.iter().zip(&b.materials) {
                if ma.id != mb.id || ma.terrain != mb.terrain || ma.source != mb.source {
                    return true;
                }
            }
            for (pa, pb) in a.passes.iter().zip(&b.passes) {
                if pa.id != pb.id
                    || pa.stage != pb.stage
                    || pa.inputs != pb.inputs
                    || pa.output != pb.output
                    || pa.source != pb.source
                {
                    return true;
                }
            }
            false
        }
    }
}
impl Modules {
    pub fn new(d: &Device, g: Option<&Graph>) -> Self {
        let items = g
            .into_iter()
            .flat_map(|g| g.passes.iter().enumerate())
            .map(|(i, pass)| {
                let module = shader(d, &pass.id, &pass.wgsl(i), false);
                match pass.stage {
                    Stage::Compute => Pipeline::Kernel(cs(d, &module, "invoke")),
                    Stage::Post => Pipeline::Pixel(screen(d, &module, "post", HDR)),
                }
            })
            .collect();
        Self {
            spec: g.cloned(),
            items,
        }
    }
    pub fn targets(&self, scene: &world::Scene, state: &world::State, alpha: f32, out: &mut Frame) {
        let Some(graph) = &self.spec else { return };
        out.material_ids = [[u32::MAX; 4]; world::graphics::MAX_MATERIALS];
        out.material_params = [Vec4::ZERO; world::graphics::MAX_MATERIALS];
        out.pass_params = [Vec4::ZERO; world::graphics::MAX_SCREEN_PASSES];
        for (i, (m, ids)) in graph
            .materials
            .iter()
            .zip(out.material_ids.iter_mut())
            .enumerate()
        {
            for (id, tag) in m.entities.iter().zip(ids) {
                if let Some(index) = scene.entities.iter().position(|e| e.id == *id) {
                    *tag = 2000 + index as u32;
                }
            }
            out.material_params[i] = Vec4::from_array(state.material_param(&m.id, m.params, alpha));
        }
        for (p, dst) in graph.passes.iter().zip(out.pass_params.iter_mut()) {
            *dst = Vec4::from_array(state.pass_param(&p.id, p.params, alpha));
        }
    }
}
pub(super) struct Scratch {
    pub images: Vec<Image>,
    pub(super) plan: Option<world::graphics::Plan>,
    bindings: Vec<BindGroup>,
    over_budget: bool,
}
impl Scratch {
    pub fn new(d: &Device, m: &Modules, uniform: &Buffer, image: &Image) -> Self {
        let mut out = Self {
            images: vec![],
            plan: None,
            bindings: vec![],
            over_budget: false,
        };
        let Some(graph) = &m.spec else { return out };
        let (width, height) = (image.width, image.height);
        if !graph.within_profile(width, height) {
            out.over_budget = !graph.passes.is_empty();
            return out;
        }
        let plan = graph.schedule(width, height);
        for i in 0..plan.physical_count {
            out.images.push(Image::with_usage(
                d,
                scratch_name(i),
                width,
                height,
                HDR,
                w::TextureUsages::STORAGE_BINDING,
            ));
        }
        for (i, (program, pass)) in m.items.iter().zip(&graph.passes).enumerate() {
            let input = |key: &str| -> &Image {
                if key == "scene" {
                    image
                } else {
                    let slot = plan.resources[..i]
                        .iter()
                        .find(|r| r.logical == key)
                        .expect("preflighted image")
                        .physical;
                    &out.images[slot]
                }
            };
            let primary = input(&pass.inputs[0]);
            let aux = pass.inputs.get(1).map(|n| input(n)).unwrap_or(primary);
            let target = &out.images[plan.resources[i].physical];
            let mut entries = vec![buf(0, uniform), tex(1, &primary.view), tex(2, &aux.view)];
            let bind = match program {
                Pipeline::Kernel(p) => {
                    entries.push(tex(3, &target.view));
                    group(d, p, &entries)
                }
                Pipeline::Pixel(p) => group(d, p, &entries),
            };
            out.bindings.push(bind);
        }
        out.plan = Some(plan);
        out
    }
    pub fn result<'a>(&'a self, scene: &'a Image) -> &'a Image {
        self.plan
            .as_ref()
            .and_then(|p| p.resources.last())
            .map_or(scene, |r| &self.images[r.physical])
    }
    pub fn record(
        &self,
        m: &Modules,
        e: &mut w::CommandEncoder,
        image: &Image,
        clock: Option<&Timer>,
    ) {
        let Some(plan) = self.plan.as_ref() else {
            return;
        };
        let g = m.spec.as_ref().unwrap();
        for (i, (program, pass)) in m.items.iter().zip(&g.passes).enumerate() {
            let pair = Timer::screen_pass_pair(i);
            match program {
                Pipeline::Kernel(p) => dispatch(
                    e,
                    &pass.id,
                    p,
                    &self.bindings[i],
                    image.width.div_ceil(8),
                    image.height.div_ceil(8),
                    clock.and_then(|c| pair.and_then(|slot| c.try_compute(slot))),
                ),
                Pipeline::Pixel(p) => quad(
                    e,
                    &pass.id,
                    p,
                    &self.bindings[i],
                    &self.images[plan.resources[i].physical].view,
                    clock.and_then(|c| pair.and_then(|slot| c.try_render(slot))),
                ),
            }
        }
    }
    pub fn report(&self, m: &Modules, clock: Option<&Timer>) -> Value {
        let Some(g) = &m.spec else {
            return json!({"enabled":false});
        };
        let mut stages: Vec<_> = g
            .materials
            .iter()
            .map(|v| {
                json!({
                    "id":v.id,"stage":"material","targets":v.entities,"terrain":v.terrain,
                    "timing":{"gpuMs":null,"reason":"Included in forward lighting"}
                })
            })
            .collect();
        for (i, p) in g.passes.iter().enumerate() {
            let timing = if self.over_budget {
                json!({"gpuMs":null,"reason":"Screen pass exceeds declared dimensions"})
            } else if let Some((frame, ms)) = clock.and_then(|c| c.screen_pass(i)) {
                json!({"frame":frame,"gpuMs":ms,"source":"timestamp-query"})
            } else {
                json!({"gpuMs":null,"reason":"Timestamp query unavailable, below resolution, or awaiting a completed batch"})
            };
            stages.push(
                json!({"id":p.id,"stage":p.stage,"inputs":p.inputs,"output":p.output,
                "timing":timing,"executing":!self.over_budget}),
            );
        }
        json!({"enabled":true,"budget":g.budget,"stages":stages,"allocationPlan":self.plan,
            "overBudget":self.over_budget,"scratchBytes":self.images.iter().map(|a|a.bytes).sum::<usize>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_populate_authored_and_interpolated_runtime_material_and_pass_params() {
        let mut p = world::fixtures::example();
        p.game.play = Some(world::Play::default());
        p.game.terrain = Some(world::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0, 4, 7]}, "Camera": {"target": [0, 0, 0], "fov": 45}}},
                {"id": "hero", "name": "Hero", "components": {"Driver": {}, "Visual": {"kind": "box"}}}
            ]
        }))
        .unwrap();
        let graph: Graph = serde_json::from_value(json!({
            "version": 1,
            "budget": {"width": 512, "height": 512, "bytes": 16777216, "operationsPerPixel": 256},
            "materials": [{
                "id": "pulse",
                "entities": ["hero"],
                "params": [0.1, 0.2, 0.3, 0.4],
                "source": "return SurfaceOutput(p.params.rgb, p.params.w, p.metallic, vec3f(0.));"
            }],
            "passes": [{
                "id": "grade",
                "stage": "post",
                "inputs": ["scene"],
                "output": "graded",
                "params": [1.0, 1.0, 1.0, 0.0],
                "source": "return p.color * p.params.rgb;"
            }]
        }))
        .unwrap();
        p.game.gpu = Some(graph.clone());
        let src = r#"return {step(f){
            if(f.tick===1)return {materials:{pulse:[1,2,3,4]},passes:{grade:[0.5,0.5,0.5,1]}}
            if(f.tick===2)return {materials:{pulse:[3,4,5,6]},passes:{grade:[1.5,1.5,1.5,3]}}
            return {}
        }}"#;
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = world::Run::new(&p, &world::cook_rules(src).unwrap(), 119, 0).unwrap();
        let modules = Modules { spec: Some(graph), items: vec![] };

        // Tick 0: authored defaults.
        let mut frame = Frame::default();
        modules.targets(&p.scene, &run.state, 1.0, &mut frame);
        assert_eq!(frame.material_ids[0][0], 2001);
        assert_eq!(frame.material_params[0], Vec4::new(0.1, 0.2, 0.3, 0.4));
        assert_eq!(frame.pass_params[0], Vec4::new(1.0, 1.0, 1.0, 0.0));

        // Tick 2 at alpha = 0.5: smooth interpolation between tick 1 and tick 2.
        run.advance(2).unwrap();
        modules.targets(&p.scene, &run.state, 0.5, &mut frame);
        assert_eq!(frame.material_params[0], Vec4::new(2.0, 3.0, 4.0, 5.0));
        assert_eq!(frame.pass_params[0], Vec4::new(1.0, 1.0, 1.0, 2.0));
    }

    #[test]
    fn six_pass_chain_and_six_materials_schedule_populate_and_compile_in_naga() {
        use naga::valid::{Capabilities, ValidationFlags, Validator};

        fn validate_wgsl(name: &str, wgsl: &str) -> naga::Module {
            let module = naga::front::wgsl::parse_str(wgsl)
                .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(wgsl)));
            Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(wgsl)));
            module
        }

        let mut p = world::fixtures::example();
        p.game.play = Some(world::Play::default());
        p.game.terrain = Some(world::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();

        let mut entities = vec![json!({
            "id": "camera",
            "name": "Cam",
            "components": {
                "Transform": {"translation": [0, 4, 7]},
                "Camera": {"target": [0, 0, 0], "fov": 45}
            }
        })];
        let mut materials = Vec::new();
        let mut passes = Vec::new();
        for i in 0..6usize {
            let eid = format!("prop{i}");
            entities.push(json!({
                "id": eid,
                "name": format!("Prop {i}"),
                "components": {"Driver": {}, "Visual": {"kind": "box"}}
            }));
            materials.push(json!({
                "id": format!("mat{i}"),
                "entities": [format!("prop{i}")],
                "params": [i as f32 * 0.1, 0.25, 0.5, 0.75],
                "source": "return SurfaceOutput(p.base * p.params.x + vec3f(0.1), p.params.y, p.params.z, vec3f(p.params.w));"
            }));
            let input = if i == 0 { "scene".to_owned() } else { format!("out{}", i - 1) };
            let stage = if i % 2 == 0 { "compute" } else { "post" };
            passes.push(json!({
                "id": format!("pass{i}"),
                "stage": stage,
                "inputs": [input],
                "output": format!("out{i}"),
                "params": [1.0 + i as f32 * 0.1, 1.0, 1.0, i as f32],
                "source": "return p.color * p.params.rgb;"
            }));
        }
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": entities,
        }))
        .unwrap();

        let graph: Graph = serde_json::from_value(json!({
            "version": 1,
            "budget": {"width": 256, "height": 256, "bytes": 16777216, "operationsPerPixel": 1024},
            "materials": materials,
            "passes": passes,
        }))
        .unwrap();
        graph.check_project(&p).unwrap();

        // Scheduling: ping-pong reuse allocates 2 physical targets; dedicated mode allocates all 6 (> 4).
        let reused = graph.schedule(256, 256);
        assert_eq!(reused.resources.len(), 6);
        assert_eq!(reused.physical_count, 2);
        let mut dedicated = graph.clone();
        dedicated.dedicated = true;
        let dedicated_plan = dedicated.schedule(256, 256);
        assert_eq!(dedicated_plan.resources.len(), 6);
        assert_eq!(dedicated_plan.physical_count, 6);
        for i in 0..dedicated_plan.physical_count {
            assert_eq!(scratch_name(i), format!("scratch {i}"));
        }

        // Modules::targets populates all 6 materials and all 6 passes cleanly.
        p.game.gpu = Some(graph.clone());
        let src = "return {step(){return {}}}";
        p.scripts.insert(p.game.rules.clone(), src.into());
        let run = world::Run::new(&p, &world::cook_rules(src).unwrap(), 119, 0).unwrap();
        let modules = Modules { spec: Some(graph.clone()), items: vec![] };
        let mut frame = Frame::default();
        modules.targets(&p.scene, &run.state, 1.0, &mut frame);
        for i in 0..6usize {
            assert_eq!(frame.material_ids[i][0], 2001 + i as u32);
            assert_eq!(frame.material_params[i], Vec4::new(i as f32 * 0.1, 0.25, 0.5, 0.75));
            assert_eq!(frame.pass_params[i], Vec4::new(1.0 + i as f32 * 0.1, 1.0, 1.0, i as f32));
        }
        assert_eq!(frame.material_ids[6], [u32::MAX; 4]);
        assert_eq!(frame.material_params[6], Vec4::ZERO);
        assert_eq!(frame.pass_params[6], Vec4::ZERO);

        // Compile all 6 screen pass shaders through Naga.
        for (i, pass) in graph.passes.iter().enumerate() {
            let pass_wgsl = pass.wgsl(i);
            assert!(pass_wgsl.contains(&format!("f.pass_params[{i}]")));
            let linked = crate::gpu::shader_source::link(&pass_wgsl, false);
            validate_wgsl(&pass.id, &linked);
        }

        // Compile forward shader with all 6 custom materials applied through Naga,
        // and assert exact Rust <-> WGSL Frame uniform layout match below 49,152 B.
        let fwd_src = forward(Some(&graph), true, true, true);
        assert!(fwd_src.contains("f.material_ids[5]"));
        assert!(fwd_src.contains("f.material_params[5]"));
        let fwd_linked = crate::gpu::shader_source::link(&fwd_src, true);
        let module = validate_wgsl("forward_6_materials", &fwd_linked);
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).unwrap();
        let frame_ty = module
            .types
            .iter()
            .find_map(|(h, ty)| (ty.name.as_deref() == Some("Frame")).then_some(h))
            .expect("Frame struct in WGSL");
        let wgsl_frame_size = layouter[frame_ty].size as usize;
        assert_eq!(wgsl_frame_size, std::mem::size_of::<Frame>());
        assert!(wgsl_frame_size < 49_152, "Frame uniform too large: {wgsl_frame_size} B");

        // Verify maximum 64-pass / 64-material population in Modules::targets never panics.
        let mut max_graph = graph.clone();
        max_graph.materials.clear();
        max_graph.passes.clear();
        for i in 0..world::graphics::MAX_MATERIALS {
            max_graph.materials.push(world::graphics::Material {
                id: format!("m{i}"),
                entities: vec![],
                terrain: true,
                params: [i as f32, 0.0, 0.0, 1.0],
                source: "return SurfaceOutput(p.base, p.roughness, p.metallic, vec3f(0.));".into(),
            });
        }
        for i in 0..world::graphics::MAX_SCREEN_PASSES {
            max_graph.passes.push(world::graphics::Pass {
                id: format!("p{i}"),
                stage: world::graphics::Stage::Compute,
                inputs: vec![if i == 0 { "scene".into() } else { format!("o{}", i - 1) }],
                output: format!("o{i}"),
                params: [0.0, 0.0, 0.0, i as f32],
                source: "return p.color;".into(),
            });
        }
        let max_modules = Modules { spec: Some(max_graph), items: vec![] };
        max_modules.targets(&p.scene, &run.state, 1.0, &mut frame);
        assert_eq!(frame.material_params[63], Vec4::new(63.0, 0.0, 0.0, 1.0));
        assert_eq!(frame.pass_params[63], Vec4::new(0.0, 0.0, 0.0, 63.0));
    }
}
