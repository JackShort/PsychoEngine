//! Fit charts into a square. Large charts drop onto a skyline, each in the
//! quarter turn and column that rest lowest, following the shapes of both
//! edges (Lévy, Petitjean, Ray and Maillot, "Least Squares Conformal Maps",
//! 2002). Charts that fit into gaps the skyline closed off go there instead.
use glam::DVec2;
use rayon::prelude::*;
use std::collections::HashMap;

/// Cells along each side of the square.
pub const GRID: usize = 1024;
/// Empty cells kept around every chart. At a 1024 texture that is four texels
/// between two charts, enough for filtering and the first two mips. A smaller
/// texture gets more, so that a chart keeps a texel around it.
const PAD: i32 = 2;
/// A few charts get up to this many, as long as the margins take no more than
/// `MARGINS` of the square. That keeps them apart when seen from afar.
const ROOMY: i32 = 8;
const MARGINS: f64 = 0.08;
/// With more charts than this the margins would take most of the image, so
/// they are halved.
const CROWD: usize = 4000;
const WORDS: usize = GRID / 64;
/// Heights of the holes that `Sky` keeps in mind.
const HOLES: [usize; 5] = [4, 8, 16, 32, 63];

/// A chart with its lowest corner near zero.
pub struct Piece<'a> {
    pub outline: &'a [[DVec2; 2]],
    pub triangles: &'a [[DVec2; 3]],
    pub size: DVec2,
    pub area: f64,
}
impl<'a> Piece<'a> {
    pub fn of(chart: &'a super::Chart) -> Self {
        let size = chart.outline.iter().flatten().fold(DVec2::ZERO, |m, &p| m.max(p));
        let area = chart.uv.iter().map(|t| (t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5).sum();
        Self { outline: &chart.outline, triangles: &chart.uv, size, area }
    }
}
/// Where a chart went: scale, turn by quarters, then move. In cells.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// Along the chart's own axes. They differ only for a chart too long for
    /// the square.
    pub scale: DVec2,
    pub quarters: u8,
    pub offset: DVec2,
}
impl Place {
    pub fn apply(&self, p: DVec2) -> DVec2 {
        turn(p * self.scale, self.quarters) + self.offset
    }
}
fn turn(p: DVec2, quarters: u8) -> DVec2 {
    match quarters & 3 {
        0 => p,
        1 => DVec2::new(-p.y, p.x),
        2 => -p,
        _ => DVec2::new(p.y, -p.x),
    }
}

/// Returns cells per metre and a place for every piece. None when so many do
/// not fit. `atlas` is the size of the texture, when that is settled.
pub fn pack(pieces: &[Piece], atlas: Option<u64>) -> Option<(f64, Vec<Place>)> {
    let area: f64 = pieces.iter().map(|p| p.area).sum();
    if area <= 0. {
        return Some((1., vec![Place { scale: DVec2::ONE, ..Place::default() }; pieces.len()]));
    }
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    let long = |i: usize| pieces[i].size.max_element();
    order.sort_by(|&a, &b| long(b).total_cmp(&long(a)).then(pieces[b].area.total_cmp(&pieces[a].area)).then(a.cmp(&b)));
    // The best a perfect packing could do, then steps down from there.
    let best = (GRID * GRID) as f64 / area;
    let steps: Vec<f64> = (0..64).map(|k| best.sqrt() * 0.94 * libm::pow(0.955, f64::from(k))).collect();
    // Do not try what cannot fit even without gaps. A margin adds its width to
    // every row and then to every column of a chart, whatever its shape.
    let pad = if pieces.len() > CROWD {
        PAD / 2
    } else {
        let least = atlas.map_or(PAD, |a| PAD.max((GRID as u64).div_ceil(a.max(64)) as i32));
        let rims: f64 = pieces.iter().map(|p| 2. * (p.size * squeeze(p, steps[0], PAD)).element_sum()).sum();
        ((MARGINS * (GRID * GRID) as f64 / rims) as i32).clamp(least, ROOMY.max(least))
    };
    let need = |s: f64| {
        let cells = |p: &Piece| {
            let k = squeeze(p, s, pad);
            p.area * k.x * k.y + 2. * f64::from(pad) * (p.size * k).element_sum()
        };
        pieces.iter().map(cells).sum::<f64>()
    };
    let first = steps.iter().position(|&s| need(s) <= (GRID * GRID) as f64).unwrap_or(steps.len() - 1);
    for batch in steps[first..].chunks(4) {
        let tries: Vec<_> = batch.par_iter().map(|&s| attempt(pieces, &order, s, pad)).collect();
        if let Some((s, places)) = batch.iter().zip(tries).find_map(|(s, t)| Some((*s, t?))) {
            return Some((s, places));
        }
    }
    None
}

/// A chart longer than the square is squeezed, instead of shrinking the rest.
fn squeeze(p: &Piece, scale: f64, pad: i32) -> DVec2 {
    let room = (GRID as i32 - 2 * pad - 2) as f64;
    DVec2::new(scale.min(room / p.size.x.max(1e-12)), scale.min(room / p.size.y.max(1e-12)))
}

/// The cells a turned chart covers, margin included.
struct Mask {
    width: usize,
    /// First and one past the last covered row of each column.
    low: Vec<i32>,
    high: Vec<i32>,
    shift: DVec2,
    quarters: u8,
}

fn attempt(pieces: &[Piece], order: &[usize], scale: f64, pad: i32) -> Option<Vec<Place>> {
    let mut out = vec![Place::default(); pieces.len()];
    let mut sky = Sky { top: vec![0; GRID], used: vec![[0; WORDS]; GRID], holes: vec![[0; HOLES.len()]; GRID], known: HashMap::new() };
    for &i in order {
        let p = &pieces[i];
        let s = squeeze(p, scale, pad);
        let masks: Vec<Mask> = (0..4).map(|q| mask(p, s, q, pad)).collect();
        let (mask, x, y) = if (p.size * s).max_element() < 96. { sky.gap(&masks) } else { None }.or_else(|| sky.drop(&masks))?;
        out[i] = Place { scale: s, quarters: mask.quarters, offset: mask.shift + DVec2::new(x as f64, f64::from(y)) };
        sky.put(mask, x, y, p, &out[i], pad);
    }
    Some(out)
}

fn mask(p: &Piece, scale: DVec2, quarters: u8, pad: i32) -> Mask {
    let to = |q: DVec2| turn(q * scale, quarters);
    let (lo, hi) = p.outline.iter().flatten().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), &q| {
        let q = to(q);
        (lo.min(q), hi.max(q))
    });
    let pad = f64::from(pad);
    let shift = -lo + DVec2::splat(pad);
    let width = ((hi.x - lo.x + 2. * pad).ceil() as usize).max(1);
    let mut low = vec![i32::MAX; width];
    let mut high = vec![i32::MIN; width];
    for s in p.outline {
        let [a, b] = s.map(|q| to(q) + shift);
        let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
        let (from, till) = ((a.x - pad).floor().max(0.) as usize, ((b.x + pad).floor() as usize).min(width - 1));
        let slope = if b.x - a.x > 1e-9 { (b.y - a.y) / (b.x - a.x) } else { 0. };
        for c in from..=till {
            let at = |x: f64| a.y + (x.clamp(a.x, b.x) - a.x) * slope;
            let (mut y0, mut y1) = (at(c as f64 - pad), at(c as f64 + 1. + pad));
            if slope == 0. {
                (y0, y1) = (a.y, b.y);
            }
            low[c] = low[c].min((y0.min(y1) - pad).floor() as i32);
            high[c] = high[c].max((y0.max(y1) + pad).ceil() as i32);
        }
    }
    for c in 0..width {
        if low[c] > high[c] {
            (low[c], high[c]) = (0, 1);
        }
        low[c] = low[c].max(0);
    }
    Mask { width, low, high, shift, quarters }
}

/// The lowest row at which an edge clears the skyline under it, or None when
/// that is above `limit`. Most columns are ruled out by their first few cells.
fn rest(top: &[i32], low: &[i32], limit: i32) -> Option<i32> {
    let mut y = 0;
    for (top, low) in top.chunks(32).zip(low.chunks(32)) {
        y = top.iter().zip(low).fold(y, |y, (t, l)| y.max(t - l));
        if y > limit {
            return None;
        }
    }
    (y <= limit).then_some(y)
}

struct Sky {
    /// The first free row above everything in each column.
    top: Vec<i32>,
    /// Covered cells by column.
    used: Vec<[u64; WORDS]>,
    /// The first row of each column where a hole of each height starts. Holes
    /// only ever fill up, so a search never has to look below.
    holes: Vec<[i32; HOLES.len()]>,
    /// For each shape and column, the first row that `gap` has not ruled out.
    /// What did not fit once never will.
    known: HashMap<(Vec<i32>, Vec<i32>), Vec<i32>>,
}
impl Sky {
    /// The lowest place on the skyline, and among equals the one that wastes
    /// the least below it.
    fn drop<'a>(&self, masks: &'a [Mask]) -> Option<(&'a Mask, usize, i32)> {
        let mut best: Option<((i32, i64), &Mask, usize, i32)> = None;
        for m in masks.iter().filter(|m| m.width <= GRID) {
            let most = m.high.iter().copied().max().unwrap_or(0);
            for x in 0..=GRID - m.width {
                let limit = best.as_ref().map_or(GRID as i32, |b| b.0.0) - most;
                let top = &self.top[x..x + m.width];
                let Some(y) = rest(top, &m.low, limit) else { continue };
                let waste = i64::from(y) * m.width as i64 + top.iter().zip(&m.low).map(|(t, l)| i64::from(l - t)).sum::<i64>();
                let key = (y + most, waste);
                if best.as_ref().is_none_or(|b| key < b.0) {
                    best = Some((key, m, x, y));
                }
            }
        }
        best.map(|(_, m, x, y)| (m, x, y))
    }
    /// A hole below the skyline, for small charts. Looks on a coarse lattice.
    fn gap<'a>(&mut self, masks: &'a [Mask]) -> Option<(&'a Mask, usize, i32)> {
        for m in masks.iter().take(2).filter(|m| m.width <= GRID) {
            let size: Vec<usize> = (0..m.width).map(|c| HOLES.iter().rposition(|&h| h as i32 <= m.high[c] - m.low[c]).unwrap_or(HOLES.len())).collect();
            let most = m.high.iter().copied().max().unwrap_or(0);
            let mut known = self.known.remove(&(m.low.clone(), m.high.clone())).unwrap_or_else(|| vec![0; GRID / 4 + 1]);
            let mut found = None;
            for x in (0..=GRID - m.width).step_by(4) {
                let roof = self.top[x..x + m.width].iter().fold(0, |a, b| a.max(*b)) - most;
                let mut y = known[x / 4];
                for (c, &size) in size.iter().enumerate().filter(|(_, s)| **s < HOLES.len()) {
                    y = y.max(self.holes[x + c][size] - m.low[c]);
                    if y > roof {
                        break;
                    }
                }
                while y <= roof {
                    match (0..m.width).find_map(|c| self.blocked(x + c, y + m.low[c], y + m.high[c]).map(|b| b - m.low[c])) {
                        None => {
                            found = Some((m, x, y));
                            break;
                        }
                        Some(next) => y = (y + 1).max(next),
                    }
                }
                known[x / 4] = y;
                if found.is_some() {
                    break;
                }
            }
            self.known.insert((m.low.clone(), m.high.clone()), known);
            if found.is_some() {
                return found;
            }
        }
        None
    }
    /// The first free row after something covered in a span of one column.
    fn blocked(&self, column: usize, from: i32, to: i32) -> Option<i32> {
        let bits = &self.used[column];
        let (from, to) = (from as usize, (to as usize).min(GRID));
        let mut y = to;
        // From the top, so the search can step past the whole obstacle.
        while y > from {
            let (word, bit) = ((y - 1) / 64, (y - 1) % 64);
            let seen = bits[word] << (63 - bit);
            if seen == 0 {
                y = word * 64;
                continue;
            }
            let hit = y as i32 - 1 - seen.leading_zeros() as i32;
            return (hit >= from as i32).then_some(hit + 1);
        }
        None
    }
    /// Mark a placed chart. The skyline rises over all of it, and the cells
    /// inside its holes stay free for small charts.
    fn put(&mut self, m: &Mask, x: usize, y: i32, piece: &Piece, place: &Place, pad: i32) {
        for c in 0..m.width {
            self.top[x + c] = self.top[x + c].max((y + m.high[c]).min(GRID as i32));
        }
        let pad = f64::from(pad);
        for t in piece.triangles {
            let t = t.map(|p| place.apply(p));
            let (left, right) = (t[0].x.min(t[1].x).min(t[2].x), t[0].x.max(t[1].x).max(t[2].x));
            let last = GRID as f64 - 1.;
            for c in (left - pad).floor().max(0.) as usize..=(right + pad).floor().min(last) as usize {
                let (from, to) = ((c as f64 - pad).clamp(left, right), (c as f64 + 1. + pad).clamp(left, right));
                let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let (a, b) = if a.x <= b.x { (a, b) } else { (b, a) };
                    if b.x < from || a.x > to {
                        continue;
                    }
                    let at = |x: f64| if b.x - a.x > 1e-9 { a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x)) } else { a.y };
                    for v in [at(from.max(a.x)), at(to.min(b.x)), if b.x - a.x > 1e-9 { at(from.max(a.x)) } else { b.y }] {
                        (lo, hi) = (lo.min(v), hi.max(v));
                    }
                }
                let (lo, hi) = ((lo - pad).floor().max(0.) as usize, ((hi + pad).ceil().max(0.) as usize).min(GRID));
                for w in lo / 64..=(hi.max(1) - 1) / 64 {
                    let (a, b) = (lo.max(w * 64) - w * 64, hi.min(w * 64 + 64) - w * 64);
                    if b > a {
                        self.used[c][w] |= (u64::MAX >> (64 - (b - a))) << a;
                    }
                }
            }
        }
        for c in x..x + m.width {
            for (k, &tall) in HOLES.iter().enumerate() {
                let mut y = self.holes[c][k].max(if k > 0 { self.holes[c][k - 1] } else { 0 });
                while (y as usize) < GRID && let Some(next) = self.blocked(c, y, y + tall as i32) {
                    y = next;
                }
                self.holes[c][k] = y;
            }
        }
    }
}
