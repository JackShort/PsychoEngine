//! Links that leave the floor. A jump is a ballistic arc. A drop walks off
//! an edge and falls. A climb or ladder rises above the lower landing and
//! steps onto the upper one. Each course is a fixed function of the tick
//! count, so the bake, the live check and the controller agree on it.
use super::*;
use bake::{Context, Layer};
use graph::Edge;

/// Clearance kept above the upper landing while crossing its edge, metres.
const LIFT: f32 = 0.05;
/// Slowest launch of a jump, m/s. It lifts the feet clear of the takeoff.
const LAUNCH: f32 = 2.;
/// A course that falls this far behind its schedule is abandoned, metres.
pub(super) const LAG: f32 = 0.75;
pub(super) const MAX_HOPS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Traversal {
    /// Longest generated jump between landings, metres. Zero generates none.
    pub jump_distance: f32,
    /// Highest landing above the takeoff that a generated jump may reach.
    pub jump_height: f32,
    /// Deepest generated drop, and the deepest landing below a jump.
    pub drop_height: f32,
    /// Highest generated climb.
    pub climb_height: f32,
    pub air_speed: f32,
    pub climb_speed: f32,
    pub gravity: f32,
    /// Extra path cost in metres per jump, per drop and per metre climbed.
    pub jump_cost: f32,
    pub drop_cost: f32,
    pub climb_cost: f32,
}
impl Default for Traversal {
    fn default() -> Self {
        Self {
            jump_distance: 0.,
            jump_height: 0.,
            drop_height: 0.,
            climb_height: 0.,
            air_speed: 4.,
            climb_speed: 1.5,
            gravity: 9.81,
            jump_cost: 1.,
            drop_cost: 0.5,
            climb_cost: 2.,
        }
    }
}
impl Traversal {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=12.).contains(&self.jump_distance)
            || !(0.0..=4.).contains(&self.jump_height)
            || !(0.0..=8.).contains(&self.drop_height)
            || !(0.0..=8.).contains(&self.climb_height)
            || !(0.5..=18.).contains(&self.air_speed)
            || !(0.1..=6.).contains(&self.climb_speed)
            || !(1.0..=60.).contains(&self.gravity)
            || [self.jump_cost, self.drop_cost, self.climb_cost]
                .iter()
                .any(|c| !(0.0..=1000.).contains(c))
        {
            return Err("traversal expects jumpDistance 0–12 m, jumpHeight 0–4 m, dropHeight and climbHeight 0–8 m, airSpeed 0.5–18 m/s, climbSpeed 0.1–6 m/s, gravity 1–60 m/s² and costs 0–1000 m".into());
        }
        Ok(())
    }
    pub(super) fn generates(&self) -> bool {
        self.jump_distance > 0. || self.drop_height > 0. || self.climb_height > 0.
    }
    fn penalty(&self, kind: Kind, a: Point, b: Point) -> f32 {
        match kind {
            Kind::Jump => self.jump_cost,
            Kind::Drop => self.drop_cost,
            _ => self.climb_cost * (a[1] - b[1]).abs(),
        }
    }
}

impl Kind {
    /// Executed as a timed course in place of a walk between two cells.
    pub fn hop(self) -> bool {
        matches!(self, Self::Jump | Self::Drop | Self::Climb | Self::Ladder)
    }
    pub(super) fn verb(self) -> &'static str {
        match self {
            Self::Jump => "jumping",
            Self::Drop => "dropping",
            _ => "climbing",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Self::Jump => "jump",
            Self::Drop => "drop",
            Self::Climb => "climb",
            _ => "ladder",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Form {
    /// Flight time in seconds and launch speed upward.
    Arc(f32, f32),
    /// Up the lower landing's column, then across at the top.
    Rise,
    /// Across at the top, then down at the climbing speed.
    Descend,
    /// Across at the top, then down under gravity.
    Fall,
}
/// Foot positions from `a` to `b`, one per tick.
#[derive(Clone, Copy, Debug)]
pub(super) struct Course {
    form: Form,
    a: Point,
    b: Point,
    first: u32,
    second: u32,
    gravity: f32,
}
fn count(length: f32, speed: f32) -> u32 {
    ((length * crate::HZ as f32 / speed).ceil() as u32).max(1)
}
impl Course {
    pub fn new(t: &Traversal, kind: Kind, a: Point, b: Point) -> std::result::Result<Self, &'static str> {
        let hz = crate::HZ as f32;
        let g = t.gravity;
        let rise = b[1] - a[1];
        let across = dist(a, b);
        let (form, first, second) = match kind {
            Kind::Jump => {
                // Land while descending, and leave the takeoff rising.
                let over = (2. * rise.max(0.) / g).sqrt() + 0.12;
                let off = (LAUNCH + (LAUNCH * LAUNCH + 2. * g * (-rise).max(0.)).sqrt()) / g;
                let time = (across / t.air_speed).max(over).max(off);
                let launch = rise / time + 0.5 * g * time;
                (Form::Arc(time, launch), (time * hz).ceil() as u32, 0)
            }
            Kind::Drop if rise < -0.01 => (
                Form::Fall,
                count(across, t.air_speed),
                ((2. * -rise / g).sqrt() * hz).ceil() as u32,
            ),
            Kind::Drop => return Err("dropRises"),
            Kind::Climb | Kind::Ladder if rise > 0.01 => (
                Form::Rise,
                count(rise + LIFT, t.climb_speed),
                count(across, t.climb_speed),
            ),
            Kind::Climb | Kind::Ladder if rise < -0.01 => (
                Form::Descend,
                count(across, t.climb_speed),
                count(-rise + LIFT, t.climb_speed),
            ),
            Kind::Climb | Kind::Ladder => return Err("levelClimb"),
            _ => return Err("notTraversal"),
        };
        Ok(Self {
            form,
            a,
            b,
            first,
            second,
            gravity: g,
        })
    }
    pub fn ticks(&self) -> u32 {
        self.first + self.second
    }
    /// The foot position scheduled `k` ticks after leaving `a`.
    pub fn at(&self, k: u32) -> Point {
        let (a, b) = (self.a, self.b);
        if k >= self.ticks() {
            return match self.form {
                Form::Rise => [b[0], b[1] + LIFT, b[2]],
                _ => b,
            };
        }
        let part = |i: u32, n: u32| i.min(n) as f32 / n.max(1) as f32;
        let flat = |u: f32, y: f32| [a[0] + (b[0] - a[0]) * u, y, a[2] + (b[2] - a[2]) * u];
        let late = k.saturating_sub(self.first);
        match self.form {
            Form::Arc(time, launch) => {
                let u = part(k, self.first);
                let s = time * u;
                flat(u, a[1] + launch * s - 0.5 * self.gravity * s * s)
            }
            Form::Rise => {
                let top = b[1] + LIFT;
                if k <= self.first {
                    [a[0], a[1] + (top - a[1]) * part(k, self.first), a[2]]
                } else {
                    flat(part(late, self.second), top)
                }
            }
            Form::Descend => {
                let top = a[1] + LIFT;
                if k <= self.first {
                    flat(part(k, self.first), a[1] + LIFT * part(k, self.first))
                } else {
                    [b[0], top + (b[1] - top) * part(late, self.second), b[2]]
                }
            }
            Form::Fall => {
                if k <= self.first {
                    flat(part(k, self.first), a[1])
                } else {
                    let s = late as f32 / crate::HZ as f32;
                    [b[0], (a[1] - 0.5 * self.gravity * s * s).max(b[1]), b[2]]
                }
            }
        }
    }
    /// The same course as straight pieces, for clearance sweeps and drawing.
    pub fn path(&self) -> Vec<Point> {
        let n = self.ticks();
        match self.form {
            Form::Arc(..) => {
                let pieces = n.clamp(2, 8);
                (0..=pieces).map(|i| self.at(n * i / pieces)).collect()
            }
            Form::Rise => vec![self.a, self.at(self.first), self.at(n), self.b],
            _ => vec![self.a, self.at(self.first), self.b],
        }
    }
    fn length(&self) -> f32 {
        self.path()
            .windows(2)
            .map(|w| (Vec3::from(w[1]) - Vec3::from(w[0])).length())
            .sum()
    }
}

/// One move with no step, snap or carry, so a body in the air stays there.
pub(super) fn controller(p: &Profile, displacement: Point) -> CharacterMove {
    CharacterMove {
        displacement,
        step_height: 0.,
        snap_distance: 0.,
        max_slope_degrees: p.max_slope_degrees,
        carry: false,
        ..Default::default()
    }
}
/// Free fall after an abandoned course, `k` ticks in.
pub(super) fn fall(p: &Profile, k: u32) -> CharacterMove {
    let hz = crate::HZ as f32;
    let drop = (p.traversal.gravity * (k as f32 - 0.5) / (hz * hz)).min(0.5);
    controller(p, [0., -drop, 0.])
}

impl Context<'_> {
    /// Clearance of one direction of a course against the static bake.
    pub(super) fn course(&self, p: &Profile, c: &Course) -> Result<Option<&'static str>> {
        let ground = self.ground && p.terrain && self.terrain.form != Landform::Void;
        for w in c.path().windows(2) {
            if ground {
                let pieces = (dist(w[0], w[1]) / 0.25).ceil().max(1.) as u32;
                for i in 1..pieces {
                    let q = Vec3::from(w[0]).lerp(Vec3::from(w[1]), i as f32 / pieces as f32);
                    if self.terrain.height(q.x, q.z) > q.y + 0.01 {
                        return Ok(Some("terrainClearance"));
                    }
                }
            }
            if !self.empty && bake::blocked(self.index, self.terrain, p, w[0], w[1], None)?.is_some() {
                return Ok(Some("staticClearance"));
            }
        }
        Ok(None)
    }
    pub(super) fn inspect_hop(
        &self,
        p: &Profile,
        link: &Link,
        a: Point,
        b: Point,
    ) -> Result<std::result::Result<u32, &'static str>> {
        let forward = match Course::new(&p.traversal, link.kind, a, b) {
            Ok(c) => c,
            Err(e) => return Ok(Err(e)),
        };
        if let Some(reason) = self.course(p, &forward)? {
            return Ok(Err(reason));
        }
        if link.bidirectional {
            match Course::new(&p.traversal, link.kind, b, a) {
                Ok(back) => {
                    if let Some(reason) = self.course(p, &back)? {
                        return Ok(Err(reason));
                    }
                }
                Err(e) => return Ok(Err(e)),
            }
        }
        Ok(Ok(cost(&p.traversal, link, &forward)))
    }
}
/// Never below the straight distance, which the search heuristic assumes.
fn cost(t: &Traversal, link: &Link, c: &Course) -> u32 {
    let extra = t.penalty(link.kind, c.a, c.b) + link.extra_cost;
    graph::mm(c.a, c.b).max((c.length() * 1000.).round() as u32).max(1) + (extra * 1000.).round() as u32
}

impl Layer {
    /// The authored or generated link behind an edge's link index.
    pub fn link<'a>(&'a self, config: &'a Config, index: u16) -> &'a Link {
        let i = index as usize;
        config.links.get(i).unwrap_or_else(|| &self.hops[i - config.links.len()])
    }
    fn joined_to(&self, from: Cell, column: usize) -> bool {
        self.spans[from as usize]
            .edges
            .iter()
            .any(|e| e.link.is_none() && self.spans[e.to as usize].column == column)
    }
    /// Offer a jump, a drop and a climb from every span whose walk ends at
    /// an edge, straight out along each grid axis to the nearest landing.
    pub(super) fn traverse(&mut self, c: &Context<'_>, config: &Config) -> Result<()> {
        if !self.profile.traversal.generates() {
            return Ok(());
        }
        for from in 0..self.spans.len() as Cell {
            if !self.offer(c, config, from)? {
                break;
            }
        }
        Ok(())
    }
    /// How many columns out a generated link can land, along one grid axis.
    pub(super) fn scan(&self, axis: usize) -> (i32, i32) {
        let pitch = self.grid.spacing[axis];
        let near = (1.5 / pitch).ceil().max(1.) as i32;
        (near, near.max((self.profile.traversal.jump_distance / pitch).floor() as i32))
    }
    /// Generate the links that start at one span. False once the table is full.
    pub(super) fn offer(&mut self, c: &Context<'_>, config: &Config, from: Cell) -> Result<bool> {
        let t = self.profile.traversal.clone();
        if !t.generates() || self.spans[from as usize].dead() {
            return Ok(true);
        }
        let step = self.profile.step_height + 0.004;
        let width = 2. * (self.profile.radius + self.profile.padding);
        let base = config.links.len();
        {
            let (column, a) = (self.spans[from as usize].column, self.spans[from as usize].at);
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let Some(next) = self.grid.offset(column, dx, dz) else {
                    continue;
                };
                if self.joined_to(from, next) {
                    continue;
                }
                let axis = if dx != 0 { 0 } else { 1 };
                let pitch = self.grid.spacing[axis];
                let (near, far) = self.scan(axis);
                let mut found = [false; 3];
                for k in 1..=far {
                    let Some(column) = self.grid.offset(column, dx * k, dz * k) else {
                        break;
                    };
                    // Highest landing first, the order the bake stored them.
                    for slot in 0..self.columns[column].len() {
                        let to = self.columns[column][slot];
                        let b = self.spans[to as usize].at;
                        let rise = b[1] - a[1];
                        let reach = k as f32 * pitch;
                        let leap = t.jump_distance > 0.
                            && reach <= t.jump_distance + 0.001
                            && rise <= t.jump_height.max(step)
                            && -rise <= t.drop_height.max(step);
                        let (which, kind) = if rise < -step && k <= near && -rise <= t.drop_height {
                            (0, Kind::Drop)
                        } else if rise > step && k <= near && rise <= t.climb_height {
                            (1, Kind::Climb)
                        } else if leap && (k > 1 || rise.abs() > step) {
                            (2, Kind::Jump)
                        } else {
                            continue;
                        };
                        if found[which] {
                            continue;
                        }
                        let link = generated(kind, from, to, a, b, width);
                        let Ok(cost) = c.inspect_hop(&self.profile, &link, a, b)? else {
                            self.stats.rejected += 1;
                            continue;
                        };
                        // A slot released by a rebake is used before a new one.
                        let slot = match self.spare.pop_first() {
                            Some(slot) => slot as usize,
                            None if self.hops.len() >= MAX_HOPS => {
                                self.stats.truncated = true;
                                return Ok(false);
                            }
                            None => {
                                self.hops.push(link.clone());
                                self.links.push(Ok([from, to]));
                                self.hops.len() - 1
                            }
                        };
                        found[which] = true;
                        self.hops[slot] = link;
                        self.links[base + slot] = Ok([from, to]);
                        self.spans[from as usize].edges.push(Edge {
                            to,
                            cost,
                            link: Some((base + slot) as u16),
                            sides: None,
                        });
                        self.stats.connections += 1;
                        self.stats.traversals += 1;
                    }
                }
            }
        }
        Ok(true)
    }
}
/// A generated link is fully named by its kind and its two landing cells.
pub(super) fn generated(kind: Kind, from: Cell, to: Cell, a: Point, b: Point, width: f32) -> Link {
    Link {
        id: format!("{}-{from}-{to}", kind.tag()),
        kind,
        from: a,
        to: b,
        body: None,
        ride: None,
        width,
        bidirectional: false,
        extra_cost: 0.,
    }
}
