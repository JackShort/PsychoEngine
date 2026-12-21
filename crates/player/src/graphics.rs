//! Programmable linear-color passes, shared by game and cinematic frames.
//! Scene -> named scratch textures -> result. Reading and writing the same
//! texture in one dispatch is deliberately impossible.
use super::*;
use crate::timing::Timer;
use serde_json::{Value, json};
use world::graphics::{Graph, Stage};

enum Pipeline {
    Kernel(ComputePipeline),
    Pixel(RenderPipeline),
}
pub(super) struct Modules {
    pub spec: Option<Graph>,
    items: Vec<Pipeline>,
}
pub(super) fn forward(graph: Option<&Graph>, detail: bool, tiles: bool, rtt: bool) -> String {
    let src = include_str!("shaders/main.wgsl");
    let linked = crate::materials::link(graph.map_or_else(|| src.to_owned(), |g| g.apply_materials(src)),detail);
    let linked = crate::materials::link_virtual(linked, tiles);
    crate::materials::link_rtt(linked, rtt)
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
        out.material_ids = [[u32::MAX; 4]; 4];
        out.material_params = [Vec4::ZERO; 4];
        out.pass_params = [Vec4::ZERO; 4];
        for (i, (m, ids)) in graph.materials.iter().zip(out.material_ids.iter_mut()).enumerate() {
            for (id, tag) in m.entities.iter().zip(ids) {
                if let Some(index) = scene.entities.iter().position(|e| e.id == *id) {
                    *tag = 2000 + index as u32;
                }
            }
            out.material_params[i] = Vec4::from_array(state.material_param(&m.id, m.params, alpha));
        }
        for (i, p) in graph.passes.iter().enumerate() {
            out.pass_params[i] = Vec4::from_array(state.pass_param(&p.id, p.params, alpha));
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
        let names = ["scratch 0", "scratch 1", "scratch 2", "scratch 3"];
        for &name in names.iter().take(plan.physical_count) {
            out.images.push(Image::with_usage(
                d,
                name,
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
            let timing = 11 + i as u32;
            match program {
                Pipeline::Kernel(p) => dispatch(
                    e,
                    &pass.id,
                    p,
                    &self.bindings[i],
                    image.width.div_ceil(8),
                    image.height.div_ceil(8),
                    clock.map(|c| c.compute(timing)),
                ),
                Pipeline::Pixel(p) => quad(
                    e,
                    &pass.id,
                    p,
                    &self.bindings[i],
                    &self.images[plan.resources[i].physical].view,
                    clock.map(|c| c.render(timing)),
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
            } else if let Some((frame, ms)) = clock.and_then(|c| c.extension(i)) {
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
        p.game.armies.clear();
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
}
