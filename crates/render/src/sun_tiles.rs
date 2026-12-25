//! What of a wide sun map has to be drawn anew. Most of a town stands still, but
//! while it is under fire something in it changes all the time: a house breaks, a
//! wreck comes to rest. To draw every still caster again for that costs more than
//! all other shadows together. So the kept depth of a wide map remembers what it
//! was drawn from, and only the tiles around what came, went or changed are
//! cleared and drawn again, from the casters that reach into them.
//!
//! Another level of detail hardly shows in a texel this wide. Tiles that differ in
//! nothing else wait, and a few of them are drawn on every turn.
//!
//! In the live map the movers lie over a copy of the kept depth. The next frame
//! puts that back only where they were, unless they were nearly everywhere.
use crate::cascades::DISTANT;
use crate::gpu::{DEPTH, group, tex, upload};
use wgpu as w;

/// Tiles across a map. Each is a whole number of texels wide in every profile.
pub const SIDE: usize = 64;
/// Tiles that wait which one turn draws.
const SHARE: usize = SIDE * SIDE / 16;
/// Casters that are looked through for one that is no longer where it was.
const NEAR: usize = 32;
/// Beyond this part of the map all of it is drawn.
const MOST: f32 = 0.5;
/// Beyond this part of the map the kept depth is copied rather than put back in places.
const COPY: f32 = 0.25;

/// Lower and upper corner in the clip space of the map.
pub type Rect = [f32; 4];

/// A caster that stands still, in the order of the actors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Still {
    /// Which it is, where it stands and what it looks like.
    pub place: u64,
    /// Its level of detail.
    pub detail: u32,
    pub rect: Rect,
}

/// A set of tiles, by rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tiles([u64; SIDE]);
impl Default for Tiles {
    fn default() -> Self {
        Self([0; SIDE])
    }
}
impl Tiles {
    /// Rows, and columns as bits, that a rectangle touches.
    fn span(r: Rect) -> Option<(std::ops::RangeInclusive<usize>, u64)> {
        let at = |v: f32| ((v + 1.) * 0.5 * SIDE as f32).floor();
        let [x0, y0, x1, y1] = r.map(at);
        let last = SIDE as f32 - 1.;
        if !(x0 <= last && y0 <= last && x1 >= 0. && y1 >= 0.) {
            return None;
        }
        let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(|v| v.clamp(0., last) as usize);
        Some((y0..=y1, (u64::MAX >> (SIDE - 1 - (x1 - x0))) << x0))
    }
    pub fn add(&mut self, r: Rect) {
        if let Some((rows, bits)) = Self::span(r) {
            self.0[rows].iter_mut().for_each(|row| *row |= bits);
        }
    }
    pub fn touches(&self, r: Rect) -> bool {
        Self::span(r).is_some_and(|(rows, bits)| self.0[rows].iter().any(|row| row & bits != 0))
    }
    pub fn count(&self) -> usize {
        self.0.iter().map(|row| row.count_ones() as usize).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.0 == [0; SIDE]
    }
    pub fn join(&mut self, other: &Self) {
        self.0.iter_mut().zip(other.0).for_each(|(a, b)| *a |= b);
    }
    pub fn leave(&mut self, other: &Self) {
        self.0.iter_mut().zip(other.0).for_each(|(a, b)| *a &= !b);
    }
    /// Move up to `most` tiles out of the set, from row `from` on. The next one to
    /// go on with comes back as well.
    fn take(&mut self, from: usize, most: usize) -> (Self, usize) {
        let mut out = Self::default();
        let mut left = most;
        for k in 0..SIDE {
            let row = (from + k) % SIDE;
            while left > 0 && self.0[row] != 0 {
                let lowest = self.0[row] & self.0[row].wrapping_neg();
                self.0[row] ^= lowest;
                out.0[row] |= lowest;
                left -= 1;
            }
            if left == 0 {
                return (out, row);
            }
        }
        (out, from)
    }
    /// The same area as rectangles that do not overlap: runs of tiles, over as many
    /// rows as have the same ones.
    pub fn rects(&self) -> Vec<Rect> {
        let mut out = vec![];
        let mut y = 0;
        while y < SIDE {
            let row = self.0[y];
            let high = self.0[y..].iter().take_while(|&&r| r == row).count();
            let mut left = row;
            while left != 0 {
                let x = left.trailing_zeros();
                let wide = (left >> x).trailing_ones();
                left &= !((u64::MAX >> (64 - wide)) << x);
                let at = |v: usize| v as f32 * 2. / SIDE as f32 - 1.;
                out.push([at(x as usize), at(y), at((x + wide) as usize), at(y + high)]);
            }
            y += high;
        }
        out
    }
}

/// What the kept depth of one map shows.
#[derive(Clone, Default)]
struct Kept {
    stills: Vec<Still>,
    /// Tiles in which something has another level of detail by now.
    stale: Tiles,
    /// The row to go on with.
    next: usize,
}
impl Kept {
    /// Tiles in which `now` differs, and those where only the detail does.
    fn changes(&self, now: &[Still]) -> [Tiles; 2] {
        let mut out = [Tiles::default(); 2];
        let (mut a, mut b) = (&self.stills[..], now);
        loop {
            match (a, b) {
                ([old, rest @ ..], [new, others @ ..]) if old.place == new.place => {
                    if old.detail != new.detail {
                        out[1].add(new.rect);
                    }
                    (a, b) = (rest, others);
                }
                ([old, ..], [new, ..]) => {
                    // The nearer of the two goes on. What is not found again counts as
                    // gone and come, which only draws a tile too many.
                    let there = |list: &[Still], place| list.iter().take(NEAR).position(|s| s.place == place);
                    let (skip_old, skip_new) = match (there(a, new.place), there(b, old.place)) {
                        (Some(n), Some(m)) if m < n => (0, m),
                        (Some(n), _) => (n, 0),
                        (None, Some(m)) => (0, m),
                        (None, None) => (1, 1),
                    };
                    a[..skip_old].iter().chain(&b[..skip_new]).for_each(|s| out[0].add(s.rect));
                    (a, b) = (&a[skip_old..], &b[skip_new..]);
                }
                _ => {
                    a.iter().chain(b).for_each(|s| out[0].add(s.rect));
                    return out;
                }
            }
        }
    }
}

/// What a frame draws anew in the kept depth of a map.
pub struct Turn {
    pub tiles: Tiles,
    kept: Kept,
}

/// The tiles that a frame draws anew in each wide map. The rest are drawn whole or not at all.
pub type Due = [Option<Tiles>; DISTANT];
/// What the frame has for a wide map.
#[derive(Default)]
pub struct Casters<'a> {
    /// All that stands still, on a turn of the map.
    pub stills: &'a [Still],
    /// Where something moves.
    pub movers: Vec<Rect>,
}

/// The wide maps as the planner knows them.
#[derive(Default)]
pub struct SunTiles {
    kept: [Option<Kept>; DISTANT],
    /// Where movers lie over the kept depth in the live map, if that is known.
    over: [Option<Vec<Rect>>; DISTANT],
    /// Of the frame at hand: the tiles to draw anew, and where to put the kept
    /// depth back, or `None` for everywhere.
    pub tiles: Due,
    pub back: [Option<Vec<Rect>>; DISTANT],
}
impl SunTiles {
    /// What differs from the kept depth of a map, which has to be of the same view.
    /// `None` when nothing is known of that, or most of it changed.
    pub fn look(&self, layer: usize, now: &[Still]) -> Option<Turn> {
        let turn = self.kept[layer].as_ref()?.due(now);
        (turn.tiles.count() as f32 <= MOST * (SIDE * SIDE) as f32).then_some(turn)
    }
    pub fn begin(&mut self) {
        (self.tiles, self.back) = Default::default();
    }
    /// The frame draws the kept depth of a map from all of these.
    pub fn build(&mut self, layer: usize, now: &[Still]) {
        self.kept[layer] = Some(Kept { stills: now.to_vec(), ..Default::default() });
        self.over[layer] = None;
    }
    /// It draws the tiles of a turn.
    pub fn renew(&mut self, layer: usize, turn: Turn) {
        (self.tiles[layer], self.kept[layer]) = (Some(turn.tiles), Some(turn.kept));
    }
    /// Nothing is known of the kept depth and the live map any more.
    pub fn forget(&mut self, layer: usize) {
        (self.kept[layer], self.over[layer]) = (None, None);
    }
    /// The live map shows the kept depth with movers over it, at these places.
    pub fn lay(&mut self, layer: usize, movers: Vec<Rect>) {
        let old = self.over[layer].replace(movers);
        self.back[layer] = old.and_then(|mut rects| {
            rects.extend(self.tiles[layer].iter().flat_map(Tiles::rects));
            let part = |r: &Rect| (r[2].min(1.) - r[0].max(-1.)).max(0.) * (r[3].min(1.) - r[1].max(-1.)).max(0.) * 0.25;
            (rects.iter().map(part).sum::<f32>() <= COPY).then_some(rects)
        });
    }
}
impl Kept {
    /// The tiles that a turn with these casters draws, and what remains to be done.
    fn due(&self, now: &[Still]) -> Turn {
        let [mut tiles, finer] = self.changes(now);
        let mut stale = self.stale;
        stale.join(&finer);
        stale.leave(&tiles);
        let (some, next) = stale.take(self.next, SHARE);
        tiles.join(&some);
        Turn { tiles, kept: Self { stills: now.to_vec(), stale, next } }
    }
}

/// Programs that clear and restore parts of a map.
pub struct Programs {
    clear: w::RenderPipeline,
    restore: w::RenderPipeline,
}
impl Programs {
    pub fn new(d: &w::Device) -> Self {
        let module = crate::gpu::shader(d, "parts of sun maps", world::wgsl!("shaders/sun_tiles.wgsl"), false);
        let of = |label, fragment: Option<&'static str>| {
            d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: w::VertexState {
                    module: &module,
                    entry_point: Some("part"),
                    compilation_options: Default::default(),
                    buffers: &[Some(w::VertexBufferLayout { array_stride: 16, step_mode: w::VertexStepMode::Instance, attributes: &w::vertex_attr_array![0 => Float32x4] })],
                },
                fragment: fragment.map(|entry| w::FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[] }),
                primitive: w::PrimitiveState { topology: w::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: Some(w::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(w::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self { clear: of("parts of a sun map to clear", None), restore: of("parts of a sun map to restore", Some("restore")) }
    }
}
/// Some rectangles on the card.
pub struct Parts {
    rects: w::Buffer,
    count: u32,
    /// Texels from the first corner that any of them reaches, and how many.
    area: [u32; 4],
    kept: Option<w::BindGroup>,
}
impl Parts {
    /// `kept` is the depth to put there, or `None` to clear them.
    pub fn new(d: &w::Device, p: &Programs, rects: &[Rect], side: u32, kept: Option<&w::TextureView>) -> Option<Self> {
        let all = rects.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
        // Rows of texels go down while the clip space goes up.
        let at = |v: f32| (v.clamp(-1., 1.) + 1.) * 0.5 * side as f32;
        let (lo, hi) = ([at(all[0]).floor() as u32, at(-all[3]).floor() as u32], [at(all[2]).ceil() as u32, at(-all[1]).ceil() as u32]);
        let area = [lo[0], lo[1], hi[0].min(side).saturating_sub(lo[0]), hi[1].min(side).saturating_sub(lo[1])];
        Some(Self {
            rects: upload(d, "parts of a sun map", w::BufferUsages::VERTEX, rects),
            count: rects.len() as u32,
            area,
            kept: kept.map(|view| group(d, &p.restore, &[tex(0, view)])),
        })
        .filter(|_| area[2] > 0 && area[3] > 0)
    }
    /// Clear them, and keep all that follows within the area around them.
    pub fn clear(&self, pass: &mut w::RenderPass<'_>, p: &Programs) {
        let [x, y, wide, high] = self.area;
        pass.set_scissor_rect(x, y, wide, high);
        self.draw(pass, &p.clear);
    }
    pub fn restore(&self, pass: &mut w::RenderPass<'_>, p: &Programs) {
        pass.set_bind_group(0, self.kept.as_ref(), &[]);
        self.draw(pass, &p.restore);
    }
    fn draw(&self, pass: &mut w::RenderPass<'_>, p: &w::RenderPipeline) {
        pass.set_pipeline(p);
        pass.set_vertex_buffer(0, self.rects.slice(..));
        pass.draw(0..4, 0..self.count);
    }
}

#[cfg(test)]
#[path = "sun_tiles_tests.rs"]
mod tests;
