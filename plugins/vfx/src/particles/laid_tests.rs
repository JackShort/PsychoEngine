//! Particles in the air reach the display in a pass of their own or in the last one,
//! and the picture is the same.
use render::plugin::{FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use render::Game;
use world::plugin::{PluginId, PluginState};

const SIZE: [u32; 2] = [320, 240];
/// Whether the plugin below says that it draws over the picture. It never does.
static OVER: AtomicBool = AtomicBool::new(false);

struct Over;
impl RenderPlugin for Over {
    fn id(&self) -> PluginId {
        "over"
    }
    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::Overlay]
    }
    fn is_active(&self, project: &world::Project) -> bool {
        project.game.name == "Laid"
    }
    fn create(&self, _: &GpuCtx<'_>, _: &world::Project) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(Over))
    }
}
impl RenderPluginInstance for Over {
    fn id(&self) -> PluginId {
        "over"
    }
    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::Overlay]
    }
    fn prepare(&mut self, _: &GpuCtx<'_>, _: Option<&dyn PluginState>, _: &FrameView<'_>) {}
    fn encode(&mut self, _: RenderStage, _: &mut wgpu::CommandEncoder, _: &RenderPassCtx<'_>) {}
    fn draws_overlay(&self) -> bool {
        OVER.load(Ordering::Relaxed)
    }
}

/// Smoke around a pillar: some of it in front and some behind.
fn scene() -> (Game, String, Vec<u8>) {
    let mut stream = art::visual::Stream::default();
    for (x, z) in [(-0.3f32, 0.), (0.3, 0.)] {
        for y in [0., 2.4] {
            stream.vertices.push(art::visual::ModelVertex::new(art::vec3(x, y, z), art::Vec3::Z, art::vec2(x, y)));
        }
    }
    stream.indices.extend([0, 2, 3, 0, 3, 1]);
    let mut piece = art::visual::Piece::measure(&stream, 0).unwrap();
    piece.material = art::visual::Finish { color: [0.85, 0.3, 0.2, 1.], roughness: 0.6, ..Default::default() };
    let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
    let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
    manifest.pages.push(page);
    manifest.visuals.models.push(art::visual::Model { source: "pillar".into(), pieces: vec![piece], ..Default::default() });
    manifest.visuals.slots.push(0);
    let mut project = world::fixtures::example();
    project.game.name = "Laid".into();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = Some(world::Terrain::default());
    project.game.play = Some(world::Play::default());
    let asset = json!({"format": "model", "digest": "abc", "source": "pillar.glb", "license": "fixture"});
    project.assets.insert("pillar".into(), serde_json::from_value(asset).unwrap());
    let smoke = |id: &str, z: f32, color: &str| {
        json!({"id": id, "name": id, "components": {"Transform": {"translation": [-0.2, 0.4, z]}, "Emitter": {"kind": "smoke", "rate": 30, "color": color,
            "simulation": {"capacity": 64, "lifetime": 2, "velocity": [0.2, 0.8, 0], "spread": [0.4, 0.3, 0.1], "radius": [0.15, 0.4]}}}})
    };
    let entities = json!([
        {"id": "camera", "name": "Camera", "components": {"Transform": {"translation": [0, 1, 5]}, "Camera": {"target": [0, 1, 0], "fov": 40}}},
        {"id": "pillar", "name": "Pillar", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "pillar"}}},
        smoke("before", 0.8, "#e0e4ea"),
        smoke("behind", -0.8, "#3a3f46")
    ]);
    for (tag, entity) in (2000..).zip(entities.as_array().unwrap()) {
        manifest.labels.insert(tag, entity["id"].as_str().unwrap().into());
    }
    project.scene = serde_json::from_value(json!({"schema": 1, "scene": project.game.scene, "entities": entities})).unwrap();
    let rules = "return {step(f){return {state:{t:f.tick}}}}";
    project.scripts.insert(project.game.rules.clone(), rules.into());
    let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
    (game, serde_json::to_string(&manifest).unwrap(), base)
}

/// The pictures after a second and a little later, and the passes of the last frame.
fn film(over: bool, scale: f32) -> (Vec<Vec<u8>>, String) {
    OVER.store(over, Ordering::Relaxed);
    let (mut game, manifest, base) = scene();
    let level = render::Level { base, coarse: None };
    let mut r = render::Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], scale, false, None, None, None, level).expect("open_headless");
    let mut pictures = vec![];
    for tick in 0..72 {
        game.advance(1).unwrap();
        // The view turns a little, so that history has somewhere to come from.
        let options = json!({"eye": [tick as f32 * 0.004, 1, 5], "target": [0, 1, 0], "fov": 40}).to_string();
        if tick >= 60 && tick % 4 == 3 {
            r.request_capture();
        }
        assert!(r.draw(&game, &options).unwrap());
        if tick >= 60 && tick % 4 == 3 {
            pictures.push(r.take_capture().unwrap().unwrap().rgba);
        }
    }
    (pictures, r.frame_graph())
}

#[test]
fn particles_laid_on_last_look_the_same() {
    card_turn::take();
    crate::register_render();
    render::plugin::register_global_render_plugin(Over);
    for scale in [1., 0.6] {
        let ((apart, passes), (last, fewer)) = (film(true, scale), film(false, scale));
        assert!(passes.contains("particle_overlay") || passes.contains("particleOverlay"), "no pass of their own: {passes}");
        assert!(fewer.len() < passes.len(), "as many passes as before");
        for (n, (a, b)) in apart.iter().zip(&last).enumerate() {
            let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            let off = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 1).count();
            println!("scale {scale}, picture {n}: at most {most} of 255 apart, {off} values by more than 1");
            assert!(most <= 2 && off * 1000 < a.len(), "picture {n} at {scale} is another: {most}, {off}");
        }
        let spread = last[0].chunks(4).map(|p| p[0]).max().unwrap() - last[0].chunks(4).map(|p| p[0]).min().unwrap();
        assert!(spread > 60, "nothing to see: {spread}");
    }
}
