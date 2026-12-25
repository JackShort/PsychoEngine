//! How a film of a simulation is framed: which moments, how much each picture
//! shows, and where on it the particle sits. The first pictures show every
//! brick with gas (`Moment::whole`), the finished ones what was seen on them.
use crate::{
    doc::Doc,
    order::{Moment, Range, Run},
};
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Cells of a sheet, across and down. Powers of two, so that a frame has whole
/// pixels at every size of the sheet and in its smaller levels.
const GRIDS: &[(u32, u32)] = &[(2, 2), (4, 2), (2, 4), (4, 4), (8, 2), (2, 8), (8, 4), (4, 8), (8, 8), (16, 4), (4, 16), (16, 8), (8, 16), (16, 16)];
/// Free room around the gas, as a share of the picture. The smaller levels of
/// the sheet need some.
const ROOM: f32 = 1.04;
/// Gas that ends this near to the middle, or to the floor, as a share of its
/// size, counts as standing there.
const NEAR: f32 = 0.12;

/// Which moments to draw, through a lens that shows every brick with gas.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    /// Frames of the simulation, one for each picture.
    pub frames: Vec<u32>,
    /// Seconds that all pictures take, the last one included.
    pub seconds: f32,
    /// How much closer the first pictures follow each other, as the emitter
    /// has it.
    pub ease: f32,
    pub looped: bool,
    pub lens: Lens,
}
/// How the pictures lie on the sheet, and the lens that shows all of the gas
/// and little else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Film {
    pub columns: u32,
    pub rows: u32,
    pub frames: Vec<u32>,
    pub seconds: f32,
    pub ease: f32,
    pub looped: bool,
    pub lens: Lens,
}
impl Film {
    /// When the particle gets to picture `i`.
    pub fn time(&self, i: usize) -> f32 {
        self.seconds * reached(i as f32 / self.frames.len() as f32, self.ease)
    }
    /// How many pictures show the same moment as the one before, and the frames
    /// a second that a recipe needs to give each its own.
    pub fn twice(&self) -> (usize, u32) {
        let same = self.frames.windows(2).filter(|w| w[0] == w[1]).count();
        (same, (self.ease * self.frames.len() as f32 / self.seconds).ceil() as u32)
    }
}
/// Share of its time at which an eased film gets to a share of its pictures.
fn reached(share: f32, ease: f32) -> f32 {
    if ease > 1. { 1. - (1. - share).powf(1. / ease) } else { share }
}
/// Metres from the particle to where a picture ends: to either side, down and up.
pub type Reach = [f32; 3];
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lens {
    /// Where the particle is, from the recipe's origin.
    pub at: [f32; 3],
    /// Metres from the middle of the widest picture to its edge.
    pub radius: f32,
    /// Height over width.
    pub aspect: f32,
    /// Where on the picture the particle sits, from its lower edge.
    pub foot: f32,
    /// Share of the width that the first picture shows, and how it grows.
    pub zoom: [f32; 2],
}
impl Lens {
    /// Share of the full width that picture `i` of `n` shows, as the particle
    /// has it.
    pub fn share(&self, i: usize, n: usize) -> f32 {
        let [start, power] = self.zoom;
        if start >= 1. { 1. } else { start + (1. - start) * (i as f32 / (n.max(2) - 1) as f32).powf(power) }
    }
}

impl Lens {
    /// Metres across and up of picture `i` of `n`.
    pub fn size(&self, i: usize, n: usize) -> [f32; 2] {
        let wide = 2. * self.radius * self.share(i, n);
        [wide, wide * self.aspect]
    }
}

/// Directions to the right and up on a picture from this side, and away.
pub fn axes(azimuth: f32, elevation: f32) -> [Vec3; 3] {
    let (a, e) = (azimuth.to_radians(), elevation.clamp(-89.9, 89.9).to_radians());
    let ahead = -Vec3::new(a.sin() * e.cos(), e.sin(), -a.cos() * e.cos());
    let right = ahead.cross(Vec3::Y).normalize_or(Vec3::X);
    [right, right.cross(ahead), ahead]
}
fn middle((a, b): Range) -> Vec3 {
    (Vec3::from(a) + Vec3::from(b)) * 0.5
}
/// Least and most of a box along a direction.
pub fn along((a, b): Range, d: Vec3) -> (f32, f32) {
    let (a, b) = (Vec3::from(a), Vec3::from(b));
    let half = ((b - a) * 0.5).dot(d.abs());
    let m = middle((a.to_array(), b.to_array())).dot(d);
    (m - half, m + half)
}
fn union(all: &[Range]) -> Range {
    all.iter().fold(all[0], |a, b| (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k]))))
}

/// The moments of a run, or None if there is nothing to see. `wish` is the number
/// of pictures if somebody chose it.
pub fn plan(doc: &Doc, run: &Run, azimuth: f32, elevation: f32, wish: Option<u32>, ease: f32) -> Option<Plan> {
    let seen = |m: &&Moment| m.visible.is_some();
    let looped = doc.repeat.is_some() && run.limited.is_none();
    let (first, last) = if looped { (0, doc.frames() - 1) } else { (run.moments.iter().find(seen)?.frame, run.moments.iter().rfind(seen)?.frame) };
    let there = last - first + 1;
    let long = there as f32 / doc.fps;
    let ease = if looped { 1. } else { ease };
    // Half a hundred pictures are enough for a few seconds, as the particle
    // blends each into the next.
    let most = wish.unwrap_or(if long > 5. { 128 } else { 64 });
    let count = there.min(most).max(1);
    // The emitter gets to the last picture before its time is up.
    let end = reached((count - 1) as f32 / count as f32, ease).max(1e-3);
    let pick = |i: u32| {
        if ease > 1. {
            return first + (reached(i as f32 / count as f32, ease) / end * (there - 1) as f32).round() as u32;
        }
        let (i, there, count) = (f64::from(i), f64::from(there), f64::from(count));
        first + if looped { (i * there / count).round() } else { (i * (there - 1.) / (count - 1.).max(1.)).round() } as u32
    };
    let frames: Vec<u32> = (0..count).map(pick).collect();
    let step = if looped { long / count as f32 } else { (there - 1) as f32 / doc.fps / (count - 1).max(1) as f32 };
    let boxes: Vec<Option<Range>> = frames.iter().map(|f| run.moments.iter().find(|m| m.frame == *f).and_then(|m| m.whole.or(m.visible))).collect();
    let lens = around(&boxes, spring(doc), doc.ground, looped, azimuth, elevation)?;
    // An even film keeps its last picture for as long as any other.
    let seconds = if ease > 1. { (there - 1) as f32 / doc.fps / end } else { step * count as f32 };
    Some(Plan { frames, seconds: seconds.max(1e-3 * count as f32), ease, looped, lens })
}
/// The film for gas that reaches so far on each picture.
pub fn film(plan: &Plan, reach: &[Option<Reach>]) -> Option<Film> {
    let needs: Vec<Option<Reach>> = reach.iter().map(|r| r.map(|r| r.map(|x| x * ROOM))).collect();
    let lens = fit(&needs, plan.looped).1;
    let lens = Lens { at: plan.lens.at, ..lens };
    // The grid whose pixels are nearest to square, of those with least waste.
    let count = plan.frames.len() as u32;
    let cells = GRIDS.iter().map(|(c, r)| c * r).filter(|n| *n >= count).min()?;
    let skew = |(c, r): (u32, u32)| (c as f32 / r as f32 / lens.aspect).ln().abs();
    let (columns, rows) = GRIDS.iter().copied().filter(|(c, r)| c * r == cells).min_by(|a, b| skew(*a).total_cmp(&skew(*b)))?;
    Some(Film { columns, rows, frames: plan.frames.clone(), seconds: plan.seconds, ease: plan.ease, looped: plan.looped, lens })
}

/// The middle of where gas comes from, if that stands still. The particle turns
/// about it and its picture may be mirrored, so a fire stays on its logs even
/// if the smoke leans.
fn spring(doc: &Doc) -> Option<Vec3> {
    if doc.sources.iter().any(|s| !s.body.path.is_empty()) {
        return None;
    }
    let at: Vec<Range> = doc.sources.iter().map(|s| (s.body.at, s.body.at)).collect();
    (!at.is_empty()).then(|| middle(union(&at)))
}
/// Where the particle goes, and a lens for boxes of gas.
fn around(boxes: &[Option<Range>], spring: Option<Vec3>, ground: Option<f32>, looped: bool, azimuth: f32, elevation: f32) -> Option<Lens> {
    let known: Vec<Range> = boxes.iter().flatten().copied().collect();
    let (first, all) = (*known.first()?, union(&known));
    let size = Vec3::from(all.1) - Vec3::from(all.0);
    let [right, up, _] = axes(azimuth, elevation);
    let flat = |c: f32, wide: f32| if c.abs() < NEAR * wide { 0. } else { c };
    let m = spring.unwrap_or(middle(all));
    let (x, z) = (flat(m.x, size.x.max(size.z)), flat(m.z, size.x.max(size.z)));
    // On the floor or the origin if it is there, else in the middle of what is
    // seen first, or at the lower end.
    let floor = ground.unwrap_or(0.);
    let stands = (all.0[1] - floor).abs() < NEAR * size.y || all.0[1] < floor && floor < all.1[1];
    let heights = if stands { vec![floor] } else { vec![all.0[1], middle(first).y] };
    let lens = heights.into_iter().map(|y| {
        let at = Vec3::new(x, y, z);
        let needs: Vec<Option<Reach>> = boxes
            .iter()
            .map(|b| {
                b.map(|b| {
                    let ((l, r), (d, u)) = (along(b, right), along(b, up));
                    let (x, y) = (at.dot(right), at.dot(up));
                    [(x - l).max(r - x), y - d, u - y].map(|v| v.max(0.) * ROOM)
                })
            })
            .collect();
        let (cost, lens) = fit(&needs, looped);
        (cost, Lens { at: at.to_array(), ..lens })
    });
    lens.min_by(|a, b| a.0.total_cmp(&b.0)).map(|b| b.1)
}
/// The lens that wastes least and cuts nothing off, with a number that is
/// smaller for a better one.
fn fit(needs: &[Option<Reach>], looped: bool) -> (f32, Lens) {
    let zooms = std::iter::once([1f32, 1.]).chain(if looped { vec![] } else { (1..20).flat_map(|s| (1..=16).map(move |p| [s as f32 * 0.05, p as f32 * 0.125])).collect() });
    let tried = zooms.map(|zoom| {
        let lens = Lens { at: [0.; 3], radius: 0., aspect: 1., foot: 0., zoom };
        let share = |i: usize| lens.share(i, needs.len());
        let mut whole = [1e-4f32, 0., 1e-4];
        for (i, need) in needs.iter().enumerate() {
            if let Some(need) = need {
                for k in 0..3 {
                    whole[k] = whole[k].max(need[k] / share(i));
                }
            }
        }
        let [side, below, above] = whole;
        // Every pixel counts the same, so the measure is how large each
        // picture is beside the others.
        let area = (2. * side * (below + above)).ln() + 2. * (0..needs.len()).map(|i| share(i).ln()).sum::<f32>() / needs.len() as f32;
        // A lens that moves has to be worth it.
        let cost = area + if zoom[0] < 1. { 0.2 } else { 0. };
        // The particle's height over width has bounds.
        let tall = (below + above).max(side * 0.1);
        let radius = side.max(tall / 8.);
        (cost, Lens { radius, aspect: tall / 2. / radius, foot: below / (below + above), ..lens })
    });
    tried.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0., Lens { at: [0.; 3], radius: 1., aspect: 1., foot: 0., zoom: [1., 1.] }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Repeat;

    fn run(boxes: impl Iterator<Item = Option<Range>>) -> Run {
        Run { moments: boxes.enumerate().map(|(i, visible)| Moment { frame: i as u32, visible, ..Moment::default() }).collect(), ..Run::default() }
    }
    /// Whether every moment lies inside its picture.
    fn holds(p: &Plan, r: &Run) -> bool {
        p.frames.iter().enumerate().all(|(i, frame)| {
            let Some((lo, hi)) = r.moments[*frame as usize].visible else { return true };
            let wide = p.lens.radius * p.lens.share(i, p.frames.len()) * 1.0001;
            let tall = 2. * wide * p.lens.aspect;
            let [x, y, _] = p.lens.at;
            lo[0] >= x - wide && hi[0] <= x + wide && lo[1] >= y - p.lens.foot * tall - 1e-4 && hi[1] <= y + (1. - p.lens.foot) * tall
        })
    }
    #[test]
    fn the_lens_widens_with_a_blast_and_nothing_is_cut_off() {
        let doc = Doc { ground: Some(0.), seconds: 2., ..Doc::default() };
        let size = |i: u32| 0.5 + 4. * (i as f32 / 48.).sqrt();
        let r = run((0..=48u32).map(|i| {
            let s = size(i);
            (i > 0).then_some(([-s, 0., -s], [s, 1.5 * s, s]))
        }));
        let p = plan(&doc, &r, 0., 0., None, 1.).unwrap();
        assert!(holds(&p, &r), "{p:?}");
        assert_eq!((p.frames.len(), p.frames[0], *p.frames.last().unwrap(), p.lens.foot), (48, 1, 48, 0.));
        // 47 steps of a 24th and the last picture as long as the rest.
        assert!((p.seconds - 2.).abs() < 1e-3);
        let reach: Vec<Option<Reach>> = p.frames.iter().map(|f| Some([size(*f), 0., 1.5 * size(*f)])).collect();
        let f = film(&p, &reach).unwrap();
        assert!((0.1..0.5).contains(&f.lens.zoom[0]) && f.columns * f.rows == 64, "{f:?}");
        for (i, need) in reach.iter().enumerate() {
            let wide = f.lens.radius * f.lens.share(i, reach.len());
            let need = need.unwrap();
            assert!(need[0] <= wide && need[2] <= 2. * wide * f.lens.aspect && need[0] > wide * 0.7, "{i} {need:?} {wide}");
        }
        let few = plan(&doc, &r, 0., 0., Some(16), 1.).unwrap();
        assert!(holds(&few, &r) && few.frames.len() == 16 && few.frames.is_sorted_by(|a, b| a < b));
    }
    #[test]
    fn an_eased_film_keeps_true_time_and_has_more_pictures_of_the_start() {
        let doc = Doc { ground: Some(0.), seconds: 4., fps: 60., ..Doc::default() };
        let r = run((0..=240u32).map(|i| (i > 0).then_some(([-1., 0., -1.], [1., 1., 1.]))));
        let reach = vec![Some([1., 0., 1.]); 64];
        let of = |ease: f32| film(&plan(&doc, &r, 0., 0., None, ease).unwrap(), &reach).unwrap();
        for ease in [1.5f32, 2., 3.] {
            let f = of(ease);
            for (i, frame) in f.frames.iter().enumerate() {
                // What particle_sheet_table.wgsl makes of the time.
                let at = 64. * (1. - (1. - f.time(i) / f.seconds).powf(ease));
                assert!((at - i as f32).abs() < 1e-2, "{ease} {i} {at}");
                assert!((f.time(i) - (*frame - 1) as f32 / 60.).abs() < 0.01, "{ease} {i} {frame}");
            }
            assert!(f.frames[32] < of(1.).frames[32] - 20 && f.frames[63] == 240 && f.twice().0 == 0, "{:?}", f.frames);
        }
        // Without enough frames at the start it says how many would do.
        let slow = Doc { fps: 24., ..doc };
        let r = run((0..=96u32).map(|i| (i > 0).then_some(([-1., 0., -1.], [1., 1., 1.]))));
        let (same, fps) = film(&plan(&slow, &r, 0., 0., None, 4.).unwrap(), &reach).unwrap().twice();
        assert!(same > 2 && (25..60).contains(&fps), "{same} {fps}");
    }
    #[test]
    fn the_particle_stands_where_the_gas_comes_from() {
        let doc = crate::recipe::run("fluid({ seconds: 1 })\nground()\nsource(\"fire\", sphere(0.2).at(1, 0.2, 0), { fuel: 1 })", &Default::default()).unwrap().doc;
        let r = run((0..=24u32).map(|i| Some(([0.8, 0., -0.2], [1.2 + i as f32 * 0.1, 2., 0.2]))));
        let p = plan(&doc, &r, 0., 0., None, 1.).unwrap();
        assert!(holds(&p, &r) && p.lens.at == [1., 0., 0.], "{p:?}");
    }
    #[test]
    fn a_loop_keeps_its_lens_and_spreads_its_pictures_over_the_round() {
        let doc = Doc { ground: Some(0.), seconds: 4., repeat: Some(Repeat { seconds: 4., blend: 1. }), ..Doc::default() };
        let r = run((0..96u32).map(|i| Some(([-0.2, 0., -0.2], [0.25, 1. + 0.2 * (i as f32).sin(), 0.2]))));
        let p = plan(&doc, &r, 0., 0., None, 1.).unwrap();
        assert!(holds(&p, &r) && p.looped);
        assert_eq!((p.frames.len(), p.frames[0], p.lens.zoom, p.lens.at), (64, 0, [1., 1.], [0., 0., 0.]));
        assert!((p.seconds - 4.).abs() < 1e-3 && *p.frames.last().unwrap() < 96);
        let f = film(&p, &vec![Some([0.25, 0., 1.2]); 64]).unwrap();
        assert!(f.lens.aspect > 2. && f.columns > f.rows, "{f:?}");
    }
    #[test]
    fn high_smoke_and_a_view_from_above_are_framed_where_they_are() {
        let doc = Doc { seconds: 1., ..Doc::default() };
        let r = run((0..=24u32).map(|i| Some(([2., 5., 3.], [3. + i as f32 * 0.1, 6. + i as f32 * 0.05, 4.]))));
        let p = plan(&doc, &r, 0., 0., None, 1.).unwrap();
        assert!(holds(&p, &r) && p.lens.at[1] >= 5., "{p:?}");
        let above = plan(&doc, &r, 0., 89., None, 1.).unwrap();
        assert!(above.lens.aspect < 1.2 && (0.2..0.8).contains(&above.lens.foot), "{above:?}");
        assert!(plan(&doc, &run((0..=24).map(|_| None)), 0., 0., None, 1.).is_none());
    }
}
