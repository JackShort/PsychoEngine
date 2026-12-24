//! Cuts with many tools that overlap, touch and lie flush with each other.
use super::{
    tests::{cuboid, cylinder},
    *,
};
use glam::DQuat;
use std::time::{Duration, Instant};

/// Fixed seeds, so a failure can be repeated (Steele, Lea and Flood 2014).
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn up_to(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// From -1 to 1.
    fn swing(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 52) as f64 - 1.
    }
    fn turn(&mut self) -> DQuat {
        let axis = DVec3::new(self.swing(), self.swing(), self.swing() + 1.5);
        DQuat::from_axis_angle(axis.normalize(), self.swing() * 3.)
    }
}

/// The body is this many cells wide, high and deep.
const CELLS: [usize; 3] = [14, 5, 12];
const CELL: f64 = 0.05;

struct Blocks {
    tools: Vec<Solid>,
    /// Cells of the body that no tool covers.
    left: usize,
}
/// Boxes on a grid, so that many faces meet exactly. All of them reach into
/// the body. Each corner is `off` by up to that much.
fn blocks(dice: &mut Dice, count: usize, off: f64) -> Blocks {
    let mut full = vec![true; CELLS.iter().product()];
    let tools = (0..count)
        .map(|_| {
            // From one cell outside the body to one cell past it.
            let (mut low, mut high) = ([0; 3], [0; 3]);
            for k in 0..3 {
                low[k] = dice.up_to(CELLS[k] + 1);
                high[k] = (low[k] + 1 + dice.up_to(3)).max(2).min(CELLS[k] + 2);
            }
            for (i, cell) in full.iter_mut().enumerate() {
                let at = [i % CELLS[0], i / CELLS[0] % CELLS[1], i / CELLS[0] / CELLS[1]];
                *cell &= !(0..3).all(|k| (low[k]..high[k]).contains(&(at[k] + 1)));
            }
            let mut corner = |c: [usize; 3]| c.map(|x| (x as f64 - 1.) * CELL + dice.swing() * off);
            cuboid(corner(low), corner(high))
        })
        .collect();
    Blocks { tools, left: full.iter().filter(|c| **c).count() }
}
fn body() -> Solid {
    cuboid([0.; 3], CELLS.map(|n| n as f64 * CELL))
}

/// Cut, check the result and give its volume. Up to `specks` triangles may be
/// too small to have a direction.
fn check(what: &str, body: &Solid, tools: &[Solid], specks: usize) -> f64 {
    let tools: Vec<&Solid> = tools.iter().collect();
    let start = Instant::now();
    let s = cut(body, &tools, Some("hole")).unwrap_or_else(|e| panic!("{what}: {e}"));
    let took = start.elapsed();
    // Far more than it needs, for a busy machine.
    assert!(took < Duration::from_secs(20), "{what}: {took:?}");
    let c = s.closure();
    assert!(c.is_closed() && c.degenerate <= specks, "{what}: {c:?}");
    s.validate().unwrap();
    let (now, all) = (s.bounds().unwrap(), body.bounds().unwrap());
    assert!(now.min.cmpge(all.min - 1e-6).all() && now.max.cmple(all.max + 1e-6).all(), "{what}: {now:?}");
    for surface in &s.surfaces {
        assert!(surface.name.starts_with("hole.") || body.surfaces.iter().any(|b| b.name == surface.name), "{what}: {}", surface.name);
    }
    s.volume()
}

fn grid(seeds: std::ops::Range<u64>, specks: usize) {
    for seed in seeds {
        let mut dice = Dice(seed);
        let count = 25 + dice.up_to(76);
        // Flush, then off by less and by more than what counts as flush.
        let off = [0., 0., 1e-7, 1e-6, 1e-5, 1e-4][dice.up_to(6)];
        let Blocks { mut tools, left } = blocks(&mut dice, count, off);
        let mut body = body();
        if dice.up_to(2) == 0 {
            let m = DAffine3::from_rotation_translation(dice.turn(), DVec3::new(dice.swing(), dice.swing(), dice.swing()));
            [&mut body].into_iter().chain(&mut tools).for_each(|s| s.transform(m));
        }
        let volume = check(&format!("seed {seed}, {count} tools, off {off}"), &body, &tools, if off == 0. { specks } else { 4 });
        let expect = left as f64 * CELL.powi(3);
        // An offset moves each face of each tool by that much at most.
        let slack = 1e-9 + (off + 1e-6 * f64::from(u8::from(off > 0.))) * tools.iter().map(Solid::area).sum::<f64>();
        assert!((volume - expect).abs() <= slack, "seed {seed}, {count} tools, off {off}: {volume} is not {expect}");
    }
}

/// Round and turned tools at round positions. Counts the heaps of tools that
/// could not be read again.
fn mixed(seeds: std::ops::Range<u64>, specks: usize) -> usize {
    let mut refused = 0;
    for seed in seeds {
        let mut dice = Dice(seed ^ 0x5eed);
        let count = 25 + dice.up_to(76);
        let body = body();
        let tools: Vec<Solid> = (0..count)
            .map(|_| {
                let r = CELL * (1 + dice.up_to(3)) as f64 * 0.5;
                let mut s = match dice.up_to(3) {
                    0 => cuboid([-r; 3], [r, r * 2., r]),
                    1 => cylinder(r, -r * 4., r * 4., 8 + 4 * dice.up_to(5) as u32),
                    _ => cylinder(r, -r, r, 12),
                };
                let turn = match dice.up_to(4) {
                    0 => dice.turn(),
                    1 => DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2),
                    2 => DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4),
                    _ => DQuat::IDENTITY,
                };
                let at = DVec3::from_array([0, 1, 2].map(|k| dice.up_to(CELLS[k] * 2 + 1) as f64 * CELL * 0.5));
                s.transform(DAffine3::from_rotation_translation(turn, at));
                s
            })
            .collect();
        let what = format!("seed {seed}, {count} mixed tools");
        let volume = check(&what, &body, &tools, specks);
        let all: Vec<&Solid> = tools.iter().collect();
        let gone = match overlap(&body, &union(&all).unwrap()) {
            Ok(gone) => gone,
            // One heap of tools in 300 has folds that nothing resolves.
            Err(e) => {
                assert_eq!(e.code, "csg_failed", "{what}: {e}");
                refused += 1;
                continue;
            }
        };
        assert!((body.volume() - gone - volume).abs() < 1e-5 * body.volume(), "{what}: {volume} and {gone}");
    }
    refused
}

#[test]
fn many_tools_on_a_grid_leave_the_right_cells() {
    grid(0..24, 0);
}
#[test]
fn many_round_and_turned_tools_add_up() {
    assert_eq!(mixed(0..12, 0), 0);
}
#[test]
fn a_heap_with_a_sheet_without_thickness_can_be_read_again() {
    assert_eq!(mixed(1045..1046, 4), 0);
}
#[test]
#[ignore = "takes minutes"]
fn many_tools_for_longer() {
    // A rare scene keeps a few triangles without area. Seed 1020 is one.
    grid(1000..1600, 4);
    assert!(mixed(1000..1300, 4) <= 1);
}
