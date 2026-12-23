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
    /// that bends fully, clearance, reserved.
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
}
/// Take the rows `last` was drawn with as the previous ones. After a cut
/// nothing moved, as with every other history.
pub fn carry(f: &mut Frame, last: &Frame, reset: bool) {
    let from = if reset { *f } else { *last };
    f.bend[1] = from.bend[0];
    f.bends[MAX_BENDS..].copy_from_slice(&from.bends[..MAX_BENDS]);
    f.bend[2] = stir(now(f), before(f));
    f.bend[3] = stir(before(f), now(f));
}
/// How much each row differs from its nearest one in the other frame, four
/// bits a row. Leaves pressed near the ground leave it at almost the depth it
/// takes, which temporal filtering reads as one surface, so main.wgsl marks
/// what lies in a moving volume as reactive.
fn stir(rows: &[Row], others: &[Row]) -> u32 {
    /// Metres in one frame that count in full.
    const FULL: f32 = 0.01;
    let change = |a: &Row, b: &Row| {
        a.base.truncate().distance(b.base.truncate())
            + a.turn.distance(b.turn).min(a.turn.distance(-b.turn)) * 2. * a.reach.x.sqrt()
            + (a.base.w - b.base.w).abs() * a.size.y
            + (a.size - b.size).abs().max_element()
    };
    rows.iter().enumerate().fold(0, |bits, (i, a)| {
        let least = others.iter().map(|b| change(a, b)).fold(a.base.w * a.size.y, f32::min);
        bits | (((least / FULL).min(1.) * 15.).round() as u32) << (4 * i)
    })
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
