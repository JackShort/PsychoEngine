//! Device-independent draw list. Images and glyphs share a bounded atlas.
use crate::{
    package::Package,
    panel::Panel,
    tree::{Box2, Node, ViewProjection},
    *,
};
use std::{f32::consts::TAU, rc::Rc};

/// Ordinary interfaces keep their original 16 MiB texture. Larger packages
/// grow the atlas on demand up to the target edge limit.
pub const EDGE: u32 = 2048;
pub const MAX_EDGE: u32 = EDGE * 2;
/// A desktop-only game may fill an atlas up to this side (checked at runtime
/// against the live GPU's `max_texture_dimension_2d`), and the atlas is only
/// as large as the images need.
pub const NATIVE_MAX_EDGE: u32 = EDGE * 8;
const GLYPH_RESERVE: u32 = EDGE * EDGE / 4;
pub const DEFAULT_QUAD_CAPACITY: usize = 16_384;
pub const MAX_QUADS: usize = 262_144;
pub const MAX_GLYPH_EDGE: usize = 4096;
pub type Quad = [[f32; 4]; 8];

/// Subset of interface nodes to include in a draw pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawFilter {
    /// Emit all visible nodes (single-view default).
    All,
    /// Emit only world-anchored (`world={[x,y,z]}`), world-surface (`surface={...}`),
    /// and diegetic 3D headset panel nodes (per-eye stereo and per-view multi-view).
    WorldOnly,
    /// Emit only 2D screen-space overlay nodes (drawn once over split-screen views).
    ScreenOnly,
}

pub struct Patch {
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
}
/// Blur shadows until they spread over this many texels, then make the glyph
/// smaller instead. A wide blur has no detail left, so it needs no more room in
/// the atlas than a narrow one.
const SOFT: f32 = 2.5;
/// Blur the coverage of a glyph. `sigma` is in texels. The result is larger by
/// the returned margin on every side.
fn soften(alpha: &[u8], [w, h]: [usize; 2], sigma: f32) -> (Vec<u8>, usize) {
    let pad = (sigma * 3.).ceil() as usize;
    let mut kernel = (0..=2 * pad)
        .map(|i| (-0.5 * ((i as f32 - pad as f32) / sigma).powi(2)).exp())
        .collect::<Vec<_>>();
    let sum = kernel.iter().sum::<f32>();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let (wide, tall) = (w + 2 * pad, h + 2 * pad);
    let mut rows = vec![0.; wide * h];
    for y in 0..h {
        for x in 0..w {
            let a = alpha[y * w + x] as f32;
            for (k, out) in kernel.iter().zip(&mut rows[y * wide + x..]) {
                *out += a * k;
            }
        }
    }
    let mut out = vec![0.; wide * tall];
    for y in 0..h {
        for (i, k) in kernel.iter().enumerate() {
            for (out, a) in out[(y + i) * wide..].iter_mut().zip(&rows[y * wide..(y + 1) * wide]) {
                *out += a * k;
            }
        }
    }
    (out.into_iter().map(|a| a.round().min(255.) as u8).collect(), pad)
}
#[derive(Clone, Copy, Default)]
struct Tile {
    region: Box2,
    offset: [f32; 2],
}
/// The lower edge of the used space as `[x, y]` steps from left to right. All
/// rows from `y` down are free as far as the next step.
struct Skyline {
    edge: u32,
    steps: Vec<[u32; 2]>,
}
impl Default for Skyline {
    fn default() -> Self {
        Self::new(EDGE)
    }
}
impl Skyline {
    fn new(edge: u32) -> Self {
        Self { edge, steps: vec![[0, 0]] }
    }
    /// Take the topmost free position, and the leftmost of several.
    fn place(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        let steps = &self.steps;
        let spots = steps.iter().enumerate().take_while(|(_, s)| s[0] + w <= self.edge);
        let [y, x] = spots
            .filter_map(|(i, &[x, _])| {
                let under = steps[i..].iter().take_while(|s| s[0] < x + w);
                Some([under.map(|s| s[1]).max()?, x])
            })
            .min()?;
        if y + h > self.edge {
            return None;
        }
        self.cover(x, w, y + h);
        Some([x, y])
    }
    /// Move the edge down to `y` for `w` columns from `x`, where a step starts.
    fn cover(&mut self, x: u32, w: u32, y: u32) {
        let from = self.steps.partition_point(|s| s[0] < x);
        let to = self.steps.partition_point(|s| s[0] < x + w);
        let next = self.steps.get(to).map_or(self.edge, |s| s[0]);
        let rest = (x + w < next).then(|| [x + w, self.steps[to - 1][1]]);
        self.steps.splice(from..to, [[x, y]].into_iter().chain(rest));
    }
    /// The largest free rectangle as `[width, height]`.
    fn largest(&self) -> [u32; 2] {
        let ends = self.steps.iter().skip(1).map(|s| s[0]).chain([self.edge]).collect::<Vec<_>>();
        let mut best = [0; 2];
        for (i, &[x, _]) in self.steps.iter().enumerate() {
            let mut top = 0;
            for (step, end) in self.steps[i..].iter().zip(&ends[i..]) {
                top = top.max(step[1]);
                let size = [end - x, self.edge - top];
                if size[0] * size[1] > best[0] * best[1] {
                    best = size;
                }
            }
        }
        best
    }
    /// Texels below the edge.
    fn open(&self) -> u32 {
        let ends = self.steps.iter().skip(1).map(|s| s[0]).chain([self.edge]);
        self.steps.iter().zip(ends).map(|(s, end)| (end - s[0]) * (self.edge - s[1])).sum()
    }
}
/// Positions for boxes sorted by height, and the space they leave for glyphs.
/// The skyline is nearly always tighter. Plain rows can still win with a few
/// large images, so keep the one that leaves more.
fn arrange(sizes: &[[u32; 2]], edge: u32) -> Option<(Vec<[u32; 2]>, Skyline)> {
    let mut sky = Skyline::new(edge);
    let spots = sizes.iter().map(|&[w, h]| sky.place(w, h)).collect::<Option<Vec<_>>>();
    let tight = spots.map(|spots| (spots, sky));
    let mut sky = Skyline::new(edge);
    let [mut x, mut y, mut strip] = [0; 3];
    let spots = sizes.iter().map(|&[w, h]| {
        if x + w > edge {
            [x, y, strip] = [0, y + strip, 0];
        }
        if w > edge || y + h > edge {
            return None;
        }
        let spot = [x, y];
        sky.cover(x, w, y + h);
        [x, strip] = [x + w, strip.max(h)];
        Some(spot)
    });
    let spots = spots.collect::<Option<Vec<_>>>();
    let rows = spots.map(|spots| (spots, sky));
    // The last of equals wins.
    rows.into_iter().chain(tight).max_by_key(|(_, sky)| sky.open())
}
/// Use identical height ordering and gutters at cook time and on the
/// player. Counting unpadded bytes misses both fragmentation and long
/// narrow strips. Size stays stable across screens and camera views.
pub(crate) fn image_edge(images: impl Iterator<Item = [u32; 2]>, max: u32) -> Result<u32> {
    let mut sizes = images.map(|s| s.map(|n| n + 2)).collect::<Vec<_>>();
    sizes.sort_by_key(|s| std::cmp::Reverse(s[1]));
    let area = sizes.iter().map(|[w, h]| u64::from(*w) * u64::from(*h)).sum::<u64>();
    for edge in (EDGE..=max).step_by(128) {
        if u64::from(edge) * u64::from(edge) >= area + u64::from(GLYPH_RESERVE)
            && let Some((_, sky)) = arrange(&sizes, edge)
            && sky.open() >= GLYPH_RESERVE
        {
            return Ok(edge);
        }
    }
    Err(format!(
        "cannot pack {} UI images ({area} padded texels) into a {max} x {max} atlas with {GLYPH_RESERVE} texels for text",
        sizes.len()
    ))
}

#[derive(Clone, PartialEq)]
struct AtlasCacheKey {
    digest: String,
    revision: u32,
    tree_version: u64,
    filter: DrawFilter,
    pixel_ratio_bits: u32,
    ray_hit: Option<crate::tree::RayHit>,
}
#[derive(Default)]
pub struct Atlas {
    pub quads: Vec<Quad>,
    pub panels: Vec<Quad>,
    pub patches: Vec<Patch>,
    pub generation: u32,
    pub draw_version: u64,
    pub dropped: usize,
    /// The largest glyph that found no room, with its frame.
    refused: Option<[u32; 2]>,
    /// By font, glyph, and quarter texels of height and blur.
    glyphs: Map<(usize, u16, u16, u16), Tile>,
    images: Map<String, Tile>,
    source: String,
    cached_key: Option<AtlasCacheKey>,
    sky: Skyline,
    pixel_ratio: f32,
    pub occupied: u32,
    pub text: usize,
}
impl Atlas {
    pub fn from_package(pkg: &Package) -> Result<Self> {
        let mut atlas = Self::default();
        atlas.reset(pkg)?;
        Ok(atlas)
    }
    fn reset(&mut self, pkg: &Package) -> Result<()> {
        self.generation += 1;
        self.source = pkg.digest.clone();
        self.cached_key = None;
        self.occupied = 0;
        self.glyphs.clear();
        self.images.clear();
        self.patches.clear();
        let mut sprites = pkg.images.iter().collect::<Vec<_>>();
        sprites.sort_by_key(|(_, v)| std::cmp::Reverse(v.size[1]));
        let sizes = sprites.iter().map(|(_, v)| v.size.map(|n| n + 2)).collect::<Vec<_>>();
        let (spots, sky) = arrange(&sizes, pkg.atlas_edge).ok_or("UI atlas cannot pack images")?;
        self.sky = sky;
        for ((key, img), spot) in sprites.into_iter().zip(spots) {
            let [w, h] = img.size;
            let tile = self.write(spot, w, h, img.pixels.clone());
            self.images.insert(key.clone(), tile);
        }
        Ok(())
    }
    /// Queue pixels and a 1 px frame around them for upload at `spot`.
    fn write(&mut self, spot: [u32; 2], w: u32, h: u32, pixels: Vec<u8>) -> Tile {
        self.occupied += (w + 2) * (h + 2);
        let width = w as usize;
        let height = h as usize;
        if width > 0 && height > 0 {
            let mut framed = vec![0; (width + 2) * (height + 2) * 4];
            for row in 0..height + 2 {
                let off = row.saturating_sub(1).min(height - 1) * width * 4;
                let slice = &pixels[off..off + width * 4];
                let dest = &mut framed[row * (width + 2) * 4..(row + 1) * (width + 2) * 4];
                dest[..4].copy_from_slice(&slice[..4]);
                dest[4..(width + 1) * 4].copy_from_slice(slice);
                dest[(width + 1) * 4..].copy_from_slice(&slice[(width - 1) * 4..]);
            }
            self.patches.push(Patch {
                origin: spot,
                size: [w + 2, h + 2],
                pixels: framed,
            });
        }
        Tile {
            region: Box2 {
                x: (spot[0] + 1) as f32,
                y: (spot[1] + 1) as f32,
                width: w as f32,
                height: h as f32,
            },
            offset: [0.; 2],
        }
    }
    fn glyph(
        &mut self,
        pkg: &Package,
        font: usize,
        glyph: u16,
        height_q: u16,
        blur_q: u16,
    ) -> Option<Tile> {
        let key = (font, glyph, height_q, blur_q);
        if let Some(tile) = self.glyphs.get(&key) {
            return Some(*tile);
        }
        let face = &pkg.fonts.faces[font].raster;
        if glyph >= face.glyph_count() {
            return None;
        }
        let height = height_q as f32 * 0.25;
        let size = face.metrics_indexed(glyph, height);
        if size.width > MAX_GLYPH_EDGE || size.height > MAX_GLYPH_EDGE {
            return None;
        }
        let sigma = blur_q as f32 * 0.25;
        // Spread this wide, even a solid glyph covers less than half a level.
        let faint = (size.width * size.height) as f32 * 510. < TAU * sigma * sigma;
        if size.width == 0 || size.height == 0 || faint {
            self.glyphs.insert(key, Tile::default());
            return Some(Tile::default());
        }
        let (m, mut alpha) = face.rasterize_indexed(glyph, height);
        let mut pad = 0;
        if blur_q > 0 {
            (alpha, pad) = soften(&alpha, [m.width, m.height], sigma);
        }
        let pixels = alpha
            .into_iter()
            .flat_map(|a| [255, 255, 255, a])
            .collect::<Vec<_>>();
        let [w, h] = [m.width, m.height].map(|n| (n + 2 * pad) as u32);
        let framed = [w + 2, h + 2];
        let Some(spot) = self.sky.place(framed[0], framed[1]) else {
            let area = |size: [u32; 2]| size[0] * size[1];
            self.refused = self.refused.into_iter().chain([framed]).max_by_key(|size| area(*size));
            return None;
        };
        let mut tile = self.write(spot, w, h, pixels);
        tile.offset =
            [m.xmin as f32 - pad as f32, -(m.height as f32 + m.ymin as f32) - pad as f32];
        self.glyphs.insert(key, tile);
        Some(tile)
    }
    #[allow(clippy::too_many_arguments)]
    fn push_raw(
        &mut self,
        b: Box2,
        matrix: glam::Affine2,
        depth: f32,
        clip: Box2,
        src: Option<Box2>,
        color: Color,
        edge: Color,
        radius: f32,
        width: f32,
    ) {
        if self.quads.len() + self.panels.len() >= MAX_QUADS {
            self.dropped += 1;
            return;
        }
        if b.width <= 0. || b.height <= 0. {
            return;
        }
        let x = matrix.matrix2.x_axis;
        let y = matrix.matrix2.y_axis;
        let t = matrix.translation;
        self.quads.push([
            b.coords(),
            [x.x, y.x, t.x, depth],
            [x.y, y.y, t.y, self.pixel_ratio],
            clip.coords(),
            src.unwrap_or_default().coords().map(|v| v / (self.sky.edge as f32)),
            color,
            edge,
            [radius, width, if src.is_some() { 1. } else { 0. }, 0.],
        ])
    }
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        n: &Node,
        matrix: glam::Affine2,
        node_clip: Box2,
        node_depth: Option<f32>,
        panels: &[Rc<Panel>],
        diegetic_bands: &[[f32; 2]],
        b: Box2,
        src: Option<Box2>,
        mut color: Color,
        mut edge: Color,
        radius: f32,
        width: f32,
    ) {
        if b.width <= 0. || b.height <= 0. {
            return;
        }
        color[3] *= n.alpha;
        edge[3] *= n.alpha;
        if let Some(panel) = &n.panel {
            if panel.diegetic && diegetic_bands.len() >= 2 {
                let transformed = b.transformed(matrix);
                let x_min = transformed.x;
                let x_max = transformed.x + transformed.width;
                for (strip_idx, &[s0, s1]) in diegetic_bands.iter().enumerate() {
                    if x_max <= s0 || x_min >= s1 {
                        continue;
                    }
                    if panels.get(strip_idx).is_some_and(|p| p.hidden.is_some()) {
                        continue;
                    }
                    let strip_clip = n.panel_clip.intersect(Box2 {
                        x: s0,
                        y: -1e5,
                        width: s1 - s0,
                        height: 2e5,
                    });
                    if strip_clip.area() <= 0. {
                        continue;
                    }
                    let depth = -((MAX_QUADS + 1 - strip_idx) as f32);
                    self.push_raw(b, matrix, depth, strip_clip, src, color, edge, radius, width);
                }
                return;
            }
            let depth = -((MAX_QUADS + 1 - panel.index) as f32);
            self.push_raw(b, matrix, depth, n.panel_clip, src, color, edge, radius, width);
        } else {
            self.push_raw(
                b,
                matrix,
                node_depth.unwrap_or(-1.),
                node_clip,
                src,
                color,
                edge,
                radius,
                width,
            );
        }
    }
    // Crop in local coordinates, including the corresponding glyph UVs.
    // The same clip then works on rotated boxes and projected panels.
    #[allow(clippy::too_many_arguments)]
    fn letter(
        &mut self,
        n: &Node,
        matrix: glam::Affine2,
        node_clip: Box2,
        node_depth: Option<f32>,
        panels: &[Rc<Panel>],
        diegetic_bands: &[[f32; 2]],
        mut b: Box2,
        mut source: Box2,
        color: Color,
        mut exact: bool,
    ) {
        if n.field.is_some() {
            let clip = b.intersect(n.content);
            if clip.area() == 0. {
                return;
            }
            if clip.coords() != b.coords() {
                exact = false;
                let ratio = source.size() / b.size();
                source = Box2::from_min(
                    source.lo() + (clip.lo() - b.lo()) * ratio,
                    source.lo() + (clip.hi() - b.lo()) * ratio,
                );
                b = clip;
            }
        }
        let start = self.quads.len();
        self.push(
            n,
            matrix,
            node_clip,
            node_depth,
            panels,
            diegetic_bands,
            b,
            Some(source),
            color,
            [0.; 4],
            0.,
            0.,
        );
        if exact {
            for q in &mut self.quads[start..] {
                q[7][2] = 3.;
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn sprite(
        &mut self,
        n: &Node,
        matrix: glam::Affine2,
        node_clip: Box2,
        node_depth: Option<f32>,
        panels: &[Rc<Panel>],
        diegetic_bands: &[[f32; 2]],
        key: &str,
    ) {
        let Some(tile) = self.images.get(key) else {
            self.dropped += 1;
            return;
        };
        let source = tile.region;
        let b = n.content;
        let tint = if n.flag("tint") {
            n.paint.color
        } else {
            [1.; 4]
        };
        if let Some(slice) = n.props["slice"].as_f64() {
            let slice = (slice as f32)
                .max(0.)
                .min(source.width.min(source.height) * 0.5);
            let px = slice.min(b.width.min(b.height) * 0.5);
            let xs = |x: f32, w: f32, v: f32| [x, x + v, x + w - v, x + w];
            let (x, y) = (xs(b.x, b.width, px), xs(b.y, b.height, px));
            let (u, v) = (
                xs(source.x, source.width, slice),
                xs(source.y, source.height, slice),
            );
            for j in 0..3 {
                for i in 0..3 {
                    let rect = |x: [f32; 4], y: [f32; 4]| Box2 {
                        x: x[i],
                        y: y[j],
                        width: x[i + 1] - x[i],
                        height: y[j + 1] - y[j],
                    };
                    self.push(
                        n,
                        matrix,
                        node_clip,
                        node_depth,
                        panels,
                        diegetic_bands,
                        rect(x, y),
                        Some(rect(u, v)),
                        tint,
                        [0.; 4],
                        0.,
                        0.,
                    )
                }
            }
        } else {
            self.push(
                n,
                matrix,
                node_clip,
                node_depth,
                panels,
                diegetic_bands,
                b,
                Some(source),
                tint,
                [0.; 4],
                n.paint.radius,
                0.,
            )
        }
    }
    fn push_reticle(
        &mut self,
        s: &Surface,
        panels: &[Rc<Panel>],
        diegetic_bands: &[[f32; 2]],
    ) {
        let Some(hit) = &s.router.input.ray_hit else {
            return;
        };
        let panel_idx = if hit.panel == crate::panel::DIEGETIC_ID && !diegetic_bands.is_empty() {
            let x = hit.local[0];
            diegetic_bands
                .iter()
                .position(|b| x >= b[0] && x <= b[1])
                .or(Some(0))
        } else {
            panels
                .iter()
                .find(|p| p.id == hit.panel && !p.diegetic)
                .map(|p| p.index)
        };
        let Some(idx) = panel_idx else { return };
        let Some(panel) = panels.get(idx) else { return };
        if panel.hidden.is_some() {
            return;
        }
        let r = 7.0;
        let rect = Box2 {
            x: hit.local[0] - r,
            y: hit.local[1] - r,
            width: r * 2.0,
            height: r * 2.0,
        };
        let depth = -((MAX_QUADS + 1 - idx) as f32);
        self.push_raw(
            rect,
            glam::Affine2::IDENTITY,
            depth,
            panel.extent(),
            None,
            [1.0, 1.0, 1.0, 0.95],
            [0.08, 0.14, 0.20, 0.95],
            r,
            2.0,
        );
    }
    fn process(
        &mut self,
        s: &Surface,
        view_proj: Option<&ViewProjection>,
        filter: DrawFilter,
    ) -> bool {
        self.quads.clear();
        self.text = 0;
        self.dropped = 0;
        self.refused = None;
        let panels: &[Rc<Panel>] = match view_proj {
            Some(vp) => &vp.panels,
            None => &s.tree.panels,
        };
        let empty_bands: &[[f32; 2]] = &[];
        let diegetic_bands: &[[f32; 2]] = match view_proj {
            Some(vp) => &vp.diegetic_bands,
            None => s
                .tree
                .diegetic
                .as_ref()
                .map_or(empty_bands, |d| d.bands.as_slice()),
        };
        let mut packed = true;
        for &ix in &s.tree.order {
            let n = &s.tree.nodes[ix];
            let is_spatial = n.panel.is_some() || n.world_root;
            match filter {
                DrawFilter::All => {}
                DrawFilter::WorldOnly if !is_spatial => continue,
                DrawFilter::ScreenOnly if is_spatial => continue,
                _ => {}
            }
            let (visible, matrix, node_clip, node_depth) = match view_proj {
                Some(vp) => {
                    let vn = &vp.nodes[ix];
                    (vn.visible, vn.matrix, vn.clip, vn.depth)
                }
                None => (n.visible, n.matrix, n.clip, n.depth),
            };
            if !visible {
                continue;
            }
            let p = &n.paint;
            if p.bg[3] > 0. || p.gradient.is_some() || p.border_width > 0. {
                let start = self.quads.len();
                self.push(
                    n,
                    matrix,
                    node_clip,
                    node_depth,
                    panels,
                    diegetic_bands,
                    n.local,
                    None,
                    p.bg,
                    p.border,
                    p.radius,
                    p.border_width,
                );
                // A solid quad does not need an atlas region. Reuse that slot
                // for the other color and keep the submission size fixed. The
                // positions share the sampling slot, twelve bits each, which a
                // 32-bit float holds exactly.
                if let Some(gradient) = p.gradient {
                    let mut end = gradient.end;
                    end[3] *= n.alpha;
                    let [from, to] = gradient.stops.map(|v| (v * 4095.).round());
                    for q in &mut self.quads[start..] {
                        q[4] = end;
                        q[7][2] = from * 4096. + to;
                        q[7][3] = gradient.degrees + 1.;
                    }
                }
            }
            if let Some(src) = n.attr("src") {
                self.sprite(n, matrix, node_clip, node_depth, panels, diegetic_bands, src)
            }
            let Some(para) = &n.paragraph else { continue };
            let text = &p.text;
            let m = matrix.matrix2;
            let axis_aligned = n.panel.is_none()
                && (m.x_axis.x - 1.).abs() < 1e-5
                && m.x_axis.y.abs() < 1e-5
                && m.y_axis.x.abs() < 1e-5
                && (m.y_axis.y - 1.).abs() < 1e-5;
            // Raster size, atlas key, exact sampling and glyph scale for a
            // font size. Inline runs of a rich paragraph each have their own.
            let ratio = self.pixel_ratio;
            let gauge = move |size: f32| {
                let desired_px = (size * ratio).clamp(4., 1024.);
                let key_q = (desired_px * 4.).round().clamp(16., 4096.) as u16;
                let raster_px = key_q as f32 * 0.25;
                let scale = if desired_px < 1024. {
                    1. / ratio
                } else {
                    size / raster_px
                };
                (desired_px, key_q, axis_aligned && desired_px < 1024., scale)
            };
            let whole = gauge(text.size);
            let tx = if axis_aligned { matrix.translation.x } else { 0. };
            let ty = if axis_aligned { matrix.translation.y } else { 0. };
            let content = n.content;
            if let Some(field) = &n.field {
                // The contrast preference trades the translucent wash for a
                // solid band chosen against the text colour.
                let light = p.color[0] * 0.2126 + p.color[1] * 0.7152 + p.color[2] * 0.0722 > 0.5;
                let marked = match (s.tree.viewport.contrast, light) {
                    (false, _) => [0.22, 0.51, 0.94, 0.45],
                    (true, true) => [0.04, 0.26, 0.78, 1.],
                    (true, false) => [0.62, 0.82, 1., 1.],
                };
                for &band in &field.bands {
                    let color = if field.composing() { p.color } else { marked };
                    self.push(
                        n,
                        matrix,
                        node_clip,
                        node_depth,
                        panels,
                        diegetic_bands,
                        band,
                        None,
                        color,
                        [0.; 4],
                        0.,
                        0.,
                    );
                }
            }
            let mut top = content.y;
            if n.tag == "button"
                || n.tag == "input"
                || n.style.get("align-items").is_some_and(|s| s == "center")
            {
                top += ((content.height - para.size[1]) * 0.5).max(0.)
            }
            // Every shadow lies under all the letters, or the soft edge of one
            // would darken the letter before it.
            let layers: &[bool] = if p.shadow.is_some() { &[true, false] } else { &[false] };
            for &under in layers {
                let mut y = top;
                for (row, line) in para.lines.iter().enumerate() {
                    let mut x = content.x + (content.width - line.width) * text.alignment();
                    if let Some([left, upper]) = n.field.as_ref().and_then(|f| f.origin(row)) {
                        x = left;
                        y = upper;
                    }
                    for icon in line.icons.iter().filter(|_| !under) {
                        let Some(style) = para.styles.get(icon.run as usize) else {
                            continue;
                        };
                        let Some(tile) = style.icon.as_ref().and_then(|src| self.images.get(src))
                        else {
                            self.dropped += 1;
                            continue;
                        };
                        let source = tile.region;
                        let tint = if style.tint { style.color } else { [1.; 4] };
                        let b = Box2 {
                            x: x + icon.pos[0],
                            y: y + icon.pos[1],
                            width: icon.size[0],
                            height: icon.size[1],
                        };
                        self.push(
                            n,
                            matrix,
                            node_clip,
                            node_depth,
                            panels,
                            diegetic_bands,
                            b,
                            Some(source),
                            tint,
                            [0.; 4],
                            0.,
                            0.,
                        );
                    }
                    for g in &line.glyphs {
                        if self.quads.len() + self.panels.len() >= MAX_QUADS {
                            self.dropped += 1;
                            continue;
                        }
                        let (text, ink, (desired_px, key_q, exact, scale)) =
                            match para.styles.get(g.run as usize) {
                                Some(run) => (&run.text, run.color, gauge(run.text.size)),
                                None => (text, p.color, whole),
                            };
                        // A shadow blurs its own copy of the glyph.
                        let blur = match p.shadow {
                            Some(shadow) if under => shadow.blur * 0.5 * ratio,
                            _ => 0.,
                        };
                        let (height_q, scale) = if blur > SOFT {
                            let height_q = (desired_px * SOFT / blur * 4.).round().clamp(4., 4096.);
                            (height_q as u16, text.size / (height_q * 0.25))
                        } else {
                            (key_q, scale)
                        };
                        let blur_q = (blur / ratio / scale * 4.).round().min(65535.) as u16;
                        let Some(tile) = self.glyph(&s.package, g.font, g.index, height_q, blur_q)
                        else {
                            packed = false;
                            // A sharp shadow is missing along with its letter.
                            self.dropped += usize::from(!under || blur_q > 0);
                            continue;
                        };
                        if tile.region.area() == 0. {
                            continue;
                        }
                        let snap_x =
                            |v: f32| ((v + tx) * self.pixel_ratio).round() / self.pixel_ratio - tx;
                        let snap_y =
                            |v: f32| ((v + ty) * self.pixel_ratio).round() / self.pixel_ratio - ty;
                        let mut b = Box2 {
                            x: x + g.pos[0] + tile.offset[0] * scale,
                            y: y + g.pos[1] + tile.offset[1] * scale,
                            width: tile.region.width * scale,
                            height: tile.region.height * scale,
                        };
                        if blur_q == 0 {
                            (b.x, b.y) = (snap_x(b.x), snap_y(b.y));
                        }
                        if let Some(shadow) = p.shadow.filter(|_| under) {
                            (b.x, b.y) = (b.x + shadow.offset[0], b.y + shadow.offset[1]);
                            if blur_q == 0 {
                                (b.x, b.y) = (snap_x(b.x), snap_y(b.y));
                            }
                            self.letter(
                                n,
                                matrix,
                                node_clip,
                                node_depth,
                                panels,
                                diegetic_bands,
                                b,
                                tile.region,
                                shadow.color,
                                exact && blur_q == 0,
                            );
                            continue;
                        }
                        if text.weight >= 600 {
                            let shift = if desired_px >= 18. {
                                (text.size * 0.027 * self.pixel_ratio).round().max(1.)
                                    / self.pixel_ratio
                            } else {
                                text.size * 0.027
                            };
                            self.letter(
                                n,
                                matrix,
                                node_clip,
                                node_depth,
                                panels,
                                diegetic_bands,
                                Box2 {
                                    x: b.x + shift,
                                    ..b
                                },
                                tile.region,
                                ink,
                                exact && desired_px >= 18.,
                            )
                        }
                        self.letter(
                            n,
                            matrix,
                            node_clip,
                            node_depth,
                            panels,
                            diegetic_bands,
                            b,
                            tile.region,
                            ink,
                            exact,
                        );
                        self.text += 1;
                    }
                    y += line.height;
                }
            }
            if let Some(caret) = n.field.as_ref().and_then(|f| f.caret) {
                self.push(
                    n,
                    matrix,
                    node_clip,
                    node_depth,
                    panels,
                    diegetic_bands,
                    caret,
                    None,
                    p.color,
                    [0.; 4],
                    0.,
                    0.,
                );
            }
        }
        if filter != DrawFilter::ScreenOnly {
            self.push_reticle(s, panels, diegetic_bands);
        }
        packed
    }
    /// Each packed image and its place in the atlas, without the 1 px frame.
    pub fn placed(&self) -> impl Iterator<Item = (&str, Box2)> {
        self.images.iter().map(|(name, tile)| (name.as_str(), tile.region))
    }
    pub fn prepare(&mut self, s: &Surface) -> Result<()> {
        self.prepare_filtered(s, DrawFilter::All)
    }
    pub fn prepare_filtered(&mut self, s: &Surface, filter: DrawFilter) -> Result<()> {
        let pixel_ratio = s.tree.viewport.pixel_ratio * s.tree.viewport.scale;
        let ray_hit = if filter == DrawFilter::ScreenOnly {
            None
        } else {
            s.router.input.ray_hit.clone()
        };
        if let Some(prev) = &self.cached_key
            && prev.digest == s.package.digest
            && prev.revision == s.revision
            && prev.tree_version == s.tree.version
            && prev.filter == filter
            && prev.pixel_ratio_bits == pixel_ratio.to_bits()
            && prev.ray_hit == ray_hit
        {
            return Ok(());
        }
        self.pixel_ratio = pixel_ratio;
        self.panels.clear();
        if filter != DrawFilter::ScreenOnly {
            self.panels
                .extend(s.tree.panels.iter().rev().map(|p| p.uniform()));
        }
        if self.source != s.package.digest {
            self.reset(&s.package)?
        }
        if !self.process(s, None, filter) {
            self.reset(&s.package)?;
            self.process(s, None, filter);
        }
        self.cached_key = Some(AtlasCacheKey {
            digest: s.package.digest.clone(),
            revision: s.revision,
            tree_version: s.tree.version,
            filter,
            pixel_ratio_bits: pixel_ratio.to_bits(),
            ray_hit,
        });
        self.draw_version = self.draw_version.wrapping_add(1);
        Ok(())
    }
    /// Prepare quads and panel uniforms reprojected for a specific stereo eye or
    /// multi-view camera without mutating `s.tree`.
    pub fn prepare_for_view(
        &mut self,
        s: &Surface,
        vp: [f32; 16],
        view_logical: [f32; 2],
        filter: DrawFilter,
    ) -> Result<()> {
        self.cached_key = None;
        self.pixel_ratio = s.tree.viewport.pixel_ratio * s.tree.viewport.scale;
        let projected = s.tree.reproject_for_view(vp, view_logical);
        self.panels.clear();
        if filter != DrawFilter::ScreenOnly {
            self.panels
                .extend(projected.panels.iter().rev().map(|p| p.uniform()));
        }
        if self.source != s.package.digest {
            self.reset(&s.package)?
        }
        if !self.process(s, Some(&projected), filter) {
            self.reset(&s.package)?;
            self.process(s, Some(&projected), filter);
        }
        self.draw_version = self.draw_version.wrapping_add(1);
        Ok(())
    }
    pub fn edge(&self) -> u32 {
        self.sky.edge
    }
    /// Why text is missing: the largest glyph that found no room and the
    /// largest free space, both `[width, height]` in texels with the frame that
    /// each glyph needs.
    pub fn unfit(&self) -> Option<Value> {
        let glyph = self.refused?;
        Some(json!({"glyph":glyph,"free":self.sky.largest()}))
    }
    pub fn report(&self) -> Value {
        let mut out = json!({"atlas":[self.edge(),self.edge()],"generation":self.generation,"glyphs":self.glyphs.len(),"images":self.images.len(),"dropCount":self.dropped,
       "capacity":MAX_QUADS,"worldSurfaces":self.panels.len(),"instances":self.quads.len(),"text":self.text,"atlasPixels":self.occupied,"uploads":self.patches.len()});
        if let Some(unfit) = self.unfit() {
            out["unfit"] = unfit;
        }
        out
    }
}
impl Atlas {
    /// Insert the projected world beneath the existing UI batch. The title
    /// screen, text, nine-slices, tiles and animated sprites share one draw.
    pub fn composite_plane(&mut self, batch: &plane::Batch<'_>) -> Result<()> {
        let extra = batch.items.len() + 1;
        if self.quads.len() + self.panels.len() + extra > MAX_QUADS {
            return Err(format!("planar world and UI exceed {MAX_QUADS} quads"));
        }
        let viewport = [0., 0., batch.logical.x, batch.logical.y];
        self.quads.push([
            viewport,
            [1., 0., 0., -1.],
            [0., 1., 0., self.pixel_ratio],
            viewport,
            [0.; 4],
            batch.clear,
            [0.; 4],
            [0., 0., -1., 0.],
        ]);
        for item in &batch.items {
            let image = self
                .images
                .get(item.image)
                .ok_or("missing planar image")?
                .region;
            let [x, y, w, h] =
                item.source
                    .unwrap_or([0, 0, image.width as u32, image.height as u32]);
            let mut uv = [image.x + x as f32, image.y + y as f32, w as f32, h as f32];
            for axis in 0..2 {
                if item.flip[axis] {
                    uv[axis] += uv[axis + 2];
                    uv[axis + 2] *= -1.
                }
            }
            let (s, c) = item.angle.sin_cos();
            let offset = -item.anchor * item.size;
            self.quads.push([
                [offset.x, offset.y, item.size.x, item.size.y],
                [c, -s, item.position.x, -1.],
                [s, c, item.position.y, self.pixel_ratio],
                viewport,
                uv.map(|f| f / self.sky.edge as f32),
                item.tint,
                [0.; 4],
                [0., 0., if item.nearest { 3. } else { 2. }, 0.],
            ])
        }
        self.quads.rotate_right(extra);
        self.cached_key = None;
        self.draw_version = self.draw_version.wrapping_add(1);
        Ok(())
    }
}
