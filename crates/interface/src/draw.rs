//! Device-independent draw list. Images and glyphs share a bounded atlas.
use crate::{
    package::Package,
    tree::{Box2, Node},
    *,
};
pub const EDGE: u32 = 2048;
pub const MAX_QUADS: usize = 16384;
pub type Quad = [[f32; 4]; 8];
pub struct Patch {
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
}
#[derive(Clone, Copy, Default)]
struct Tile {
    region: Box2,
    offset: [f32; 2],
}
#[derive(Default)]
pub struct Atlas {
    pub quads: Vec<Quad>,
    pub panels: Vec<Quad>,
    pub patches: Vec<Patch>,
    pub generation: u32,
    pub dropped: usize,
    glyphs: Map<(usize, u16, u16), Tile>,
    images: Map<String, Tile>,
    source: String,
    x: u32,
    y: u32,
    strip: u32,
    pixel_ratio: f32,
    pub occupied: u32,
    pub text: usize,
}
impl Atlas {
    fn reset(&mut self, pkg: &Package) -> Result<()> {
        self.generation += 1;
        self.source = pkg.digest.clone();
        self.occupied = 0;
        self.glyphs.clear();
        self.images.clear();
        self.patches.clear();
        self.strip = 0;
        self.x = 0;
        self.y = 0;
        let mut sprites = pkg.images.iter().collect::<Vec<_>>();
        sprites.sort_by_key(|(_, v)| std::cmp::Reverse(v.size[1]));
        for (key, img) in sprites {
            let [w, h] = img.size;
            let tile = self
                .write(w, h, img.pixels.clone())
                .ok_or("UI atlas cannot pack images")?;
            self.images.insert(key.clone(), tile);
        }
        Ok(())
    }
    fn write(&mut self, w: u32, h: u32, pixels: Vec<u8>) -> Option<Tile> {
        if w + 2 > EDGE || h + 2 > EDGE {
            return None;
        }
        if self.x + w + 2 > EDGE {
            self.y += self.strip;
            self.x = 0;
            self.strip = 0;
        }
        if self.y + h + 2 > EDGE {
            return None;
        }
        let (x, y) = (self.x + 1, self.y + 1);
        self.strip = self.strip.max(h + 2);
        self.x += w + 2;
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
                origin: [x - 1, y - 1],
                size: [w + 2, h + 2],
                pixels: framed,
            });
        }
        Some(Tile {
            region: Box2 {
                x: x as f32,
                y: y as f32,
                width: w as f32,
                height: h as f32,
            },
            offset: [0.; 2],
        })
    }
    fn glyph(&mut self, pkg: &Package, font: usize, glyph: u16, height_q: u16) -> Option<Tile> {
        let key = (font, glyph, height_q);
        if let Some(tile) = self.glyphs.get(&key) {
            return Some(*tile);
        }
        let face = &pkg.fonts.faces[font].raster;
        if glyph >= face.glyph_count() {
            return None;
        }
        let height = height_q as f32 * 0.25;
        let size = face.metrics_indexed(glyph, height);
        if size.width > 1024 || size.height > 1024 {
            return None;
        }
        if size.width == 0 || size.height == 0 {
            self.glyphs.insert(key, Tile::default());
            return Some(Tile::default());
        }
        let (m, alpha) = face.rasterize_indexed(glyph, height);
        let pixels = alpha
            .into_iter()
            .flat_map(|a| [255, 255, 255, a])
            .collect::<Vec<_>>();
        let mut tile = self.write(m.width as u32, m.height as u32, pixels)?;
        tile.offset = [m.xmin as f32, -(m.height as f32 + m.ymin as f32)];
        self.glyphs.insert(key, tile);
        Some(tile)
    }
    fn push(
        &mut self,
        n: &Node,
        b: Box2,
        src: Option<Box2>,
        mut color: Color,
        mut edge: Color,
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
        color[3] *= n.alpha;
        edge[3] *= n.alpha;
        let x = n.matrix.matrix2.x_axis;
        let y = n.matrix.matrix2.y_axis;
        let t = n.matrix.translation;
        let (depth, clip) = if let Some(panel) = &n.panel {
            (-((MAX_QUADS + 1 - panel.index) as f32), n.panel_clip)
        } else {
            (n.depth.unwrap_or(-1.), n.clip)
        };
        self.quads.push([
            b.coords(),
            [x.x, y.x, t.x, depth],
            [x.y, y.y, t.y, self.pixel_ratio],
            clip.coords(),
            src.unwrap_or_default().coords().map(|v| v / (EDGE as f32)),
            color,
            edge,
            [radius, width, if src.is_some() { 1. } else { 0. }, 0.],
        ])
    }
    // Crop in local coordinates, including the corresponding glyph UVs.
    // The same clip then works on rotated boxes and projected panels.
    fn letter(&mut self, n: &Node, mut b: Box2, mut source: Box2, color: Color, mut exact: bool) {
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
        let index = self.quads.len();
        self.push(n, b, Some(source), color, [0.; 4], 0., 0.);
        if exact && let Some(q) = self.quads.get_mut(index) {
            q[7][2] = 3.;
        }
    }
    fn sprite(&mut self, n: &Node, key: &str) {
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
                    self.push(n, rect(x, y), Some(rect(u, v)), tint, [0.; 4], 0., 0.)
                }
            }
        } else {
            self.push(n, b, Some(source), tint, [0.; 4], n.paint.radius, 0.)
        }
    }
    fn process(&mut self, s: &Surface) -> bool {
        self.quads.clear();
        self.text = 0;
        self.dropped = 0;
        let mut packed = true;
        for &ix in &s.tree.order {
            let n = &s.tree.nodes[ix];
            if !n.visible {
                continue;
            }
            let p = &n.paint;
            if p.bg[3] > 0. || p.gradient.is_some() || p.border_width > 0. {
                let index = self.quads.len();
                self.push(n, n.local, None, p.bg, p.border, p.radius, p.border_width);
                // A solid quad does not need an atlas region. Reuse that slot
                // for the other color stop and keep the submission size fixed.
                if let Some((degrees, mut end)) = p.gradient
                    && let Some(q) = self.quads.get_mut(index)
                {
                    end[3] *= n.alpha;
                    q[4] = end;
                    q[7][3] = degrees + 1.;
                }
            }
            if let Some(src) = n.attr("src") {
                self.sprite(n, src)
            }
            let Some(para) = &n.paragraph else { continue };
            let text = &p.text;
            let m = n.matrix.matrix2;
            let axis_aligned = n.panel.is_none()
                && (m.x_axis.x - 1.).abs() < 1e-5
                && m.x_axis.y.abs() < 1e-5
                && m.y_axis.x.abs() < 1e-5
                && (m.y_axis.y - 1.).abs() < 1e-5;
            // Raster size, atlas key, exact sampling and glyph scale for a
            // font size. Inline runs of a rich paragraph each have their own.
            let ratio = self.pixel_ratio;
            let gauge = move |size: f32| {
                let desired_px = (size * ratio).clamp(4., 320.);
                let key_q = (desired_px * 4.).round().clamp(16., 1280.) as u16;
                let raster_px = key_q as f32 * 0.25;
                let scale = if desired_px < 320. {
                    1. / ratio
                } else {
                    size / raster_px
                };
                (desired_px, key_q, axis_aligned && desired_px < 320., scale)
            };
            let whole = gauge(text.size);
            let tx = if axis_aligned {
                n.matrix.translation.x
            } else {
                0.
            };
            let ty = if axis_aligned {
                n.matrix.translation.y
            } else {
                0.
            };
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
                    self.push(n, band, None, color, [0.; 4], 0., 0.);
                }
            }
            let mut y = content.y;
            if n.tag == "button"
                || n.tag == "input"
                || n.style.get("align-items").is_some_and(|s| s == "center")
            {
                y += ((content.height - para.size[1]) * 0.5).max(0.)
            }
            for (row, line) in para.lines.iter().enumerate() {
                let mut x = content.x + (content.width - line.width) * text.alignment();
                if let Some([left, top]) = n.field.as_ref().and_then(|f| f.origin(row)) {
                    x = left;
                    y = top;
                }
                for icon in &line.icons {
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
                    self.push(n, b, Some(source), tint, [0.; 4], 0., 0.);
                }
                for g in &line.glyphs {
                    if self.quads.len() >= MAX_QUADS {
                        self.dropped += 1;
                        continue;
                    }
                    let (text, ink, (desired_px, key_q, exact, scale)) =
                        match para.styles.get(g.run as usize) {
                            Some(run) => (&run.text, run.color, gauge(run.text.size)),
                            None => (text, p.color, whole),
                        };
                    let Some(tile) = self.glyph(&s.package, g.font, g.index, key_q) else {
                        packed = false;
                        self.dropped += 1;
                        continue;
                    };
                    if tile.region.area() == 0. {
                        continue;
                    }
                    let snap_x =
                        |v: f32| ((v + tx) * self.pixel_ratio).round() / self.pixel_ratio - tx;
                    let snap_y =
                        |v: f32| ((v + ty) * self.pixel_ratio).round() / self.pixel_ratio - ty;
                    let b = Box2 {
                        x: snap_x(x + g.pos[0] + tile.offset[0] * scale),
                        y: snap_y(y + g.pos[1] + tile.offset[1] * scale),
                        width: tile.region.width * scale,
                        height: tile.region.height * scale,
                    };
                    if let Some((offset, color)) = p.shadow {
                        self.letter(
                            n,
                            Box2 {
                                x: snap_x(b.x + offset[0]),
                                y: snap_y(b.y + offset[1]),
                                ..b
                            },
                            tile.region,
                            color,
                            exact,
                        )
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
                            Box2 {
                                x: b.x + shift,
                                ..b
                            },
                            tile.region,
                            ink,
                            exact && desired_px >= 18.,
                        )
                    }
                    self.letter(n, b, tile.region, ink, exact);
                    self.text += 1;
                }
                y += line.height;
            }
            if let Some(caret) = n.field.as_ref().and_then(|f| f.caret) {
                self.push(n, caret, None, p.color, [0.; 4], 0., 0.);
            }
        }
        packed
    }
    pub fn prepare(&mut self, s: &Surface) -> Result<()> {
        self.pixel_ratio = s.tree.viewport.pixel_ratio * s.tree.viewport.scale;
        self.panels.clear();
        self.panels
            .extend(s.tree.panels.iter().rev().map(|p| p.uniform()));
        if self.source != s.package.digest {
            self.reset(&s.package)?
        }
        if !self.process(s) {
            self.reset(&s.package)?;
            self.process(s);
        }
        Ok(())
    }
    pub fn report(&self) -> Value {
        json!({"atlas":[EDGE,EDGE],"generation":self.generation,"glyphs":self.glyphs.len(),"images":self.images.len(),"dropCount":self.dropped,
       "capacity":MAX_QUADS,"worldSurfaces":self.panels.len(),"instances":self.quads.len(),"text":self.text,"atlasPixels":self.occupied,"uploads":self.patches.len()})
    }
}
impl Atlas {
    /// Insert the projected world beneath the existing UI batch. The title
    /// screen, text, nine-slices, tiles and animated sprites share one draw.
    pub fn composite_plane(&mut self, batch: &plane::Batch<'_>) -> Result<()> {
        let extra = batch.items.len() + 1;
        if self.quads.len() + extra > MAX_QUADS {
            return Err("planar world and UI exceed 16384 quads".into());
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
                uv.map(|f| f / EDGE as f32),
                item.tint,
                [0.; 4],
                [0., 0., if item.nearest { 3. } else { 2. }, 0.],
            ])
        }
        self.quads.rotate_right(extra);
        Ok(())
    }
}
