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

    pub fn formats(&self) -> &'static [TextureFormat] {
        use TextureFormat::{R32Uint, Rgba8Unorm};
        let count = self.ids as usize + self.material_ids as usize;
        if self.normals {
            &[HDR, HDR, Rgba8Unorm, R32Uint, R32Uint][..3+count]
        } else {
            &[HDR, HDR, R32Uint, R32Uint][..2+count]
        }
    }

    pub fn link(&self, source: String) -> String {
        let source=if self.deformation{world::extension_gpu::deformation::link(source)}else{source};
        if !self.normals && !self.ids && !self.material_ids {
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

        source
            .replace("/*OE_SIGNAL_FIELDS*/", &fields)
            .replace("/*OE_COVERAGE_ID*/", &id)
            .replace("/*OE_NORMAL_OUT*/", normal)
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
        }
    }
}

pub(super) struct Maps {
    pub normals: Option<Image>,
    pub ids: Option<Image>,
    pub material_ids: Option<Image>,
}
impl Maps {
    pub fn iter(&self) -> impl Iterator<Item = &Image> {
        self.normals.iter().chain(self.coverage())
    }
    pub fn coverage(&self) -> impl Iterator<Item = &Image> {
        self.ids.iter().chain(self.material_ids.iter())
    }
}

impl Targets {
    pub(super) fn forward_attachments(
        &self,
        preserve_ids: bool,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 5] {
        let mut out = [
            attach(&self.color.view, false),
            attach(&self.motion.view, false),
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
            *slot = Some(a);
        }
        out
    }
    /// Preserve every forward color, motion, and signal attachment across the
    /// split refractive/transparent pass so opaque shading is never cleared.
    pub(super) fn transparent_attachments(
        &self,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 5] {
        let mut out = [
            attach(&self.color.view, true),
            attach(&self.motion.view, true),
            None,
            None,
            None,
        ];
        for (slot, img) in out[2..].iter_mut().zip(self.signals.iter()) {
            *slot = attach(&img.view, true);
        }
        out
    }
}
