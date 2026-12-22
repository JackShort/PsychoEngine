//! Optional render.sweep attachment. One selected pass, one sample per
//! pixel. Drop everything when the next observation does not request it.
use super::*;

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(in crate::render) struct Selection {
    pub(super) plugin: String,
    pass: String,
}

const FORMAT: TextureFormat = TextureFormat::Rg16Float;

pub(super) fn target() -> w::ColorTargetState {
    let add = w::BlendComponent {
        src_factor: w::BlendFactor::One,
        dst_factor: w::BlendFactor::One,
        operation: w::BlendOperation::Add,
    };
    w::ColorTargetState {
        format: FORMAT,
        blend: Some(w::BlendState {
            color: add,
            alpha: add,
        }),
        write_mask: w::ColorWrites::RED | w::ColorWrites::GREEN,
    }
}

pub(super) struct Meter {
    pub key: Selection,
    pub index: u32,
    pub storage: Allocation,
    pub pipeline: RenderPipeline,
}

impl Meter {
    pub fn image(&self) -> &Image {
        let Allocation::Image(image) = &self.storage else {
            unreachable!()
        };
        image
    }
    pub fn report(&self, frame: u32) -> Value {
        let img = self.image();
        json!({"frame":frame,"plugin":self.key.plugin,"pass":self.key.pass,"order":self.index,
               "size":[img.width,img.height],"format":"rg16float","bytes":img.bytes,
               "channels":["depthPassed","positiveWeight"],"saturation":2048})
    }
}

fn scratch(d: &Device, [w, h]: [u32; 2]) -> Allocation {
    Allocation::Image(Image::new(d, "plugin.coverage", w, h, FORMAT))
}

pub(super) fn prepare(
    current: &mut Option<Meter>,
    request: Option<&Selection>,
    packages: &[Package],
    d: &Device,
    game: &Game,
    size: [u32; 2],
) -> Result<(), String> {
    let Some(key) = request else {
        *current = None;
        return Ok(());
    };
    if u64::from(size[0]) * u64::from(size[1]) > 8_388_608 {
        return Err("coverage exceeds the 32 MiB target limit".into());
    }
    if let Some(m) = current.as_mut().filter(|m| &m.key == key) {
        if size != [m.image().width, m.image().height] {
            m.storage = scratch(d, size)
        }
        return Ok(());
    }
    let package = packages
        .iter()
        .find(|p| p.id == key.plugin)
        .ok_or("unknown GPU package for coverage")?;
    let program = package.passes.iter()
        .find(|pass| pass.spec.id == key.pass)
        .ok_or("unknown draw pass for coverage")?;
    let graph = game
        .project
        .game
        .play
        .as_ref()
        .and_then(|h| h.plugins.get(&key.plugin))
        .and_then(|plugin| plugin.manifest.gpu.as_ref())
        .ok_or("missing graph for coverage")?;
    let pass = graph
        .passes
        .iter()
        .find(|p| p.id == key.pass)
        .ok_or("unknown pass for coverage")?;
    // Program::new discards inline shader source. Resolve from the full
    // manifest using the exact selection that produced this bind group.
    let selected = graph.resolved_pass(pass, package.variant.as_ref());
    let pass = selected.as_ref();
    if program.spec.bindings != pass.bindings || program.spec.shader != pass.shader {
        return Err("coverage bindings do not match the connected draw".into());
    }
    let shader = graph.coverage_wgsl(pass)?;
    let label = Some("draw fragment measurement");
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label,
        source: w::ShaderSource::Wgsl(shader.into()),
    });
    let slots = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label,
        bind_group_layouts: &[Some(&program.layout)],
        immediate_size: 0,
    });
    let pipeline = Program::surface(d, label, &slots, pass, &module, true);
    *current = Some(Meter {
        key: key.clone(),
        index: program.index,
        storage: scratch(d, size),
        pipeline,
    });
    Ok(())
}
