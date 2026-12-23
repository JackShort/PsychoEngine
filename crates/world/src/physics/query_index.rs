//! A borrowed, immutable broad phase for many queries against one tick.
//! A mutable step cannot race a scan or invalidate a captured collider.
use super::*;
use geometry::Bounds;

const LEAF: usize = 6;

#[derive(Clone, Copy)]
struct Item<T> {
    bounds: Bounds,
    data: T,
}
trait Named {
    fn id(&self) -> &str;
}
impl Named for (&str, &Entry) {
    fn id(&self) -> &str {
        self.0
    }
}
impl Named for String {
    fn id(&self) -> &str {
        self
    }
}

enum Node {
    Branch {
        bounds: Bounds,
        children: Box<[Node; 2]>,
    },
    Leaf {
        bounds: Bounds,
        first: usize,
        len: usize,
    },
}

impl Node {
    fn build<T: Named>(items: &mut [Item<T>], first: usize) -> Self {
        let bounds = items.iter().fold(items[0].bounds, |b, i| b.union(i.bounds));
        if items.len() <= LEAF {
            return Self::Leaf {
                bounds,
                first,
                len: items.len(),
            };
        }
        let extents = bounds.max - bounds.min;
        let axis = if extents.z > extents.x.max(extents.y) {
            2
        } else if extents.y > extents.x {
            1
        } else {
            0
        };
        let value = |b: Bounds| b.min[axis] + b.max[axis];
        let half = items.len() / 2;
        items.select_nth_unstable_by(half, |a, b| {
            value(a.bounds)
                .total_cmp(&value(b.bounds))
                .then(a.data.id().cmp(b.data.id()))
        });
        let (left, right) = items.split_at_mut(half);
        Self::Branch {
            bounds,
            children: Box::new([Self::build(left, first), Self::build(right, first + half)]),
        }
    }
    /// Return the number of node and leaf AABB tests for profiling.
    fn visit<T>(&self, items: &[Item<T>], region: Bounds, f: &mut impl FnMut(&T)) -> usize {
        match self {
            Node::Branch { bounds, children } if bounds.intersects(region) => {
                1 + children[0].visit(items, region, f) + children[1].visit(items, region, f)
            }
            Node::Leaf { bounds, first, len } if bounds.intersects(region) => {
                for item in &items[*first..*first + *len] {
                    if item.bounds.intersects(region) {
                        f(&item.data)
                    }
                }
                1 + len
            }
            _ => 1,
        }
    }
}

/// Construct once per immutable frame for batched perception, scattering or
/// inspection. Results, filtering and stable ordering match Physics::query.
pub struct QueryIndex<'a> {
    pub(in crate::physics) physics: &'a Physics,
    items: Vec<Item<(&'a str, &'a Entry)>>,
    root: Option<Node>,
}
impl Physics {
    pub fn query_index(&self) -> QueryIndex<'_> {
        self.query_index_where(|_, _, _| true)
    }
    /// Build a narrow immutable query set, e.g. just the mobile blockers
    /// overlaying a precomputed navigation mesh.
    pub fn query_index_where(
        &self,
        include: impl Fn(&str, &Body, &Pose) -> bool,
    ) -> QueryIndex<'_> {
        let mut items = self
            .0
            .bodies
            .iter()
            .filter(|(id, e)| e.pose.enabled && include(id, &e.body, &e.pose))
            .map(|(id, e)| Item {
                data: (id.as_str(), e),
                bounds: Collider::from_entry(e).bounds_in(self.config().plane),
            })
            .collect::<Vec<_>>();
        let root = (!items.is_empty()).then(|| Node::build(&mut items, 0));
        QueryIndex {
            physics: self,
            items,
            root,
        }
    }
}
impl QueryIndex<'_> {
    pub(super) fn visit(&self, region: Bounds, f: &mut impl FnMut(&str, &Entry)) {
        if let Some(root) = &self.root {
            root.visit(&self.items, region, &mut |&(id, body)| f(id, body));
        }
    }
    pub(crate) fn vertical_faces(
        &self,
        x: f32,
        z: f32,
        filter: &QueryFilter,
        mut visit: impl FnMut(&str, [f32; 3], [f32; 3]),
    ) {
        let at = dvec3(f64::from(x), 0., f64::from(z));
        let bounds = Bounds {
            min: at - V::Y * 13000.,
            max: at + V::Y * 13000.,
        }
        .grow(CAST_EPS);
        self.visit(bounds, &mut |id, e| {
            if e.body.layer & filter.mask == 0
                || e.body.mask & filter.layer == 0
                || (!filter.sensors && e.body.sensor)
                || filter.ignore.as_deref() == Some(id)
            {
                return;
            }
            Collider::from_entry(e).vertical(bounds, |p, n| visit(id, arr(p), arr(n)))
        })
    }
    pub fn query(&self, terrain: &Terrain, q: &PhysicsQuery) -> Result<Vec<Hit>> {
        self.physics.query_at(terrain, q, ScanTime::Indexed(self), None)
    }
}

/// A dispatch can re-enter the host for arbitrary queries. Hold only IDs in
/// this index so the containing simulation can move between the VM scope and
/// the staged commit without pinning, raw pointers or cloned Body snapshots.
/// Each instance belongs to one immutable read barrier and never survives it.
#[derive(Default)]
pub(crate) struct FrameQueries {
    tree: std::cell::OnceCell<FrameTree>,
    many: std::cell::Cell<bool>,
    stats: std::cell::Cell<ScanStats>,
}
pub(crate) struct FrameTree {
    items: Vec<Item<String>>,
    root: Option<Node>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanStats {
    pub scans: u64,
    pub builds: u64,
    pub bounds_tests: u64,
    pub candidates: u64,
    pub full_scan: u64,
}
impl FrameTree {
    pub(crate) fn build(p: &Physics) -> Self {
        let plane = p.config().plane;
        let mut items =
            p.0.bodies
                .iter()
                .filter(|(_, e)| e.pose.enabled)
                .map(|(id, e)| {
                    let mut bounds = Collider::from_entry(e).bounds_in(plane);
                    if e.body.kind == BodyKind::Kinematic {
                        // A controller probes its old support and its destination
                        // pose after platform carry. Both must reach the exact scan.
                        bounds = bounds.union(ScanTime::Target.collider(e).bounds_in(plane));
                    }
                    Item {
                        bounds,
                        data: id.clone(),
                    }
                })
                .collect::<Vec<_>>();
        let root = (!items.is_empty()).then(|| Node::build(&mut items, 0));
        Self { items, root }
    }
    pub(super) fn visit(&self, p: &Physics, bounds: Bounds, f: &mut impl FnMut(&str, &Entry)) {
        if let Some(root) = &self.root {
            root.visit(&self.items, bounds, &mut |id| f(id, &p.0.bodies[id]));
        }
    }
}
impl FrameQueries {
    /// Small scenes and individual queries avoid the index construction cost.
    const MIN_BODIES: usize = 32;
    const MIN_QUERIES: usize = 6;
    pub(crate) fn expect(&self, queries: usize) {
        if queries >= Self::MIN_QUERIES {
            self.many.set(true);
        }
    }
    pub(crate) fn stats(&self) -> ScanStats {
        self.stats.get()
    }
    pub(crate) fn cast(&self, p: &Physics, t: &Terrain, q: &PhysicsQuery) -> Result<Vec<Hit>> {
        p.query_at(t, q, ScanTime::Frame(self, false), None)
    }
    pub(crate) fn cast_with_hit_regions(
        &self,
        p: &Physics,
        t: &Terrain,
        q: &PhysicsQuery,
        hit_regions: &[hit_region::ActorRegions],
    ) -> Result<Vec<Hit>> {
        p.query_at(t, q, ScanTime::Frame(self, false), Some(hit_regions))
    }
    pub(super) fn visit(&self, p: &Physics, bounds: Bounds, f: &mut impl FnMut(&str, &Entry)) {
        let mut stats = self.stats.get();
        stats.scans += 1;
        stats.full_scan += p.len() as u64;
        if p.len() >= Self::MIN_BODIES
            && (self.many.get() || stats.scans >= Self::MIN_QUERIES as u64)
        {
            let tree = self.tree.get_or_init(|| FrameTree::build(p));
            stats.builds = 1;
            if let Some(root) = &tree.root {
                stats.bounds_tests += root.visit(&tree.items, bounds, &mut |id| {
                    stats.candidates += 1;
                    f(id, &p.0.bodies[id])
                }) as u64;
            }
        } else {
            stats.candidates += p.len() as u64;
            for (id, e) in &p.0.bodies {
                f(id, e)
            }
        }
        self.stats.set(stats);
    }
}
