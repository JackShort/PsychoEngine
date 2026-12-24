//! Broad phase on a uniform grid over the two widest axes of the moving
//! bodies. It reports every pair of intersecting bounds exactly once, moving
//! against moving and fixed against moving, in no particular order. The
//! caller sorts, so the pair list is the same as an exhaustive search's.
use super::geometry::Bounds;
use crate::Result;

pub(super) type Interval = (usize, Bounds);

/// Below this many bounds an exhaustive search is quicker than a grid.
const SMALL: usize = 24;
/// Bounds covering more cells than this are tested against everything.
const WIDE: usize = 16;
/// Moving bounds that are worth more than one thread.
const PARALLEL: usize = if cfg!(debug_assertions) { 64 } else { 1024 };

#[derive(Clone, Copy)]
struct Cells {
    low: [f64; 2],
    size: [f64; 2],
    count: [usize; 2],
    axes: [usize; 2],
}

impl Cells {
    /// The cell range of a bound as [u0, u1, v0, v1]. Clamping is monotone,
    /// so bounds that intersect always share the cell at the larger of
    /// their two lower corners.
    fn range(&self, b: &Bounds) -> [usize; 4] {
        let at = |k: usize, x: f64| {
            let cell = ((x - self.low[k]) / self.size[k]).floor();
            // A negative or huge quotient saturates. NaN cannot occur.
            (cell.max(0.) as usize).min(self.count[k] - 1)
        };
        let [u, v] = self.axes;
        [at(0, b.min[u]), at(0, b.max[u]), at(1, b.min[v]), at(1, b.max[v])]
    }
}

fn exhaustive(
    mobile: &[Interval],
    fixed: &[Interval],
    report: &mut impl FnMut(Interval, Interval) -> Result<()>,
) -> Result<()> {
    for (k, &a) in mobile.iter().enumerate() {
        for &b in &mobile[k + 1..] {
            if a.1.intersects(b.1) {
                report(a, b)?;
            }
        }
        for &b in fixed {
            if a.1.intersects(b.1) {
                report(a, b)?;
            }
        }
    }
    Ok(())
}

/// Report every pair of intersecting bounds to one closure.
pub(super) fn overlaps(
    mobile: &[Interval],
    fixed: &[Interval],
    mut report: impl FnMut(Interval, Interval) -> Result<()>,
) -> Result<()> {
    if mobile.len() <= SMALL {
        return exhaustive(mobile, fixed, &mut report);
    }
    let grid = Grid::new(mobile, fixed);
    grid.cells(0..grid.cells.count[1], &mut report)?;
    grid.wide(&mut report)
}

/// Append what `accept` makes of every pair of intersecting bounds, given the
/// indices of the two, searching on several threads when it pays. Returns
/// false and leaves the list incomplete when it would exceed `most`.
pub(super) fn collect<T: Copy + Send + Sync>(
    mobile: &[Interval],
    fixed: &[Interval],
    out: &mut Vec<T>,
    most: usize,
    accept: impl Fn(usize, usize) -> Option<T> + Sync,
) -> bool {
    let push = |out: &mut Vec<T>, a: Interval, b: Interval| {
        out.extend(accept(a.0, b.0));
        if out.len() > most { Err(String::new()) } else { Ok(()) }
    };
    if mobile.len() < PARALLEL || crate::parallel::configured_threads() == 1 {
        return overlaps(mobile, fixed, |a, b| push(out, a, b)).is_ok();
    }
    let grid = Grid::new(mobile, fixed);
    let found = std::sync::Mutex::new((out, true));
    crate::parallel::par_ranges(grid.cells.count[1], 2, 1, |rows| {
        let mut part = vec![];
        let fits = grid.cells(rows, &mut |a, b| push(&mut part, a, b)).is_ok();
        let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
        found.1 &= fits && found.0.len().saturating_add(part.len()) <= most;
        if found.1 {
            found.0.extend_from_slice(&part);
        }
    });
    let (out, fits) = found.into_inner().unwrap_or_else(|e| e.into_inner());
    fits && grid.wide(&mut |a, b| push(out, a, b)).is_ok()
}

/// The bounds sorted into the cells they cover.
struct Grid<'a> {
    mobile: &'a [Interval],
    fixed: &'a [Interval],
    cells: Cells,
    /// The cells of every bound in the grid. None for wide and culled ones.
    ranges: Vec<Option<[usize; 4]>>,
    wide: Vec<usize>,
    is_wide: Vec<bool>,
    /// Where the list of each cell starts in `slots`.
    counts: Vec<u32>,
    slots: Vec<u32>,
}

impl<'a> Grid<'a> {
    fn new(mobile: &'a [Interval], fixed: &'a [Interval]) -> Self {
        let mut low = mobile[0].1.min;
        let mut high = mobile[0].1.max;
        let mut total = glam::DVec3::ZERO;
        for (_, b) in mobile {
            low = low.min(b.min);
            high = high.max(b.max);
            total += b.max - b.min;
        }
        let extent = high - low;
        let mean = total / mobile.len() as f64;
        // Drop the narrowest axis. Ties keep the lower axes.
        let narrow = (0..3).fold(0, |n, k| if extent[k] < extent[n] { k } else { n });
        let axes = match narrow {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        };
        let most = ((2 * mobile.len()) as f64).sqrt().ceil().clamp(1., 1024.);
        let mut cells = Cells { low: [0.; 2], size: [1.; 2], count: [1; 2], axes };
        for k in 0..2 {
            let axis = axes[k];
            cells.low[k] = low[axis];
            let size = (2. * mean[axis]).max(extent[axis] / most);
            if size > 0. && extent[axis] > 0. {
                cells.size[k] = size;
                cells.count[k] = ((extent[axis] / size).ceil().clamp(1., most)) as usize;
            }
        }
        let all = Bounds { min: low, max: high };
        // Entries below mobile.len() are moving bodies, the rest fixed ones.
        let total = mobile.len() + fixed.len();
        let entry = |e: usize| if e < mobile.len() { mobile[e] } else { fixed[e - mobile.len()] };
        let mut ranges = Vec::with_capacity(total);
        let mut wide = vec![];
        let mut is_wide = vec![false; total];
        let mut counts = vec![0u32; cells.count[0] * cells.count[1] + 1];
        for e in 0..total {
            let (_, b) = entry(e);
            // A fixed bound away from every moving body touches none of them.
            if e >= mobile.len() && !b.intersects(all) {
                ranges.push(None);
                continue;
            }
            let r = cells.range(&b);
            if (r[1] - r[0] + 1) * (r[3] - r[2] + 1) > WIDE {
                wide.push(e);
                is_wide[e] = true;
                ranges.push(None);
                continue;
            }
            for v in r[2]..=r[3] {
                for u in r[0]..=r[1] {
                    counts[v * cells.count[0] + u + 1] += 1;
                }
            }
            ranges.push(Some(r));
        }
        for k in 1..counts.len() {
            counts[k] += counts[k - 1];
        }
        let mut next = counts.clone();
        let mut slots = vec![0u32; counts[counts.len() - 1] as usize];
        // Filled in entry order, so the moving bodies of a cell come first.
        for (e, range) in ranges.iter().enumerate() {
            let Some(r) = range else { continue };
            for v in r[2]..=r[3] {
                for u in r[0]..=r[1] {
                    let cell = v * cells.count[0] + u;
                    slots[next[cell] as usize] = e as u32;
                    next[cell] += 1;
                }
            }
        }
        Self { mobile, fixed, cells, ranges, wide, is_wide, counts, slots }
    }
    fn entry(&self, e: usize) -> Interval {
        self.mobile.get(e).copied().unwrap_or_else(|| self.fixed[e - self.mobile.len()])
    }
    /// The pairs that meet in some rows of cells.
    fn cells(
        &self,
        rows: std::ops::Range<usize>,
        report: &mut impl FnMut(Interval, Interval) -> Result<()>,
    ) -> Result<()> {
        for v in rows {
            for u in 0..self.cells.count[0] {
                let cell = v * self.cells.count[0] + u;
                let list = &self.slots[self.counts[cell] as usize..self.counts[cell + 1] as usize];
                for (k, &a) in list.iter().enumerate() {
                    let a = a as usize;
                    if a >= self.mobile.len() {
                        break;
                    }
                    let (ia, ra) = (self.entry(a), self.ranges[a].unwrap_or_default());
                    for &b in &list[k + 1..] {
                        let b = b as usize;
                        let rb = self.ranges[b].unwrap_or_default();
                        // Two bounds may share several cells. Count the pair in one.
                        if ra[0].max(rb[0]) != u || ra[2].max(rb[2]) != v {
                            continue;
                        }
                        let ib = self.entry(b);
                        if ia.1.intersects(ib.1) {
                            report(ia, ib)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// The pairs with a wide bound.
    fn wide(&self, report: &mut impl FnMut(Interval, Interval) -> Result<()>) -> Result<()> {
        let gridded = |e: usize| self.ranges[e].is_some();
        for (k, &a) in self.wide.iter().enumerate() {
            let ia = self.entry(a);
            if a < self.mobile.len() {
                // Against every gridded body, every later wide one, and every
                // fixed body, including those culled from the grid.
                for e in 0..self.ranges.len() {
                    let fresh = if e < self.mobile.len() { gridded(e) } else { !self.is_wide[e] };
                    if fresh && ia.1.intersects(self.entry(e).1) {
                        report(ia, self.entry(e))?;
                    }
                }
                for &b in &self.wide[k + 1..] {
                    if ia.1.intersects(self.entry(b).1) {
                        report(ia, self.entry(b))?;
                    }
                }
            } else {
                for (e, &ib) in self.mobile.iter().enumerate() {
                    if gridded(e) && ia.1.intersects(ib.1) {
                        report(ia, ib)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec3;

    struct Random(u64);
    impl Random {
        fn unit(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn found(mobile: &[Interval], fixed: &[Interval], grid: bool) -> Vec<(usize, usize)> {
        let mut pairs = vec![];
        let mut report = |a: Interval, b: Interval| {
            pairs.push((a.0.min(b.0), a.0.max(b.0)));
            Ok(())
        };
        if grid {
            overlaps(mobile, fixed, &mut report).unwrap();
        } else {
            exhaustive(mobile, fixed, &mut report).unwrap();
        }
        pairs.sort_unstable();
        pairs
    }

    #[test]
    fn the_grid_finds_exactly_the_exhaustive_pairs() {
        let mut r = Random(3);
        for case in 0..60 {
            let count = 30 + case * 13;
            // Spread, flat, tall and coincident layouts, with a few huge
            // bodies and bounds far outside the moving set.
            let spread = dvec3(
                [40., 6., 0., 1e-9][case % 4],
                [3., 40., 0.5, 0.][case % 4],
                [40., 40., 12., 2.][(case / 4) % 4],
            );
            let mut next = |index: usize, huge: f64| {
                let centre = dvec3(r.unit() - 0.5, r.unit() - 0.5, r.unit() - 0.5) * spread;
                let size = if r.unit() < huge {
                    dvec3(r.unit(), r.unit(), r.unit()) * 30.
                } else {
                    dvec3(r.unit(), r.unit(), r.unit()) * 0.8 + 0.01
                };
                (index, Bounds { min: centre - size, max: centre + size })
            };
            let mobile = (0..count).map(|i| next(i, 0.03)).collect::<Vec<_>>();
            let mut fixed = (0..count / 3).map(|i| next(count + i, 0.2)).collect::<Vec<_>>();
            for (k, b) in fixed.iter_mut().enumerate() {
                if k % 5 == 0 {
                    b.1 = Bounds { min: b.1.min + 500., max: b.1.max + 500. };
                }
            }
            let grid = found(&mobile, &fixed, true);
            let brute = found(&mobile, &fixed, false);
            assert!(!brute.is_empty());
            assert_eq!(grid, brute, "case {case}");
            let split = |most| {
                let mut pairs = vec![];
                let accept = |i: usize, j: usize| Some((i.min(j), i.max(j)));
                let fits = crate::parallel::with_threads(4, || collect(&mobile, &fixed, &mut pairs, most, accept));
                pairs.sort_unstable();
                (fits, pairs)
            };
            assert_eq!(split(brute.len()), (true, brute.clone()), "case {case} on threads");
            assert!(!split(brute.len() - 1).0, "case {case} ignored the limit");
            let mut unique = grid.clone();
            unique.dedup();
            assert_eq!(unique.len(), grid.len(), "case {case} reported a pair twice");
        }
    }
}
