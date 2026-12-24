//! Foliage bend volumes as the shaders read them. `foliage_press` in
//! main.wgsl and far_field.wgsl moves the vertices; this module packs the
//! rows and keeps culling bounds and cached shadows in step with them.
use crate::lighting::Frame;
use glam::{Quat, Vec3, Vec4};
use world::{BendSample, MAX_BENDS, Project, RuntimeBend, State};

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

/// Stable per-row identity keys for the active bend rows packed into `Frame::bends`.
/// Zero marks an anonymous/fading row matched spatially.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    pub ids: Vec<u64>,
}

fn hash_id(id: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in id.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h << 1) | 1
}

fn sample_runtime(b: &RuntimeBend, alpha: f32) -> BendSample {
    let alpha = alpha.clamp(0., 1.);
    let t = b.previous_level + (b.level - b.previous_level) * alpha;
    let at = if alpha >= 1. || b.pose == b.previous_pose {
        b.pose.at
    } else {
        Vec3::from_array(b.previous_pose.at)
            .lerp(Vec3::from_array(b.pose.at), alpha)
            .to_array()
    };
    let turn = if alpha >= 1. || b.pose == b.previous_pose {
        b.pose.turn
    } else {
        Quat::from_array(b.previous_pose.turn)
            .slerp(Quat::from_array(b.pose.turn), alpha)
            .normalize()
            .to_array()
    };
    BendSample {
        at,
        turn,
        size: b.size,
        edge: b.edge,
        flex: b.flex,
        press: t * t * (3. - 2. * t) * b.strength,
    }
}

/// Volumes of a project that runs no gameplay host. Keeps all authored volumes
/// so `load` / `load_tracked` can prioritize the nearest `MAX_BENDS` around the camera.
pub fn authored(p: &Project) -> Vec<BendSample> {
    let terrain = p.game.terrain();
    world::RuntimeBends::start(p, |x, z| terrain.height(x, z), &Default::default())
        .map(|b| {
            b.items
                .values()
                .map(|item| sample_runtime(item, 1.))
                .filter(|s| s.press > 0.)
                .collect()
        })
        .unwrap_or_default()
}

/// Write the rows this state shows `alpha` through its tick, prioritizing the
/// `MAX_BENDS` highest-importance volumes around the camera (`f.eye` / `f.view`)
/// by distance, radius, and press strength, and returning stable per-row keys.
pub fn load_tracked(f: &mut Frame, state: &State, authored: &[BendSample], alpha: f32) -> Keys {
    let mut candidates: Vec<(usize, u64, BendSample)> = Vec::new();
    if let Some(g) = &state.play {
        for (id, b) in &g.bends.items {
            let s = sample_runtime(b, alpha);
            if s.press > 0. {
                candidates.push((candidates.len(), hash_id(id), s));
            }
        }
        let mut fading: Vec<BendSample> = g
            .bends
            .fading
            .iter()
            .map(|b| sample_runtime(b, alpha))
            .filter(|s| s.press > 0.)
            .collect();
        fading.sort_by(|a, b| b.press.total_cmp(&a.press));
        for s in fading {
            candidates.push((candidates.len(), 0, s));
        }
    } else {
        for (i, &s) in authored.iter().enumerate() {
            if s.press > 0. {
                candidates.push((i, ((i as u64) + 1) << 1, s));
            }
        }
    }
    if candidates.len() > MAX_BENDS {
        let eye = f.eye.truncate();
        let view = f.view.truncate();
        let score = |s: &BendSample| -> f32 {
            let center = Vec3::from_array(s.at) + Vec3::new(0., s.size[1] * 0.5, 0.);
            let radius = (Vec3::new(s.size[0] * 0.5, s.size[1], s.size[2] * 0.5)
                + Vec3::splat(s.edge))
            .length()
            .max(0.05);
            let dist = (center.distance(eye) - radius)
                .max(0.)
                .min((center.distance(view) - radius).max(0.));
            let v = (radius / (dist + 0.5)) * (0.25 + s.press);
            if v.is_finite() { v } else { 0. }
        };
        candidates.select_nth_unstable_by(MAX_BENDS, |a, b| {
            score(&b.2).total_cmp(&score(&a.2)).then_with(|| a.0.cmp(&b.0))
        });
        candidates.truncate(MAX_BENDS);
        candidates.sort_unstable_by_key(|c| c.0);
    }
    f.bend = [0; 4];
    let mut ids = Vec::with_capacity(candidates.len());
    for (to, (_, key, from)) in f.bends.iter_mut().zip(candidates) {
        *to = from.into();
        ids.push(key);
        f.bend[0] += 1;
    }
    f.bends[f.bend[0] as usize..MAX_BENDS].fill(Row::default());
    Keys { ids }
}

/// Write the rows this state shows `alpha` through its tick.
pub fn load(f: &mut Frame, state: &State, authored: &[BendSample], alpha: f32) {
    let _ = load_tracked(f, state, authored, alpha);
}

/// Take the rows `last` was drawn with as the previous ones, matching bend rows
/// by stable source key so stir heat stays accurate when volumes enter/leave or
/// swap slots. After a cut nothing moved, as with every other history.
pub fn carry_with_keys(
    f: &mut Frame,
    last: &Frame,
    reset: bool,
    now_keys: &Keys,
    prev_keys: &Keys,
) {
    let prev_k: &[u64] = if reset {
        f.bend[1] = f.bend[0];
        f.bends.copy_within(..MAX_BENDS, MAX_BENDS);
        &now_keys.ids
    } else {
        f.bend[1] = last.bend[0];
        f.bends[MAX_BENDS..].copy_from_slice(&last.bends[..MAX_BENDS]);
        &prev_keys.ids
    };
    f.bends[f.bend[0] as usize..MAX_BENDS].fill(Row::default());
    f.bends[MAX_BENDS + f.bend[1] as usize..ROWS].fill(Row::default());
    let (now_slice, prev_slice) = f.bends.split_at_mut(MAX_BENDS);
    let now_len = (f.bend[0] as usize).min(MAX_BENDS);
    let prev_len = (f.bend[1] as usize).min(MAX_BENDS);
    let now_k = &now_keys.ids[..now_keys.ids.len().min(now_len)];
    let prev_k = &prev_k[..prev_k.len().min(prev_len)];
    f.bend[2] = stir_keyed(&mut now_slice[..now_len], now_k, &prev_slice[..prev_len], prev_k);
    f.bend[3] = stir_keyed(&mut prev_slice[..prev_len], prev_k, &now_slice[..now_len], now_k);
}

/// Take the rows `last` was drawn with as the previous ones. After a cut
/// nothing moved, as with every other history.
pub fn carry(f: &mut Frame, last: &Frame, reset: bool) {
    let empty = Keys::default();
    carry_with_keys(f, last, reset, &empty, &empty);
}

/// How much each row differs from its matching row in the other frame.
/// Named/authored rows match strictly by stable key (so an entering/leaving
/// neighbor never masks motion or corrupts stir heat); anonymous/fading rows
/// match spatially. Stores each row's normalized stir heat in `[0, 1]` into
/// `Row.reach.w` for all `MAX_BENDS` rows, and keeps the first 8 rows' 4-bit
/// nibbles in `Frame.bend[2]` / `Frame.bend[3]` (setting bit 0 when only rows
/// `>= 8` moved so `(f.bend.z | f.bend.w) == 0u` stays a valid fast-exit guard).
fn stir_keyed(rows: &mut [Row], row_keys: &[u64], others: &[Row], other_keys: &[u64]) -> u32 {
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
        let key = row_keys.get(i).copied().unwrap_or(0);
        let least = if key != 0 {
            other_keys
                .iter()
                .position(|&k| k == key)
                .and_then(|j| others.get(j))
                .map_or(a.base.w * a.size.y, |b| change(a, b))
        } else if other_keys.is_empty() {
            others.iter().map(|b| change(a, b)).fold(a.base.w * a.size.y, f32::min)
        } else {
            others
                .iter()
                .enumerate()
                .filter(|&(j, _)| other_keys.get(j).copied().unwrap_or(0) == 0)
                .map(|(_, b)| change(a, b))
                .fold(a.base.w * a.size.y, f32::min)
        };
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

    #[test]
    fn prioritizes_nearest_largest_bends_and_matches_history_by_stable_key() {
        let state = State { tick: 0, limit: 0, seed: 0, player: 0, result: None, play: None, orders: 0 };
        // 80 bends: 0..70 are far away, 70..80 are right beside the camera eye.
        let mut authored: Vec<BendSample> = (0..80)
            .map(|i| {
                if i < 70 {
                    sample(500. + i as f32 * 5., 1.0)
                } else {
                    sample((i - 70) as f32 * 0.5, 1.0)
                }
            })
            .collect();
        let mut f0 = Frame::default();
        f0.eye = Vec4::new(2., 1., 0., 0.);
        f0.view = Vec4::new(2., 0., 0., 0.);
        let k0 = load_tracked(&mut f0, &state, &authored, 1.0);
        assert_eq!(f0.bend[0] as usize, MAX_BENDS);
        // Every nearby bend (x in 0..5) must be admitted despite sitting past index 63.
        for i in 70..80 {
            let x = (i - 70) as f32 * 0.5;
            assert!(now(&f0).iter().any(|r| (r.base.x - x).abs() < 1e-4), "nearby bend {i} missing");
        }
        carry_with_keys(&mut f0, &Frame::default(), true, &k0, &Keys::default());
        assert_eq!((f0.bend[2], f0.bend[3]), (0, 0));

        // Frame 1: bend 70 moves directly onto bend 71's exact old coordinates while bend 71
        // disappears (press -> 0). Anonymous nearest-row matching would report 0 stir heat
        // because bend 70's new spot matches bend 71's old spot; stable key matching catches
        // BOTH bend 70's motion AND bend 71's departure!
        authored[70].at[0] = authored[71].at[0];
        authored[71].press = 0.0;
        let mut f1 = Frame::default();
        f1.eye = f0.eye;
        f1.view = f0.view;
        let k1 = load_tracked(&mut f1, &state, &authored, 1.0);
        carry_with_keys(&mut f1, &f0, false, &k1, &k0);
        let key70 = ((70u64) + 1) << 1;
        let key71 = ((71u64) + 1) << 1;
        let pos70 = k1.ids.iter().position(|&k| k == key70).unwrap();
        let old71 = k0.ids.iter().position(|&k| k == key71).unwrap();
        assert_eq!(f1.bends[pos70].reach.w, 1., "moving onto a departing neighbor's old spot must still stir");
        assert_eq!(f1.bends[MAX_BENDS + old71].reach.w, 1., "departing bend must stir its previous slot");
        // Stationary bend 72 stays at zero stir heat even though slot indices shifted!
        let key72 = ((72u64) + 1) << 1;
        let pos72 = k1.ids.iter().position(|&k| k == key72).unwrap();
        assert_eq!(f1.bends[pos72].reach.w, 0., "stationary bend must not spuriously stir when earlier slot leaves");
    }
}
