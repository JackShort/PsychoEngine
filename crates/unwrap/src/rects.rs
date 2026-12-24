//! Lay boxes of whole texels side by side. Each goes to the lowest place on
//! the skyline and, among equals, to the one that wastes least below it
//! (Jylänki, "A Thousand Ways to Pack the Bin", 2010, "Skyline Bottom-Left").

/// The skyline over a strip of fixed width: where each step starts, and its
/// height.
struct Sky {
    width: u32,
    steps: Vec<[u32; 2]>,
}
impl Sky {
    /// The height at which a box rests on the steps from `i` on, and the area
    /// that it closes off below.
    fn rest(&self, i: usize, wide: u32) -> Option<(u32, u64)> {
        let x = self.steps[i][0];
        if x + wide > self.width {
            return None;
        }
        let under = || self.steps[i..].iter().take_while(|s| s[0] < x + wide);
        let top = under().map(|s| s[1]).max()?;
        let end = |k: usize| self.steps.get(k + 1).map_or(self.width, |s| s[0]).min(x + wide);
        let waste = under().enumerate().map(|(k, s)| u64::from(end(i + k) - s[0]) * u64::from(top - s[1])).sum();
        Some((top, waste))
    }
    fn put(&mut self, i: usize, wide: u32, top: u32) {
        let (from, to) = (self.steps[i][0], self.steps[i][0] + wide);
        let last = self.steps.iter().rposition(|s| s[0] < to).unwrap_or(i);
        let after = (to < self.width && self.steps.get(last + 1).is_none_or(|s| s[0] > to)).then_some([to, self.steps[last][1]]);
        self.steps.splice(i..=last, std::iter::once([from, top]).chain(after));
        self.steps.dedup_by(|b, a| a[1] == b[1]);
    }
}

/// Where each box goes in a strip `width` wide that is as high as it needs to
/// be, and that height. None when a box is wider than the strip. A box may
/// keep `[0, 0]` for no size.
pub fn rects(sizes: &[[u32; 2]], width: u32) -> Option<(u32, Vec<[u32; 2]>)> {
    let mut order: Vec<usize> = (0..sizes.len()).filter(|&i| sizes[i][0] > 0 && sizes[i][1] > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(sizes[i][1]), std::cmp::Reverse(sizes[i][0]), i));
    let mut sky = Sky { width, steps: vec![[0, 0]] };
    let mut out = vec![[0, 0]; sizes.len()];
    let mut high = 0;
    for i in order {
        let [wide, tall] = sizes[i];
        let (k, top) = (0..sky.steps.len()).filter_map(|k| sky.rest(k, wide).map(|(top, waste)| ((top, waste, k), k, top))).min_by_key(|v| v.0).map(|v| (v.1, v.2))?;
        out[i] = [sky.steps[k][0], top];
        sky.put(k, wide, top + tall);
        high = high.max(top + tall);
    }
    Some((high, out))
}

/// The strip that takes the least area, among widths from half to twice the
/// side of a square that would hold it all. Width is a multiple of `step`, and
/// neither side is longer than `most`. None when nothing of that kind fits.
pub fn squarish(sizes: &[[u32; 2]], step: u32, most: u32) -> Option<([u32; 2], Vec<[u32; 2]>)> {
    let area: u64 = sizes.iter().map(|s| u64::from(s[0]) * u64::from(s[1])).sum();
    let widest = sizes.iter().map(|s| s[0]).max().unwrap_or(0);
    let side = (area as f64).sqrt().ceil() as u32;
    let mut widths: Vec<u32> = (4..=16).map(|k| (side * k).div_ceil(8).max(widest).next_multiple_of(step).min(most)).collect();
    widths.dedup();
    widths
        .into_iter()
        .filter_map(|w| rects(sizes, w).filter(|r| r.0 <= most).map(|(h, at)| ([w, h], at)))
        .min_by_key(|(s, _)| (u64::from(s[0]) * u64::from(s[1]), s[0].abs_diff(s[1]), s[0]))
}
