//! Lay the pieces of a coat on a body.
use super::{BUDGET, Blade, Coat, Ground, Kind, MOST, Pelt, Root, Shapes, Way, flow::Flow, gaps, picture::ACROSS, place::{Dice, Field}, roof::{self, Roof}};
use crate::kernel::fault::{Fault, Result};
use glam::{DMat3, DVec3};
use rayon::prelude::*;
use std::sync::Arc;

/// How often bald spots are looked for and covered.
const TURNS: usize = 5;

/// What a kind does unless the recipe says otherwise. `length` is a share of
/// the root of the covered area, so that a mouse and a bear both look right.
struct Habit {
    length: f64,
    /// Width against length.
    width: f64,
    cover: f64,
    lift: f64,
    bend: f64,
    /// Whether a piece follows a round body.
    hugs: bool,
    /// Whether pieces lie in rows.
    rows: bool,
    /// How far a piece hangs over an eave, in lengths, for what covers a roof:
    /// it ends at hard edges, and a row of it lies over each ridge.
    roof: Option<f64>,
    /// How much the normals lean toward those of the body.
    lean: f64,
    /// Where tips point.
    way: [f64; 3],
    vary: f64,
}
fn habit(kind: Option<Kind>) -> Habit {
    let back = [0., -0.4, 1.];
    let down = [0., -1., 0.];
    let soft = |length, width, cover, lift, bend| Habit { length, width, cover, lift, bend, hugs: true, rows: false, roof: None, lean: 1.6, way: back, vary: 0.5 };
    match kind {
        Some(Kind::Fur) => soft(0.05, 0.5, 9., 26., 31.),
        Some(Kind::Down) => soft(0.062, 0.78, 14., 26., 31.),
        Some(Kind::Feathers) => soft(0.08, 0.66, 9., 20., 23.),
        Some(Kind::Scales) => Habit { cover: 2.2, lift: 7., bend: 7., rows: true, lean: 0.35, vary: 0.25, ..soft(0.06, 0.9, 0., 0., 0.) },
        Some(Kind::Shingles) => Habit { length: 0.09, width: 0.5, cover: 2.6, lift: 3., bend: 0., hugs: false, rows: true, roof: Some(0.1), lean: 0., way: down, vary: 0.35 },
        Some(Kind::Leaves) => Habit { length: 0.07, width: 0.55, cover: 6., lift: 32., bend: 40., hugs: false, rows: false, roof: None, lean: 0.8, way: down, vary: 1. },
        Some(Kind::Straw) => Habit { length: 0.14, width: 0.3, cover: 12., lift: 9., bend: 8., hugs: true, rows: false, roof: Some(0.2), lean: 1., way: down, vary: 0.5 },
        None => Habit { length: 0.06, width: 1., cover: 3., lift: 15., bend: 0., hugs: false, rows: false, roof: None, lean: 0.3, way: back, vary: 0.4 },
    }
}

pub(super) struct Plan {
    coat: Coat,
    habit: Habit,
    blade: Blade,
    /// The length and width of a shape of the recipe.
    own: Option<[f64; 2]>,
    pub ways: Vec<Way>,
    paints: Vec<u32>,
}
impl Plan {
    pub fn new(coat: &Coat, shapes: &Shapes) -> Result<Self> {
        let kind = coat.kind.filter(|_| coat.piece.is_none());
        let habit = habit(kind);
        let made = shapes.piece.as_deref().map(|s| {
            Blade::from(s).ok_or_else(|| Fault::new("coat_piece", "A piece of a coat needs a length and a width.").fix("Lay the shape flat, with its front as the tip."))
        });
        let (blade, own) = match (made, kind) {
            (Some(made), _) => made.map(|(b, size)| (b, Some(size)))?,
            (None, Some(kind)) => (Blade::of(kind), None),
            (None, None) => return Err(Fault::new("coat_kind", "A coat needs a kind or a piece.").fix("coat: \"fur\"")),
        };
        for w in &coat.flow {
            if DVec3::from_array(w.way).try_normalize().is_none() {
                return Err(Fault::new("no_direction", format!("The coat's direction {:?} has none.", w.way)).fix("flow: \"back\""));
            }
        }
        let ways = if coat.along { vec![] } else if coat.flow.is_empty() { vec![Way { at: None, way: habit.way }] } else { coat.flow.clone() };
        let paints = shapes.piece.iter().flat_map(|s| &s.surfaces).map(|s| s.material.unwrap_or(u32::MAX)).collect();
        Ok(Self { coat: coat.clone(), habit, blade, own, ways, paints })
    }
    /// The one direction of the whole coat, if it has only one.
    fn one(&self) -> Option<DVec3> {
        (self.ways.len() == 1 && self.ways[0].at.is_none()).then(|| DVec3::from_array(self.ways[0].way).normalize_or_zero())
    }
    /// Where a roof has its underside, which stays bare unless the recipe names
    /// the places.
    pub fn under(&self) -> Option<DVec3> {
        self.one().filter(|_| self.habit.roof.is_some() && self.coat.on.is_empty())
    }
}

/// Two digits are enough for a size that nobody asked for.
fn round(x: f64) -> f64 {
    let digit = libm::pow(10., libm::floor(libm::log10(x.max(1e-9))) - 1.);
    (x / digit).round() * digit
}

pub(super) fn lay(coat: &Coat, ground: &Ground, field: &Field, flow: &Flow, plan: &Plan) -> Result<Pelt> {
    let (habit, blade) = (&plan.habit, &plan.blade);
    let length = coat.length.unwrap_or_else(|| plan.own.map_or_else(|| round(habit.length * field.area.sqrt()), |o| o[0]));
    let width = coat.width.unwrap_or_else(|| plan.own.map_or(habit.width, |o| o[1] / o[0]) * length);
    let cover = coat.cover.unwrap_or(habit.cover);
    let most = coat.triangles.unwrap_or(BUDGET);
    let wanted = cover * field.area / (length * width);
    // A few are left for the gaps.
    let fits = (most / blade.triangles.len()) as f64 * 0.95;
    if fits < 1. {
        return Err(Fault::new("coat_budget", format!("One piece has {} triangles, and the coat may have {most}.", blade.triangles.len())).fix("Make the piece simpler with `.reduce(60)`."));
    }
    // Somewhat wider pieces cover as much. Much wider ones are no longer what
    // the recipe asked for.
    if wanted > fits * if coat.triangles.is_some() { 3. } else { 1.5 } {
        let all = (wanted * blade.triangles.len() as f64 / 950.).ceil() as usize * 1000;
        let longer = format!("length: {}", round(length * (wanted / fits).sqrt() * 1.1));
        return Err(Fault::new("coat_budget", format!("The {} would take {wanted:.0} pieces of {} triangles, and the coat may have {most} triangles.", coat.name(), blade.triangles.len()))
            .fix(if all <= MOST { format!("triangles: {all}, or {longer}") } else { longer }));
    }
    // Fewer pieces are wider, so that they still cover the body.
    let grown = (wanted / fits).max(1.);
    let width = width * grown;
    let count = (wanted / grown).round().max(1.) as usize;
    let seed = u64::from(coat.seed.unwrap_or(1));
    let one = plan.one();
    let roof = one.filter(|_| habit.roof.is_some()).map(|way| Roof::new(ground, way));
    let size = [length, width];
    let dice = |i: usize| Dice::new(seed << 32 ^ i as u64);
    // They come last, so that every other piece keeps its place in the dice.
    let caps = roof.as_ref().map_or_else(Vec::new, |r| caps(ground, field, plan, r, size, length / cover, dice));
    let fits = (fits - caps.len() as f64).max(1.);
    let mut seats: Vec<Seat> = match one.filter(|_| habit.rows) {
        Some(way) => {
            // As a roof is covered: each row leaves its share of the one below
            // in sight.
            let rows = |more: f64| -> Vec<Seat> {
                let (row, wide) = (length / cover * more, width * 0.97 * more);
                let even = |t: u32| roof.as_ref().is_some_and(|r| r.even(t));
                let mut list: Vec<Seat> = field.rows(way, row, wide).into_iter().filter(|r| !even(r.triangle)).map(|r| Seat::on(ground, r)).collect();
                if let Some(r) = &roof {
                    list.extend(r.courses(ground, field, [length, wide], row, habit.roof.unwrap_or(0.) * length));
                }
                list
            };
            let mut list = rows(1.);
            if list.len() > (fits as usize).max(1) {
                list = rows((list.len() as f64 / fits).sqrt() * 1.02);
                list.truncate(fits as usize);
            }
            list
        }
        None => field.even(count.min(fits as usize).max(1), seed).into_iter().map(|r| Seat::on(ground, r)).collect(),
    };
    if seats.is_empty() {
        seats = field.even(count.max(1), seed).into_iter().map(|r| Seat::on(ground, r)).collect();
    }
    let trim = |s: Seat| match &roof {
        Some(r) => r.trim(s, length, habit.roof.unwrap_or(0.) * length),
        None => Some(s),
    };
    let seats: Vec<Seat> = seats.into_iter().filter_map(trim).collect();
    let n = blade.points.len();
    let make = |i: usize, s: &Seat| piece(ground, flow, plan, s, roof.as_ref(), size, dice(i));
    let mut laid: Vec<Laid> = seats.par_iter().enumerate().map(|(i, s)| make(i, s)).collect();
    let tops: Vec<Root> = caps.iter().map(|c| c.0).collect();
    laid.extend(caps.into_iter().map(|c| c.1));
    let mut roots: Vec<Root> = seats.iter().map(|s| s.root).chain(tops).collect();
    // Where tips part, as on a crown, they leave a bald spot.
    let mut spots = gaps::spots(field, laid.len());
    if let (Some(r), true) = (&roof, habit.rows) {
        // Rows that were counted from the eave leave none.
        spots.retain(|s| !r.even(s.triangle));
    }
    for _ in 0..TURNS {
        let more = gaps::fill(ground, field, flow, blade, &laid, size, cover, most / blade.triangles.len(), &mut spots);
        let more: Vec<Seat> = more.into_iter().filter_map(|(r, way)| trim(Seat { way: Some(way), ..Seat::on(ground, r) })).collect();
        let from = laid.len();
        laid.par_extend(more.par_iter().enumerate().map(|(i, s)| make(from + i, s)));
        roots.extend(more.iter().map(|s| s.root));
    }
    let mut out = Pelt {
        coat: coat.clone(),
        size: [length, width],
        blade: Arc::new(blade.clone()),
        paints: plan.paints.clone(),
        looks: Vec::with_capacity(laid.len()),
        under: Vec::with_capacity(laid.len() * blade.columns),
        bright: Vec::with_capacity(laid.len()),
        points: Vec::with_capacity(laid.len() * n),
        normals: Vec::with_capacity(laid.len() * n),
        roots,
    };
    for l in laid {
        out.looks.push(l.look);
        out.bright.push(l.bright);
        out.under.extend(l.under);
        out.points.extend(l.points);
        out.normals.extend(l.normals);
    }
    Ok(out)
}

pub(super) struct Laid {
    look: u8,
    bright: f32,
    under: Vec<Root>,
    /// Where the middle of the piece runs over the body, and to its right.
    pub spine: Vec<[DVec3; 2]>,
    points: Vec<DVec3>,
    normals: Vec<DVec3>,
}
/// Where a piece begins, and how much of it there is.
#[derive(Clone, Copy)]
pub(super) struct Seat {
    pub root: Root,
    pub start: DVec3,
    pub normal: DVec3,
    /// Goes before the flow.
    pub way: Option<DVec3>,
    /// Of its length and width.
    pub share: [f64; 2],
    /// The face of a roof that it ends with, and how far that goes on.
    pub face: Option<(u32, f64)>,
}
impl Seat {
    pub fn on(ground: &Ground, root: Root) -> Self {
        Self { root, start: ground.point(&root), normal: ground.normal(&root), way: None, share: [1.; 2], face: None }
    }
}
/// The middle of a piece at one of its rows.
struct Rib {
    at: DVec3,
    /// To the right, out and toward the tip.
    frame: DMat3,
    /// The surface's own normal.
    out: DVec3,
    /// How the body rises to the sides: height is `a u + b u²` at `u` widths.
    side: [f64; 2],
    /// How far it may go to the left and right.
    room: [f64; 2],
}
const FREE: [f64; 2] = [f64::NEG_INFINITY, f64::INFINITY];
/// What the dice say about one piece as a whole.
struct Skin {
    look: u8,
    bright: f32,
    under: Vec<Root>,
}

fn piece(ground: &Ground, flow: &Flow, plan: &Plan, seat: &Seat, roof: Option<&Roof>, size: [f64; 2], mut dice: Dice) -> Laid {
    let (habit, blade) = (&plan.habit, &plan.blade);
    let vary = plan.coat.vary.unwrap_or(habit.vary);
    let mut other = |by: f64| f64::from(dice.about(1.)) * by * vary;
    let calm = if habit.rows { 0.25 } else { 1. };
    let scale = 1. + other(0.25) * calm;
    let [length, width] = [(size[0] * scale).min(if seat.share[0] < 1. { size[0] * seat.share[0] } else { f64::INFINITY }), size[1] * seat.share[1] * (1. + other(0.2) * calm)];
    let yaw = other(0.6) * calm;
    let roll = other(0.22) * calm;
    let lift = plan.coat.lift.unwrap_or(habit.lift).to_radians() * (1. + other(0.5) * calm) + other(0.015);
    let bend = plan.coat.bend.unwrap_or(habit.bend).to_radians() * (1. + other(0.3));
    let bright = (1. + other(0.22)) as f32;
    let look = (dice.next() % (2 * ACROSS * ACROSS) as u64) as u8;

    let (root, start, mut n) = (&seat.root, seat.start, seat.normal);
    let mut d = seat.way.unwrap_or_else(|| flow.at(ground, root, n));
    let turned = |d: DVec3, n: DVec3, by: f64| d * libm::cos(by) + d.cross(n) * libm::sin(by);
    // Before it is turned: a line that is not level could pass over a gable.
    let first = [d.cross(n), n, d];
    d = turned(d, n, yaw);
    // Walk over the body from row to row, and rise from it by the angle there.
    let mut ribs: Vec<Rib> = vec![];
    // The root sits a little below the surface, so no gap shows under it.
    let (mut at, mut high, mut off) = (start, -0.03 * length, false);
    for (k, &t) in blade.rows.iter().enumerate() {
        if k > 0 {
            let step = (t - blade.rows[k - 1]) * length;
            let angle = lift - bend * (t + blade.rows[k - 1]) / 2.;
            let next = at + d * step * libm::cos(angle);
            high += step * libm::sin(angle);
            let near = if habit.hugs && !off { ground.nearest(next) } else { None };
            // Beyond an edge there is nothing to follow, so it goes straight on.
            let same = |r: &Root| roof.zip(seat.face).is_none_or(|(roof, f)| roof.face(r.triangle) == f.0);
            match near.filter(|(r, p)| p.distance(next) < 0.6 * step && same(r)) {
                Some((r, p)) => {
                    (at, n) = (p, ground.normal(&r));
                    d = (d - n * d.dot(n)).normalize_or(d);
                }
                None => {
                    off |= habit.hugs;
                    at = next;
                }
            }
        }
        let angle = lift - bend * t;
        let (s, c) = (libm::sin(angle), libm::cos(angle));
        let along = d * c + n * s;
        let right = (d.cross(n) + n * roll).normalize_or(d.cross(n));
        let mut side = [0.; 2];
        if habit.hugs && !off && blade.picture.is_some() {
            let rise = |u: f64| {
                let p = at + right * u * width;
                ground.nearest(p).map_or(0., |(_, q)| (q - p).dot(n)).clamp(-0.4 * width, 0.4 * width)
            };
            let [l, r] = [rise(-0.5), rise(0.5)];
            side = [r - l, 2. * (l + r)];
        }
        let room = match (roof, seat.face) {
            (Some(r), Some((face, far))) => {
                // Just inside the face, where its sides can be seen.
                let least = 1e-3 * length;
                let p = start + first[2] * (t * length).min(far - least).max(least);
                // From where the turned piece runs, and along its own side.
                let (off, lean) = ((at - p).dot(first[0]), right.dot(first[0]).max(0.3));
                r.span(face, p, first[0], first[1], 0.06 * size[0]).map(|x| (x - off) / lean)
            }
            _ => FREE,
        };
        ribs.push(Rib { at: at + n * high, frame: DMat3::from_cols(right, along.cross(-right).normalize_or(n), along), out: n, side, room });
    }
    let columns = blade.columns;
    let under = (0..columns).map(|c| {
        if columns == 1 {
            return *root;
        }
        // Hair has the colour of its own root, and a feather mostly one.
        let share = if plan.coat.kind == Some(Kind::Fur) { 1. } else { 0.6 };
        let u = (c as f64 / (columns - 1) as f64 - 0.5) * share;
        ground.nearest(start + first[0] * u * width).map_or(*root, |f| f.0)
    }).collect();
    close(blade, habit, &ribs, [length, width], Skin { look, bright, under })
}
/// The points of a piece between its ribs.
fn close(blade: &Blade, habit: &Habit, ribs: &[Rib], [length, width]: [f64; 2], skin: Skin) -> Laid {
    let Skin { look, bright, under } = skin;
    let spine = ribs.iter().map(|r| [r.at, r.frame.x_axis]).collect();
    let mut out = Laid { look, bright, under, spine, points: Vec::with_capacity(blade.points.len()), normals: Vec::with_capacity(blade.points.len()) };
    for p in &blade.points {
        let i = blade.rows.partition_point(|&r| r <= p.along).clamp(1, ribs.len() - 1);
        let (a, b) = (&ribs[i - 1], &ribs[i]);
        let f = ((p.along - blade.rows[i - 1]) / (blade.rows[i] - blade.rows[i - 1])).clamp(0., 1.);
        let lay = |r: &Rib| {
            let aside = (p.across * width).clamp(r.room[0], r.room[1]);
            let u = aside / width;
            r.at + r.frame * DVec3::new(aside, p.up * length, 0.) + r.out * (r.side[0] * u + r.side[1] * u * u)
        };
        out.points.push(lay(a).lerp(lay(b), f));
        let turn = |r: &Rib| {
            let slope = (r.side[0] + 2. * r.side[1] * p.across) / width;
            (r.frame * p.normal - r.frame.x_axis * slope * p.normal.y).normalize_or(r.out)
        };
        let (own, out_) = (turn(a).lerp(turn(b), f), a.out.lerp(b.out, f));
        // Only what faces outward takes light as the body does.
        let lean = habit.lean * own.dot(out_).max(0.);
        out.normals.push((own + out_ * lean).normalize_or(out_));
    }
    out
}

/// How high the pieces lie that a ridge piece has to cover, in lengths.
const PILE: [f64; 2] = [0.03, 0.1];

/// The pieces over the ridges. Stiff ones run along the ridge in pairs, one on
/// each side, and what bends goes over it, from one side and from the other.
fn caps(ground: &Ground, field: &Field, plan: &Plan, roof: &Roof, [length, width]: [f64; 2], row: f64, dice: impl Fn(usize) -> Dice) -> Vec<(Root, Laid)> {
    let (habit, blade) = (&plan.habit, &plan.blade);
    let vary = plan.coat.vary.unwrap_or(habit.vary);
    let mut out = vec![];
    for line in &roof.ridges {
        let long = roof::long(line);
        // Pieces overlap down a hip as they do on the roof.
        let turned = (line[line.len() - 1].ends[1] - line[0].ends[0]).dot(roof.way) < 0.;
        let place = |s: f64| {
            let (p, way, sides) = roof::along(line, if turned { long - s } else { s }.clamp(0., long));
            (p, if turned { -way } else { way }, sides)
        };
        let step = if habit.hugs { width * 0.3 } else { row };
        let one = length.min(long);
        let run = if habit.hugs { (long - width).max(0.) } else { long - one };
        let count = (run / step).ceil() as usize;
        for k in 0..=count {
            let from = if count == 0 { 0. } else { run * k as f64 / count as f64 };
            for j in 0..2 {
                if habit.hugs && k % 2 != j {
                    continue;
                }
                let mut dice = dice((1 << 31) + out.len());
                let mut other = |by: f64| f64::from(dice.about(1.)) * by * vary;
                let bright = (1. + other(0.22)) as f32;
                let jitter = other(0.2);
                let look = (dice.next() % (2 * ACROSS * ACROSS) as u64) as u8;
                let middle = from + if habit.hugs { width.min(long) / 2. } else { one / 2. };
                let (p, _, sides) = place(middle);
                let side = sides[j];
                let (_, at) = ground.nearest(p + side.into * 0.2 * width).unwrap_or((Root::default(), p));
                let root = ground.root(side.triangle, at);
                if sides.iter().any(|s| !field.holds(&ground.root(s.triangle, p), p + s.into * 0.02 * width)) {
                    continue;
                }
                let up = (sides[0].normal + sides[1].normal).normalize_or(side.normal);
                // Where both sides meet that lie so high over the faces.
                let over = |p: DVec3, high: f64| p + up * high / up.dot(side.normal).max(0.2);
                let rib = |at: DVec3, along: DVec3, n: DVec3| {
                    let right = along.cross(n).normalize_or(n.any_orthonormal_vector());
                    Rib { at, frame: DMat3::from_cols(right, along.cross(-right).normalize_or(n), along), out: n, side: [0.; 2], room: FREE }
                };
                let (ribs, size) = if habit.hugs {
                    let other = sides[1 - j];
                    let reach = length * (1. + jitter);
                    let (a, b) = (0.38 * reach, 0.5 * reach);
                    let high = PILE[1] * length;
                    let ribs = vec![
                        rib(p + side.into * a + side.normal * high * 0.8, -side.into, side.normal),
                        rib(over(p, high * 1.2), (other.into - side.into).normalize_or(other.into), up),
                        rib(p + other.into * b + other.normal * high * 1.1, other.into, other.normal),
                    ];
                    (ribs, [reach, width])
                } else {
                    let lift = libm::sin(plan.coat.lift.unwrap_or(habit.lift).to_radians());
                    let rim = blade.points.iter().map(|p| p.up).fold(0., f64::max);
                    let wide = width.max(1.4 * row);
                    let ribs = blade.rows.iter().map(|&t| {
                        let (p, way, sides) = place(from + t * one);
                        let (n, into) = (sides[j].normal, sides[j].into);
                        let high = (PILE[0] + t * lift) * length;
                        // Its upper edge ends where the two tops meet.
                        let top = over(p, high + rim * one) - p;
                        rib(p + n * high + into * (top.dot(into) + wide / 2.), way, n)
                    }).collect();
                    (ribs, [one, wide])
                };
                let laid = close(blade, habit, &ribs, size, Skin { look, bright, under: vec![root; blade.columns] });
                out.push((root, laid));
            }
        }
    }
    out
}
