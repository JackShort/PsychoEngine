//! Optional read-only scene attachments shared by all GPU ABI 1 passes.
//! Resolve tags at the coverage test (alpha-tested cutouts included), and
//! write final world shading normals in the opaque forward pass. Neither
//! signal requires a copy, a second geometry pass or a diagnostic render.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Demand {
    pub normals: bool,
    pub ids: bool,
    pub deformation:bool,
}

impl Demand {
    pub fn new(project: &world::Project) -> Self {
        let mut result = Self::default();
        if let Some(play) = project.game.host() {
            for graph in play
                .plugins
                .values()
                .filter_map(|p| p.manifest.gpu.as_ref())
            {
                result.deformation |= !graph.deformations.is_empty();
                for pass in &graph.passes {
                    result.normals |= pass.requests("@normals");
                    result.ids |= pass.requests("@ids");
                }
            }
        }
        result
    }

    pub fn formats(&self) -> &'static [TextureFormat] {
        use TextureFormat::{R32Uint, Rgba8Unorm};
        match (self.normals, self.ids) {
            (false, false) => &[HDR, HDR],
            (false, true) => &[HDR, HDR, R32Uint],
            (true, false) => &[HDR, HDR, Rgba8Unorm],
            (true, true) => &[HDR, HDR, Rgba8Unorm, R32Uint],
        }
    }

    pub fn link(&self, source: String) -> String {
        let source=if self.deformation{world::extension_gpu::deformation::link(source)}else{source};
        if !self.normals && !self.ids {
            return source;
        }
        let mut fields = String::new();
        let mut normal = "";
        let mut id = "";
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
            id = "o.objectTag=u32(v.data.x);";
        }

        source
            .replace("/*OE_SIGNAL_FIELDS*/", &fields)
            .replace("/*OE_COVERAGE_ID*/", id)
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
        }
    }
}

pub(super) struct Maps {
    pub normals: Option<Image>,
    pub ids: Option<Image>,
}
impl Maps {
    pub fn iter(&self) -> impl Iterator<Item = &Image> {
        self.normals.iter().chain(self.ids.iter())
    }
}

impl Targets {
    pub(super) fn forward_attachments(
        &self,
        preserve_ids: bool,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 4] {
        let mut out = [
            attach(&self.color.view, false),
            attach(&self.motion.view, false),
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
}
