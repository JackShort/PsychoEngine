//! Which materials hold their 1K and 2K maps when the texture pool has no
//! room for all of them. The base arrays always hold every material at 512,
//! so whatever loses its place is blurrier, never missing.
//!
//! Each material is ranked by how much of the screen it covers. What left the
//! screen longest ago goes first, then what covers least. A material gives up
//! one level at a time: from 2048 it falls to 1024 while there is room there.
//! What already holds a place counts double, so two materials of about the
//! same size never swap back and forth. No GPU state, so tests drive it.
use art::material::{
    Layer, MAX_LAYERS,
    detail::{DETAIL_EDGES, Layout},
};

/// Score left after a frame off screen. Half is gone in about two seconds.
const FADE: f32 = 0.995;
/// Weight of a place already held.
const HELD: f32 = 2.;
/// Terrain, foliage and built-in actors report no size on screen. They count
/// as this much of it, as they do for the order of loading.
const SHARED: f32 = 1. / 64.;

/// How many pairs of each edge `bytes` hold, for `count` materials that want
/// them. `pair` is the size of one pair of maps.
pub fn split(count: [u32; 2], bytes: usize, pair: [usize; 2], most: u32) -> [u32; 2] {
    let need = count[0] as usize * pair[0] + count[1] as usize * pair[1];
    if need <= bytes && count.iter().all(|c| *c <= most) {
        return count;
    }
    let all = (count[0] + count[1]) as usize;
    // With room for everything at 1K and one place to swap through, what is
    // left goes to 2K. Short of that, half goes to the few largest on screen.
    let rich = bytes.saturating_sub((all + 1) * pair[0]) / (pair[1] - pair[0]);
    let two = rich.max(bytes / 2 / pair[1]).min(count[1] as usize).min(most as usize);
    let one = ((bytes - two * pair[1]) / pair[0]).min(all).min(most as usize);
    [one as u32, two as u32]
}

pub struct Plan {
    want: Vec<u32>,
    least: Vec<f32>,
    score: Vec<f32>,
    seen: Vec<bool>,
    /// Pairs of each edge the pool holds.
    pub room: [u32; 2],
    /// The edge each material should hold now.
    pub target: Vec<u32>,
    /// Everything fits, so nothing is ever ranked.
    pub whole: bool,
}

impl Plan {
    pub fn new(layers: &[Layer], layout: &Layout, bytes: usize, pair: [usize; 2], most: u32) -> Self {
        let want: Vec<u32> = layout.edges.iter().map(|&e| u32::from(e)).collect();
        let mut out = Self {
            target: want.clone(),
            want,
            least: vec![0.; MAX_LAYERS],
            score: vec![0.; MAX_LAYERS],
            seen: vec![false; MAX_LAYERS],
            room: [0; 2],
            whole: true,
        };
        for layer in layers {
            let slot = layer.slot as usize;
            // Hinted materials count as filling the screen until they are drawn.
            out.score[slot] = if layer.load_early { 1. } else { 0. };
            out.least[slot] = if layer.flags & 32 == 0 { SHARED } else { 0. };
        }
        out.resize(layout, bytes, pair, most, 0);
        out
    }
    /// `halfway` materials hold 1K on the way to 2K. With room for all, they
    /// get places too, so none turns blurrier before it sharpens.
    pub fn resize(&mut self, layout: &Layout, bytes: usize, pair: [usize; 2], most: u32, halfway: u32) {
        self.room = split(layout.count, bytes, pair, most);
        self.whole = self.room == layout.count;
        if self.whole {
            let spare = (bytes - self.room[0] as usize * pair[0] - self.room[1] as usize * pair[1]) / pair[0];
            self.room[0] += halfway.min(spare as u32).min(most - self.room[0]);
        }
        self.target.copy_from_slice(&self.want);
    }
    /// Rank again for this frame's sizes on screen. `resident` is the edge
    /// each material holds.
    pub fn rank(&mut self, demand: &[f32], resident: impl Fn(usize) -> u32) {
        if self.whole {
            return;
        }
        for slot in 0..MAX_LAYERS {
            let now = demand.get(slot).copied().unwrap_or(0.);
            self.seen[slot] = now > 0. || self.least[slot] > 0.;
            self.score[slot] = now.max(self.least[slot]).max(self.score[slot] * FADE);
        }
        self.assign(resident);
    }
    /// Give the places to the highest scores.
    pub fn assign(&mut self, resident: impl Fn(usize) -> u32) {
        if self.whole {
            return;
        }
        self.target.fill(0);
        // The larger maps first. Those left over try for the smaller ones.
        for bank in [1, 0] {
            let edge = DETAIL_EDGES[bank];
            let worth = |s: usize| if resident(s) >= edge { self.score[s] * HELD + 1e-6 } else { self.score[s] };
            let mut list: Vec<usize> = (0..MAX_LAYERS).filter(|&s| self.want[s] >= edge && self.target[s] == 0).collect();
            list.sort_by(|&a, &b| worth(b).total_cmp(&worth(a)));
            for &s in list.iter().take(self.room[bank] as usize) {
                self.target[s] = edge;
            }
        }
    }
    pub fn score(&self, slot: usize) -> f32 {
        self.score[slot]
    }
    /// Materials on screen that hold less than they ask for.
    pub fn below(&self, resident: impl Fn(usize) -> u32) -> usize {
        (0..MAX_LAYERS).filter(|&s| self.want[s] > 0 && (self.whole || self.seen[s]) && resident(s) < self.want[s]).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAIR: [usize; 2] = [3, 11];

    fn plan(edges: &[u32], bytes: usize) -> Plan {
        let layers: Vec<_> = edges.iter().enumerate()
            .map(|(i, &e)| Layer { slot: i as u32, flags: 32, detail_edge: Some(e), ..Default::default() })
            .collect();
        Plan::new(&layers, &Layout::new(&layers).unwrap(), bytes, PAIR, 128)
    }
    fn step(p: &mut Plan, held: &mut [u32], demand: &[f32]) {
        p.rank(demand, |s| held.get(s).copied().unwrap_or(0));
        for (h, &t) in held.iter_mut().zip(&p.target) {
            *h = t;
        }
    }

    #[test]
    fn everything_keeps_its_maps_while_they_fit() {
        let mut p = plan(&[1024, 2048, 2048], 25);
        assert!(p.whole);
        assert_eq!((p.room, &p.target[..3]), ([1, 2], &[1024, 2048, 2048][..]));
        p.rank(&[0.; 3], |_| 0);
        assert_eq!(&p.target[..3], [1024, 2048, 2048]);
    }

    #[test]
    fn the_split_never_exceeds_the_pool() {
        for ones in 0..12 {
            for twos in 0..12 {
                for bytes in 0..160 {
                    let [a, b] = split([ones, twos], bytes, PAIR, 128);
                    assert!(a as usize * 3 + b as usize * 11 <= bytes, "{ones} {twos} {bytes}");
                    assert!(b <= twos && a <= ones + twos);
                }
            }
        }
        // A device with short arrays holds fewer, and no longer fails.
        assert_eq!(split([0, 200], usize::MAX / 4, PAIR, 128), [128, 128]);
    }

    #[test]
    fn the_least_visible_blur_first_and_one_level_at_a_time() {
        // Two places at 2K, and at 1K for the rest.
        let mut p = plan(&[2048; 6], 44);
        assert_eq!(p.room, [6, 2]);
        let mut held = [0; 6];
        step(&mut p, &mut held, &[0.4, 0.3, 0.2, 0.1, 0.05, 0.01]);
        assert_eq!(held, [2048, 2048, 1024, 1024, 1024, 1024]);
        let mut p = plan(&[2048; 6], 28);
        assert_eq!(p.room, [5, 1]);
        let mut held = [0; 6];
        step(&mut p, &mut held, &[0.4, 0.3, 0.2, 0.1, 0.05, 0.]);
        assert_eq!(held, [2048, 1024, 1024, 1024, 1024, 1024]);
        // Tighter still: the smallest on screen keep only the base map.
        let mut p = plan(&[2048; 6], 20);
        let mut held = [0; 6];
        step(&mut p, &mut held, &[0.4, 0.3, 0.2, 0.1, 0.05, 0.]);
        assert_eq!((p.room, held), ([6, 0], [1024; 6]));
        assert_eq!(p.below(|s| held.get(s).copied().unwrap_or(0)), 5);
    }

    #[test]
    fn similar_sizes_do_not_swap_and_a_close_up_wins() {
        let mut p = plan(&[2048; 3], 23);
        assert_eq!(p.room[1], 1);
        let mut held = [0; 3];
        step(&mut p, &mut held, &[0.2, 0.19, 0.]);
        assert_eq!(held[0], 2048);
        // Two seconds of a camera that sways between them.
        for k in 0..240 {
            let sway = if k % 40 < 20 { 0.05 } else { -0.05 };
            step(&mut p, &mut held, &[0.2 + sway, 0.2 - sway, 0.]);
            assert_eq!(held[0], 2048, "{k}");
        }
        step(&mut p, &mut held, &[0.1, 0.9, 0.]);
        assert_eq!(&held[..2], [1024, 2048]);
    }

    #[test]
    fn growing_back_keeps_a_place_for_what_is_halfway() {
        let layers: Vec<_> = (0..4).map(|i| Layer { slot: i, flags: 32, detail_edge: Some(2048), ..Default::default() }).collect();
        let layout = Layout::new(&layers).unwrap();
        let mut p = Plan::new(&layers, &layout, 20, PAIR, 128);
        assert!(!p.whole);
        p.resize(&layout, 60, PAIR, 128, 3);
        assert_eq!((p.whole, p.room), (true, [3, 4]));
        // Never past the pool.
        p.resize(&layout, 50, PAIR, 128, 3);
        assert_eq!((p.whole, p.room), (true, [2, 4]));
    }

    #[test]
    fn what_left_the_screen_longest_ago_goes_first_and_returns() {
        let mut p = plan(&[1024; 3], 6);
        assert_eq!(p.room, [2, 0]);
        let mut held = [0; 3];
        for _ in 0..10 {
            step(&mut p, &mut held, &[0.3, 0., 0.]);
        }
        for _ in 0..600 {
            step(&mut p, &mut held, &[0., 0.3, 0.]);
        }
        assert_eq!(held, [1024, 1024, 0]);
        step(&mut p, &mut held, &[0., 0.3, 0.3]);
        assert_eq!(held, [0, 1024, 1024]);
        // Room again, and all of it returns.
        let layers: Vec<_> = (0..3).map(|i| Layer { slot: i, flags: 32, detail_edge: Some(1024), ..Default::default() }).collect();
        p.resize(&Layout::new(&layers).unwrap(), 9, PAIR, 128, 0);
        assert!(p.whole);
        assert_eq!(&p.target[..3], [1024; 3]);
    }
}
