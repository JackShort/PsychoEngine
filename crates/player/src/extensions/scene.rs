//! Optional read-only scene attachments shared by all GPU ABI 1 passes.
//! Resolve tags at the coverage test (alpha-tested cutouts included), and
//! write final world shading normals in the opaque forward pass. Surface
//! IDs share the coverage test. No signal needs a second geometry pass.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Demand {
    pub normals: bool,
    pub ids: bool,
    pub material_ids: bool,
    pub deformation:bool,
    pub fixed_products: bool,
    /// Diffuse light on skin, kept apart for the subsurface filter. Present
    /// when the world holds skin and the attachments fit.
    pub scatter: bool,
}

/// A device without raised limits gives one sample of the forward pass this
/// many bytes across its colour attachments.
const SAMPLE_BYTES: usize = 32;
/// Whether a piece of any model in the world, or the look an entity gives
/// one of its parts, is skin. A sealed world keeps a model's families in its
/// catalogue alone.
pub fn holds_skin(models: &art::visual::Catalog, project: &world::Project) -> bool {
    use world::shading::Family::Skin;
    fn layered(v: &world::Visual) -> bool {
        v.shading.is_some_and(|s| s.family == Skin) || v.parts.iter().any(layered)
    }
    let cooked = |m: &art::visual::Model| m.pieces.iter().any(|p| p.material.shading.is_some_and(|s| s.family == Skin));
    models.models.iter().any(cooked) || project.scene.entities.iter().any(|e| e.components.visual.as_ref().is_some_and(layered))
}

impl Demand {
    pub fn new(project: &world::Project, fixed_products: bool) -> Result<Self, String> {
        let mut result = Self { fixed_products, ..Self::default() };
        if let Some(play) = project.game.host() {
            for (id, plugin) in &play.plugins {
                let Some(graph) = plugin.manifest.gpu.as_ref() else { continue };
                let choice = graph.select_product(fixed_products, play.plugin_inputs.get(id).map(|p| &p.buffers))?;
                result.deformation |= !graph.deformations.is_empty();
                for pass in &graph.passes {
                    let pass = graph.resolved_pass(pass, choice.as_ref());
                    result.normals |= pass.requests("@normals");
                    result.ids |= pass.requests("@ids");
                    result.material_ids |= pass.requests("@materialIds");
                }
            }
        }
        Ok(result)
    }
    /// Adds the attachment for light on skin to a world that holds any.
    /// Every plugin signal at once leaves no room for it. Skin then scatters
    /// on the surface alone, as it does at a distance.
    pub fn with_skin(mut self, held: bool) -> Self {
        self.scatter = held && self.bytes() + 8 <= SAMPLE_BYTES;
        self
    }
    fn bytes(&self) -> usize {
        16 + 4 * (self.normals as usize + self.ids as usize + self.material_ids as usize)
    }

    pub fn formats(&self) -> &'static [TextureFormat] {
        use TextureFormat::{R32Uint, Rgba8Unorm};
        let count = self.ids as usize + self.material_ids as usize;
        // Skin light comes last, so the plugin signals keep their places.
        match (self.scatter, self.normals, count) {
            (true, true, 0) => &[HDR, HDR, Rgba8Unorm, HDR],
            (true, true, _) => &[HDR, HDR, Rgba8Unorm, R32Uint, HDR],
            (true, false, _) => &[&[HDR, HDR, HDR][..], &[HDR, HDR, R32Uint, HDR], &[HDR, HDR, R32Uint, R32Uint, HDR]][count],
            (false, true, _) => &[HDR, HDR, Rgba8Unorm, R32Uint, R32Uint][..3+count],
            (false, false, _) => &[HDR, HDR, R32Uint, R32Uint][..2+count],
        }
    }

    pub fn link(&self, source: String) -> String {
        let source=if self.deformation{world::extension_gpu::deformation::link(source)}else{source};
        if !self.normals && !self.ids && !self.material_ids && !self.scatter {
            return source;
        }
        let mut fields = String::new();
        let mut normal = "";
        let mut id = String::new();
        if self.normals {
            fields.push_str("@location(2) sceneNormal:vec4f,");
            normal = "o.sceneNormal=vec4f(.5+.5*n,1.);";
        }
        if self.ids {
            fields.push_str(if self.normals {
                "@location(3) objectTag:u32,"
            } else {
                "@location(2) objectTag:u32,"
            });
            id.push_str("o.objectTag=u32(v.data.x);");
        }
        if self.material_ids {
            let index = 2 + self.normals as usize + self.ids as usize;
            fields.push_str(&format!("@location({index}) materialId:u32,"));
            id.push_str("o.materialId=v.props.z+1u;");
        }
        let mut skin = "";
        if self.scatter {
            let index = self.formats().len() - 1;
            fields.push_str(&format!("@location({index}) scatter:vec4f,"));
            skin = "o.scatter=scatter;";
        }

        source
            .replace("/*OE_SIGNAL_FIELDS*/", &fields)
            .replace("/*OE_COVERAGE_ID*/", &id)
            .replace("/*OE_NORMAL_OUT*/", normal)
            .replace("/*OE_SCATTER_OUT*/", skin)
    }

    pub fn allocate(&self, d: &Device, width: u32, height: u32) -> Maps {
        Maps {
            normals: self.normals.then(|| {
                Image::new(
                    d,
                    "plugin.normals",
                    width,
                    height,
                    TextureFormat::Rgba8Unorm,
                )
            }),
            ids: self
                .ids
                .then(|| Image::new(d, "plugin.ids", width, height, TextureFormat::R32Uint)),
            material_ids: self.material_ids
                .then(|| Image::new(d, "plugin.materialIds", width, height, TextureFormat::R32Uint)),
            scatter: self.scatter.then(|| Image::new(d, "skin.scatter", width, height, HDR)),
        }
    }
}

pub(super) struct Maps {
    pub normals: Option<Image>,
    pub ids: Option<Image>,
    pub material_ids: Option<Image>,
    pub scatter: Option<Image>,
}
impl Maps {
    /// In attachment order, as `Demand::formats` lists them.
    pub fn iter(&self) -> impl Iterator<Item = &Image> {
        self.normals.iter().chain(self.coverage()).chain(self.scatter.iter())
    }
    pub fn coverage(&self) -> impl Iterator<Item = &Image> {
        self.ids.iter().chain(self.material_ids.iter())
    }
    fn holds_scatter(&self, image: &Image) -> bool {
        self.scatter.as_ref().is_some_and(|s| std::ptr::eq(s, image))
    }
}

impl Targets {
    /// `scatter` says whether the skin filter reads the skin light this
    /// frame. Without a reader it is not kept, which spares a tiled GPU the
    /// write of a whole target.
    pub(super) fn forward_attachments(
        &self,
        preserve_ids: bool,
        scatter: bool,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 6] {
        let mut out = [
            attach(&self.color.view, false),
            attach(&self.motion.view, false),
            None,
            None,
            None,
            None,
        ];
        for (slot, img) in out[2..].iter_mut().zip(self.signals.iter()) {
            let mut a = attach(
                &img.view,
                preserve_ids && img.texture.format() == TextureFormat::R32Uint,
            )
            .unwrap();
            if !matches!(a.ops.load, w::LoadOp::Load) {
                a.ops.load = w::LoadOp::Clear(w::Color::TRANSPARENT);
            }
            if !scatter && self.signals.holds_scatter(img) {
                a.ops.store = w::StoreOp::Discard;
            }
            *slot = Some(a);
        }
        out
    }
    /// Preserve every forward color, motion, and signal attachment across the
    /// split refractive/transparent pass so opaque shading is never cleared.
    /// Skin light is the exception: its filter has run by then and nothing
    /// reads it again, so it is neither read back nor kept.
    pub(super) fn transparent_attachments(
        &self,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 6] {
        let mut out = [
            attach(&self.color.view, true),
            attach(&self.motion.view, true),
            None,
            None,
            None,
            None,
        ];
        for (slot, img) in out[2..].iter_mut().zip(self.signals.iter()) {
            let mut a = attach(&img.view, true).unwrap();
            if self.signals.holds_scatter(img) {
                a.ops = w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Discard };
            }
            *slot = Some(a);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid(code: &str) {
        use naga::valid::{Capabilities, ValidationFlags, Validator};
        let module = naga::front::wgsl::parse_str(code).unwrap_or_else(|e| panic!("{}", e.emit_to_string(code)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(code)));
    }

    #[test]
    fn skin_light_takes_the_last_attachment_when_the_sample_has_room() {
        let source = super::super::graphics::forward(None, true);
        for mask in 0..8 {
            let plain = Demand { normals: mask & 1 != 0, ids: mask & 2 != 0, material_ids: mask & 4 != 0, ..Demand::default() };
            let wide = plain.with_skin(true);
            let fits = wide.scatter;
            // Only every plugin signal at once crowds it out.
            assert_eq!(fits, mask != 7);
            assert!(!plain.with_skin(false).scatter);
            let bytes = |formats: &[TextureFormat]| formats.iter().map(|f| if *f == HDR { 8 } else { 4 }).sum::<usize>();
            assert!(bytes(wide.formats()) <= SAMPLE_BYTES, "{mask}");
            if fits {
                // The plugin signals keep their places.
                assert_eq!(wide.formats(), [plain.formats(), &[HDR]].concat(), "{mask}");
            }
            let linked = wide.link(source.clone());
            assert_eq!(linked.contains("o.scatter=scatter;"), fits);
            assert_eq!(linked.contains(&format!("@location({}) scatter:vec4f,", wide.formats().len() - 1)), fits);
            assert!(!linked.contains("OE_SCATTER_OUT") || mask == 0 && !fits);
            valid(&crate::gpu::shader_source::link(&linked, true));
        }
        valid(&crate::gpu::shader_source::link(&crate::skin::source(), false));
    }

    #[test]
    fn only_a_world_that_holds_skin_asks_for_its_light() {
        use world::shading::{Family, Shading};
        let mut project = world::fixtures::example();
        let piece = |family| art::visual::Piece {
            material: art::visual::Finish { shading: Some(Shading { family, ..Shading::default() }), ..Default::default() },
            ..Default::default()
        };
        let models = |pieces| art::visual::Catalog { models: vec![art::visual::Model { pieces, ..Default::default() }], ..Default::default() };
        // A sealed world names a model's families in its catalogue.
        assert!(!holds_skin(&art::visual::Catalog::default(), &project));
        assert!(!holds_skin(&models(vec![piece(Family::Fabric), piece(Family::Hair)]), &project));
        assert!(holds_skin(&models(vec![piece(Family::Fabric), piece(Family::Skin)]), &project));
        // An entity can also give one of its parts the look.
        let entity = |look| serde_json::from_value(json!({"id":"bust","name":"Bust","components":{"Visual":look}})).unwrap();
        project.scene.entities.push(entity(json!({"kind":"sphere","parts":[{"kind":"box","shading":{"family":"hair"}}]})));
        assert!(!holds_skin(&art::visual::Catalog::default(), &project));
        project.scene.entities.push(entity(json!({"kind":"sphere","parts":[{"kind":"box","shading":{"family":"skin"}}]})));
        assert!(holds_skin(&art::visual::Catalog::default(), &project));
        assert!(!Demand::new(&project, false).unwrap().scatter);
        assert!(Demand::new(&project, false).unwrap().with_skin(true).scatter);
    }
}
