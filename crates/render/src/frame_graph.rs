//! Keep a lightweight pass journal as the renderer encodes a frame.
//! Expand it only on explicit inspection. Cross-frame references are labelled
//! by physical object, never by which frame a delayed GPU timer came from.
use super::*;
use serde_json::json;

#[derive(Copy, Clone, Default)]
pub(super) enum Pass {
    #[default]
    Visibility,
    /// The cut of the sun's clustered casters.
    Casters,
    Shadow(usize),
    DistantShadows,
    LocalShadows,
    CloudShadow,
    HazeShadow,
    Bounce,
    Rtt(usize),
    Depth,
    Refine,
    VisRaster,
    CustomGbuf,
    Forward,
    Glossy,
    Subsurface,
    Refraction,
    Transparent,
    Volume,
    Pyramid,
    Particles,
    ParticleLayer,
    ParticleOverlay,
    Glow,
    Occlusion,
    Clouds,
    Compose,
    Deformation,
    NativePlugin(usize, crate::plugin::RenderStage),
    Program(usize),
    Temporal,
    Spatial,
    Bloom,
    Present,
    PresentAloft,
    Overlay,
    Debug,
}
#[derive(Default)]
pub(super) struct Journal {
    order: Vec<Pass>,
    /// The timestamps between passes, while somebody measures.
    pub marks: Option<crate::marks::Marks>,
}
impl Journal {
    pub fn has_refraction(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::Refraction))
    }
    pub fn draws_transparent(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::Transparent | Pass::Refraction))
    }
    pub fn has_subsurface(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::Subsurface))
    }
    pub fn has_depth_prepass(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::Depth))
    }
    pub fn has_visbuffer(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::VisRaster))
    }
    pub fn has_custom_gbuf(&self) -> bool {
        self.order.iter().any(|p| matches!(p, Pass::CustomGbuf))
    }
    pub fn add(&mut self, pass: Pass) {
        self.order.push(pass);
    }
    /// The GPU time of what `e` records from here on goes to `name`, until the next part or [`Self::end`].
    pub fn part(&mut self, e: &mut wgpu::CommandEncoder, name: &'static str) {
        if let Some(marks) = &mut self.marks {
            marks.begin(e, crate::gpu_parts::Name::Pass(name));
        }
    }
    /// What `e` records from here on has no name.
    pub fn end(&mut self, e: &mut wgpu::CommandEncoder) {
        if let Some(marks) = &mut self.marks {
            marks.end(e);
        }
    }
    pub fn native_stages_for(&self, index: usize) -> Vec<&'static str> {
        self.order
            .iter()
            .filter_map(|p| match *p {
                Pass::NativePlugin(i, stage) if i == index => Some(stage.name()),
                _ => None,
            })
            .collect()
    }
}
pub(super) struct Layout {
    resources: Vec<Value>,
    stages: Vec<Value>,
    atmosphere: Option<Value>,
    native_plugins: Vec<Value>,
}
impl Layout {
    fn new() -> Self {
        Self {
            resources: vec![],
            stages: vec![],
            atmosphere: None,
            native_plugins: vec![],
        }
    }
    pub(super) fn image(&mut self, key: &str, img: &Image, persistent: bool) {
        self.resources.push(json!({"id":key,"physical":img.name,"extent":[img.width,img.height],
           "samples":1,"layers":img.texture.depth_or_array_layers(),"format":format!("{:?}",img.texture.format()),"bytes":img.bytes,"persistent":persistent}))
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn raw_image(
        &mut self,
        key: &str,
        physical: &str,
        width: u32,
        height: u32,
        format: w::TextureFormat,
        bytes: usize,
        persistent: bool,
    ) {
        self.resources.push(json!({"id":key,"physical":physical,"extent":[width,height],
           "samples":1,"layers":1,"format":format!("{format:?}"),"bytes":bytes,"persistent":persistent}))
    }
    pub(super) fn stage(&mut self, name: &str, kind: &str, reads: &[&str], writes: &[&str], buffers: &[&str]) {
        self.stages
            .push(json!({"index":self.stages.len(),"name":name,"kind":kind,
            "reads":reads,"writes":writes,"bufferGroups":buffers}))
    }
    fn display(&mut self, c: &w::SurfaceConfiguration) {
        self.resources.push(
            json!({"id":"display","physical":"surface","extent":[c.width,c.height],
            "samples":1,"format":format!("{:?}",c.format),"bytes":null,"external":true}),
        )
    }
    fn finish(mut self, frame: u32, tick: u32) -> String {
        let mut logical = 0u64;
        let mut used = std::collections::BTreeMap::new();
        for r in &mut self.resources {
            let mut first = None;
            let mut last = None;
            for (i, stage) in self.stages.iter().enumerate() {
                if ["reads", "writes"]
                    .iter()
                    .any(|k| stage[*k].as_array().unwrap().contains(&r["id"]))
                {
                    first.get_or_insert(i);
                    last = Some(i);
                }
            }
            r["firstUse"] = json!(first);
            r["lastUse"] = json!(last);
            let n = r["bytes"].as_u64().unwrap_or(0);
            logical += n;
            used.insert(r["physical"].as_str().unwrap().to_owned(), n);
        }
        let physical = used.values().sum::<u64>();
        json!({"frame":frame,"tick":tick,"stages":self.stages,"textures":self.resources,"atmosphere":self.atmosphere,
               "nativePlugins":self.native_plugins,
               "logicalBytes":logical,"physicalBytes":physical,"savedBytes":logical-physical,
               "scope":"Frame targets, shadow maps and active local radiance. Persistent scene data, atlas, storage buffers, swapchain and driver-private memory are excluded from these byte totals. Intervals are inclusive."}).to_string()
    }
}
pub(super) fn unavailable() -> String {
    json!({"unavailable":"No frame has been submitted at this extent yet."}).to_string()
}
pub(super) fn plane(frame: u32, tick: u32, c: &w::SurfaceConfiguration, depth: &Image) -> String {
    let mut out = Layout::new();
    out.display(c);
    out.image("unusedDepthBinding", depth, true);
    out.stage(
        "spritesAndInterface",
        "render",
        &[],
        &["display"],
        &["interface", "sprites"],
    );
    out.finish(frame, tick)
}
impl Renderer {
    fn atmosphere_layout(&self) -> Value {
        let f=&self.frame;
        let dome=&self.steady.dome;
        let last=self.clock.as_ref().and_then(|c| c.recent_air_passes());
        let timing=last.map(|(frame,[forward,compose,history])|json!({
            "frame":frame, "source":"timestamp-query", "unit":"ms",
            "forward":forward,"composition":compose,"temporal":history
        }));
        let bytes:usize=self.targets.history.iter().map(|h|h.bytes).sum();
        json!({
            "optics":dome.optics_report(f),
            "medium":self.steady.medium.report(f,self.clock.as_ref()),
            "clouds":self.steady.clouds.report(f,&self.targets.clouds,dome,self.clock.as_ref()),
            "skyBytes":dome.bytes+dome.cloud_sky_bytes(), "exposure":f.grade.y,
            "shadows":{"direction":f.sun.truncate().to_array(),"clouds":f.weather.y,
                "cloudShadowActive":f.cloud_ctrl[1]!=0,
                "nearPitchM":f.grade.z,"farPitchM":f.grade.w},
            "history":{"sharedBytes":bytes,"reset":f.settings[1]!=0,"dedicatedBytes":self.targets.clouds.bytes()},
            "timing":timing,
            "timingScope":"Whole shared passes. Unavailable before the first completed batch, on unsupported devices or after draining timings."
        })
    }
    pub(super) fn describe_frame(&self) -> String {
        if self.generation == 0 {
            return unavailable();
        }
        let t = &self.targets;
        let i = (self.frames.saturating_sub(1) % 2) as usize;
        let mut out = Layout::new();
        out.atmosphere = Some(self.atmosphere_layout());
        out.native_plugins = self
            .native_plugins
            .iter()
            .enumerate()
            .map(|(idx, plugin)| {
                json!({
                    "id": plugin.id(),
                    "stages": plugin.stages().iter().map(|s| s.name()).collect::<Vec<_>>(),
                    "executedStages": self.journal.native_stages_for(idx),
                    "report": plugin.report(),
                })
            })
            .collect();
        let shadows = ["shadowNear", "shadowFar"];
        let mapped = self.steady.local.plan.entries.iter().any(|v| v.valid);
        let mut illumination = shadows.to_vec();
        if self.frame.cascade[0] > 2 {
            out.image("shadowDistant", &self.steady.distant.image, true);
            illumination.push("shadowDistant");
        }
        if mapped {
            out.image("localShadows", &self.steady.local.image, true);
            illumination.push("localShadows");
        }
        let cloud_active = self.frame.cloud_ctrl[0] != 0 && t.clouds.active();
        let cloud_shadow = cloud_active && self.frame.cloud_ctrl[1] != 0;
        if cloud_shadow {
            out.image("cloudShadow", self.steady.clouds.shadow_image(), true);
            illumination.push("cloudShadow");
        }
        let haze_shadow = self.frame.haze_ctrl.x > 0.;
        if haze_shadow && let Some(image) = self.steady.haze.image() {
            out.image("softShadow", image, true);
            illumination.push("softShadow");
        }
        if cloud_active {
            out.image("cloudHistory", t.clouds.hist_image(i), true);
            out.image("cloudMeta", t.clouds.meta_image(i), true);
        }
        let local = self.frame.reflection_counts[0] > 0 && self.frame.settings[3] != 3;
        if local {
            out.image("localRadiance", &self.steady.transport.reflection_map, true)
        }
        if let Some(rtt_img) = self.steady.rtt.image() {
            out.image("rttTargets", rtt_img, true);
        }
        for (id, img) in shadows.iter().zip(self.steady.shadow.iter()) {
            out.image(id, img, true)
        }
        for (id, img) in [
            ("opaque", &t.color),
            ("motion", &t.motion),
            ("depth", &t.depth),
            ("contactTrace", &t.contact_trace),
            ("contact", &t.contact),
            ("scene", &t.water),
            ("bloom", &t.bloom.half),
        ] {
            out.image(id, img, false)
        }
        if self.journal.has_refraction() {
            out.image("refractionScene", &t.scene, false);
        }
        if self.journal.draws_transparent() {
            out.image("veil", &t.veil, false);
        }
        if self.journal.has_visbuffer()
            && let Some(vis) = &t.vis
        {
            out.image("visGbuf0", &vis.gbuf0, false);
            out.image("visGbuf1", &vis.gbuf1, false);
        }
        if self.journal.has_custom_gbuf()
            && let Some(cg) = &t.custom_gbuf
        {
            let layer_bytes = cg.bytes / 2;
            out.raw_image(
                "customGbuf0",
                "custom material gbuf0",
                cg.size.0,
                cg.size.1,
                w::TextureFormat::Rgba32Uint,
                layer_bytes,
                false,
            );
            out.raw_image(
                "customGbuf1",
                "custom material gbuf1",
                cg.size.0,
                cg.size.1,
                w::TextureFormat::Rgba32Uint,
                layer_bytes,
                false,
            );
        }
        out.image("pyramid", &t.hiz, true);
        for map in t.signals.iter() {
            out.image(map.name, map, false);
        }
        out.image("wide", &t.wide, true);
        if let Some(layer) = &t.particles {
            out.image("particleLayer", &layer.image, true);
            out.image("particleHidden", &layer.hidden, false);
            out.image("particleOutlinesPrevious", &layer.open[1 - i], true);
            out.image("particleOutlines", &layer.open[i], true);
        }
        out.image("previous", &t.history[1 - i], true);
        out.image("current", &t.history[i], true);
        if self.film.is_none() {
            out.display(&self.config)
        }
        let spec = self.program.graph.spec.as_ref();
        if let Some(plan) = &t.custom.plan {
            for r in &plan.resources {
                out.image(
                    &format!("output/{}", r.logical),
                    &t.custom.images[r.physical],
                    false,
                );
            }
        }
        let logical = |name: &str| {
            if name == "scene" {
                "scene".to_owned()
            } else {
                format!("output/{name}")
            }
        };
        let mut final_scene = "scene".to_owned();
        let mut shown = "current";
        let mut prepass = false;
        for pass in &self.journal.order {
            match *pass {
                Pass::Visibility => out.stage(
                    "visibility",
                    "compute",
                    if self.steady.world.cuts().next().is_some() {
                        &["pyramid", "wide"]
                    } else {
                        &["pyramid"]
                    },
                    &[],
                    &["draw lists", "cluster feedback"],
                ),
                Pass::Casters => out.stage(
                    "casters",
                    "compute",
                    &[],
                    &[],
                    &["draw lists", "cluster feedback"],
                ),
                Pass::Shadow(layer) => out.stage(
                    shadows[layer],
                    "render",
                    &[],
                    &[shadows[layer]],
                    &["instances", "poses"],
                ),
                Pass::DistantShadows => out.stage(
                    "shadowDistant",
                    "render",
                    &[],
                    &["shadowDistant"],
                    &["instances", "poses"],
                ),
                Pass::LocalShadows => out.stage(
                    "localShadows",
                    "render",
                    &[],
                    &["localShadows"],
                    &["poses", "draw lists", "materials"],
                ),
                Pass::CloudShadow => out.stage(
                    "cloudShadow",
                    "compute",
                    &[],
                    if cloud_shadow { &["cloudShadow"] } else { &[] },
                    &["cloud LUTs"],
                ),
                Pass::HazeShadow => out.stage("softShadow", "render", &[], &["softShadow"], &["draw lists", "materials"]),
                Pass::Bounce => out.stage(
                    "indirect",
                    "compute",
                    &illumination,
                    if self.frame.reflection_counts[2] > 0 {
                        &["localRadiance"]
                    } else {
                        &[]
                    },
                    &["probes previous", "probes current", "lights", "scene BVH"],
                ),
                Pass::Rtt(slot) => out.stage(
                    &format!("rtt.{slot}"),
                    "render",
                    &illumination,
                    &["rttTargets"],
                    &["draw lists", "materials", "lights", "probes current"],
                ),
                Pass::Depth => {
                    prepass = true;
                    let mut depth_writes = vec!["opaque", "motion", "depth"];
                    for tags in t.signals.coverage() {
                        depth_writes.push(tags.name);
                    }
                    out.stage(
                        "clusterDepth",
                        "render",
                        &[],
                        &depth_writes,
                        &["draw lists", "poses"],
                    )
                }
                Pass::Refine => out.stage(
                    "currentDepth",
                    "compute",
                    &["depth"],
                    &["pyramid", "wide"],
                    &["draw lists", "cluster feedback"],
                ),
                Pass::VisRaster => out.stage(
                    "visBufferRaster",
                    "compute",
                    &[],
                    &["visGbuf0", "visGbuf1"],
                    &["sw cluster queue", "vis depth", "vis payload", "model geometry"],
                ),
                Pass::CustomGbuf => out.stage(
                    "customGbuf",
                    "render",
                    &["depth"],
                    &["customGbuf0", "customGbuf1"],
                    &["draw lists", "materials", "custom material params", "poses"],
                ),
                Pass::Forward => {
                    let ids = matches!(self.frame.settings[2], 4 | 12);
                    let mut inputs = if ids { vec![] } else { illumination.clone() };
                    if !ids && local {
                        inputs.push("localRadiance")
                    }
                    if !ids && self.frame.rtt[1] != 0 && self.steady.rtt.is_allocated() {
                        inputs.push("rttTargets")
                    }
                    if !ids && self.journal.has_custom_gbuf() {
                        inputs.push("customGbuf0");
                        inputs.push("customGbuf1");
                    }
                    if !ids && self.journal.has_visbuffer() {
                        inputs.push("visGbuf0");
                        inputs.push("visGbuf1");
                    }
                    if prepass {
                        inputs.push("depth")
                    }
                    let mut outputs = vec!["opaque", "motion", "depth"];
                    if !ids {
                        if let Some(normals) = &t.signals.normals {
                            outputs.push(normals.name);
                        }
                        if let Some(light) = &t.signals.scatter {
                            outputs.push(light.name);
                        }
                        if let Some(notes) = &t.signals.glossy {
                            outputs.push(notes.name);
                        }
                        if let Some(indirect) = &t.signals.indirect {
                            outputs.push(indirect.name);
                        }
                        if !prepass {
                            for tags in t.signals.coverage() {
                                outputs.push(tags.name);
                            }
                        }
                    }
                    out.stage(
                        if ids { "objectIds" } else { "forward" },
                        "render",
                        &inputs,
                        &outputs,
                        &["draw lists", "materials", "lights", "probes current"],
                    )
                }
                // Reflections of glossy surfaces, on screen first and traced
                // where the screen has no answer.
                Pass::Glossy => out.stage(
                    "glossyReflections",
                    "compute",
                    match t.signals.glossy.is_some().then_some(t.signals.indirect.is_some()) {
                        Some(true) => &["glossy.notes", "indirect.gbuf", "depth", "opaque"],
                        Some(false) => &["glossy.notes", "skin.scatter", "depth", "opaque"],
                        None => &["skin.scatter", "indirect.gbuf", "depth", "opaque"],
                    },
                    &["opaque"],
                    &["lights", "probes current"],
                ),
                // Runs only with skin near enough for its light to spread
                // across pixels. Transparent surfaces draw after it.
                Pass::Subsurface => out.stage(
                    "skinDiffusion",
                    "render",
                    &["skin.scatter", "depth", "opaque"],
                    &["opaque"],
                    &[],
                ),
                // The copy of the opaque scene is part of this stage.
                Pass::Refraction => out.stage(
                    "refraction",
                    "render",
                    &["opaque", "depth", "refractionScene"],
                    &["refractionScene", "opaque", "motion", "veil"],
                    &["draw lists", "materials", "lights", "probes current"],
                ),
                // Transparent surfaces in a frame without glass.
                Pass::Transparent => out.stage(
                    "transparent",
                    "render",
                    &["opaque", "depth"],
                    &["opaque", "motion", "veil"],
                    &["draw lists", "materials", "lights", "probes current"],
                ),
                Pass::Volume => {
                    let mut reads = vec![];
                    if mapped {
                        reads.push("localShadows");
                    }
                    if cloud_shadow {
                        reads.push("cloudShadow");
                    }
                    if haze_shadow {
                        reads.push("softShadow");
                    }
                    out.stage(
                        "volumeLighting",
                        "compute",
                        &reads,
                        &[],
                        &["lights", "scattering volume"],
                    )
                }
                Pass::Pyramid => {
                    out.stage("depthHistory", "compute", &["depth"], &["pyramid"], &[])
                }
                Pass::Particles => out.stage(
                    "particles",
                    "compute",
                    &[],
                    &[],
                    &["particle states", "collision proxies"],
                ),
                Pass::Occlusion => {
                    out.stage(
                        "contactTrace",
                        "compute",
                        &["depth", "shadowNear"],
                        &["contactTrace"],
                        &[],
                    );
                    out.stage("contactFilter", "compute", &["contactTrace"], &["contact"], &[])
                }
                Pass::Clouds => out.stage(
                    "volumetricClouds",
                    "compute",
                    &["depth"],
                    if cloud_active { &["cloudHistory", "cloudMeta"] } else { &[] },
                    &["cloud LUTs"],
                ),
                Pass::Compose => {
                    let mut reads = vec!["opaque", "motion", "depth", "contact"];
                    if let Some(indirect) = &t.signals.indirect {
                        reads.push(indirect.name);
                    }
                    if self.journal.draws_transparent() {
                        reads.push("veil");
                    }
                    if mapped {
                        reads.push("localShadows");
                    }
                    if cloud_shadow {
                        reads.push("cloudShadow");
                    }
                    if haze_shadow {
                        reads.push("softShadow");
                    }
                    if cloud_active {
                        reads.push("cloudHistory");
                        reads.push("cloudMeta");
                    }
                    out.stage(
                        "atmosphere",
                        "render",
                        &reads,
                        &["scene"],
                        &["lights", "particles"],
                    )
                }
                Pass::Deformation => {
                    if self.steady.world.visuals.as_ref().is_some_and(|m| m.has_gpu_presentation_sim()) {
                        out.stage("presentationSim", "compute", &[], &[], &["vertex history"]);
                    }
                }
                Pass::NativePlugin(idx, stage) => {
                    if let Some(plugin) = self.native_plugins.get(idx) {
                        use crate::plugin::RenderStage;
                        let name = format!("plugin.{}.{}", plugin.id(), stage.name());
                        let (reads, writes, buffers): (Vec<&str>, Vec<&str>, Vec<&str>) = match stage {
                            RenderStage::PreCompute => (
                                vec![],
                                vec![],
                                vec!["frameUniform", "lights", "lightClusters", "scene BVH"],
                            ),
                            RenderStage::VertexDeform => (
                                vec![],
                                vec![],
                                vec!["frameUniform", "vertexDeltas"],
                            ),
                            RenderStage::PreShadow => (
                                vec![],
                                vec![],
                                vec!["frameUniform", "lights", "scene BVH"],
                            ),
                            RenderStage::Opaque => (
                                illumination.clone(),
                                vec!["opaque", "motion", "depth"],
                                vec!["frameUniform", "lights", "lightClusters", "scene BVH"],
                            ),
                            RenderStage::SkyAndAtmosphere => (
                                vec!["scene", "depth"],
                                vec!["scene"],
                                vec!["frameUniform", "lights", "lightClusters"],
                            ),
                            RenderStage::Water => (
                                vec!["scene", "depth"],
                                vec!["scene", "motion", "depth"],
                                vec!["frameUniform", "lights", "lightClusters", "scene BVH"],
                            ),
                            RenderStage::Translucent => (
                                vec!["scene", "depth"],
                                vec!["scene", "motion"],
                                vec!["frameUniform", "lights", "lightClusters", "scene BVH"],
                            ),
                            RenderStage::PostLinear => (
                                vec!["scene", "depth", "motion"],
                                vec!["scene"],
                                vec!["frameUniform"],
                            ),
                            RenderStage::Overlay => (
                                vec![shown, "depth"],
                                vec![shown],
                                vec!["frameUniform"],
                            ),
                        };
                        out.stage(&name, stage.kind(), &reads, &writes, &buffers);
                    }
                }
                Pass::Program(n) => {
                    let p = &spec.unwrap().passes[n];
                    let inputs: Vec<_> = p.inputs.iter().map(|k| logical(k)).collect();
                    let input_names: Vec<_> = inputs.iter().map(String::as_str).collect();
                    final_scene = logical(&p.output);
                    out.stage(
                        &format!("custom.{}", p.id),
                        if p.stage == world::graphics::Stage::Compute {
                            "compute"
                        } else {
                            "render"
                        },
                        &input_names,
                        &[&final_scene],
                        &[],
                    )
                }
                Pass::Temporal => out.stage(
                    "temporal",
                    "render",
                    &[&final_scene, "motion", "previous"],
                    &["current"],
                    &[],
                ),
                Pass::Spatial => out.stage("spatialResolve", "render", &[&final_scene], &["current"], &[]),
                Pass::ParticleLayer => {
                    out.stage("particleLayer", "render", &["scene", "depth"], &["particleLayer", "particleHidden"], &["particles"]);
                }
                Pass::ParticleOverlay => {
                    out.stage(
                        "particleOverlay",
                        "render",
                        &["current", "motion", "particleLayer", "particleHidden", "particleOutlinesPrevious"],
                        &["previous", "particleOutlines"],
                        &[],
                    );
                    shown = "previous";
                }
                Pass::Bloom => out.stage("bloom", "render", &[shown], &["bloom"], &[]),
                Pass::Glow => {
                    let mut reads = vec!["previous", "motion"];
                    if t.particles.is_some() {
                        reads.push("particleLayer");
                    }
                    out.stage("glow", "render", &reads, &["bloom"], &[]);
                }
                Pass::PresentAloft => out.stage(
                    "transfer",
                    "render",
                    &[shown, "bloom", "motion", "particleLayer", "particleHidden", "particleOutlinesPrevious"],
                    &["display", "particleOutlines"],
                    &[],
                ),
                Pass::Present => out.stage(
                    "transfer",
                    "render",
                    &[shown, "bloom"],
                    &["display"],
                    &[],
                ),
                Pass::Debug => out.stage("diagnostic", "render", &["opaque"], &["display"], &[]),
                Pass::Overlay => out.stage(
                    "interface",
                    "render",
                    &["depth", "display"],
                    &["display"],
                    &["interface"],
                ),
            }
        }
        out.finish(self.frames, self.last_tick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_records_past_96_passes_without_dropping() {
        let mut journal = Journal::default();
        for slot in 0..16 {
            journal.add(Pass::Rtt(slot));
        }
        for i in 0..64 {
            journal.add(Pass::Program(i));
        }
        for _ in 0..32 {
            journal.add(Pass::Shadow(0));
        }
        // Push passes well past the old 96-pass ceiling.
        journal.add(Pass::Refraction);
        journal.add(Pass::VisRaster);
        journal.add(Pass::NativePlugin(3, crate::plugin::RenderStage::Overlay));
        assert_eq!(journal.order.len(), 115);
        assert!(journal.has_refraction());
        assert!(journal.has_visbuffer());
        assert_eq!(journal.native_stages_for(3), vec!["overlay"]);
    }
}
