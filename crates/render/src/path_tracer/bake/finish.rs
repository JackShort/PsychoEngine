//! From what the rays brought to texels that a game can read: take out the
//! noise, fill what lies inside of walls, close the seams, and pack.
//!
//! A texel's light is four numbers a colour, `a` and `b`: a surface whose
//! normal is `n` receives `a + dot(b, n)`, over PI.
use art::visual::light;

/// `a` for red, green and blue, then `b` for red, for green and for blue.
pub type Value = [f32; 12];

pub struct Field {
    pub size: [u32; 2],
    /// The chart of each texel, or 0 between charts.
    pub chart: Vec<u32>,
    /// Whether light is known there: rays began in the open.
    pub known: Vec<bool>,
    pub value: Vec<Value>,
    /// Brightness at the texel's own normal, and its variance.
    pub bright: Vec<f32>,
    pub error: Vec<f32>,
}
impl Field {
    pub fn new(size: [u32; 2], chart: Vec<u32>) -> Self {
        let n = chart.len();
        Self { size, chart, known: vec![false; n], value: vec![[0.; 12]; n], bright: vec![0.; n], error: vec![0.; n] }
    }
    fn around(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let [w, h] = self.size.map(|s| s as i64);
        let (x, y) = (i as i64 % w, i as i64 / w);
        (-1..=1).flat_map(move |b| (-1..=1).map(move |a| (x + a, y + b))).filter(move |&(a, b)| a >= 0 && b >= 0 && a < w && b < h && (a, b) != (x, y)).map(move |(a, b)| (b * w + a) as usize)
    }
    /// Take out what a few rare paths brought, such as the image of a small
    /// lamp in a pane: much more light than the texels around have, that is
    /// chance by its own spread and by theirs. The filter would make a bright
    /// spot of each. Returns how much brightness went, over all texels.
    pub fn calm(&mut self) -> f64 {
        let [w, h] = self.size.map(|s| s as i64);
        let middle = |list: &mut Vec<(f32, usize)>| {
            let k = list.len() / 2;
            *list.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0)).1
        };
        let mut found = vec![];
        for i in (0..self.chart.len()).filter(|&i| self.known[i]) {
            let (x, y) = (i as i64 % w, i as i64 / w);
            let near = (y - 2..=y + 2).flat_map(|b| (x - 2..=x + 2).map(move |a| (a, b))).filter(|&(a, b)| a >= 0 && b >= 0 && a < w && b < h && (a, b) != (x, y));
            let near = near.map(|(a, b)| (b * w + a) as usize).filter(|&j| self.known[j] && self.chart[j] == self.chart[i]);
            let mut list: Vec<_> = near.map(|j| (self.bright[j], j)).collect();
            if list.len() < 5 {
                continue;
            }
            let (usual, twin) = middle(&mut list);
            let more = self.bright[i] - usual;
            if more <= 0.1 * usual || self.error[i].sqrt() < 0.4 * more {
                continue;
            }
            list.iter_mut().for_each(|e| e.0 = self.error[e.1]);
            if more > 4. * middle(&mut list).0.sqrt() {
                found.push((i, twin, more));
            }
        }
        // All from what was there before, so that the order says nothing.
        let new: Vec<_> = found.iter().map(|&(_, j, _)| (self.value[j], self.bright[j], self.error[j])).collect();
        for (&(i, ..), v) in found.iter().zip(new) {
            (self.value[i], self.bright[i], self.error[i]) = v;
        }
        found.iter().map(|f| f64::from(f.2)).sum()
    }
    /// Average neighbours of a chart whose difference may be chance. Only
    /// known texels hand light on, so nothing crosses a wall that stands on
    /// the surface.
    pub fn smooth(&mut self, rounds: usize) {
        for _ in 0..rounds {
            let (value, bright, error) = (self.value.clone(), self.bright.clone(), self.error.clone());
            for i in 0..self.chart.len() {
                if !self.known[i] {
                    continue;
                }
                let (mut sum, mut light, mut spread, mut all) = (value[i], bright[i], error[i], 1f32);
                for j in self.around(i) {
                    if !self.known[j] || self.chart[j] != self.chart[i] {
                        continue;
                    }
                    let gap = bright[j] - bright[i];
                    let floor = 0.004 * (bright[i] + bright[j]);
                    let share = 1. - gap * gap / (6. * (error[i] + error[j]) + floor * floor + 1e-20);
                    if share > 0. {
                        (0..12).for_each(|k| sum[k] += value[j][k] * share);
                        light += bright[j] * share;
                        spread += error[j] * share * share;
                        all += share;
                    }
                }
                self.value[i] = sum.map(|v| v / all);
                self.bright[i] = light / all;
                self.error[i] = spread / (all * all);
            }
        }
    }
    /// Give the texels that lie inside of something the light beside them,
    /// and one ring around every chart, for the filter of the texture. Where
    /// a texel has two sides of very different light, the darker one wins: a
    /// dark line beside a wall is better than light through it. Returns how
    /// many texels of charts were filled.
    pub fn fill(&mut self) -> usize {
        let mut filled = 0;
        let mut ring: Vec<usize> = (0..self.chart.len()).filter(|&i| self.chart[i] != 0 && !self.known[i]).collect();
        while !ring.is_empty() {
            let made: Vec<_> = ring.iter().filter_map(|&i| Some((i, self.beside(i, true)?))).collect();
            if made.is_empty() {
                break;
            }
            for &(i, (value, bright)) in &made {
                (self.value[i], self.bright[i], self.known[i]) = (value, bright, true);
            }
            filled += made.len();
            ring.retain(|&i| !self.known[i]);
        }
        let edge: Vec<_> = (0..self.chart.len()).filter(|&i| self.chart[i] == 0).filter_map(|i| Some((i, self.beside(i, false)?))).collect();
        for (i, (value, bright)) in edge {
            (self.value[i], self.bright[i], self.known[i]) = (value, bright, true);
        }
        filled
    }
    fn beside(&self, i: usize, same: bool) -> Option<(Value, f32)> {
        let near: Vec<usize> = self.around(i).filter(|&j| self.known[j] && self.chart[j] != 0 && (!same || self.chart[j] == self.chart[i])).collect();
        let dark = near.iter().map(|&j| self.bright[j]).reduce(f32::min)?;
        let (mut sum, mut light, mut n) = ([0.; 12], 0., 0.);
        for j in near.into_iter().filter(|&j| self.bright[j] <= dark * 2. + 1e-6) {
            (0..12).for_each(|k| sum[k] += self.value[j][k]);
            light += self.bright[j];
            n += 1.;
        }
        Some((sum.map(|v| v / n), light / n))
    }
    /// The four texels that a place in the block reads, and their shares.
    fn reads(&self, at: [f32; 2]) -> [(usize, f32); 4] {
        let [w, h] = self.size;
        let p = [(at[0] - 0.5).clamp(0., w as f32 - 1.), (at[1] - 0.5).clamp(0., h as f32 - 1.)];
        let low = p.map(|v| v.floor());
        let part = [p[0] - low[0], p[1] - low[1]];
        [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[a, b]| {
            let x = (low[0] as u32 + a).min(w - 1);
            let y = (low[1] as u32 + b).min(h - 1);
            let share = |k: u32, t: f32| if k == 1 { t } else { 1. - t };
            ((y * w + x) as usize, share(a, part[0]) * share(b, part[1]))
        })
    }
    /// The light at a place of the block, as a game reads it.
    pub fn at(&self, at: [f32; 2]) -> Value {
        let mut out = [0.; 12];
        for (i, share) in self.reads(at) {
            (0..12).for_each(|k| out[k] += self.value[i][k] * share);
        }
        out
    }
    /// Make both sides of every seam show the same light, with the least
    /// change that does it (Kaczmarz' method over the points of the seams).
    pub fn close(&mut self, seams: &[[[f32; 2]; 2]]) {
        for _ in 0..if seams.is_empty() { 0 } else { 12 } {
            for [p, q] in seams {
                let (a, b) = (self.reads(*p), self.reads(*q));
                let (one, two) = (self.at(*p), self.at(*q));
                let size: f32 = a.iter().chain(&b).map(|(_, s)| s * s).sum();
                for (reads, sign) in [(a, 1.), (b, -1.)] {
                    for (i, share) in reads {
                        (0..12).for_each(|k| self.value[i][k] += sign * share * (two[k] - one[k]) / size);
                    }
                }
            }
        }
    }
    /// A texel's words, one for each layer: the brightest that any normal
    /// receives, then how light leans along x, y and z as a share of that.
    /// With `shared` one lean serves all colours, and there are two words.
    pub fn pack(value: &Value, shared: bool) -> ([u32; 4], usize) {
        let color = |k: usize| art::vec3(value[3 + k * 3], value[4 + k * 3], value[5 + k * 3]);
        let most = [0, 1, 2].map(|k| value[k].max(0.) + color(k).length());
        let share = |v: f32| v.clamp(-1., 1.) * 0.5 + 0.5;
        if shared {
            let weight = [0.2126, 0.7152, 0.0722];
            let lean: art::Vec3 = (0..3).map(|k| color(k) * weight[k]).sum();
            let all = (0..3).map(|k| most[k] * weight[k]).sum::<f32>();
            let lean = if all > 0. { lean / all } else { lean };
            return ([light::pack(most), light::pack(lean.to_array().map(share)), 0, 0], 2);
        }
        let axis = |j: usize| light::pack([0, 1, 2].map(|k| share(if most[k] > 0. { color(k)[j] / most[k] } else { 0. })));
        ([light::pack(most), axis(0), axis(1), axis(2)], 4)
    }
    /// The light that went into those words.
    pub fn value(words: &[u32]) -> Value {
        let most = light::unpack(words[0]);
        let mut out = [0.; 12];
        for k in 0..3 {
            let lean = if words.len() == 2 { art::Vec3::from(light::unpack(words[1])) } else { art::Vec3::from([1, 2, 3].map(|j| light::unpack(words[j])[k])) } * 2. - 1.;
            out[k] = most[k] * (1. - lean.length()).max(0.);
            out[3 + k * 3..6 + k * 3].copy_from_slice(&(lean * most[k]).to_array());
        }
        out
    }
    /// What a game makes of those words for a normal. Match baked.wgsl.
    #[cfg(test)]
    pub fn unpack(words: &[u32], n: art::Vec3) -> [f32; 3] {
        let most = light::unpack(words[0]);
        let lean = |k: usize| {
            let v = if words.len() == 2 { art::Vec3::from(light::unpack(words[1])) } else { art::Vec3::from([1, 2, 3].map(|j| light::unpack(words[j])[k])) };
            v * 2. - 1.
        };
        [0, 1, 2].map(|k| most[k] * (1. - lean(k).length() + lean(k).dot(n)).max(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::{Vec3, vec3};

    fn flat(w: u32, h: u32) -> Field {
        let mut f = Field::new([w, h], vec![1; (w * h) as usize]);
        f.known.fill(true);
        f
    }
    fn even(v: f32) -> Value {
        let mut out = [0.; 12];
        out[..3].fill(v * 0.5);
        [4, 7, 10].into_iter().for_each(|k| out[k] = v * 0.5);
        out
    }
    #[test]
    fn packed_light_is_what_went_in() {
        let mut v = [0.3, 0.1, 2., 0.2, 0.1, -0.1, 0., 0.4, 0.1, -1., 0.3, 0.2];
        let truth = |v: &Value, n: Vec3| [0, 1, 2].map(|k| v[k] + Vec3::from_slice(&v[3 + k * 3..]).dot(n));
        for n in [Vec3::Y, vec3(0.6, 0.8, 0.), vec3(-0.6, 0.64, 0.48)] {
            let (words, layers) = Field::pack(&v, false);
            let back = Field::unpack(&words[..layers], n);
            for (a, b) in back.iter().zip(truth(&v, n)) {
                assert!((a - b.max(0.)).abs() < 0.015 * (b.abs() + 0.5), "{a} {b}");
            }
        }
        // Grey light loses nothing when its colours share one lean.
        v = even(3.);
        let (words, layers) = Field::pack(&v, true);
        assert!(Field::unpack(&words[..layers], Vec3::Y).iter().all(|c| (c - 3.).abs() < 0.03));
    }
    #[test]
    fn noise_goes_and_an_edge_stays() {
        let mut f = flat(32, 32);
        let mut seed = 1u32;
        for i in 0..1024 {
            seed = seed.wrapping_mul(747796405).wrapping_add(2891336453);
            let noise = (seed >> 16) as f32 / 65535. - 0.5;
            f.bright[i] = if i % 32 < 16 { 1. } else { 4. } + noise * 0.4;
            f.value[i] = even(f.bright[i]);
            f.error[i] = 0.16 / 12.;
        }
        f.smooth(5);
        let spread = |f: &Field, x: std::ops::Range<usize>, mean: f32| (0..32).flat_map(|y| x.clone().map(move |x| y * 32 + x)).map(|i| (f.bright[i] - mean).powi(2)).sum::<f32>() / (32. * x.len() as f32);
        assert!(spread(&f, 0..15, 1.).sqrt() < 0.04, "{}", spread(&f, 0..15, 1.).sqrt());
        assert!((f.bright[15] - 1.).abs() < 0.12 && (f.bright[16] - 4.).abs() < 0.12);
    }
    #[test]
    fn a_rare_path_leaves_no_spot_and_a_small_window_stays() {
        let mut f = flat(32, 32);
        for i in 0..1024 {
            // Noise of a tenth, and in one place a patch that is really lit.
            f.bright[i] = 1. + 0.1 * ((i * 7919 % 13) as f32 / 6. - 1.) + if (10..12).contains(&(i % 32)) && i / 32 < 2 { 6. } else { 0. };
            f.error[i] = 0.01;
        }
        // One path of 256 brought 500 times the usual light.
        (f.bright[600], f.error[600]) = (3., 4.);
        f.value = f.bright.iter().map(|b| even(*b)).collect();
        assert!((f.calm() - 2.).abs() < 0.2);
        f.smooth(4);
        assert!((f.bright[600] - 1.).abs() < 0.1 && (f.bright[599] - 1.).abs() < 0.1, "{}", f.bright[599]);
        assert!(f.bright[10] > 6.5, "{}", f.bright[10]);
    }
    #[test]
    fn a_wall_on_a_floor_keeps_the_sun_out() {
        // Sun on the left, a wall three texels thick, then a dark room.
        let mut f = flat(16, 4);
        for i in 0..64 {
            f.bright[i] = if i % 16 < 6 { 50. } else { 0.01 };
            f.value[i] = even(f.bright[i]);
            f.known[i] = !(6..9).contains(&(i % 16));
        }
        f.smooth(5);
        assert_eq!(f.fill(), 12);
        let inside = f.at([9.0, 2.])[0] + f.at([9.0, 2.])[4];
        assert!(inside < 0.02, "{inside}");
        assert!(f.at([5.9, 2.])[0] > 20.);
    }
    #[test]
    fn a_seam_shows_one_light_from_both_sides() {
        let mut f = Field::new([9, 4], (0..36).map(|i| [1, 1, 1, 1, 0, 2, 2, 2, 2][i % 9]).collect());
        for i in 0..36 {
            f.known[i] = f.chart[i] != 0;
            f.value[i] = even(1. + f.chart[i] as f32 * 0.1);
        }
        f.fill();
        let seams: Vec<_> = (0..=8).map(|k| [[3.5, 0.5 + k as f32 * 0.375], [5.5, 3.5 - k as f32 * 0.375]]).collect();
        f.close(&seams);
        for [p, q] in seams {
            assert!((f.at(p)[0] - f.at(q)[0]).abs() < 1e-3);
        }
        assert!((f.at([0.5, 1.5])[0] - 0.55).abs() < 1e-6, "far texels stay");
    }
}
