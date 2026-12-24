//! Foliage bend volumes as the shaders read them. `foliage_press` in
//! main.wgsl and far_field.wgsl moves the vertices; this module packs the
//! rows and keeps culling bounds and cached shadows in step with them.
use crate::lighting::Frame;
use glam::{Quat, Vec3, Vec4};
use world::{BendSample, MAX_BENDS, Project, State};

/// Rows for this frame, then as many for the last one, for motion vectors.
pub const ROWS: usize = 2 * MAX_BENDS;
/// Pressed leaves end up this far below the underside, in metres.
const CLEARANCE: f32 = 0.01;

/// Match `FoliageBend` in global.wgsl and `FarBend` in far_field.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Row {
    /// Centre of the underside, and the eased strength.
    pub base: Vec4,
    pub turn: Vec4,
    /// Half width, height, half length and the soft edge outside them.
    pub size: Vec4,
    /// Squared distance from `base` the volume reaches, one over the weight
    /// that bends fully, clearance, and per-row motion stir heat in `[0, 1]`.
    pub reach: Vec4,
}
impl From<BendSample> for Row {
    fn from(s: BendSample) -> Self {
        let size = Vec3::new(s.size[0] * 0.5, s.size[1], s.size[2] * 0.5);
        Self {
            base: Vec3::from_array(s.at).extend(s.press),
            turn: Vec4::from_array(s.turn),
            size: size.extend(s.edge),
            reach: Vec4::new((size + Vec3::splat(s.edge)).length_squared(), s.flex.recip(), CLEARANCE, 0.),
        }
    }
}

/// Volumes of a project that runs no gameplay host. They never change.
pub fn authored(p: &Project) -> Vec<BendSample> {
    let terrain = p.game.terrain();
    world::RuntimeBends::start(p, |x, z| terrain.height(x, z), &Default::default()).map(|b| b.samples(1.)).unwrap_or_default()
}

/// Write the rows this state shows `alpha` through its tick.
pub fn load(f: &mut Frame, state: &State, authored: &[BendSample], alpha: f32) {
    let live = state.play.as_ref().map(|g| g.bends.samples(alpha));
    let rows = live.as_deref().unwrap_or(authored);
    f.bend = [0; 4];
    for (to, &from) in f.bends.iter_mut().zip(rows.iter().take(MAX_BENDS)) {
        *to = from.into();
        f.bend[0] += 1;
    }
    f.bends[f.bend[0] as usize..MAX_BENDS].fill(Row::default());
}
/// Take the rows `last` was drawn with as the previous ones. After a cut
/// nothing moved, as with every other history.
pub fn carry(f: &mut Frame, last: &Frame, reset: bool) {
    if reset {
        f.bend[1] = f.bend[0];
        f.bends.copy_within(..MAX_BENDS, MAX_BENDS);
    } else {
        f.bend[1] = last.bend[0];
        f.bends[MAX_BENDS..].copy_from_slice(&last.bends[..MAX_BENDS]);
    }
    f.bends[f.bend[0] as usize..MAX_BENDS].fill(Row::default());
    f.bends[MAX_BENDS + f.bend[1] as usize..ROWS].fill(Row::default());
    let (now_slice, prev_slice) = f.bends.split_at_mut(MAX_BENDS);
    let now_len = (f.bend[0] as usize).min(MAX_BENDS);
    let prev_len = (f.bend[1] as usize).min(MAX_BENDS);
    f.bend[2] = stir(&mut now_slice[..now_len], &prev_slice[..prev_len]);
    f.bend[3] = stir(&mut prev_slice[..prev_len], &now_slice[..now_len]);
}
/// How much each row differs from its nearest one in the other frame.
/// Stores each row's normalized stir heat in `[0, 1]` into `Row.reach.w` for
/// all `MAX_BENDS` rows, and keeps the first 8 rows' 4-bit nibbles in the
/// returned word (`Frame.bend[2]` / `Frame.bend[3]`) for backwards compat
/// (setting bit 0 when only rows `>= 8` moved so `(f.bend.z | f.bend.w) == 0u`
/// remains a valid fast-exit guard in shaders).
/// Leaves pressed near the ground leave it at almost the depth it takes, which
/// temporal filtering reads as one surface, so main.wgsl marks what lies in a
/// moving volume as reactive.
fn stir(rows: &mut [Row], others: &[Row]) -> u32 {
    /// Metres in one frame that count in full.
    const FULL: f32 = 0.01;
    let change = |a: &Row, b: &Row| {
        a.base.truncate().distance(b.base.truncate())
            + a.turn.distance(b.turn).min(a.turn.distance(-b.turn)) * 2. * a.reach.x.sqrt()
            + (a.base.w - b.base.w).abs() * a.size.y
            + (a.size - b.size).abs().max_element()
    };
    let mut bits = 0u32;
    let mut any_high = false;
    for (i, a) in rows.iter_mut().enumerate() {
        let least = others.iter().map(|b| change(a, b)).fold(a.base.w * a.size.y, f32::min);
        let q = ((least / FULL).min(1.) * 15.).round() as u32;
        a.reach.w = q as f32 * (1. / 15.);
        if i < 8 {
            bits |= q << (4 * i);
        } else if q > 0 {
            any_high = true;
        }
    }
    if bits == 0 && any_high { 1 } else { bits }
}
pub fn now(f: &Frame) -> &[Row] {
    &f.bends[..f.bend[0] as usize]
}
pub fn before(f: &Frame) -> &[Row] {
    &f.bends[MAX_BENDS..][..f.bend[1] as usize]
}

fn touches(row: &Row, lo: Vec3, hi: Vec3) -> bool {
    let base = row.base.truncate();
    base.clamp(lo, hi).distance_squared(base) <= row.reach.x
}
/// The rows that can reach a box, in order.
pub fn over(rows: &[Row], lo: Vec3, hi: Vec3) -> impl Iterator<Item = &Row> {
    rows.iter().filter(move |r| touches(r, lo, hi))
}
/// Grow a box by as far as the rows can press anything inside it. The
/// shader's `pressed_box` in refinement.wgsl does the same for clusters.
pub fn pad(rows: &[Row], lo: Vec3, hi: Vec3) -> (Vec3, Vec3) {
    let (mut a, mut b) = (lo, hi);
    for r in rows {
        // Each volume acts on what the ones before it left.
        if !touches(r, a, b) {
            continue;
        }
        let up = Quat::from_vec4(r.turn) * Vec3::Y;
        let top = ((a + b) * 0.5 - r.base.truncate()).dot(up) + up.abs().dot((b - a) * 0.5);
        let drop = top.min(r.size.y + r.size.w) + r.reach.z;
        if drop > 0. {
            let shift = -up * drop * r.base.w;
            a += shift.min(Vec3::ZERO);
            b += shift.max(Vec3::ZERO);
        }
    }
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(x: f32, press: f32) -> BendSample {
        BendSample { at: [x, 0., 0.], turn: [0., 0., 0., 1.], size: [1.5, 1.2, 1.5], edge: 0.4, flex: 1.0, press }
    }

    #[test]
    fn carries_64_bends_with_per_row_motion_in_reach_w_and_legacy_nibbles() {
        assert_eq!((MAX_BENDS, ROWS), (64, 128));
        let authored: Vec<BendSample> = (0..MAX_BENDS).map(|i| sample(i as f32 * 5., 1.0)).collect();
        let state = State { tick: 0, limit: 0, seed: 0, player: 0, result: None, play: None, orders: 0 };
        let mut f0 = Frame::default();
        load(&mut f0, &state, &authored, 1.0);
        assert_eq!(f0.bend[0], 64);
        carry(&mut f0, &Frame::default(), true);
        assert_eq!((f0.bend[1], f0.bend[2], f0.bend[3]), (64, 0, 0));
        assert_eq!(now(&f0), before(&f0));
        assert!(f0.bends.iter().all(|r| r.reach.w == 0.));

        // Move only row 40 (> 8): reach.w reflects full motion on row 40 (now and previous),
        // rows 0..8 stay 0, and f.bend[2..4] stays nonzero so shaders do not early-exit.
        let mut moved = authored.clone();
        moved[40].at[0] += 0.25;
        let mut f1 = Frame::default();
        load(&mut f1, &state, &moved, 1.0);
        carry(&mut f1, &f0, false);
        assert!(f1.bend[2] != 0 && f1.bend[3] != 0);
        assert_eq!(f1.bends[0].reach.w, 0.);
        assert_eq!(f1.bends[40].reach.w, 1.);
        assert_eq!(f1.bends[MAX_BENDS + 40].reach.w, 1.);
        assert_ne!(now(&f1), before(&f1));

        // Next stationary frame clears reach.w on both current and previous slices so now == before.
        let mut f2 = Frame::default();
        load(&mut f2, &state, &moved, 1.0);
        carry(&mut f2, &f1, false);
        assert_eq!((f2.bend[2], f2.bend[3]), (0, 0));
        assert_eq!(now(&f2), before(&f2));
        assert!(f2.bends.iter().all(|r| r.reach.w == 0.));
    }
}
