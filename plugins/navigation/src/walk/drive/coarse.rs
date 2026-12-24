//! Long-range goals in streamed worlds. A coarse route over the cell grid
//! assumes unloaded cells are passable, joins live cells only where a seam of
//! their tiles leads across and forgets seams the follower failed to cross.
//! The follower walks to the seam at the end of the live prefix of that route,
//! and the route refines whenever the live set changes. Every input is
//! committed state, so load timing never changes a decision.
use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use tiles::Tiled;

type C3 = [i32; 3];
const MAX_COARSE: usize = 262_144;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Plan {
    goal: Option<C3>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    path: Vec<C3>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    blocked: Vec<(C3, C3)>,
    revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seam: Option<(C3, C3)>,
    status: String,
    replans: u32,
}
fn pair(a: C3, b: C3) -> (C3, C3) {
    (a.min(b), a.max(b))
}
fn route(t: &Tiled, from: C3, to: C3, blocked: &[(C3, C3)]) -> Option<Vec<C3>> {
    if !(t.exists)(to) {
        return None;
    }
    let h = |c: C3| {
        u64::from(c[0].abs_diff(to[0]))
            + u64::from(c[1].abs_diff(to[1]))
            + u64::from(c[2].abs_diff(to[2]))
    };
    let mut open = BinaryHeap::from([Reverse((h(from), 0u64, from))]);
    let mut came = BTreeMap::<C3, C3>::new();
    let mut best = BTreeMap::from([(from, 0u64)]);
    let mut spent = 0;
    while let Some(Reverse((_, g, c))) = open.pop() {
        if c == to {
            let mut path = vec![c];
            while let Some(&p) = came.get(path.last().unwrap()) {
                path.push(p)
            }
            path.reverse();
            return Some(path);
        }
        if best.get(&c).is_some_and(|&b| b < g) {
            continue;
        }
        spent += 1;
        if spent > MAX_COARSE {
            return None;
        }
        for [dx, dy, dz] in [
            [1, 0, 0],
            [-1, 0, 0],
            [0, 0, 1],
            [0, 0, -1],
            [0, 1, 0],
            [0, -1, 0],
        ] {
            let Some(n) = (|| {
                Some([
                    c[0].checked_add(dx)?,
                    c[1].checked_add(dy)?,
                    c[2].checked_add(dz)?,
                ])
            })() else {
                continue;
            };
            let p = pair(c, n);
            if !(t.exists)(n) || blocked.binary_search(&p).is_ok() || (t.live(c) && t.live(n) && !t.leads(c, n)) {
                continue;
            }
            if best.get(&n).is_none_or(|&b| g + 1 < b) {
                best.insert(n, g + 1);
                came.insert(n, c);
                open.push(Reverse((g + 1 + h(n), g + 1, n)));
            }
        }
    }
    None
}
impl Plan {
    pub(super) fn report(&self) -> Value {
        json!({"goalCell":self.goal,"cells":self.path.len(),"next":self.path.get(1),"seam":self.seam,
            "blocked":self.blocked,"status":self.status,"replans":self.replans})
    }
    /// The goal the local follower pursues this tick.
    pub(super) fn steer(&mut self, t: &Tiled, v: &View<'_>, goal: &Goal, at: Point, failed: bool, current: Option<Point>) -> Goal {
        let target = match goal.cell {
            Some(c) => std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(t.origin[i])) as f64 * f64::from(t.size) + f64::from(goal.to[i])) as f32),
            None => goal.to,
        };
        let snap = |p: Point| match current {
            Some(q) if dist(p, q) < 1e-3 => q,
            _ => p,
        };
        let aim = |to: Point| Goal { to: snap(to), cell: None, to_level: None, exit: None, ..goal.clone() };
        let end = goal.cell.unwrap_or_else(|| t.cell_of(target));
        // A far destination cannot know its ground height. Once its cell
        // is live, use the walk floor nearest the given point.
        let floor = |p: Point| -> Option<Point> {
            let g = &v.layer.grid;
            let column = g.column(p)?;
            let mut best: Option<(f32, u32)> = None;
            for dz in -2..=2 {
                for dx in -2..=2 {
                    for &n in g.offset(column, dx, dz).map_or(&[][..], |c| &v.layer.columns[c][..]) {
                        let q = v.at(n);
                        let d = Vec2::new(q[0] - p[0], q[2] - p[2]).length_squared() * 4. + (q[1] - p[1]).abs();
                        if best.is_none_or(|b| d < b.0 || d == b.0 && n < b.1) {
                            best = Some((d, n))
                        }
                    }
                }
            }
            best.map(|b| v.at(b.1))
        };
        let target = if goal.cell.is_some() && t.live(end) && v.layer.pick(target).is_none() { floor(target).unwrap_or(target) } else { target };
        if t.live(end) && v.layer.pick(target).is_some() {
            self.status = "local".into();
            self.path.clear();
            self.seam = None;
            self.goal = Some(end);
            return aim(target);
        }
        if failed && let Some(s) = self.seam.take() {
            if let Err(i) = self.blocked.binary_search(&s) {
                self.blocked.insert(i, s);
            }
            self.revision.clear();
        }
        let start = t.cell_of(at);
        if self.goal != Some(end) || self.revision != v.mesh.revision || self.path.first() != Some(&start) {
            self.goal = Some(end);
            self.revision.clone_from(&v.mesh.revision);
            self.replans += 1;
            self.path = route(t, start, end, &self.blocked).unwrap_or_default();
        }
        if self.path.len() < 2 {
            self.status = "noRoute".into();
            self.seam = None;
            return aim(target);
        }
        let live = self.path.iter().take_while(|c| t.live(**c)).count();
        if live == self.path.len() {
            self.status = "local".into();
            self.seam = None;
            return aim(target);
        }
        let (l, n) = (self.path[live.max(1) - 1], self.path[live.max(1)]);
        self.seam = Some(pair(l, n));
        self.status = if live == 0 { "outside".into() } else { "seam".into() };
        let centre = t.offset(l);
        let half = t.size as f32 * 0.5;
        let vertical = n[1] != l[1];
        let mark = [
            centre[0] + (n[0] - l[0]) as f32 * half,
            if vertical { centre[1] + (n[1] - l[1]) as f32 * half } else { at[1] },
            centre[2] + (n[2] - l[2]) as f32 * half,
        ];
        let range = t.ranges.get(&goal.profile).and_then(|r| r.iter().find(|r| r.0 == l));
        let best = range.and_then(|&(_, a, b)| {
            (a..b).min_by(|&x, &y| {
                let d = |k: u32| {
                    let p = v.at(k);
                    let h = Vec2::new(p[0] - mark[0], p[2] - mark[2]).length_squared();
                    if vertical { h + (p[1] - mark[1]).powi(2) } else { h }
                };
                d(x).total_cmp(&d(y)).then(x.cmp(&y))
            })
        });
        match best {
            Some(k) => aim(v.at(k)),
            None => {
                self.status = "noRoute".into();
                aim(target)
            }
        }
    }
}

/// A streamed world's `toLevel`: the named or implicit cell, as a cell goal.
pub(super) fn named(goal: &Goal, frame: &Frame<'_>, t: &Tiled, name: &str) -> Result<Goal> {
    if goal.exit.is_some() || goal.cell.is_some() {
        return Err("in a streamed world give toLevel or cell, without an exit".into());
    }
    let cell = frame.grid.and_then(|g| g.origins.get(name).copied()).or_else(|| world::levels::stream::parse(name));
    match cell {
        Some(c) if (t.exists)(c) => Ok(Goal { cell: Some(c), to_level: None, ..goal.clone() }),
        _ => Err(format!("unknown streamed cell {name}")),
    }
}
