//! Pages for the coverage of glyphs, one byte a texel. A page is divided into
//! shelves, and each shelf into slots. A slot can be given back alone, so a
//! glyph that nobody has drawn for a while makes room for another.

/// Every browser with WebGPU has textures of this side.
pub const PAGE: u32 = 2048;
/// Fill this many before a glyph has to go (16 MiB).
pub const KEPT_PAGES: usize = 4;
/// One frame can draw from this many (64 MiB).
pub const MAX_PAGES: usize = 16;

/// Rows that share a height. A shelf without a glyph is open space, which can
/// be divided again.
struct Shelf {
    y: u32,
    height: u32,
    /// Free slots as `[x, width]`, from left to right.
    free: Vec<[u32; 2]>,
}
impl Shelf {
    fn new(y: u32, height: u32) -> Self {
        Self { y, height, free: vec![[0, PAGE]] }
    }
    fn open(&self) -> bool {
        self.free.first().is_some_and(|slot| slot[1] == PAGE)
    }
    fn fits(&self, w: u32) -> bool {
        self.free.iter().any(|slot| slot[1] >= w)
    }
    fn take(&mut self, w: u32) -> u32 {
        let i = self.free.iter().position(|slot| slot[1] >= w).unwrap();
        let slot = &mut self.free[i];
        let x = slot[0];
        *slot = [x + w, slot[1] - w];
        if slot[1] == 0 {
            self.free.remove(i);
        }
        x
    }
    fn give(&mut self, x: u32, w: u32) {
        let i = self.free.partition_point(|slot| slot[0] < x);
        self.free.insert(i, [x, w]);
        for i in [i + 1, i] {
            if i > 0 && i < self.free.len() && self.free[i - 1][0] + self.free[i - 1][1] == self.free[i][0] {
                self.free[i - 1][1] += self.free[i][1];
                self.free.remove(i);
            }
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub page: usize,
    pub origin: [u32; 2],
}
#[derive(Default)]
pub struct Pages {
    /// The shelves of each page, from top to bottom without a gap.
    pages: Vec<Vec<Shelf>>,
}
impl Pages {
    pub fn len(&self) -> usize {
        self.pages.len()
    }
    pub fn add(&mut self) {
        self.pages.push(vec![Shelf::new(0, PAGE)]);
    }
    pub fn pop(&mut self) {
        self.pages.pop();
    }
    pub fn clear(&mut self) {
        self.pages.clear();
    }
    /// Take a slot, on the first page that has one of the best height.
    pub fn place(&mut self, w: u32, h: u32) -> Option<Spot> {
        // Similar heights share a shelf: 18 texels take 18, 27 take 28, 50 take 56.
        let step = (h / 8).max(2).next_power_of_two();
        let wanted = h.next_multiple_of(step).min(PAGE);
        let loose = h + h / 4 + 2;
        let mut best: Option<([u32; 2], usize, usize)> = None;
        for (p, page) in self.pages.iter().enumerate() {
            for (s, shelf) in page.iter().enumerate() {
                // First a shelf of about this height, then a new one, then any that is higher.
                let rank = match shelf.open() {
                    true if shelf.height >= wanted => 1,
                    false if shelf.height >= h => 2 * u32::from(shelf.height > loose),
                    _ => continue,
                };
                let order = [rank, shelf.height];
                if best.is_none_or(|(least, ..)| order < least) && shelf.fits(w) {
                    best = Some((order, p, s));
                }
            }
        }
        let ([rank, _], page, s) = best?;
        let shelves = &mut self.pages[page];
        if rank == 1 && shelves[s].height > wanted {
            let rest = Shelf::new(shelves[s].y + wanted, shelves[s].height - wanted);
            shelves[s].height = wanted;
            shelves.insert(s + 1, rest);
        }
        Some(Spot { page, origin: [shelves[s].take(w), shelves[s].y] })
    }
    pub fn give(&mut self, spot: Spot, w: u32) {
        let shelves = &mut self.pages[spot.page];
        let s = shelves.partition_point(|shelf| shelf.y < spot.origin[1]);
        shelves[s].give(spot.origin[0], w);
        for s in [s + 1, s] {
            if s > 0 && s < shelves.len() && shelves[s - 1].open() && shelves[s].open() {
                shelves[s - 1].height += shelves[s].height;
                shelves.remove(s);
            }
        }
    }
    /// The largest free slot as `[width, height]`.
    pub fn largest(&self) -> [u32; 2] {
        let shelves = self.pages.iter().flatten();
        let slots = shelves.flat_map(|shelf| shelf.free.iter().map(|slot| [slot[1], shelf.height]));
        slots.max_by_key(|[w, h]| w * h).unwrap_or_default()
    }
    #[cfg(test)]
    pub fn check(&self) -> u32 {
        for page in &self.pages {
            let mut y = 0;
            for shelf in page {
                assert_eq!(shelf.y, y);
                y += shelf.height;
                assert!(shelf.free.windows(2).all(|s| s[0][0] + s[0][1] < s[1][0]));
            }
            assert_eq!(y, PAGE);
            assert!(!page.windows(2).any(|s| s[0].open() && s[1].open()));
        }
        let shelves = self.pages.iter().flatten();
        shelves.map(|s| s.height * (PAGE - s.free.iter().map(|slot| slot[1]).sum::<u32>())).sum()
    }
}

/// Texels to upload. Images have four bytes each, glyphs one.
pub struct Patch {
    /// The page of a glyph. Images have a texture of their own.
    pub page: Option<usize>,
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub pixels: Vec<u8>,
}
/// Join glyphs that stand side by side on a shelf, because thousands of small
/// uploads cost more than drawing them. What lies below a lower glyph on its
/// shelf belongs to nobody.
pub fn join(patches: &mut Vec<Patch>, from: usize) {
    let mut glyphs = patches.split_off(from);
    glyphs.sort_by_key(|p| (p.page, p.origin[1], p.origin[0]));
    let mut run: Vec<Patch> = vec![];
    let mut finish = |run: &mut Vec<Patch>| {
        if run.len() < 2 {
            patches.append(run);
            return;
        }
        let first = &run[0];
        let width = run.iter().map(|p| p.size[0]).sum::<u32>();
        let height = run.iter().map(|p| p.size[1]).max().unwrap();
        let mut pixels = vec![0; (width * height) as usize];
        for patch in run.iter() {
            let left = (patch.origin[0] - first.origin[0]) as usize;
            let rows = pixels.chunks_exact_mut(width as usize);
            for (row, line) in rows.zip(patch.pixels.chunks_exact(patch.size[0] as usize)) {
                row[left..left + line.len()].copy_from_slice(line);
            }
        }
        patches.push(Patch { page: first.page, origin: first.origin, size: [width, height], pixels });
        run.clear();
    };
    for patch in glyphs {
        let next = |last: &Patch| {
            last.page == patch.page && last.origin[1] == patch.origin[1] && last.origin[0] + last.size[0] == patch.origin[0]
        };
        if !run.last().is_some_and(next) {
            finish(&mut run);
        }
        run.push(patch);
    }
    finish(&mut run);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_never_overlap_and_come_back_whole() {
        let mut pages = Pages::default();
        pages.add();
        pages.add();
        let mut taken: Vec<(Spot, [u32; 2])> = vec![];
        let mut seed = 7u32;
        let mut roll = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        for round in 0..6000 {
            if roll(5) < if round < 3000 { 1 } else { 4 } && !taken.is_empty() {
                let (spot, [w, _]) = taken.swap_remove(roll(taken.len() as u32) as usize);
                pages.give(spot, w);
            } else {
                let size = [3 + roll(90), 3 + roll(90)];
                if let Some(spot) = pages.place(size[0], size[1]) {
                    let meets = |(other, [w, h]): &(Spot, [u32; 2])| {
                        let [[x, y], [a, b]] = [spot.origin, other.origin];
                        other.page == spot.page && x < a + w && a < x + size[0] && y < b + h && b < y + size[1]
                    };
                    assert!(!taken.iter().any(meets), "{spot:?}");
                    assert!(spot.origin[0] + size[0] <= PAGE && spot.origin[1] + size[1] <= PAGE);
                    taken.push((spot, size));
                }
            }
            if round % 100 == 0 {
                pages.check();
            }
        }
        for (spot, [w, _]) in taken {
            pages.give(spot, w);
        }
        assert_eq!(pages.check(), 0);
        assert_eq!(pages.largest(), [PAGE, PAGE]);
    }
    #[test]
    fn letters_of_one_size_leave_little_empty() {
        let mut pages = Pages::default();
        pages.add();
        // About what ideographs of 24 px look like.
        let mut used = 0;
        for i in 0u32.. {
            let [w, h] = [20 + i * 7 % 7, 21 + i * 11 % 6];
            if pages.place(w, h).is_none() {
                break;
            }
            used += w * h;
        }
        assert!(used > PAGE * PAGE / 100 * 85, "{}", used as f32 / (PAGE * PAGE) as f32);
    }
}
