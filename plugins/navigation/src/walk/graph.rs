//! Directed span connectivity and greedy convex merging. A portal retains
//! its exact aperture and constituent span IDs after a coplanar merge.
use super::*;
use bake::{Context, Layer, Span};
use world::Body;

/// Metres a walk through the bake moves in one tick: 3 m/s for a person, up to 15 for what is five
/// times as wide or more.
fn stride(p: &Profile) -> f32 {
    (p.radius * 0.1).clamp(0.05, 0.25)
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub(super) struct Edge {
    pub to: Cell,
    pub cost: u32,
    pub link: Option<u16>,
    pub sides: Option<[Cell; 2]>,
}
#[derive(Clone, Debug, Serialize)]
pub(super) struct Polygon {
    id: u32,
    support: String,
    normal: Point,
    pub(super) corners: [Point; 4],
    cells: usize,
    pub neighbors: Vec<u32>,
}
#[derive(Clone, Debug, Serialize)]
pub(super) struct Portal {
    pub polygons: [u32; 2],
    spans: [Cell; 2],
    pub(super) points: [Point; 2],
}
pub(super) fn mm(a: Point, b: Point) -> u32 {
    ((Vec3::from(a) - Vec3::from(b)).length() * 1000.).round() as u32
}
/// Join two spans in the directions that are open, from `a` and from `b`. A
/// diagonal has to be open both ways. Returns whether they were joined.
pub(super) fn edges(
    a: Cell,
    b: Cell,
    layer: &mut Layer,
    sides: Option<[Cell; 2]>,
    open: [bool; 2],
) -> bool {
    if !open[0] && !open[1] || sides.is_some() && open != [true; 2] {
        return false;
    }
    let cost = mm(layer.spans[a as usize].at, layer.spans[b as usize].at).max(1);
    for ((from, to), open) in [(a, b), (b, a)].into_iter().zip(open) {
        if open {
            layer.spans[from as usize].edges.push(Edge { to, cost, link: None, sides });
            layer.stats.connections += 1;
        }
    }
    true
}
fn height(s: &Span, x: f32, z: f32) -> f32 {
    let [u, y, v] = s.at;
    let [i, j, k] = s.normal;
    y - ((x - u) * i + (z - v) * k) / j
}

impl Span {
    /// Whether the way to a neighbour leads over a step, not along one slope.
    pub(super) fn steps(&self, to: &Span) -> bool {
        (height(self, to.at[0], to.at[2]) - to.at[1]).abs() > 0.05
    }
}

pub(super) trait LinkExt {
    fn crosses(&self, a: Point, b: Point, radius: f32) -> bool;
}
impl LinkExt for Link {
    // Reserve the portal for this link even if a narrow doorway also has
    // ordinary floor polygons below it. One-way links cannot be bypassed
    // through the same aperture by stepping to an adjacent cell.
    fn crosses(&self, a: Point, b: Point, radius: f32) -> bool {
        let m = (horizontal(self.from) + horizontal(self.to)) * 0.5;
        let y = (self.from[1] + self.to[1]) * 0.5;
        if (a[1] - y).abs().min((b[1] - y).abs()) > 1. {
            return false;
        }
        let n = (horizontal(self.to) - horizontal(self.from)).normalize_or_zero();
        let a = horizontal(a) - m;
        let b = horizontal(b) - m;
        let (u, v) = (n.dot(a), n.dot(b));
        if (u < 0.) == (v < 0.) {
            return false;
        }
        let w = a.lerp(b, u / (u - v));
        w.length() <= self.width * 0.5 + radius
    }
}

/// The lower and the higher end of a step, and how far before the lower one a
/// foot can meet it: up to its radius.
pub(super) fn tread(p: &Profile, a: Point, b: Point) -> (Point, Point, Point) {
    let (low, high) = if a[1] < b[1] { (a, b) } else { (b, a) };
    let back = (Vec3::from(low) - Vec3::from(high)).with_y(0.).normalize_or_zero() * p.radius;
    (low, high, (Vec3::from(low) + back).to_array())
}
/// Whether the character controller gets from one floor to another among the
/// bodies of an index, except `ignore`.
pub(super) fn walk(
    index: &QueryIndex<'_>,
    terrain: &Terrain,
    p: &Profile,
    ignore: Option<&str>,
    ends: [Point; 2],
) -> Result<bool> {
    // The head keeps the padding of the sweeps. They have seen the sides.
    let half = (p.height + p.padding + 0.003) * 0.5;
    let body = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Capsule { radius: p.radius, half_height: half - p.radius },
        layer: p.layer,
        mask: p.mask,
        terrain: p.terrain,
        ..Default::default()
    };
    let ends = ends.map(|[x, y, z]| [x, y + half, z]);
    index.walk(terrain, &body, ends, stride(p), &p.controller([0.; 3]), ignore)
}

impl Context<'_> {
    /// Whether a follower can walk from `a` to the neighbour `b`, and back.
    pub(super) fn connect(&self, p: &Profile, a: &Span, b: &Span, links: &[Link]) -> Result<[bool; 2]> {
        let dy = (a.at[1] - b.at[1]).abs();
        if dy > p.step_height + 0.004 {
            let n = p.floor_normal();
            // A slight grade next to a level tread cannot justify a jump.
            // Give the inclined side its full projected run, then require
            // the remaining discontinuity to fit the step budget.
            if (a.normal[1] >= 0.99999 || b.normal[1] >= 0.99999)
                && (height(a, b.at[0], b.at[2]) - b.at[1]).abs() > p.step_height + 0.004
                && (height(b, a.at[0], a.at[2]) - a.at[1]).abs() > p.step_height + 0.004
                || dy * n > dist(a.at, b.at) * (1. - n * n).sqrt() + 0.003
            {
                return Ok([false; 2]);
            }
        }
        if links.iter().any(|l| !l.kind.hop() && l.crosses(a.at, b.at, p.radius)) {
            return Ok([false; 2]);
        }
        let samples = (dist(a.at, b.at) / 0.32).ceil().clamp(2., 20.) as usize;
        for i in 1..samples {
            let u = i as f32 / samples as f32;
            let point = Vec3::from(a.at).lerp(Vec3::from(b.at), u).to_array();
            if self.grade(p, point) {
                continue;
            }
            if self.empty
                || bake::support(
                    self.index,
                    self.terrain,
                    p,
                    point,
                    p.step_height.max(0.08) + 0.08,
                    None,
                )?
                .is_none()
            {
                return Ok([false; 2]);
            }
        }
        self.clear(p, a.at, b.at, a.steps(b))
    }
    /// The body's way there and back past ceilings and walls. A straight
    /// sweep tells for one floor or slope, and for a step with room over it.
    /// Under a low ceiling it matters where the body rises, which is in front
    /// of the step on the way up and behind it on the way down. There the
    /// character controller itself has to get through.
    fn clear(&self, p: &Profile, a: Point, b: Point, step: bool) -> Result<[bool; 2]> {
        if self.empty {
            return Ok([true; 2]);
        }
        let filter = p.filter(None);
        let free = |shape, a, b| bake::free(self.index, shape, &filter, a, b);
        let (low, _, front) = tread(p, a, b);
        if free(p.crown(p.step_height), a, b)?
            && (!step || free(p.crown(p.step_height), front, low)?)
        {
            return Ok([true; 2]);
        }
        if !free(p.crown(-p.step_height), a, b)? {
            return Ok([false; 2]);
        }
        // A level floor without a sill.
        let foot = Shape::Sphere { radius: p.radius };
        if (a[1] - b[1]).abs() < 0.005 && free((foot, p.radius + 0.005), a, b)? {
            return Ok([free(p.shape(), a, b)?; 2]);
        }
        let walk = |ends| walk(self.index, self.terrain, p, None, ends);
        Ok([walk([a, b])?, walk([b, a])?])
    }
    fn inspect_link(
        &self,
        p: &Profile,
        link: &Link,
        a: Point,
        b: Point,
    ) -> Result<Option<&'static str>> {
        let obstructed = |x, y| -> Result<bool> {
            Ok(!self.empty && bake::blocked(self.index, self.terrain, p, x, y, None)?.is_some())
        };
        if let Some(ride) = &link.ride {
            if obstructed(a, ride.board)? || obstructed(ride.exit, b)? {
                return Ok(Some("staticClearance"));
            }
        } else {
            let closed = if link.kind == Kind::Platform {
                obstructed(a, b)?
            } else {
                let [there, back] = self.clear(p, a, b, true)?;
                !there || link.bidirectional && !back
            };
            if closed {
                return Ok(Some("staticClearance"));
            }
            let n = (dist(a, b) / 0.19).ceil() as usize;
            if link.kind != Kind::Platform {
                for i in 1..n {
                    let at = Vec3::from(a)
                        .lerp(Vec3::from(b), i as f32 / n as f32)
                        .to_array();
                    if !self.grade(p, at)
                        && bake::support(
                            self.index,
                            self.terrain,
                            p,
                            at,
                            p.step_height.max(0.08) + 0.08,
                            None,
                        )?
                        .is_none()
                    {
                        return Ok(Some("unsupportedPassage"));
                    }
                }
            }
        }
        Ok(None)
    }
}

impl Layer {
    /// The highest span of `column` with plain passages between it and both
    /// `a` and `b`, open there and back.
    pub(super) fn through(&self, a: Cell, b: Cell, column: usize) -> Option<Cell> {
        let plain = |from, to| self.joined(from, to) && self.joined(to, from);
        self.columns[column]
            .iter()
            .copied()
            .find(|&side| plain(a, side) && plain(side, b))
    }
    pub fn connect(&mut self, c: &Context<'_>, config: &Config) -> Result<()> {
        // Diagonal movement needs both orthogonal passages at the same
        // elevation. Check them again in the live overlay at query time.
        for (dx, dz) in [(1, 0), (0, 1), (1, 1), (-1, 1)] {
            for i in 0..self.spans.len() {
                let col = self.spans[i].column;
                let Some(next) = self.grid.offset(col, dx, dz) else {
                    continue;
                };
                for j in 0..self.columns[next].len() {
                    let a = i as u32;
                    let b = self.columns[next][j];
                    let sides = if dx != 0 && dz != 0 {
                        let Some(x) = self.through(a, b, self.grid.offset(col, dx, 0).unwrap())
                        else {
                            continue;
                        };
                        let Some(z) = self.through(a, b, self.grid.offset(col, 0, dz).unwrap())
                        else {
                            continue;
                        };
                        Some([x, z])
                    } else {
                        None
                    };
                    let open = c.connect(
                        &self.profile,
                        &self.spans[i],
                        &self.spans[b as usize],
                        &config.links,
                    )?;
                    edges(a, b, self, sides, open);
                }
            }
        }
        for i in 0..config.links.len() {
            let pair = self.attach(c, config, i)?;
            self.links.push(pair);
        }
        self.traverse(c, config)?;
        self.index();
        Ok(())
    }
    /// Sort every edge list and number the edges in one flat sequence.
    pub(super) fn index(&mut self) {
        let mut offset = 0;
        for span in &mut self.spans {
            span.edges.sort_by_key(|e| (e.to, e.link));
            span.first_edge = offset;
            offset += span.edges.len() as u32;
        }
    }
    /// Resolve the landings of one authored link and add its edges.
    pub(super) fn attach(
        &mut self,
        c: &Context<'_>,
        config: &Config,
        i: usize,
    ) -> Result<std::result::Result<[Cell; 2], String>> {
        let link = &config.links[i];
        {
            let mut pair = self.links_in_scope(link);
            if let Ok([a, b]) = pair {
                let start = self.spans[a as usize].at;
                let end = self.spans[b as usize].at;
                let checked = if link.kind.hop() {
                    c.inspect_hop(&self.profile, link, start, end)?.map(Some)
                } else {
                    match c.inspect_link(&self.profile, link, start, end)? {
                        Some(reason) => Err(reason),
                        None => Ok(None),
                    }
                };
                if let Err(reason) = checked {
                    pair = Err(reason.into())
                } else {
                    let d = if let Some(r) = &link.ride {
                        mm(start, r.board) + mm(r.board, r.exit) + mm(r.exit, end)
                    } else {
                        mm(start, end)
                    };
                    let cost = checked.ok().flatten().unwrap_or_else(|| {
                        d.max(mm(start, end)).max(1) + (link.extra_cost * 1000.).round() as u32
                    });
                    let edge = Edge {
                        to: b,
                        cost,
                        link: Some(i as u16),
                        sides: None,
                    };
                    self.spans[a as usize].edges.push(edge);
                    self.stats.connections += 1;
                    if link.bidirectional {
                        self.spans[b as usize].edges.push(Edge { to: a, ..edge });
                        self.stats.connections += 1;
                    }
                }
            }
            Ok(pair)
        }
    }

    fn compatible_poly(&self, anchor: &Span, other: &Span, other_poly: u32) -> bool {
        other_poly == u32::MAX
            && anchor.support == other.support
            && Vec3::from(anchor.normal).dot(Vec3::from(other.normal)) > 0.99999
            && (height(anchor, other.at[0], other.at[2]) - other.at[1]).abs() <= 0.002
    }
    /// Whether a plain passage along the grid leads from one span to another.
    pub(super) fn joined(&self, from: Cell, to: Cell) -> bool {
        self.spans[from as usize]
            .edges
            .iter()
            .any(|e| e.to == to && e.sides.is_none() && e.link.is_none())
    }
    fn extend_poly(&self, anchor: &Span, from: Cell, dx: i32, dz: i32, polys: &[u32]) -> Option<Cell> {
        let source = &self.spans[from as usize];
        let column = self.grid.offset(source.column, dx, dz)?;
        source.edges.iter().find_map(|e| {
            let v = &self.spans[e.to as usize];
            (v.column == column && e.link.is_none() && self.compatible_poly(anchor, v, polys[e.to as usize])).then_some(e.to)
        })
    }
    pub(super) fn compute_merge(&self) -> bake::Merged {
        if !self.profile.medium.is_walk() {
            return bake::Merged { polygons: vec![], portals: vec![], polys: vec![u32::MAX; self.spans.len()] };
        }
        let [dx, dz] = self.grid.spacing;
        // Column by column, highest floor first: the order the bake numbers
        // its spans in, and one that a repaired mesh still has.
        let order = self.columns.iter().flatten().copied().collect::<Vec<_>>();
        let mut place = vec![u32::MAX; self.spans.len()];
        for (at, &k) in order.iter().enumerate() {
            place[k as usize] = at as u32;
        }
        let mut polys = vec![u32::MAX; self.spans.len()];
        let mut polygons = vec![];
        for &i in &order {
            let i = i as usize;
            let anchor = &self.spans[i];
            if polys[i] != u32::MAX {
                continue;
            }
            let mut cells = vec![i as Cell];
            while let Some(next) = self.extend_poly(anchor, *cells.last().unwrap(), 1, 0, &polys) {
                cells.push(next)
            }
            let w = cells.len();
            let mut tail = Vec::with_capacity(w);
            'rows: loop {
                tail.clear();
                for &above in &cells[cells.len() - w..] {
                    let Some(next) = self.extend_poly(anchor, above, 0, 1, &polys) else {
                        break 'rows;
                    };
                    if tail.last().is_some_and(|&prev| !self.joined(prev, next)) {
                        break 'rows;
                    }
                    tail.push(next)
                }
                cells.extend_from_slice(&tail)
            }
            let last = &self.spans[*cells.last().unwrap() as usize];
            let l = anchor.at[0] - dx * 0.5;
            let n = anchor.at[2] - dz * 0.5;
            let r = last.at[0] + dx * 0.5;
            let b = last.at[2] + dz * 0.5;
            let corners =
                [[l, n], [l, b], [r, b], [r, n]].map(|[x, z]| [x, height(anchor, x, z), z]);
            let id = polygons.len() as u32;
            polygons.push(Polygon {
                id,
                corners,
                cells: cells.len(),
                normal: anchor.normal,
                support: anchor.support.to_string(),
                neighbors: vec![],
            });
            for cell in cells {
                polys[cell as usize] = id
            }
        }
        let mut portals = vec![];
        let mut pairs = BTreeSet::new();
        for &i in &order {
            let a = &self.spans[i as usize];
            let a_poly = polys[i as usize];
            let mut plain = a.edges.iter().filter(|e| e.link.is_none() && e.sides.is_none()).collect::<Vec<_>>();
            plain.sort_by_key(|e| place[e.to as usize]);
            for edge in plain {
                // The earlier cell brings the portal, unless the way is only open
                // from the later one.
                let back = self.joined(edge.to, i);
                if back && place[edge.to as usize] <= place[i as usize] {
                    continue;
                }
                let b = &self.spans[edge.to as usize];
                let b_poly = polys[edge.to as usize];
                if a_poly == b_poly {
                    continue;
                }
                let mid = (Vec3::from(a.at) + Vec3::from(b.at)) * 0.5;
                let side = if a.column % self.grid.width == b.column % self.grid.width {
                    vec3(dx * 0.5, 0., 0.)
                } else {
                    vec3(0., 0., dz * 0.5)
                };
                portals.push(Portal {
                    polygons: [a_poly, b_poly],
                    spans: [i, edge.to],
                    points: [(mid - side).to_array(), (mid + side).to_array()],
                });
                pairs.insert((a_poly, b_poly));
                if back {
                    pairs.insert((b_poly, a_poly));
                }
            }
        }
        for (from, to) in pairs {
            polygons[from as usize].neighbors.push(to)
        }
        bake::Merged { polygons, portals, polys }
    }
    pub fn merge(&mut self) {
        self.lazy.clear();
        if !self.profile.medium.is_walk() {
            return;
        }
        let merged = self.compute_merge();
        self.polygons = merged.polygons;
        self.portals = merged.portals;
        for (s, p) in self.spans.iter_mut().zip(merged.polys) {
            s.poly = p;
        }
        self.stats.portals = self.portals.len();
    }
    fn lazy_merged(&self) -> Option<&bake::Merged> {
        if !self.polygons.is_empty() || !self.profile.medium.is_walk() || self.spans.is_empty() {
            return None;
        }
        Some(self.lazy.0.get_or_init(|| self.compute_merge()))
    }
    pub(super) fn polygons(&self) -> &[Polygon] {
        match self.lazy_merged() {
            Some(m) => &m.polygons,
            None => &self.polygons,
        }
    }
    pub(super) fn portals(&self) -> &[Portal] {
        match self.lazy_merged() {
            Some(m) => &m.portals,
            None => &self.portals,
        }
    }
    pub(super) fn poly_of(&self, id: Cell) -> u32 {
        match self.lazy_merged() {
            Some(m) => m.polys[id as usize],
            None => self.spans[id as usize].poly,
        }
    }
    pub(super) fn stats_view(&self) -> bake::Stats {
        let mut s = self.stats.clone();
        if s.portals == 0 && self.profile.medium.is_walk() && !self.spans.is_empty() {
            s.portals = self.portals().len();
        }
        s
    }
}
