//! Local avoidance between held navigate intents. Every agent reads the same
//! frozen positions, accepted velocities and wishes, so the result does not
//! depend on the order in which followers are visited. Each neighbour forbids
//! one half-plane of velocities for the next `horizon` seconds. The chosen
//! velocity is the permitted one closest to the route's wish.
//!
//! The arithmetic uses f32 addition, multiplication, division and square
//! root only. Those are exact IEEE operations on native and WebAssembly.
//! The battle kit's centimetre formation solver and the crowds plugin keep
//! their own members. Their bodies enter here as neighbours that do not
//! cooperate, so a follower takes the whole correction around them.
use super::*;
use bake::Layer;

/// Ticks of little progress under pressure before the lower rank gives way.
const STALL: u8 = 24;
const GIVE: u16 = 150;
pub(super) const LOOSE: u8 = 45;
const EPS: f32 = 0.0001;
/// Unit headings every 22.5 degrees in the first quadrant, as literals.
const COMPASS: [[f32; 2]; 4] = [
    [1., 0.],
    [0.9238795, 0.38268343],
    [0.70710677, 0.70710677],
    [0.38268343, 0.9238795],
];

/// Per-follower steering memory. It is part of the snapshot because a
/// yielding agent must keep yielding after a restore.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Steer {
    /// Horizontal displacement requested on the previous tick, in metres.
    pub sent: [f32; 2],
    pub stall: u8,
    pub give: u16,
    /// Ticks left in which waypoints are passed by cell, not by centre.
    pub loose: u8,
    pub pressed: bool,
    /// Another round body is within arm's reach.
    pub crowded: bool,
    pub neighbors: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearest: Option<String>,
    #[serde(skip)]
    pub free: bool,
}
impl Steer {
    pub fn is_idle(&self) -> bool {
        Self {
            free: false,
            ..self.clone()
        } == Self::default()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Mover<'a> {
    pub id: &'a str,
    pub at: Vec2,
    /// Foot and crown elevation. Agents on other floors do not interact.
    pub span: [f32; 2],
    pub radius: f32,
    /// Accepted horizontal motion of the previous tick in m/s.
    pub velocity: Vec2,
    /// Intended motion of this tick in m/s.
    pub wish: Vec2,
    pub priority: f32,
    pub layer: u32,
    pub mask: u32,
    /// A follower that takes its share of a correction.
    pub steer: bool,
    pub give: bool,
}
impl<'a> Mover<'a> {
    fn outranks(&self, other: &Self) -> bool {
        self.priority > other.priority || self.priority == other.priority && self.id < other.id
    }
    /// A capsule or sphere that moves under some other owner: a player, a
    /// crowd member or a dynamic prop. Boxes and decks stay with the planner.
    pub fn other(mesh: &Mesh, id: &'a str, body: &world::Body, pose: &world::physics::Pose) -> Option<Self> {
        if !pose.enabled || body.sensor || body.kind == BodyKind::Static {
            return None;
        }
        let (radius, half) = match body.shape {
            Shape::Capsule {
                radius,
                half_height,
            } => (radius, radius + half_height),
            Shape::Sphere { radius } => (radius, radius),
            _ => return None,
        };
        if mesh.fixed.contains_key(id) {
            return None;
        }
        let moved = pose
            .movement
            .as_ref()
            .map(|m| m.displacement.map(|x| x * world::HZ as f32))
            .unwrap_or(pose.velocity);
        let velocity = vec2(moved[0], moved[2]);
        let [x, y, z] = pose.translation;
        Some(Self {
            id,
            at: vec2(x, z),
            span: [y - half, y + half],
            radius,
            velocity,
            wish: velocity,
            priority: f32::MAX,
            layer: body.layer,
            mask: body.mask,
            steer: false,
            give: false,
        })
    }
}

#[derive(Clone, Copy)]
struct Line {
    point: Vec2,
    normal: Vec2,
}
impl Line {
    fn depth(&self, v: Vec2) -> f32 {
        (v - self.point).dot(self.normal)
    }
}

/// The smallest change of the relative velocity that leaves the region
/// leading to contact within `horizon`, and the outward normal there.
fn escape(offset: Vec2, relative: Vec2, reach: f32, horizon: f32, flip: bool) -> (Vec2, Vec2) {
    let dist2 = offset.length_squared();
    let tie = if flip { vec2(-1., 0.) } else { vec2(1., 0.) };
    if dist2 <= reach * reach {
        // Already touching. Separate within one tick.
        let rate = world::HZ as f32;
        let w = relative - offset * rate;
        let len = w.length();
        let normal = if len > EPS { w / len } else { tie };
        return (normal * (reach * rate - len), normal);
    }
    let w = relative - offset / horizon;
    let along = w.dot(offset);
    if along < 0. && along * along > reach * reach * w.length_squared() {
        // Closest to the rounded front of the region.
        let len = w.length();
        let normal = w / len;
        return (normal * (reach / horizon - len), normal);
    }
    let leg = (dist2 - reach * reach).sqrt();
    // Both agents of a mirrored pair take the same hand, so they pass.
    let cross = offset.x * w.y - offset.y * w.x;
    let (side, normal) = if cross >= 0. {
        let side = vec2(
            offset.x * leg - offset.y * reach,
            offset.x * reach + offset.y * leg,
        ) / dist2;
        (side, vec2(-side.y, side.x))
    } else {
        let side = vec2(
            offset.x * leg + offset.y * reach,
            -offset.x * reach + offset.y * leg,
        ) / dist2;
        (side, vec2(side.y, -side.x))
    };
    (side * relative.dot(side) - relative, normal)
}

/// Exact optimum for a handful of half-planes inside the speed disc: the
/// wish, its projection on one line, a corner of two lines or a point where
/// a line leaves the disc. Candidates are visited in a fixed order.
fn choose(lines: &[Line], wish: Vec2, speed: f32, allowed: &dyn Fn(Vec2) -> bool) -> Vec2 {
    let worst = |v: Vec2| lines.iter().map(|l| -l.depth(v)).fold(0f32, f32::max);
    let inside = |v: Vec2| v.length_squared() <= (speed + EPS) * (speed + EPS);
    if inside(wish) && worst(wish) <= EPS && allowed(wish) {
        return wish;
    }
    let mut options = Vec::with_capacity(4 + lines.len() * (lines.len() + 5) / 2);
    for (i, a) in lines.iter().enumerate() {
        let along = vec2(a.normal.y, -a.normal.x);
        options.push(wish + a.normal * (a.point - wish).dot(a.normal));
        for b in &lines[i + 1..] {
            let turn = along.dot(b.normal);
            if turn.abs() > 0.000001 {
                options.push(a.point + along * ((b.point - a.point).dot(b.normal) / turn));
            }
        }
        let mid = a.point.dot(along);
        let reach = mid * mid - (a.point.length_squared() - speed * speed);
        if reach >= 0. {
            let root = reach.sqrt();
            options.push(a.point + along * (-mid + root));
            options.push(a.point + along * (-mid - root));
        }
    }
    // A wall or a ledge can rule out every geometric optimum. Fixed
    // headings give a walker a way to back out of a doorway.
    for [x, y] in COMPASS {
        for [x, y] in [[x, y], [y, -x], [-x, -y], [-y, x]] {
            options.push(vec2(x, y) * speed);
            options.push(vec2(x, y) * (speed * 0.5));
        }
    }
    options.push(wish * 0.5);
    options.push(Vec2::ZERO);
    let mut best: Option<(f32, f32, Vec2)> = None;
    for v in options {
        if !v.is_finite() || !inside(v) || !allowed(v) {
            continue;
        }
        // Prefer a velocity that meets every constraint. Otherwise take the
        // least violation, which slows a crowd down before it overlaps.
        let score = (worst(v) - EPS).max(0.);
        let far = (v - wish).length_squared();
        if best.is_none_or(|(s, d, _)| score < s || score == s && far < d) {
            best = Some((score, far, v));
        }
    }
    best.map_or(Vec2::ZERO, |b| b.2)
}

/// Which movers may be in reach of which. A cell is as wide as the furthest two of them can
/// matter to each other, so the nine cells around one hold all its neighbours. The few that are
/// much wider than a person are looked at every time.
pub(super) struct Grid {
    cell: f64,
    /// By cell, then by number.
    cells: Vec<([i64; 2], usize)>,
    wide: Vec<usize>,
}
impl Grid {
    const WIDE: f32 = 1.5;
    pub fn new(movers: &[Mover], range: f32) -> Self {
        let mut grid = Self {
            // A little more than the reach, which is compared after rounding.
            cell: f64::from(range + 2. * Self::WIDE) * 1.001,
            cells: Vec::with_capacity(movers.len()),
            wide: vec![],
        };
        for (i, m) in movers.iter().enumerate() {
            if m.radius <= Self::WIDE {
                grid.cells.push((grid.cell_of(m.at), i));
            } else {
                grid.wide.push(i);
            }
        }
        grid.cells.sort_unstable();
        grid
    }
    fn cell_of(&self, at: Vec2) -> [i64; 2] {
        [at.x, at.y].map(|v| (f64::from(v) / self.cell).floor() as i64)
    }
    /// Every mover in reach of `a`, and others.
    fn around(&self, a: &Mover, mut visit: impl FnMut(usize)) {
        if a.radius > Self::WIDE {
            self.cells.iter().for_each(|c| visit(c.1));
        } else {
            let [x, z] = self.cell_of(a.at);
            for x in x.saturating_sub(1)..=x.saturating_add(1) {
                let from = [x, z.saturating_sub(1)];
                let to = [x, z.saturating_add(1)];
                let first = self.cells.partition_point(|c| c.0 < from);
                self.cells[first..].iter().take_while(|c| c.0 <= to).for_each(|c| visit(c.1));
            }
        }
        self.wide.iter().for_each(|i| visit(*i));
    }
}

pub(super) struct Outcome {
    pub velocity: Vec2,
    pub neighbors: u8,
    pub nearest: Option<usize>,
    /// The wish itself was not permitted.
    pub pressed: bool,
    /// A cooperating neighbour of higher rank is within arm's reach.
    pub outranked: bool,
    pub crowded: bool,
}

pub(super) fn solve(
    me: usize,
    movers: &[Mover],
    grid: &Grid,
    c: &Avoidance,
    speed: f32,
    allowed: &dyn Fn(Vec2) -> bool,
) -> Outcome {
    let a = &movers[me];
    let mut near = Vec::<(f32, usize)>::new();
    grid.around(a, |j| {
        let b = &movers[j];
        if j == me
            || a.span[0] > b.span[1]
            || b.span[0] > a.span[1]
            || a.mask & b.layer == 0
            || b.mask & a.layer == 0
        {
            return;
        }
        let reach = c.range + a.radius + b.radius;
        let gap = (b.at - a.at).length_squared();
        if gap <= reach * reach {
            near.push((gap, j));
        }
    });
    near.sort_by(|x, y| {
        x.0.total_cmp(&y.0)
            .then_with(|| movers[x.1].id.cmp(&movers[y.1].id))
    });
    near.truncate(c.neighbors);
    let mut lines = Vec::with_capacity(near.len());
    let mut limits = Vec::with_capacity(near.len());
    let mut outranked = false;
    let mut crowded = false;
    let rate = world::HZ as f32;
    for &(gap, j) in &near {
        let b = &movers[j];
        let reach = a.radius + b.radius;
        let close = gap <= (reach + 0.6) * (reach + 0.6);
        crowded |= close;
        // Both bodies move in the same solver step. Each may close at most
        // its part of the remaining gap, so neither steps into the other.
        let centres = gap.sqrt();
        if centres > EPS {
            let toward = (b.at - a.at) / centres;
            let room = (centres - reach).max(0.) * rate;
            limits.push((
                toward,
                if b.steer {
                    room * 0.5
                } else {
                    (room + b.velocity.dot(toward).min(0.)).max(0.)
                },
            ));
        }
        // A yielding neighbour clears the way by itself.
        if b.steer && b.give && a.outranks(b) {
            continue;
        }
        let (other, share) = if !b.steer {
            (b.velocity, 1.)
        } else if a.give && b.outranks(a) {
            (b.wish, 1.)
        } else {
            (b.velocity, b.priority / (a.priority + b.priority))
        };
        outranked |= b.steer && close && b.outranks(a);
        let (change, normal) = escape(b.at - a.at, a.velocity - other, reach, c.horizon, a.id > b.id);
        lines.push(Line {
            point: a.velocity + change * share,
            normal,
        });
    }
    let clear = |v: Vec2| limits.iter().all(|(n, most)| v.dot(*n) <= most + EPS) && allowed(v);
    let velocity = choose(&lines, a.wish, speed, &clear);
    Outcome {
        velocity,
        neighbors: near.len() as u8,
        nearest: near.first().map(|n| n.1),
        pressed: velocity != a.wish,
        outranked,
        crowded,
    }
}

impl Steer {
    /// Advance the stall and yield clocks from the frozen frame.
    pub fn settle(&mut self, out: &Outcome, moved: f32, wish: f32) {
        let slow = wish > 0.0005 && moved < 0.25 * wish;
        self.give = self.give.saturating_sub(1);
        if out.pressed && slow {
            self.stall = self.stall.saturating_add(1);
        } else {
            self.stall = self.stall.saturating_sub(2);
        }
        if self.stall >= STALL && out.outranked {
            self.give = GIVE;
            self.stall = 0;
        }
        self.loose = if out.pressed {
            LOOSE
        } else {
            self.loose.saturating_sub(1)
        };
        self.pressed = out.pressed;
        self.crowded = out.crowded;
        self.neighbors = out.neighbors;
    }
}

/// A steered step may enter the cell it is in or a directly joined one.
/// It never leaves the baked surface or crosses a gap between floors.
pub(super) fn onto(layer: &Layer, here: Cell, at: Point, step: Vec2) -> bool {
    let Some(next) = layer.pick([at[0] + step.x, at[1], at[2] + step.y]) else {
        return false;
    };
    next == here
        || layer.spans[here as usize]
            .edges
            .iter()
            .any(|e| e.to == next && e.link.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(point: [f32; 2], normal: [f32; 2]) -> Line {
        Line {
            point: point.into(),
            normal: Vec2::from(normal).normalize(),
        }
    }
    #[test]
    fn the_closest_permitted_velocity_is_exact_and_ordered() {
        let free = |_: Vec2| true;
        let wish = vec2(1., 0.);
        assert_eq!(choose(&[], wish, 2., &free), wish);
        // One wall ahead: slide along it.
        let v = choose(&[line([0.5, 0.], [-1., 0.])], wish, 2., &free);
        assert!((v - vec2(0.5, 0.)).length() < 0.0001, "{v}");
        // A corner: the meeting point of both lines.
        let v = choose(
            &[line([0.5, 0.], [-1., 0.]), line([0., -0.25], [0., -1.])],
            vec2(1., 1.),
            2.,
            &free,
        );
        assert!((v - vec2(0.5, -0.25)).length() < 0.0001, "{v}");
        // Contradictory constraints still produce a bounded answer.
        let v = choose(
            &[line([1., 0.], [1., 0.]), line([-1., 0.], [-1., 0.])],
            wish,
            0.5,
            &free,
        );
        assert!(v.length() <= 0.5001);
        // A rejected region falls back to a slower permitted candidate.
        let v = choose(&[], wish, 2., &|v: Vec2| v.x < 0.75);
        assert_eq!(v, vec2(0.5, 0.));
    }
    #[test]
    fn the_grid_holds_every_mover_in_reach() {
        let mut seed = 7u32;
        let mut random = |span: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32 / 16777216. - 0.5) * span
        };
        for (range, span) in [(0.25, 3.), (3., 20.), (3., 100000.), (20., 60.)] {
            let ids: Vec<_> = (0..200).map(|i| format!("m{i}")).collect();
            let movers = (0..200)
                .map(|i| Mover {
                    id: &ids[i],
                    // Some stand exactly on the edge of a cell.
                    at: if i % 5 == 0 {
                        vec2((i / 5 % 6) as f32 - 3., (i / 30) as f32 - 3.) * (range + 3.)
                    } else {
                        vec2(random(span), random(span))
                    },
                    span: [0., 1.8],
                    radius: [0.3, 1.5, 0.05, 6.][i % 4],
                    velocity: Vec2::ZERO,
                    wish: Vec2::ZERO,
                    priority: 1.,
                    layer: 1,
                    mask: 1,
                    steer: true,
                    give: false,
                })
                .collect::<Vec<_>>();
            let grid = Grid::new(&movers, range);
            for a in &movers {
                let mut found = vec![];
                grid.around(a, |j| found.push(j));
                found.sort_unstable();
                assert!(found.windows(2).all(|w| w[0] != w[1]));
                for (j, b) in movers.iter().enumerate() {
                    let reach = range + a.radius + b.radius;
                    if (b.at - a.at).length_squared() <= reach * reach {
                        assert!(found.binary_search(&j).is_ok(), "{} {}", a.id, b.id);
                    }
                }
            }
        }
    }
    #[test]
    fn head_on_agents_choose_opposite_sides() {
        let mover = |id: &'static str, x: f32, vx: f32| Mover {
            id,
            at: vec2(x, 0.),
            span: [0., 1.8],
            radius: 0.3,
            velocity: vec2(vx, 0.),
            wish: vec2(vx, 0.),
            priority: 1.,
            layer: 1,
            mask: u32::MAX,
            steer: true,
            give: false,
        };
        let pair = [mover("a", -1., 1.5), mover("b", 1., -1.5)];
        let c = Avoidance::default();
        let grid = Grid::new(&pair, c.range);
        let a = solve(0, &pair, &grid, &c, 1.5, &|_| true);
        let b = solve(1, &pair, &grid, &c, 1.5, &|_| true);
        assert!(a.pressed && b.pressed);
        // Mirror images: both turn to their own same side and pass.
        assert!(a.velocity.y * b.velocity.y < 0., "{} {}", a.velocity, b.velocity);
        assert_eq!(a.velocity.x, -b.velocity.x);
    }
}
