//! Which materials hold a layer of the shared arrays, for a level with more
//! of them than the arrays have layers.
//!
//! A material's slot is its ID in the level and never moves. The layer that
//! holds its pixels is a separate number, written in its table entry, so one
//! table write moves a material and nothing that names it changes. This is
//! the page table of a virtual texture at the grain of a whole material: every
//! layer of an array has the same size, so dropping mips would free nothing.
//!
//! The first layers are an atlas of one small tile per material, written with
//! the level's coarse packet and never replaced. A material without a layer of
//! its own draws its tile: the right colour, response and cutout, less detail.
//!
//! A layer passes to the material that needs it from the one not on screen
//! for longest. A material on screen loses its layer only to one that covers
//! far more of the view, and not soon after it got it, so a view that asks for
//! more than the arrays hold settles instead of reloading for ever.
//!
//! No frame samples a layer that was given away. Texel and table writes go to
//! the queue between frames, after the commands already submitted and before
//! the next ones, and the table names a layer only once all of it is written.
use art::material::{EDGES, Layer, MAX_LAYERS, MODEL};

/// Texels of a small tile and of its cell in the atlas. Match `paged_at` in
/// main.wgsl.
pub const TILE: u32 = 32;
pub const CELL: u32 = 64;
/// Levels of a cell: 32 texels of tile down to 2, the last one its mean.
pub const CELL_LEVELS: u32 = 5;
/// Array layers at most. Every WebGPU device has 256 and a table entry
/// gives the layer eight bits.
pub const MOST: u32 = 256;
/// Layers beside the fixed ones that even the smallest budget gets.
const LEAST: u32 = 8;
/// Frames off screen before a layer can pass on. Turning back at once finds
/// everything still there.
const HOLD: u64 = 30;
/// How much more of the view a material must cover to take the layer of one
/// on screen, and the frames that one keeps it first.
const SWAP: f32 = 4.;
const STAY: u64 = 120;
/// Materials offered to the loader at once.
const OFFER: usize = 8;

const NONE: u32 = u32::MAX;

/// Whether a level's layers outnumber those the array draws directly.
pub fn paged(layers: &[Layer]) -> bool {
    layers.iter().any(|l| l.slot as usize >= art::material::DIRECT_LAYERS)
}

#[derive(Default, Clone, Copy)]
struct Stats {
    placed: u64,
    evicted: u64,
    swapped: u64,
    refused: u64,
    /// Material frames drawn from a small tile.
    missed: u64,
}

/// The layers of one array and the materials that share them. No GPU state.
pub(crate) struct Pool {
    /// Array layers before the first shared one.
    first: u32,
    owner: Vec<u32>,
    free: Vec<u32>,
    /// Per ID: its layer, whether it takes part, and what is read with it.
    at: Vec<u32>,
    member: Vec<bool>,
    fixed: Vec<bool>,
    early: Vec<bool>,
    ready: Vec<bool>,
    with: Vec<[u32; 4]>,
    seen: Vec<u64>,
    placed: Vec<u64>,
    score: Vec<f32>,
    frame: u64,
    stats: Stats,
}

impl Pool {
    /// `layers` share `count` array layers from `first` on.
    pub fn new<'a>(layers: impl Iterator<Item = &'a Layer>, first: u32, count: u32) -> Self {
        let mut pool = Self {
            first,
            owner: vec![NONE; count as usize],
            free: (0..count).rev().collect(),
            at: vec![NONE; MAX_LAYERS],
            member: vec![false; MAX_LAYERS],
            fixed: vec![false; MAX_LAYERS],
            early: vec![false; MAX_LAYERS],
            ready: vec![false; MAX_LAYERS],
            with: vec![[NONE; 4]; MAX_LAYERS],
            seen: vec![0; MAX_LAYERS],
            placed: vec![0; MAX_LAYERS],
            score: vec![0.; MAX_LAYERS],
            frame: 0,
            stats: Stats::default(),
        };
        for l in layers {
            let i = l.slot as usize;
            pool.member[i] = true;
            pool.early[i] = l.load_early;
            pool.with[i] = [l.relief, l.layer, l.stretched, l.compressed].map(|s| s.unwrap_or(NONE));
        }
        pool
    }
    /// Give `id` a layer for good. False when none is free.
    pub fn fix(&mut self, id: u32) -> bool {
        self.fixed[id as usize] = self.at[id as usize] != NONE || self.place(id).is_some();
        self.fixed[id as usize]
    }
    pub fn fixed(&self, id: u32) -> bool {
        self.fixed[id as usize]
    }
    pub fn layer(&self, id: u32) -> Option<u32> {
        Some(self.at[id as usize]).filter(|&a| a != NONE).map(|a| self.first + a)
    }
    /// Every texel of the layer is written, or will be before the next frame.
    pub fn finish(&mut self, id: u32) {
        self.ready[id as usize] = true;
    }
    pub fn ready(&self, id: u32) -> bool {
        self.ready[id as usize]
    }
    pub fn member(&self, id: u32) -> bool {
        self.member.get(id as usize).copied().unwrap_or(false)
    }

    /// Once a frame: each material's share of the view, from the poses and
    /// decals it draws. The maps read with a material are as visible as it is.
    pub fn observe(&mut self, scores: &[f32]) {
        self.frame += 1;
        self.score.fill(0.);
        for (i, &s) in scores.iter().enumerate().take(MAX_LAYERS) {
            if s <= 0. {
                continue;
            }
            for id in [i as u32].into_iter().chain(self.with[i]).filter(|&id| id != NONE) {
                let id = id as usize;
                self.score[id] = self.score[id].max(s);
                self.seen[id] = self.frame;
            }
        }
        self.stats.missed += self.visible().filter(|&i| !self.ready[i]).count() as u64;
    }
    fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        (0..MAX_LAYERS).filter(|&i| self.member[i] && self.score[i] > 0.)
    }
    fn rested(&self, id: usize) -> bool {
        self.seen[id] == 0 || self.frame - self.seen[id] > HOLD
    }

    /// The array layer `id` would take, and whether from one on screen.
    fn victim(&self, id: u32) -> Option<(u32, bool)> {
        let id = id as usize;
        if self.score[id] <= 0. {
            return None;
        }
        let owned = || self.owner.iter().enumerate().filter(|(_, o)| **o != NONE && !self.fixed[**o as usize]).map(|(a, &o)| (a as u32, o as usize));
        let rested = owned().filter(|&(_, o)| self.rested(o)).min_by_key(|&(_, o)| (self.early[o], self.seen[o]));
        if let Some((a, _)) = rested {
            return Some((a, false));
        }
        owned()
            .filter(|&(_, o)| self.score[o] * SWAP < self.score[id] && self.frame - self.placed[o] > STAY)
            .min_by(|a, b| self.score[a.1].total_cmp(&self.score[b.1]))
            .map(|(a, _)| (a, true))
    }

    /// A layer for `id`, with the material that gave it up. None when every
    /// layer is in better use.
    pub fn place(&mut self, id: u32) -> Option<(u32, Option<u32>)> {
        let i = id as usize;
        if self.at[i] != NONE {
            return Some((self.first + self.at[i], None));
        }
        let (a, old) = match self.free.pop() {
            Some(a) => (a, None),
            None => {
                let Some((a, swap)) = self.victim(id) else {
                    self.stats.refused += 1;
                    return None;
                };
                let old = std::mem::replace(&mut self.owner[a as usize], NONE);
                self.at[old as usize] = NONE;
                self.ready[old as usize] = false;
                self.stats.evicted += 1;
                self.stats.swapped += u64::from(swap);
                (a, Some(old))
            }
        };
        self.owner[a as usize] = id;
        self.at[i] = a;
        self.ready[i] = false;
        self.placed[i] = self.frame;
        self.stats.placed += 1;
        Some((self.first + a, old))
    }

    /// Materials to load, most wanted first, of those that could be placed
    /// now: what is on screen, then anything while layers are unused.
    pub fn wants(&self) -> Vec<u32> {
        let missing = |i: &usize| self.member[*i] && !self.ready[*i];
        let mut shown: Vec<usize> = (0..MAX_LAYERS).filter(missing).filter(|&i| self.score[i] > 0. || self.fixed[i]).collect();
        let rank = |i: usize| if self.fixed[i] { self.score[i].max(1. / 64.) } else { self.score[i] };
        shown.sort_by(|&a, &b| rank(b).total_cmp(&rank(a)));
        let mut out: Vec<u32> = vec![];
        for i in shown {
            if out.len() == OFFER {
                return out;
            }
            if self.at[i] != NONE || !self.free.is_empty() || self.victim(i as u32).is_some() {
                out.push(i as u32);
            }
        }
        let mut rest: Vec<usize> = (0..MAX_LAYERS).filter(missing).filter(|&i| self.score[i] <= 0. && !self.fixed[i]).collect();
        rest.sort_by_key(|&i| !self.early[i]);
        let room = self.free.len().saturating_sub(out.len());
        out.extend(rest.into_iter().take(room.min(OFFER - out.len())).map(|i| i as u32));
        out
    }
    /// On screen without a layer, most visible first.
    pub fn missing(&self) -> Vec<u32> {
        let mut out: Vec<usize> = self.visible().filter(|&i| !self.ready[i]).collect();
        out.sort_by(|&a, &b| self.score[b].total_cmp(&self.score[a]));
        out.into_iter().map(|i| i as u32).collect()
    }
    pub fn report(&self) -> serde_json::Value {
        let missing = self.missing();
        serde_json::json!({
            "layers":self.owner.len(),"freeLayers":self.free.len(),"fixed":self.fixed.iter().filter(|f|**f).count(),
            "materials":self.member.iter().filter(|m|**m).count(),"resident":self.ready.iter().filter(|r|**r).count(),
            "active":self.visible().count(),"fallbacks":missing.len(),
            "misses":self.stats.missed,"placed":self.stats.placed,"evictions":self.stats.evicted,
            "swaps":self.stats.swapped,"refused":self.stats.refused,
        })
    }
}

/// How the arrays of a paged level divide: atlas layers, then shared ones.
pub(crate) struct Plan {
    pub atlas: u32,
    pub layers: u32,
}
impl Plan {
    /// `budget` is what the arrays may take and `each` the bytes of a layer
    /// of both. Named surfaces need a layer each beside the atlas.
    pub fn new(count: u32, named: u32, dim: u32, budget: usize, each: usize, device: u32) -> Result<Self, String> {
        let atlas = count.div_ceil((dim / CELL).pow(2));
        let most = MOST.min(device);
        let least = atlas + named + LEAST;
        if least > most {
            return Err(format!("{named} terrain, costume and foliage surfaces leave no room for this level's {count} materials"));
        }
        let fits = u32::try_from(budget / each).unwrap_or(u32::MAX);
        Ok(Self { atlas, layers: fits.clamp(least, most) - atlas })
    }
}
/// Surfaces that terrain and built-in shapes read with no Visual to say so.
pub(crate) fn unseen(l: &Layer) -> bool {
    l.flags & MODEL == 0
}

/// One level of a material's atlas cell: its tile repeated across the cell,
/// so that filtering past an edge finds the texels a repeat would. `tile` is
/// the material's own mip of `CELL / 2 >> level` texels, or its mean.
pub(crate) fn cell(tile: &[u8], n: u32, level: u32) -> Vec<u8> {
    let side = CELL >> level;
    let start = side / 4;
    (0..side * side)
        .flat_map(|i| {
            let (x, y) = ((i % side + n - start % n) % n, (i / side + n - start % n) % n);
            let at = ((y * n + x) * 4) as usize;
            tile[at..at + 4].try_into().unwrap() as [u8; 4]
        })
        .collect()
}
const _: () = assert!(EDGES[0] >= TILE);

#[cfg(test)]
mod tests {
    use super::*;
    fn layers(n: u32) -> Vec<Layer> {
        (0..n).map(|slot| Layer { slot, flags: MODEL, ..Default::default() }).collect()
    }
    fn look(p: &mut Pool, ids: std::ops::Range<u32>, share: f32) {
        let mut scores = vec![0.; MAX_LAYERS];
        ids.for_each(|i| scores[i as usize] = share);
        p.observe(&scores);
    }
    /// Load what the pool asks for, a few a frame, as the players do.
    fn walk(p: &mut Pool, ids: std::ops::Range<u32>, frames: u32) {
        for _ in 0..frames {
            look(p, ids.clone(), 0.01);
            for id in p.wants().into_iter().take(2) {
                p.place(id).unwrap();
                p.finish(id);
            }
            // A layer never has two materials, and each knows its own.
            for (a, &o) in p.owner.iter().enumerate().filter(|(_, o)| **o != NONE) {
                assert_eq!(p.at[o as usize], a as u32);
            }
            assert_eq!(p.at.iter().filter(|a| **a != NONE).count() + p.free.len(), p.owner.len());
        }
    }
    #[test]
    fn two_regions_share_layers_that_cannot_hold_both() {
        let all = layers(300);
        let mut p = Pool::new(all.iter(), 5, 200);
        walk(&mut p, 0..150, 120);
        assert!((0..150).all(|i| p.ready(i)) && p.stats.evicted == 0);
        walk(&mut p, 150..300, 200);
        assert!((150..300).all(|i| p.ready(i)), "{}", p.report());
        // Only what no longer fits left, and turning back reloads just that.
        let kept = (0..150).filter(|&i| p.ready(i)).count();
        assert_eq!(kept, 50);
        walk(&mut p, 0..150, 200);
        assert!((0..150).all(|i| p.ready(i)));
        assert!(p.missing().is_empty() && p.layer(0).is_some_and(|a| (5..205).contains(&a)));
    }
    #[test]
    fn a_view_of_more_than_fits_settles_and_serves_the_largest() {
        let all = layers(300);
        let mut p = Pool::new(all.iter(), 0, 200);
        walk(&mut p, 0..300, 400);
        let (placed, missing) = (p.stats.placed, p.missing());
        assert_eq!((placed, missing.len()), (200, 100));
        walk(&mut p, 0..300, 400);
        assert_eq!(p.stats.placed, placed, "nothing reloads while the view stays");
        // One that fills the view takes the layer of a small one, once.
        let hero = missing[0];
        let mut scores = vec![0.01; 300];
        scores[hero as usize] = 0.5;
        for _ in 0..200 {
            p.observe(&scores);
            for id in p.wants() {
                p.place(id).unwrap();
                p.finish(id);
            }
        }
        assert!(p.ready(hero));
        assert_eq!((p.stats.swapped, p.stats.placed), (1, placed + 1));
    }
    #[test]
    fn a_glance_away_keeps_layers_and_fixed_ones_never_leave() {
        let all = layers(6);
        let mut p = Pool::new(all.iter(), 0, 3);
        assert!(p.fix(0));
        p.finish(0);
        walk(&mut p, 1..3, 3);
        // Straight after a turn everything behind is still held.
        look(&mut p, 3..6, 0.01);
        assert!(p.wants().is_empty());
        assert!(p.place(4).is_none());
        walk(&mut p, 3..6, 60);
        assert!(p.ready(0) && (3..6).filter(|&i| p.ready(i)).count() == 2);
    }
    #[test]
    fn maps_read_together_are_wanted_together() {
        let mut all = layers(8);
        all[1].relief = Some(6);
        all[6].stretched = None;
        let mut p = Pool::new(all.iter(), 0, 4);
        look(&mut p, 1..2, 0.2);
        assert_eq!(p.wants()[..2], [1, 6]);
    }
    #[test]
    fn plans_keep_a_floor_and_stay_within_the_device() {
        let each = 2 * 349_552;
        // 300 materials take five layers of 64 tiles each.
        let full = Plan::new(300, 2, 512, 512 << 20, each, 2048).unwrap();
        assert_eq!((full.atlas, full.layers), (5, 251));
        let half = Plan::new(300, 2, 512, 96 << 20, each, 256).unwrap();
        assert_eq!(half.atlas + half.layers, (96 << 20) / each as u32);
        assert_eq!(Plan::new(300, 2, 512, 0, each, 256).unwrap().layers, 10);
        assert!(Plan::new(300, 250, 512, usize::MAX, each, 256).is_err());
    }
    #[test]
    fn cells_repeat_their_tile_past_every_edge() {
        let n = 32;
        let tile: Vec<u8> = (0..n * n).flat_map(|i| [(i % n) as u8, (i / n) as u8, 7, 255]).collect();
        let out = cell(&tile, n, 0);
        let at = |x: u32, y: u32| &out[((y * CELL + x) * 4) as usize..][..2];
        assert_eq!(at(16, 16), [0, 0]);
        assert_eq!(at(47, 47), [31, 31]);
        assert_eq!(at(15, 48), [31, 0]);
        assert_eq!(cell(&[1, 2, 3, 4], 1, 4), [1, 2, 3, 4].repeat(16));
    }
}
