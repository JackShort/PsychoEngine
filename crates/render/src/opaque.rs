//! Optional read-only scene attachments for the opaque forward pass.
//! Resolve tags at the coverage test (alpha-tested cutouts included), and
//! write final world shading normals in the opaque forward pass. Surface
//! IDs share the coverage test. No signal needs a second geometry pass.
use crate::glossy::Keep;
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Demand {
    pub normals: bool,
    pub ids: bool,
    pub material_ids: bool,
    /// Presentation-only live cloth & hair-strand simulation (and native
    /// `RenderStage::VertexDeform` plugins) reusing `@binding(26)`
    /// `model_deltas` via `deformation.wgsl` without extra MRTs.
    pub presentation_sim: bool,
    /// Diffuse light on skin, kept apart for the subsurface filter. Present
    /// when the world holds skin and the attachments fit.
    pub scatter: bool,
    /// The virtual material tile each pixel needs, written by the coverage
    /// test. Present when the level holds virtual materials and it fits.
    /// The forward shader then also reads the tile cache.
    pub feedback: bool,
    /// Separated forward environment specular + DDGI diffuse metadata
    /// (`Rgba16Uint`, 8 B/sample) for clean SSR replacement & near-field SSGI
    /// in tile memory without disabling TBDR Early-Z/HSR.
    pub indirect: bool,
    /// Normal and roughness of the pixels that leave their reflection to
    /// glossy.rs. `keep` says where they go. An attachment of their own is
    /// signed, because the pipelines take every unsigned word for a tag of
    /// the coverage test.
    pub glossy: bool,
    /// Light that a bake left on still parts (baked.rs). Without attachments
    /// of its own, like `presentation_sim`.
    pub baked: bool,
}

/// Attachment formats for every combination of the optional signals, in the
/// order normals, IDs, material IDs, tile feedback, skin light, glossy notes,
/// indirect G-buffer.
const fn layout(bits: usize) -> ([TextureFormat; 9], usize) {
    use TextureFormat::{R32Sint, R32Uint, Rgba16Uint, Rgba8Unorm};
    let mut out = [HDR; 9];
    let mut n = 2;
    let kinds = [Rgba8Unorm, R32Uint, R32Uint, R32Uint, HDR, R32Sint, Rgba16Uint];
    let mut i = 0;
    while i < kinds.len() {
        if bits & (1 << i) != 0 {
            out[n] = kinds[i];
            n += 1;
        }
        i += 1;
    }
    (out, n)
}
static LAYOUTS: [([TextureFormat; 9], usize); 128] = {
    let mut table = [([HDR; 9], 0); 128];
    let mut i = 0;
    while i < 128 {
        table[i] = layout(i);
        i += 1;
    }
    table
};

/// A device without raised limits gives one sample of the forward pass this
/// many bytes across its colour attachments.
pub(crate) const SAMPLE_BYTES: usize = 32;

/// What WebGPU counts for one sample of these colour attachments.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn format_cost(formats: &[TextureFormat]) -> usize {
    formats.iter().fold(0, |sum: u32, f| {
        sum.next_multiple_of(f.target_component_alignment().unwrap())
            + f.target_pixel_byte_cost().unwrap()
    }) as usize
}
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

/// Which pixels leave their reflection to glossy.rs. The frame gives the
/// roughness that starts it, or zero for a picture without the pass. Up to
/// half as much again, blocks of two by two pixels change over at random,
/// so that a roughness map shows no edge between the two. Coats, brushed
/// metal, fibres, skin, glass and see-through pieces keep their rays.
const GLOSSY_HELD: &str = "if f.occlusion_range.w>0.&&spec_rough>=f.occlusion_range.w*(1.25+.5*note_noise(floor(s.pos_xy*.5)))&&spec_rough<f.mesh_reach.z
        &&!(over||has_coat||hair||flesh||canopy||(deep&&lobe_axis.w>0.)||layer.family==2u||s.detail_iris>0.)
        &&max(split.x,max(split.y,split.z))>MESH_SHARE.x{glossy_note=note_surface(n,spec_rough);}";
const DITHER: &str = "let u=note_noise(s.pos_xy);ambient_spec=note_light(ambient_spec,u);spec_weight=note_weight(spec_weight,-u);";
impl Demand {
    /// Enable `deformation.wgsl` shader linking for live presentation cloth/groom
    /// simulation and native `VertexDeform` plugins without changing MRT attachment layouts.
    pub fn with_presentation_sim(mut self, enabled: bool) -> Self {
        self.presentation_sim = enabled;
        self
    }
    /// The vertex stage of opaque models, which also says where their baked
    /// light lies.
    pub fn lit_vertex(&self) -> &'static str {
        if self.baked { "visual_lit" } else { "visual" }
    }
    /// Adds the attachment for light on skin to a world that holds any.
    /// Normals together with either ID signal leave no room for it. Skin then
    /// scatters on the surface alone, as it does at a distance.
    pub fn with_skin(mut self, held: bool) -> Self {
        self.scatter = held && self.bytes() + 4 * self.feedback as usize + 8 <= SAMPLE_BYTES;
        self
    }
    /// Adds tile feedback for virtual materials when it fits after the
    /// scene signals and skin light, which keep their claim to the sample.
    pub fn with_feedback(mut self, held: bool) -> Self {
        self.feedback = held && self.bytes() + 8 * self.scatter as usize + 4 <= SAMPLE_BYTES;
        self
    }
    /// Adds the 64-bit `Rgba16Uint` indirect metadata MRT when the 32 B
    /// portable sample budget still has 8 bytes free after signals, skin, and
    /// virtual-texture tile feedback.
    pub fn with_indirect(mut self, held: bool) -> Self {
        self.indirect = held
            && self.bytes() + 8 * self.scatter as usize + 4 * self.feedback as usize + 8 <= SAMPLE_BYTES;
        self
    }
    /// Adds the notes for the glossy reflection pass last, so that they never
    /// push out anything else.
    pub fn with_glossy(mut self, held: bool) -> Self {
        let taken = self.bytes() + 8 * (self.scatter as usize + self.indirect as usize) + 4 * self.feedback as usize;
        self.glossy = held && (self.indirect && self.scatter || (self.indirect || self.scatter) && taken + 4 <= SAMPLE_BYTES);
        self
    }
    /// Where the glossy pass finds its notes and the light it replaces.
    pub fn keep(&self) -> Option<Keep> {
        self.glossy.then_some(match (self.scatter, self.indirect) {
            (false, _) => Keep::Apart,
            (true, true) => Keep::NoteInSkin,
            (true, false) => Keep::LightInSkin,
        })
    }
    /// Whether the glossy notes have an attachment of their own.
    pub fn notes_apart(&self) -> bool {
        self.keep().is_some_and(|k| k != Keep::NoteInSkin)
    }
    /// Colour, motion and optional signals. WebGPU counts eight bytes for
    /// the four that a normal is stored in.
    fn bytes(&self) -> usize {
        16 + 8 * self.normals as usize + 4 * (self.ids as usize + self.material_ids as usize)
    }

    pub fn formats(&self) -> &'static [TextureFormat] {
        // Skin light and indirect G-buffer come last so base signals keep their places.
        let bits = self.normals as usize
            | (self.ids as usize) << 1
            | (self.material_ids as usize) << 2
            | (self.feedback as usize) << 3
            | (self.scatter as usize) << 4
            | (self.notes_apart() as usize) << 5
            | (self.indirect as usize) << 6;
        let (formats, n) = &LAYOUTS[bits];
        &formats[..*n]
    }

    pub fn link(&self, source: String) -> String {
        let source = if self.presentation_sim {
            world::graphics::deformation::link(source)
        } else {
            source
        };
        let source = if self.baked { crate::materials::link_baked(source) } else { source };
        if !self.normals && !self.ids && !self.material_ids && !self.scatter && !self.feedback && !self.indirect && !self.glossy {
            return source;
        }
        let mut fields = String::new();
        let mut normal = "";
        let mut id = String::new();
        let mut vis = String::new();
        if self.normals {
            fields.push_str("@location(2) sceneNormal:vec4f,");
            normal = "o.sceneNormal=vec4f(.5+.5*n,1.);";
            vis.push_str("out.sceneNormal=shaded.sceneNormal;");
        }
        if self.ids {
            fields.push_str(if self.normals {
                "@location(3) objectTag:u32,"
            } else {
                "@location(2) objectTag:u32,"
            });
            id.push_str("o.objectTag=u32(v.data.x);");
            vis.push_str("out.objectTag=shaded.objectTag;");
        }
        if self.material_ids {
            let index = 2 + self.normals as usize + self.ids as usize;
            fields.push_str(&format!("@location({index}) materialId:u32,"));
            id.push_str("o.materialId=v.props.z+1u;");
            vis.push_str("out.materialId=shaded.materialId;");
        }
        if self.feedback {
            let index = 2 + self.normals as usize + self.ids as usize + self.material_ids as usize;
            fields.push_str(&format!("@location({index}) tileRequest:u32,"));
            id.push_str("o.tileRequest=virtual_request(v);");
            vis.push_str("out.tileRequest=virtual_request_grad(v,dx,dy,ds,dt);");
        }
        let mut skin = "";
        if self.scatter {
            let index = 2 + self.normals as usize + self.ids as usize + self.material_ids as usize + self.feedback as usize;
            fields.push_str(&format!("@location({index}) scatter:vec4f,"));
            skin = "o.scatter=scatter;";
            vis.push_str("out.scatter=shaded.scatter;");
        }
        let mut glossy = "";
        let mut held = "";
        let mut packed = String::new();
        let mut source = source;
        if self.glossy {
            if self.notes_apart() {
                let index = self.formats().len() - 1 - self.indirect as usize;
                fields.push_str(&format!("@location({index}) glossyNote:i32,"));
                glossy = "o.glossyNote=bitcast<i32>(glossy_note);";
                vis.push_str("out.glossyNote=shaded.glossyNote;");
            }
            held = GLOSSY_HELD;
            packed = match self.keep() {
                Some(Keep::NoteInSkin) => format!("if glossy_note!=0u{{{DITHER}scatter=note_in_light(glossy_note);}}"),
                Some(Keep::LightInSkin) => "if glossy_note!=0u{
           scatter=specular_in_light(Specular(ambient_spec*through,note_weight(spec_weight*through,note_noise(s.pos_xy))));}"
                    .into(),
                _ => format!("if glossy_note!=0u{{{DITHER}}}"),
            };
            source = [world::wgsl!("shaders/surface_note.wgsl"), &source].join("\n");
        }
        let mut indirect = "";
        if self.indirect {
            let index = self.formats().len() - 1;
            fields.push_str(&format!("@location({index}) indirect:vec4u,"));
            indirect = "o.indirect=indirect_packed;";
            vis.push_str("out.indirect=shaded.indirect;");
        }

        source
            .replace("/*OE_SIGNAL_FIELDS*/", &fields)
            .replace("/*OE_COVERAGE_ID*/", &id)
            .replace("/*OE_NORMAL_OUT*/", normal)
            .replace("/*OE_SCATTER_OUT*/", skin)
            .replace("/*OE_GLOSSY_HELD*/", held)
            .replace("/*OE_GLOSSY_DITHER*/", &packed)
            .replace("/*OE_GLOSSY_OUT*/", glossy)
            .replace("/*OE_INDIRECT_OUT*/", indirect)
            .replace("/*OE_VIS_SIGNALS*/", &vis)
    }

    pub fn allocate(&self, d: &Device, width: u32, height: u32) -> Maps {
        Maps {
            normals: self.normals.then(|| {
                Image::new(
                    d,
                    "scene.normals",
                    width,
                    height,
                    TextureFormat::Rgba8Unorm,
                )
            }),
            ids: self
                .ids
                .then(|| Image::new(d, "scene.ids", width, height, TextureFormat::R32Uint)),
            material_ids: self.material_ids
                .then(|| Image::new(d, "scene.materialIds", width, height, TextureFormat::R32Uint)),
            feedback: self.feedback
                .then(|| Image::new(d, "virtual.feedback", width, height, TextureFormat::R32Uint)),
            scatter: self.scatter.then(|| Image::new(d, "skin.scatter", width, height, HDR)),
            glossy: self.notes_apart()
                .then(|| Image::new(d, "glossy.notes", width, height, TextureFormat::R32Sint)),
            indirect: self
                .indirect
                .then(|| Image::new(d, "indirect.gbuf", width, height, TextureFormat::Rgba16Uint)),
        }
    }
}

pub(super) struct Maps {
    pub normals: Option<Image>,
    pub ids: Option<Image>,
    pub material_ids: Option<Image>,
    pub feedback: Option<Image>,
    pub scatter: Option<Image>,
    pub glossy: Option<Image>,
    pub indirect: Option<Image>,
}
impl Maps {
    /// In attachment order, as `Demand::formats` lists them.
    pub fn iter(&self) -> impl Iterator<Item = &Image> {
        self.normals
            .iter()
            .chain(self.coverage())
            .chain(self.scatter.iter())
            .chain(self.glossy.iter())
            .chain(self.indirect.iter())
    }
    /// Tags the coverage test writes, tile feedback included.
    pub fn coverage(&self) -> impl Iterator<Item = &Image> {
        self.ids.iter().chain(self.material_ids.iter()).chain(self.feedback.iter())
    }
    /// Where the forward pass notes the surfaces of glossy.wgsl.
    pub(super) fn notes(&self) -> Option<&Image> {
        self.glossy.as_ref().or(self.scatter.as_ref())
    }
    /// Where it leaves the light that glossy.wgsl replaces.
    pub(super) fn separated(&self) -> Option<&Image> {
        self.indirect.as_ref().or(self.scatter.as_ref())
    }
    fn holds_scatter(&self, image: &Image) -> bool {
        self.scatter.as_ref().is_some_and(|s| std::ptr::eq(s, image))
    }
    fn holds_glossy(&self, image: &Image) -> bool {
        self.glossy.as_ref().is_some_and(|s| std::ptr::eq(s, image))
    }
    pub(super) fn holds_indirect(&self, image: &Image) -> bool {
        self.indirect.as_ref().is_some_and(|s| std::ptr::eq(s, image))
    }
}

pub(super) fn forward_attachments<'a>(
    color: &'a Image,
    motion: &'a Image,
    signals: &'a Maps,
    preserve_ids: bool,
    scatter: bool,
    keep_indirect: bool,
) -> [Option<w::RenderPassColorAttachment<'a>>; 7] {
    let mut out = [
        attach(&color.view, false),
        attach(&motion.view, false),
        None,
        None,
        None,
        None,
        None,
    ];
    for (slot, img) in out[2..].iter_mut().zip(signals.iter()) {
        let mut a = attach(
            &img.view,
            preserve_ids && img.texture.format() == TextureFormat::R32Uint,
        )
        .unwrap();
        if !matches!(a.ops.load, w::LoadOp::Load) {
            a.ops.load = w::LoadOp::Clear(w::Color::TRANSPARENT);
        }
        if (!scatter && signals.holds_scatter(img))
            || (!keep_indirect && (signals.holds_indirect(img) || signals.holds_glossy(img)))
        {
            a.ops.store = w::StoreOp::Discard;
        }
        *slot = Some(a);
    }
    out
}

/// Colour, motion and the veil: how much of each pixel transparent surfaces
/// hide, and at which distance. They write no signal of the opaque scene, so
/// a pass of their own leaves those attachments alone.
pub(crate) const VEILED: [TextureFormat; 3] = [HDR, HDR, TextureFormat::Rg16Float];

pub(super) fn transparent_attachments<'a>(
    color: &'a Image,
    motion: &'a Image,
    veil: &'a Image,
    keep_veil: bool,
) -> [Option<w::RenderPassColorAttachment<'a>>; 3] {
    [attach(&color.view, true), attach(&motion.view, true), attach(&veil.view, keep_veil)]
}

/// The scene behind see-through pieces, for `Kind::Sheer` and `Kind::Blend`.
pub(crate) type Scenes = [Option<w::BindGroup>; 2];

/// Transparent surfaces that one pass draws over one copy of the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Layer {
    /// Draws, each with the instances of it that belong here, in the order they are drawn in.
    pub runs: Vec<(usize, std::ops::Range<u32>)>,
    /// Whether one of them is rough glass, which reads the blurred levels of the copy.
    pub frosted: bool,
    /// What they read of the copy.
    pub area: Area,
    /// Union of the cells touched by the draws, across every eye.
    painted: Area,
}
/// The part of the picture that a layer needs a copy of, in shares of its width and height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Area {
    #[default]
    Nothing,
    Part([f32; 4]),
    Whole,
}
impl Area {
    fn join(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::Nothing, a) | (a, Self::Nothing) => a,
            (Self::Part([x, y, z, w]), Self::Part([a, b, c, d])) => Self::Part([x.min(a), y.min(b), z.max(c), w.max(d)]),
            _ => Self::Whole,
        };
    }
    /// Corner and size in texels, with a border for the filter.
    pub fn texels(self, [w, h]: [u32; 2]) -> Option<[u32; 4]> {
        let [x0, y0, x1, y1] = match self {
            Self::Nothing => return None,
            Self::Whole => return Some([0, 0, w, h]),
            Self::Part(p) => p,
        };
        let at = |v: f32, n: u32| (v.clamp(0., 1.) * n as f32) as u32;
        let (x, y) = (at(x0, w).saturating_sub(2), at(y0, h).saturating_sub(2));
        let (right, bottom) = ((at(x1, w) + 3).min(w), (at(y1, h) + 3).min(h));
        (right > x && bottom > y).then(|| [x, y, right - x, bottom - y])
    }
}
impl Layer {
    /// Only the draws in between can change a complete copy made earlier in
    /// this pass. A partial copy or an unknown footprint starts over.
    pub fn copy_after(&self, before: &Self) -> Area {
        if self.frosted && self.area == Area::Whole && before.frosted && before.area == Area::Whole
            && matches!(before.painted, Area::Part(_))
        {
            before.painted
        } else {
            self.area
        }
    }

    fn push(&mut self, k: usize, at: u32, frosted: bool) {
        self.frosted |= frosted;
        match self.runs.last_mut() {
            Some((last, instances)) if *last == k && instances.end == at => instances.end += 1,
            _ => self.runs.push((k, at..at + 1)),
        }
    }
}
/// The transparent surfaces from back to front, with a new layer before each that bends what lies
/// behind it. The copy then holds the smoke and glass drawn so far, and the surface shifts them
/// along with the opaque scene.
pub(crate) fn in_turn(draws: &[crate::visual::Draw], bends: impl Fn(u32) -> bool) -> Vec<Layer> {
    let mut layers = vec![Layer::default()];
    for (k, draw) in draws.iter().enumerate() {
        let bends = draw.custom_master != 0 && bends(draw.custom_master);
        for at in draw.instances.clone() {
            if bends && !layers.last().unwrap().runs.is_empty() {
                layers.push(Layer::default());
            }
            let last = layers.last_mut().unwrap();
            last.push(k, at, draw.frosted);
            if bends || draw.glass {
                last.area = Area::Whole;
            }
        }
    }
    layers
}
/// The same picture with fewer copies. Surfaces that lie apart in every view can change places, so
/// one that bends the scene only has to wait for those behind it that it can show. `reach` is the
/// centre and radius of every instance, and a surface shows nothing farther from its outline than
/// that radius.
pub(crate) fn layers(draws: &[crate::visual::Draw], reach: &[Vec4], clips: &[Mat4], bends: impl Fn(u32) -> bool) -> Vec<Layer> {
    const GRID: [usize; 2] = [64, 36];
    // One more than the layer of what was drawn last at each place, or 0.
    let mut taken = vec![[0u16; GRID[0] * GRID[1]]; clips.len()];
    let mut layers = vec![Layer::default()];
    let mut reach = reach.iter();
    for (k, draw) in draws.iter().enumerate() {
        let bends = draw.custom_master != 0 && bends(draw.custom_master);
        for at in draw.instances.clone() {
            let ball = *reach.next().expect("the reach of every instance");
            let highest = |ball: Vec4| clips.iter().zip(&taken).flat_map(|(clip, taken)| {
                let [x, y] = cells(clip, ball, GRID);
                y.flat_map(move |y| taken[y * GRID[0] + x.start..y * GRID[0] + x.end].iter().copied())
            }).max().unwrap_or(0) as usize;
            let wide = ball.truncate().extend(ball.w * 2.);
            let layer = if bends { highest(wide) } else { highest(ball).saturating_sub(1) };
            if layer == layers.len() {
                layers.push(Layer::default());
            }
            layers[layer].push(k, at, draw.frosted);
            if draw.glass {
                layers[layer].area = Area::Whole;
            } else if bends {
                for clip in clips {
                    layers[layer].area.join(outline(clip, wide));
                }
            }
            for (clip, taken) in clips.iter().zip(&mut taken) {
                let [x, y] = cells(clip, ball, GRID);
                layers[layer].painted.join(covered(&x, &y, GRID));
                for y in y {
                    taken[y * GRID[0] + x.start..y * GRID[0] + x.end].fill(layer as u16 + 1);
                }
            }
        }
    }
    layers
}
/// Where a ball can lie in the picture.
fn outline(clip: &Mat4, ball: Vec4) -> Area {
    const FINE: [usize; 2] = [512, 512];
    let [x, y] = cells(clip, ball, FINE);
    covered(&x, &y, FINE)
}

fn covered(x: &std::ops::Range<usize>, y: &std::ops::Range<usize>, grid: [usize; 2]) -> Area {
    if x.is_empty() || y.is_empty() {
        return Area::Nothing;
    }
    // Rows count upwards in clip space and downwards in the picture.
    let [w, h] = grid.map(|n| n as f32);
    Area::Part([x.start as f32 / w, 1. - y.end as f32 / h, x.end as f32 / w, 1. - y.start as f32 / h])
}
/// Project affected texels through the blur filter. Four source texels on
/// either side cover the widest 2.6 texel ring with bilinear filtering.
/// Round outwards for odd sizes and the last levels of the chain.
pub(crate) fn glass_next(area: [u32; 4], size: [u32; 2]) -> ([u32; 4], [u32; 2]) {
    let mut bounds = [0; 4];
    let next = size.map(|n| (n / 2).max(1));
    for j in 0..2 {
        let (n, m) = (size[j], next[j]);
        let first = area[j].saturating_sub(4) * m / n;
        let end = (area[j] + area[j + 2] + 4).min(n);
        bounds[j] = first;
        bounds[j + 2] = (end * m).div_ceil(n) - first;
    }
    (bounds, next)
}

/// The cells of a grid over the picture that a ball can cover.
fn cells(clip: &Mat4, ball: Vec4, grid: [usize; 2]) -> [std::ops::Range<usize>; 2] {
    let (at, w) = (*clip * ball.truncate().extend(1.), clip.row(3));
    let spread = ball.w * w.truncate().length();
    // All of it where the ball reaches the plane of the eye.
    if at.w - spread <= 1e-4 {
        return grid.map(|n| 0..n);
    }
    std::array::from_fn(|axis| {
        let n = grid[axis] as f32;
        let across = ball.w * clip.row(axis).truncate().length();
        let edge = |v: f32| [v / (at.w - spread), v / (at.w + spread)];
        let (lo, hi) = (edge(at[axis] - across), edge(at[axis] + across));
        // Half a cell more for what the jitter moves.
        let cell = |v: f32| ((v * 0.5 + 0.5) * n).clamp(-1., n + 1.);
        let first = (cell(lo[0].min(lo[1])) - 0.5).floor().clamp(0., n) as usize;
        first..(cell(hi[0].max(hi[1])) + 0.5).ceil().clamp(first as f32, n) as usize
    })
}

impl Targets {
    /// `scatter` says whether the skin filter reads the skin light this
    /// frame. Without a reader it is not kept, which spares a tiled GPU the
    /// write of a whole target.
    pub(super) fn forward_attachments(
        &self,
        preserve_ids: bool,
        scatter: bool,
        keep_indirect: bool,
    ) -> [Option<w::RenderPassColorAttachment<'_>>; 7] {
        forward_attachments(&self.color, &self.motion, &self.signals, preserve_ids, scatter, keep_indirect)
    }
    /// The attachments of a pass that draws depth before the forward pass.
    /// That one clears all but the tags, so a tiled GPU need not write the
    /// others. `go_on` adds to the tags of an earlier pass. `parted` keeps them all the same, for a
    /// forward pass in a later command list: see `reel::Reel::turn`.
    pub(super) fn depth_attachments(&self, go_on: bool, parted: bool) -> [Option<w::RenderPassColorAttachment<'_>>; 7] {
        let mut out = self.forward_attachments(go_on, false, false);
        for (slot, attachment) in out.iter_mut().enumerate() {
            let tags = slot.checked_sub(2).and_then(|i| self.signals.iter().nth(i)).is_some_and(|img| img.texture.format() == TextureFormat::R32Uint);
            if let Some(a) = attachment.as_mut().filter(|_| !tags) {
                a.ops.store = if parted { w::StoreOp::Store } else { w::StoreOp::Discard };
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What WebGPU counts for one sample of these attachments.
    fn cost(formats: &[TextureFormat]) -> usize {
        format_cost(formats)
    }

    #[test]
    fn frosted_snapshots_keep_only_unchanged_texels() {
        let patch = Area::Part([0.2, 0.4, 0.35, 0.6]);
        let mut earlier = Layer { area: Area::Whole, painted: patch, frosted: true, ..Default::default() };
        let later = Layer { area: Area::Whole, frosted: true, ..Default::default() };
        assert_eq!(later.copy_after(&earlier), patch);
        earlier.area = patch;
        assert_eq!(later.copy_after(&earlier), Area::Whole);
        earlier.area = Area::Whole;
        earlier.frosted = false;
        assert_eq!(later.copy_after(&earlier), Area::Whole);
        earlier.frosted = true;
        earlier.painted = Area::Nothing;
        assert_eq!(later.copy_after(&earlier), Area::Whole);

        // Every footprint that can touch a changed source texel, including
        // at a clamp edge and when dimensions are odd, must be redrawn.
        for n in 1u32..=67 {
            for x in 0..n {
                let ([lo, _, width, _], [m, _]) = glass_next([x, 0, 1, 1], [n, 1]);
                assert!(lo < m && width > 0 && lo + width <= m);
                for i in 0..m {
                    let centre = (i as f32 + 0.5) * n as f32 / m as f32;
                    if (centre - (x as f32 + 0.5)).abs() <= 3.6 {
                        assert!((lo..lo + width).contains(&i), "{n} {x} {i}");
                    }
                }
            }
        }
        let (bounds, size) = glass_next([112, 70, 4, 4], [255, 145]);
        assert_eq!(size, [127, 72]);
        assert_eq!(bounds, [53, 32, 7, 7]);
    }

    /// Surfaces that lie over each other keep their order, and what a bending one can show is drawn
    /// in an earlier layer. All else shares as few copies as that leaves.
    #[test]
    fn surfaces_change_places_only_where_they_lie_apart() {
        let clip = Mat4::perspective_infinite_reverse_rh(0.9, 1.6, 0.1) * Mat4::look_at_rh(vec3(0., 60., 40.), Vec3::ZERO, Vec3::Y);
        let aside = Mat4::perspective_infinite_reverse_rh(0.7, 1., 0.1) * Mat4::look_at_rh(vec3(50., 30., 0.), Vec3::ZERO, Vec3::Y);
        let mut seed = 7u32;
        let mut random = |n: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 * n
        };
        for clips in [vec![clip], vec![clip, aside]] {
            let balls: Vec<Vec4> = (0..240).map(|i| vec4(random(80.) - 40., random(4.), random(60.) - 30., if i % 5 == 0 { 3. } else { 1. })).collect();
            // Every fifth bends, three smokes at a time share a draw.
            let mut draws: Vec<crate::visual::Draw> = vec![];
            for i in 0..balls.len() as u32 {
                let master = if i % 5 == 0 { 2 } else { 1 };
                match draws.last_mut() {
                    Some(d) if d.custom_master == master && d.instances.len() < 3 => d.instances.end += 1,
                    _ => draws.push(crate::visual::Draw { indices: 0..3, instances: i..i + 1, masked: false, custom_master: master, program: crate::visual::Program::Plain, unlit: false, frosted: false, glass: false }),
                }
            }
            let sorted = layers(&draws, &balls, &clips, |m| m == 2);
            let mut at = vec![None; balls.len()];
            let mut order = 0;
            for (l, layer) in sorted.iter().enumerate() {
                for (k, run) in &layer.runs {
                    assert!(run.start >= draws[*k].instances.start && run.end <= draws[*k].instances.end);
                    for i in run.clone() {
                        assert!(at[i as usize].replace((l, order)).is_none());
                        order += 1;
                    }
                }
            }
            let place = |i: usize| at[i].expect("every surface is drawn");
            let over = |a: Vec4, b: Vec4| clips.iter().any(|clip| {
                // The outlines themselves, not the cells they cover.
                let on = |v: Vec4| {
                    let p = *clip * v.truncate().extend(1.);
                    (vec2(p.x, p.y) / p.w, v.w * clip.row(1).truncate().length().min(clip.row(0).truncate().length()) / p.w)
                };
                let ((a, ra), (b, rb)) = (on(a), on(b));
                a.distance(b) < ra + rb && a.abs().max_element() < 1. && b.abs().max_element() < 1.
            });
            for late in 0..balls.len() {
                for early in 0..late {
                    if over(balls[early], balls[late]) {
                        assert!(place(early).1 < place(late).1, "{early} {late}");
                        assert!(late % 5 != 0 || place(early).0 < place(late).0, "{early} is not in the copy for {late}");
                    }
                }
            }
            // Each copy holds what the surfaces of its layer can show, and no more than the picture.
            let size = [2560, 1440];
            for (i, ball) in balls.iter().enumerate().filter(|(i, _)| i % 5 == 0) {
                let Some([x, y, w, h]) = sorted[place(i).0].area.texels(size) else { panic!("{i} bends what is not copied") };
                assert!(x + w <= size[0] && y + h <= size[1]);
                for clip in &clips {
                    // Points on the ball of twice its size, as far as they are in the picture.
                    for k in 0..200 {
                        let (turn, up) = (k as f32 * 2.4, 1. - k as f32 / 100.);
                        let side = (1. - up * up).max(0.).sqrt();
                        let p = *clip * (ball.truncate() + vec3(turn.cos() * side, up, turn.sin() * side) * ball.w * 2.).extend(1.);
                        let at = vec2(p.x / p.w * 0.5 + 0.5, 0.5 - p.y / p.w * 0.5) * vec2(size[0] as f32, size[1] as f32);
                        if p.w > 0. && at.cmpge(Vec2::ZERO).all() && at.x < size[0] as f32 && at.y < size[1] as f32 {
                            assert!(at.x >= x as f32 && at.y >= y as f32 && at.x <= (x + w) as f32 && at.y <= (y + h) as f32, "{i}: {at} outside {x} {y} {w} {h}");
                        }
                    }
                }
            }
            let copies = in_turn(&draws, |m| m == 2).len();
            println!("{} layers in place of {copies}", sorted.len());
            assert!(sorted.len() * 2 < copies);
        }
        // Whatever reaches the eye covers all of the picture.
        assert_eq!(cells(&clip, vec4(0., 60., 40., 1.), [64, 36]), [0..64, 0..36]);
    }

    /// Browsers refuse `a && b || c` without parentheses, which naga takes.
    fn mixes_and_with_or(code: &str) -> Option<&str> {
        let mut open = vec![(false, false)];
        for line in code.lines() {
            let line = line.split("//").next().unwrap();
            for (i, c) in line.char_indices() {
                match c {
                    '(' | '[' => open.push((false, false)),
                    ')' | ']' => drop(open.pop()),
                    ';' | ',' | '{' | '}' => *open.last_mut().unwrap() = (false, false),
                    '&' if line[i..].starts_with("&&") => open.last_mut().unwrap().0 = true,
                    '|' if line[i..].starts_with("||") => open.last_mut().unwrap().1 = true,
                    _ => {}
                }
                if open.last() == Some(&(true, true)) {
                    return Some(line);
                }
            }
        }
        None
    }
    fn valid(code: &str) {
        assert_eq!(mixes_and_with_or(code), None);
        use naga::valid::{Capabilities, ValidationFlags, Validator};
        let module = naga::front::wgsl::parse_str(code).unwrap_or_else(|e| panic!("{}", e.emit_to_string(code)));
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(code)));
    }

    #[test]
    fn skin_light_takes_the_last_attachment_when_the_sample_has_room() {
        let source = super::super::graphics::forward(None, true, false, false);
        for mask in 0..8 {
            let plain = Demand { normals: mask & 1 != 0, ids: mask & 2 != 0, material_ids: mask & 4 != 0, ..Demand::default() };
            let wide = plain.with_skin(true);
            let fits = wide.scatter;
            // Normals together with either ID signal crowd it out.
            assert_eq!(fits, mask & 1 == 0 || mask & 6 == 0, "{mask}");
            assert!(!plain.with_skin(false).scatter);
            assert!(cost(wide.formats()) <= SAMPLE_BYTES, "{mask}");
            if fits {
                // Base signals keep their places.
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
    fn tile_feedback_yields_to_signals_and_skin_and_links_a_valid_shader() {
        let source = super::super::graphics::forward(None, true, true, false);
        for mask in 0..16 {
            let plain = Demand { normals: mask & 1 != 0, ids: mask & 2 != 0, material_ids: mask & 4 != 0, ..Demand::default() };
            let skin = plain.with_skin(mask & 8 != 0);
            let wide = skin.with_feedback(true);
            let signals = (mask & 7usize).count_ones() as usize;
            // Feedback takes four bytes after the signals and skin light.
            assert_eq!(wide.feedback, cost(skin.formats()) + 4 <= SAMPLE_BYTES, "{mask}");
            assert_eq!(wide.scatter, skin.scatter, "{mask}");
            assert!(!skin.with_feedback(false).feedback);
            assert!(cost(wide.formats()) <= SAMPLE_BYTES, "{mask}");
            // Base signals keep their places and skin light stays last.
            assert_eq!(wide.formats()[..plain.formats().len()], *plain.formats(), "{mask}");
            if wide.scatter {
                assert_eq!(wide.formats().last(), Some(&HDR));
            }
            let linked = wide.link(source.clone());
            let at = 2 + signals;
            assert_eq!(linked.contains(&format!("@location({at}) tileRequest:u32,")), wide.feedback, "{mask}");
            if wide.feedback {
                assert_eq!(wide.formats()[at], TextureFormat::R32Uint);
            }
            valid(&crate::gpu::shader_source::link(&linked, true));
        }
    }

    #[test]
    fn indirect_gbuf_fits_within_32_byte_sample_budget_and_links_valid_shader() {
        let source = super::super::graphics::forward(None, true, true, false);
        for mask in 0..32 {
            let base = Demand { normals: mask & 1 != 0, ids: mask & 2 != 0, material_ids: mask & 4 != 0, ..Demand::default() }
                .with_skin(mask & 8 != 0)
                .with_feedback(mask & 16 != 0);
            let wide = base.with_indirect(true);
            let expected = cost(base.formats()) + 8 <= SAMPLE_BYTES;
            assert_eq!(wide.indirect, expected, "mask={mask}");
            assert!(!base.with_indirect(false).indirect);
            assert!(cost(wide.formats()) <= SAMPLE_BYTES, "mask={mask}");
            let linked = wide.link(source.clone());
            assert_eq!(linked.contains("o.indirect=indirect_packed;"), expected, "mask={mask}");
            if expected {
                let last = wide.formats().len() - 1;
                assert_eq!(wide.formats()[last], TextureFormat::Rgba16Uint);
                assert!(linked.contains(&format!("@location({last}) indirect:vec4u,")), "mask={mask}");
            }
            valid(&crate::gpu::shader_source::link(&linked, true));
        }
    }

    /// Skin light holds what does not fit, so worlds with skin get the pass
    /// without a wider sample, also when they stream tiles.
    #[test]
    fn glossy_notes_push_nothing_out_and_link_a_valid_shader() {
        let source = super::super::graphics::forward(None, true, true, false);
        for mask in 0..32 {
            let base = Demand { normals: mask & 1 != 0, ids: mask & 2 != 0, material_ids: mask & 4 != 0, ..Demand::default() }
                .with_skin(mask & 8 != 0)
                .with_feedback(mask & 16 != 0)
                .with_indirect(true);
            let wide = base.with_glossy(true);
            assert!(!base.with_glossy(false).glossy);
            let room = cost(base.formats()) + 4 <= SAMPLE_BYTES;
            let keep = match (base.scatter, base.indirect) {
                (false, true) if room => Some(Keep::Apart),
                (true, true) => Some(Keep::NoteInSkin),
                (true, false) if room => Some(Keep::LightInSkin),
                _ => None,
            };
            assert_eq!(wide.keep(), keep, "mask={mask}");
            assert_eq!((wide.scatter, wide.feedback, wide.indirect), (base.scatter, base.feedback, base.indirect), "mask={mask}");
            assert!(cost(wide.formats()) <= SAMPLE_BYTES, "mask={mask}");
            let linked = wide.link(source.clone());
            let at = wide.formats().iter().position(|&f| f == TextureFormat::R32Sint);
            assert_eq!(at.is_some(), matches!(keep, Some(Keep::Apart | Keep::LightInSkin)), "mask={mask}");
            assert_eq!(linked.contains("scatter=note_in_light(glossy_note);"), keep == Some(Keep::NoteInSkin), "mask={mask}");
            assert_eq!(linked.contains("scatter=specular_in_light("), keep == Some(Keep::LightInSkin), "mask={mask}");
            if let Some(at) = at {
                assert!(linked.contains(&format!("@location({at}) glossyNote:i32,")), "mask={mask}");
            }
            valid(&crate::gpu::shader_source::link(&linked, true));
        }
        // What games hold: neither, skin, tiles, and both.
        for (skin, tiles, keep) in [
            (false, false, Keep::Apart),
            (true, false, Keep::NoteInSkin),
            (false, true, Keep::Apart),
            (true, true, Keep::LightInSkin),
        ] {
            let world = Demand::default().with_skin(skin).with_feedback(tiles).with_indirect(true).with_glossy(true);
            assert_eq!(world.keep(), Some(keep));
            valid(&crate::gpu::shader_source::link(&crate::glossy::source(keep), true));
        }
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
        assert!(!Demand::default().scatter);
        assert!(Demand::default().with_skin(true).scatter);
    }

    #[test]
    fn opaque_forward_and_solid_prepass_entry_points_never_discard_and_match_bindings() {
        use naga::{Block, Expression, Handle, Statement};
        use naga::valid::{Capabilities, ValidationFlags, Validator};
        use std::collections::BTreeSet;

        fn inspect_block(
            module: &naga::Module,
            func: &naga::Function,
            block: &Block,
            visited: &mut BTreeSet<Handle<naga::Function>>,
            kills: &mut bool,
            bindings: &mut BTreeSet<(u32, u32)>,
        ) {
            for stmt in block.iter() {
                match stmt {
                    Statement::Kill => *kills = true,
                    Statement::Block(inner) => inspect_block(module, func, inner, visited, kills, bindings),
                    Statement::If { accept, reject, .. } => {
                        inspect_block(module, func, accept, visited, kills, bindings);
                        inspect_block(module, func, reject, visited, kills, bindings);
                    }
                    Statement::Switch { cases, .. } => {
                        for case in cases {
                            inspect_block(module, func, &case.body, visited, kills, bindings);
                        }
                    }
                    Statement::Loop { body, continuing, .. } => {
                        inspect_block(module, func, body, visited, kills, bindings);
                        inspect_block(module, func, continuing, visited, kills, bindings);
                    }
                    Statement::Call { function, .. } => {
                        if visited.insert(*function) {
                            let callee = &module.functions[*function];
                            inspect_function(module, callee, visited, kills, bindings);
                        }
                    }
                    _ => {}
                }
            }
        }
        fn inspect_function(
            module: &naga::Module,
            func: &naga::Function,
            visited: &mut BTreeSet<Handle<naga::Function>>,
            kills: &mut bool,
            bindings: &mut BTreeSet<(u32, u32)>,
        ) {
            for (_, expr) in func.expressions.iter() {
                if let Expression::GlobalVariable(handle) = expr {
                    if let Some(binding) = &module.global_variables[*handle].binding {
                        bindings.insert((binding.group, binding.binding));
                    }
                }
            }
            inspect_block(module, func, &func.body, visited, kills, bindings);
        }
        let analyze = |module: &naga::Module, entry: &str| {
            let ep = module.entry_points.iter().find(|e| e.name == entry).unwrap_or_else(|| panic!("missing entry {entry}"));
            let mut visited = BTreeSet::new();
            let mut kills = false;
            let mut bindings = BTreeSet::new();
            inspect_function(module, &ep.function, &mut visited, &mut kills, &mut bindings);
            (kills, bindings)
        };

        let cases = [
            Demand::default(),
            Demand::default().with_indirect(true),
            Demand { presentation_sim: true, scatter: true, ..Demand::default() }.with_indirect(true),
            Demand { ids: true, material_ids: true, presentation_sim: true, ..Demand::default() }.with_indirect(true),
            Demand { feedback: true, scatter: true, presentation_sim: true, ..Demand::default() },
            Demand { normals: true, ids: true, material_ids: true, feedback: true, presentation_sim: true, ..Demand::default() },
            Demand::default().with_presentation_sim(true).with_indirect(true),
            Demand { baked: true, ..Demand::default() }.with_indirect(true),
            Demand { baked: true, presentation_sim: true, scatter: true, feedback: true, ..Demand::default() },
        ];
        for demand in cases {
            for rtt in [false, true] {
                let src = super::super::graphics::forward(None, true, demand.feedback, rtt);
                let linked = crate::gpu::shader_source::link(&demand.link(src), true);
                let module = naga::front::wgsl::parse_str(&linked).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&linked)));
                Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                    .validate(&module)
                    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&linked)));

                for entry in ["surface", "model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface", "solid_depth", "solid_coverage", "sky"] {
                    let (kills, _) = analyze(&module, entry);
                    assert!(!kills, "entry {entry} must not contain discard");
                }
                for entry in ["transparent", "transparent_plain", "coverage", "id_coverage", "cutout", "visual_cutout"] {
                    let (kills, _) = analyze(&module, entry);
                    assert!(kills, "entry {entry} should retain discard");
                }

                let (_, vd_bindings) = analyze(&module, "visual_depth");
                let (_, sd_bindings) = analyze(&module, "solid_depth");
                let depth_bindings: BTreeSet<_> = vd_bindings.union(&sd_bindings).copied().collect();
                assert_eq!(depth_bindings, BTreeSet::from([(0, 0), (0, 14), (0, 15), (0, 26), (0, 60)]));

                let (_, vis_bindings) = analyze(&module, "visual");
                let (_, sc_bindings) = analyze(&module, "solid_coverage");
                let solid_cov_bindings: BTreeSet<_> = vis_bindings.union(&sc_bindings).copied().collect();
                let mut expected = BTreeSet::from([(0, 0), (0, 14), (0, 15), (0, 26), (0, 60)]);
                if demand.feedback {
                    expected.extend([(0, 29), (0, 42)]);
                }
                assert_eq!(solid_cov_bindings, expected);
                // Only opaque models read baked light.
                let light = [(0, 61), (0, 62)];
                for entry in ["surface", "transparent", "transparent_plain", "transparent_held", "vis_resolve", "visual"] {
                    assert!(light.iter().all(|b| !analyze(&module, entry).1.contains(b)), "{entry}");
                }
                for entry in ["model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface"] {
                    assert_eq!(analyze(&module, entry).1.contains(&light[1]), demand.baked, "{entry}");
                }
                assert_eq!(analyze(&module, demand.lit_vertex()).1.contains(&light[0]), demand.baked);
                // Whatever takes live probes reads those of the bake first.
                for entry in ["surface", "model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface", "transparent", "transparent_plain", "transparent_held", "vis_resolve", "custom_resolve"] {
                    assert_eq!(analyze(&module, entry).1.contains(&(0, 63)), demand.baked, "{entry}");
                }
            }
        }
    }
}
