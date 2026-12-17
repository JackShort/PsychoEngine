//! Uniform world-space texel density, padded chart rectangles and optional
//! 90-degree rotations. Skyline trials choose the largest fitting scale.
use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    rotate: bool,
}
pub(super) struct Layout {
    pub regions: Vec<Rect>,
    pub scale: f32,
    pad: f32,
}
impl Layout {
    pub fn texels(&self, i: usize, chart: &Chart, points: [Vec3; 3]) -> [Vec2; 3] {
        if chart.rescue {
            let r = self.regions[i];
            let center = Vec2::new(
                r.x as f32 + r.width as f32 * 0.5,
                r.y as f32 + r.height as f32 * 0.5,
            );
            return [
                Vec2::new(-0.45, -0.45),
                Vec2::new(0.45, -0.45),
                Vec2::new(0., 0.45),
            ]
            .map(|v| v + center);
        }
        points.map(|v| self.texel(i, chart, v))
    }
    fn texel(&self, i: usize, chart: &Chart, q: Vec3) -> Vec2 {
        let rect = self.regions[i];
        let d = chart.local(q);
        let local = if rect.rotate {
            Vec2::new(chart.size.y - d.y, d.x)
        } else {
            d
        };
        let edges = Vec2::new(rect.width as f32, rect.height as f32);
        let span = if rect.rotate {
            Vec2::new(chart.size.y, chart.size.x)
        } else {
            chart.size
        } * self.scale;
        Vec2::new(rect.x as f32, rect.y as f32)
            + local * self.scale
            + ((edges - span) * 0.5).max(Vec2::splat(self.pad))
    }
    pub fn new(charts: &[Chart], opts: &Options) -> Result<Self> {
        let mut order = (0..charts.len()).collect::<Vec<_>>();
        let longest = |i: usize| charts[i].size.max_element();
        order.sort_unstable_by(|&i, &j| {
            longest(j)
                .total_cmp(&longest(i))
                .then(charts[j].projected.total_cmp(&charts[i].projected))
                .then(i.cmp(&j))
        });
        let area = charts
            .iter()
            .map(|c| c.size.x as f64 * c.size.y as f64)
            .sum::<f64>();
        let total = EDGE as f64 * EDGE as f64;
        let mut upper = ((total / area).sqrt() as f32)
            .min(EDGE as f32 / longest(order[0]))
            .min(1e8);
        if let Some(density) = opts.texels_per_metre {
            upper = upper.min(density);
        }
        let mut lower = 0.;
        let mut best = None;
        for trial in 0..20 {
            let scale = if trial == 0 {
                upper
            } else {
                (lower + upper) * 0.5
            };
            if let Some(regions) = Self::attempt(charts, &order, scale, opts.padding) {
                best = Some(Self {
                    regions,
                    scale,
                    pad: opts.padding as f32 + 0.5,
                });
                if trial == 0 {
                    break;
                }
                lower = scale;
            } else {
                upper = scale;
            }
        }
        let Some(layout) = best else {
            return fault(
                "atlas_full",
                "Fewer triangles, lower padding or fewer disconnected parts can fit more chart area in one atlas",
                json!({"charts":charts.len(),"padding":opts.padding,"resolution":EDGE,"minPixelsPerChart":(2*opts.padding+2).pow(2)}),
            );
        };
        Ok(layout)
    }
    fn attempt(charts: &[Chart], order: &[usize], scale: f32, padding: usize) -> Option<Vec<Rect>> {
        let mut skyline = [0usize; EDGE];
        let mut rects = vec![Rect::default(); charts.len()];
        let border = padding * 2 + 1;
        for &i in order {
            let size = charts[i].size * scale;
            let w = (size.x.ceil() as usize).max(1) + border;
            let h = (size.y.ceil() as usize).max(1) + border;
            if w > EDGE || h > EDGE {
                return None;
            }
            let mut best = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
            let mut choice = None;
            for (width, height, rotate) in [(w, h, false), (h, w, true)] {
                if rotate && w == h {
                    continue;
                }
                for x in 0..=EDGE - width {
                    if x != 0 && skyline[x - 1] == skyline[x] {
                        continue;
                    }
                    if skyline[x] + height > EDGE || skyline[x] + height > best.0 {
                        continue;
                    }
                    let span = &skyline[x..x + width];
                    let y = span.iter().copied().max().unwrap();
                    let top = y + height;
                    if top > EDGE || top > best.0 {
                        continue;
                    }
                    let waste = span.iter().map(|&v| y - v).sum::<usize>();
                    let key = (top, waste, y, x);
                    if key < best {
                        choice = Some(Rect {
                            x,
                            y,
                            width,
                            height,
                            rotate,
                        });
                        best = key;
                    }
                }
            }
            let r = choice?;
            skyline[r.x..r.x + r.width].fill(r.y + r.height);
            rects[i] = r;
        }
        Some(rects)
    }
}
