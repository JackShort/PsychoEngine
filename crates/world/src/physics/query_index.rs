//! A borrowed, immutable broad phase for many queries against one tick.
//! A mutable step cannot race a scan or invalidate a captured collider.
use super::*;
use geometry::Bounds;

const LEAF: usize = 6;

#[derive(Clone, Copy, Debug)]
struct Item<T> {
    bounds: Bounds,
    data: T,
}
/// What breaks a tie between two items at the same place.
trait Named {
    fn id(&self) -> impl Ord + '_;
}
impl Named for (&str, &Entry) {
    fn id(&self) -> impl Ord + '_ {
        self.0
    }
}
impl Named for String {
    fn id(&self) -> impl Ord + '_ {
        self.as_str()
    }
}
impl Named for u32 {
    fn id(&self) -> impl Ord + '_ {
        *self
    }
}

#[derive(Debug)]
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
    fn bounds(&self) -> Bounds {
        match self {
            Self::Branch { bounds, .. } | Self::Leaf { bounds, .. } => *bounds,
        }
    }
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
                .then_with(|| a.data.id().cmp(&b.data.id()))
        });
        let (left, right) = items.split_at_mut(half);
        Self::Branch {
            bounds,
            children: Box::new([Self::build(left, first), Self::build(right, first + half)]),
        }
    }
    /// Return the number of node and leaf AABB tests for profiling.
    fn visit<T>(&self, items: &[Item<T>], region: Bounds, f: &mut impl FnMut(&T)) -> usize {
        self.visit_if(items, &|b| b.intersects(region), f)
    }
    fn visit_if<T>(&self, items: &[Item<T>], meets: &impl Fn(Bounds) -> bool, f: &mut impl FnMut(&T)) -> usize {
        match self {
            Node::Branch { bounds, children } if meets(*bounds) => {
                1 + children[0].visit_if(items, meets, f) + children[1].visit_if(items, meets, f)
            }
            Node::Leaf { bounds, first, len } if meets(*bounds) => {
                for item in &items[*first..*first + *len] {
                    if meets(item.bounds) {
                        f(&item.data)
                    }
                }
                1 + len
            }
            _ => 1,
        }
    }
}

fn root<T: Named>(items: &mut [Item<T>]) -> Option<Node> {
    (!items.is_empty()).then(|| Node::build(items, 0))
}

/// Numbered bounds with a tree over them.
#[derive(Debug, Default)]
pub(in crate::physics) struct Numbered {
    items: Vec<Item<u32>>,
    root: Option<Node>,
}
impl Numbered {
    pub(in crate::physics) fn new(items: Vec<(u32, Bounds)>) -> Self {
        let mut items = items.into_iter().map(|(data, bounds)| Item { bounds, data }).collect::<Vec<_>>();
        Self { root: root(&mut items), items }
    }
    pub(in crate::physics) fn items(&self) -> impl Iterator<Item = (u32, Bounds)> + '_ {
        self.items.iter().map(|i| (i.data, i.bounds))
    }
    /// Report the number of everything that meets a region. Returns how many
    /// bounds were tested.
    pub(in crate::physics) fn visit(&self, region: Bounds, f: &mut impl FnMut(u32)) -> usize {
        self.root.as_ref().map_or(0, |root| root.visit(&self.items, region, &mut |&k| f(k)))
    }
}

/// The enabled static bodies with a tree over their bounds. Most of a world is
/// scenery that rests from one tick to the next, so its tree does too.
struct Fixed {
    plane: Option<Plane>,
    rows: Vec<(String, SharedBody, [f32; 3], [f32; 4])>,
    items: Vec<Item<String>>,
    root: Option<Node>,
}
impl Fixed {
    fn build(p: &Physics) -> Self {
        let plane = p.config().plane;
        let mut items = Self::bodies(p)
            .map(|(id, e)| Item {
                bounds: Collider::from_entry(e).bounds_in(plane),
                data: id.clone(),
            })
            .collect::<Vec<_>>();
        Self {
            plane,
            rows: Self::bodies(p)
                .map(|(id, e)| (id.clone(), e.body.clone(), e.pose.translation, e.pose.rotation))
                .collect(),
            root: root(&mut items),
            items,
        }
    }
    fn bodies(p: &Physics) -> impl Iterator<Item = (&String, &Entry)> {
        p.0.bodies.iter().filter(|(_, e)| e.body.kind == BodyKind::Static && e.pose.enabled)
    }
    fn holds(&self, p: &Physics) -> bool {
        let mut rows = self.rows.iter();
        self.plane == p.config().plane
            && Self::bodies(p).all(|(id, e)| {
                rows.next().is_some_and(|(key, body, at, turn)| {
                    *at == e.pose.translation && *turn == e.pose.rotation && key == id && *body == e.body
                })
            })
            && rows.next().is_none()
    }
    /// Match the saved static bodies while collecting the mobile bodies.
    /// A changed or new wall joins the latter, with its current bounds.
    fn for_probes<'a>(self: std::sync::Arc<Self>, p: &'a Physics) -> Option<QueryIndex<'a>> {
        use std::cmp::Ordering;
        if self.plane != p.config().plane {
            return None;
        }
        // Limit both the size of the temporary tree and the number of
        // defunct walls retained by the old one. Rebuild after larger edits.
        let limit = self.rows.len() / 8;
        let mut old = self.rows.as_slice();
        let mut moving = Vec::new();
        let mut changed = Vec::new();
        let mut gone = 0;
        for (id, e) in &p.0.bodies {
            if !e.pose.enabled {
                continue;
            }
            if e.body.kind == BodyKind::Static {
                let same = loop {
                    let Some(((key, body, at, turn), rest)) = old.split_first() else { break false };
                    match key.cmp(id) {
                        Ordering::Less => {
                            old = rest;
                            gone += 1;
                        }
                        Ordering::Equal => {
                            old = rest;
                            break *at == e.pose.translation && *turn == e.pose.rotation && *body == e.body;
                        }
                        Ordering::Greater => break false,
                    }
                };
                if same {
                    continue;
                }
                changed.push(id.as_str());
                if gone + changed.len() > limit {
                    return None;
                }
            }
            moving.push((id, e));
        }
        let edits = gone + changed.len() + old.len();
        if edits > limit {
            return None;
        }
        let mut index = p.index_for(moving.into_iter());
        index.fixed = Some(self);
        index.changed = (edits != 0).then_some(changed);
        Some(index)
    }
}
/// The last tree of what is fixed. It follows from the bodies alone, so it is
/// neither saved nor compared, and copies of a world share it.
// A simulation worker may hand off the next snapshot before anyone
// has cast a ray. Clones share even that *empty* slot, so the first
// listener can warm the tree for subsequent frames. Every reader still
// validates the tree against its own snapshot. A rebuild detaches only
// this snapshot, leaving concurrent readers and old snapshots untouched.
type SharedFixed = std::sync::Arc<Fixed>;
type FirstTree = std::sync::Arc<std::sync::OnceLock<SharedFixed>>;
#[derive(Default)]
pub(in crate::physics) struct FixedCache(std::sync::Mutex<FirstTree>);
impl FixedCache {
    fn get(&self, p: &Physics) -> SharedFixed {
        let mut slot = self.0.lock().unwrap();
        let mut built = false;
        let tree = slot.get_or_init(|| {
            built = true;
            std::sync::Arc::new(Fixed::build(p))
        });
        if built || tree.holds(p) {
            return tree.clone();
        }
        let next = std::sync::Arc::new(Fixed::build(p));
        *slot = std::sync::Arc::new(std::sync::OnceLock::from(next.clone()));
        next
    }
    fn last(&self) -> Option<SharedFixed> {
        self.0.lock().unwrap().get().cloned()
    }
}
impl Clone for FixedCache {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.0.lock().unwrap().clone()))
    }
}
impl PartialEq for FixedCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for FixedCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FixedCache")
    }
}

/// Construct once per immutable frame for batched perception, scattering or
/// inspection. Results, filtering and stable ordering match Physics::query.
pub struct QueryIndex<'a> {
    pub(in crate::physics) physics: &'a Physics,
    fixed: Option<std::sync::Arc<Fixed>>,
    /// When the fixed tree is older, these static bodies have new bounds in
    /// the small tree. The list is empty if bodies only went away.
    changed: Option<Vec<&'a str>>,
    items: Vec<Item<(&'a str, &'a Entry)>>,
    root: Option<Node>,
}
impl Physics {
    pub fn query_index(&self) -> QueryIndex<'_> {
        self.query_index_with(|_, _, _| true)
    }
    /// Sound probes can follow a town losing a few walls every tick. Put
    /// replacements with the mobile bodies instead of rebuilding the town.
    pub(crate) fn probe_index(&self) -> QueryIndex<'_> {
        self.0.fixed.last().and_then(|tree| tree.for_probes(self)).unwrap_or_else(|| self.query_index())
    }
    /// Every fixed body, and of the others what `include` picks. The tree over the fixed ones is
    /// kept from tick to tick, so this costs far less in a town than `query_index_where`. The
    /// filter of a query still leaves out sensors and other layers.
    pub fn query_index_with(&self, include: impl Fn(&str, &Body, &Pose) -> bool) -> QueryIndex<'_> {
        QueryIndex {
            fixed: Some(self.0.fixed.get(self)),
            ..self.query_index_where(|id, body, pose| body.kind != BodyKind::Static && include(id, body, pose))
        }
    }
    /// Build a narrow immutable query set, e.g. just the mobile blockers
    /// overlaying a precomputed navigation mesh.
    pub fn query_index_where(
        &self,
        include: impl Fn(&str, &Body, &Pose) -> bool,
    ) -> QueryIndex<'_> {
        self.index_for(self.0.bodies.iter().filter(|(id, e)| e.pose.enabled && include(id, &e.body, &e.pose)))
    }
    fn index_for<'a>(&'a self, bodies: impl Iterator<Item = (&'a String, &'a Entry)>) -> QueryIndex<'a> {
        let mut items = bodies
            .map(|(id, e)| Item {
                data: (id.as_str(), e),
                bounds: Collider::from_entry(e).bounds_in(self.config().plane),
            })
            .collect::<Vec<_>>();
        QueryIndex {
            physics: self,
            fixed: None,
            changed: None,
            root: root(&mut items),
            items,
        }
    }
}
impl QueryIndex<'_> {
    /// A long diagonal can span most of the scene. Prune nodes and bodies
    /// outside the segment before looking them up or testing their meshes.
    pub(super) fn visit_motion(&self, motion: Motion, region: Bounds, f: &mut impl FnMut(&str, &Entry)) {
        let (origin, travel) = (motion.collider.p, motion.travel);
        // The box already fits an axis-aligned ray. Sweeps and planar
        // projections have a different footprint, so keep their usual test.
        if !matches!(motion.collider.shape, Shape::Sphere { radius: 0. })
            || self.config_plane()
            || travel.cmpne(V::ZERO).bitmask().count_ones() < 2
        {
            return self.visit(region, f);
        }
        self.visit_if(|b| {
            if !b.intersects(region) {
                return false;
            }
            // Allow more than CAST_EPS, rounding in the fixed mesh walk
            // and the scale-dependent tolerance on convex face planes.
            let padded = b.grow(1e-5 * (1. + (b.max - b.min).max_element()));
            mesh::slab(origin, travel, padded.min, padded.max).is_some()
        }, f);
    }
    pub(super) fn visit(&self, region: Bounds, f: &mut impl FnMut(&str, &Entry)) {
        self.visit_if(|b| b.intersects(region), f);
    }
    fn visit_if(&self, meets: impl Fn(Bounds) -> bool, f: &mut impl FnMut(&str, &Entry)) {
        if let Some(fixed) = &self.fixed
            && let Some(root) = &fixed.root
        {
            root.visit_if(&fixed.items, &meets, &mut |id| {
                // A probe's fixed tree may predate removal, disablement, a
                // change to mobile, or replacement under the same ID.
                let Some(changed) = &self.changed else { return f(id, &self.physics.0.bodies[id]) };
                if let Some(e) = self.physics.0.bodies.get(id)
                    && e.pose.enabled && e.body.kind == BodyKind::Static
                    && changed.binary_search(&id.as_str()).is_err()
                {
                    f(id, e)
                }
            });
        }
        if let Some(root) = &self.root {
            root.visit_if(&self.items, &meets, &mut |&(id, body)| f(id, body));
        }
    }
    pub fn most_hits(&self) -> usize {
        self.physics.most_hits()
    }
    pub fn vertical_faces(
        &self,
        x: f32,
        z: f32,
        filter: &QueryFilter,
        mut visit: impl FnMut(&str, [f32; 3], [f32; 3]),
    ) {
        let mut y_min = f64::INFINITY;
        let mut y_max = f64::NEG_INFINITY;
        if let Some(fixed) = &self.fixed
            && let Some(root) = &fixed.root
        {
            let b = root.bounds();
            y_min = y_min.min(b.min.y);
            y_max = y_max.max(b.max.y);
        }
        if let Some(root) = &self.root {
            let b = root.bounds();
            y_min = y_min.min(b.min.y);
            y_max = y_max.max(b.max.y);
        }
        if !y_min.is_finite() || !y_max.is_finite() {
            return;
        }
        let bounds = Bounds {
            min: dvec3(f64::from(x), y_min, f64::from(z)),
            max: dvec3(f64::from(x), y_max, f64::from(z)),
        }
        .grow(CAST_EPS);
        self.visit(bounds, &mut |id, e| {
            if !filter.admits(id, &e.body) {
                return;
            }
            Collider::from_entry(e).vertical(bounds, |p, n| visit(id, arr(p), arr(n)))
        })
    }
    pub fn query(&self, terrain: &Terrain, q: &PhysicsQuery) -> Result<Vec<Hit>> {
        self.physics.query_at(terrain, q, ScanTime::Indexed(self), None)
    }
    /// Whether an upright round solid touches any body on a straight way: whether a sweep there
    /// (an overlap, without a displacement) hits anything but the ground. A sweep looks for the
    /// nearest hit and describes it. This stops at the first.
    pub fn touches(&self, shape: &Shape, at: [f32; 3], displacement: [f32; 3], filter: &QueryFilter) -> Result<bool> {
        if !matches!(shape, Shape::Sphere { .. } | Shape::Capsule { .. }) || self.config_plane() {
            return Err("only a sphere or a capsule in a 3D world can be asked for a touch".into());
        }
        shape.validate()?;
        check_transform(at, IDENTITY)?;
        if !bounded(displacement, MAX_POSITION) {
            return Err("Invalid sweep displacement".into());
        }
        let motion = Motion {
            collider: Collider { shape, hull: None, tree: None, p: vec(at), q: Q::IDENTITY },
            travel: vec(displacement),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let bounds = motion.bounds().grow(CAST_EPS);
        let mut hit = false;
        self.visit(bounds, &mut |id, e| {
            if hit
                || !e.pose.enabled
                || filter.ignore.as_deref() == Some(id)
                || (!filter.sensors && e.body.sensor)
                || e.body.layer & filter.mask == 0
                || e.body.mask & filter.layer == 0
            {
                return;
            }
            let other = Collider::from_entry(e);
            hit = bounds.intersects(other.bounds()) && geometry::touches(motion, Motion::still(other));
        });
        Ok(hit)
    }
    fn config_plane(&self) -> bool {
        self.physics.config().plane.is_some()
    }
}

/// The bodies near a few places, for a look at the world between two ticks. The tree over what
/// rests is the one that the tick keeps. The others are few, or cost the tick far more than this.
pub struct Nearby<'a> {
    physics: &'a Physics,
    still: Option<super::solver::Resting>,
    others: Vec<(Bounds, &'a str, &'a Entry)>,
}
impl Physics {
    pub fn nearby(&self) -> Nearby<'_> {
        let plane = self.config().plane;
        let groups = self.0.groups();
        let still = groups.as_ref().map(|g| g.rest());
        let moving: Vec<(&String, &Entry)> = match &groups {
            Some(groups) => groups.movers(&self.0.bodies).into_iter().filter(|(_, e)| e.body.kind != BodyKind::Static).collect(),
            None => self.0.bodies.iter().collect(),
        };
        let enabled = moving.into_iter().filter(|(_, e)| e.pose.enabled);
        let others = enabled.map(|(id, e)| (Collider::from_entry(e).bounds_in(plane), id.as_str(), e)).collect();
        Nearby { physics: self, still, others }
    }
}
impl<'a> Nearby<'a> {
    /// The enabled bodies whose bounds touch the box from `min` to `max`, in no fixed order.
    pub fn within(&self, min: [f32; 3], max: [f32; 3], filter: &QueryFilter, mut visit: impl FnMut(&'a str, &'a Body, &'a Pose)) {
        let region = Bounds { min: vec(min), max: vec(max) };
        let mut near = |id: &'a str, e: &'a Entry| {
            if filter.admits(id, &e.body) {
                visit(id, &e.body, &e.pose);
            }
        };
        if let Some(still) = &self.still {
            let plane = self.physics.config().plane;
            still.visit(region, &mut |id| {
                let Some((id, e)) = self.physics.0.bodies.get_key_value(id) else { return };
                if e.pose.enabled && Collider::from_entry(e).bounds_in(plane).intersects(region) {
                    near(id, e);
                }
            });
        }
        for &(_, id, e) in self.others.iter().filter(|(bounds, ..)| bounds.intersects(region)) {
            near(id, e);
        }
    }
    /// Where the vertical line through each of `lines` meets the faces of the body `id`: the
    /// number of the line, the place and the normal.
    pub fn faces_below(&self, id: &str, lines: impl Iterator<Item = [f32; 2]>, mut visit: impl FnMut(usize, [f32; 3], [f32; 3])) {
        let Some(e) = self.physics.0.bodies.get(id).filter(|e| e.pose.enabled) else { return };
        let collider = Collider::from_entry(e);
        let all = collider.bounds_in(self.physics.config().plane);
        let many = lines.size_hint().0 >= 8 && matches!(collider.shape, Shape::Mesh { .. });
        let columns = lines.fuse().enumerate().filter_map(|(k, [x, z])| {
            let line = Bounds { min: dvec3(f64::from(x), all.min.y, f64::from(z)), max: dvec3(f64::from(x), all.max.y, f64::from(z)) }.grow(CAST_EPS);
            line.intersects(all).then_some((k, line))
        });
        if many {
            collider.mesh_columns(columns, |k, p, n| visit(k, arr(p), arr(n)));
        } else {
            for (k, line) in columns {
                collider.vertical(line, |p, n| visit(k, arr(p), arr(n)));
            }
        }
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
    still: Still,
    items: Vec<Item<String>>,
    root: Option<Node>,
}
/// What needs no new tree in every frame.
enum Still {
    Fixed(std::sync::Arc<Fixed>),
    /// The static bodies and the groups that rest.
    Resting(super::solver::Resting),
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
        let item = |(id, e): (&String, &Entry)| {
            if !e.pose.enabled || e.body.kind == BodyKind::Static {
                return None;
            }
            let mut bounds = Collider::from_entry(e).bounds_in(plane);
            if e.body.kind == BodyKind::Kinematic {
                // A controller probes its old support and its destination
                // pose after platform carry. Both must reach the exact scan.
                bounds = bounds.union(ScanTime::Target.collider(e).bounds_in(plane));
            }
            Some(Item { bounds, data: id.clone() })
        };
        let (still, mut items) = match p.0.groups() {
            Some(groups) => {
                (Still::Resting(groups.rest()), groups.movers(&p.0.bodies).into_iter().filter_map(item).collect::<Vec<_>>())
            }
            None => (Still::Fixed(p.0.fixed.get(p)), p.0.bodies.iter().filter_map(item).collect()),
        };
        Self { still, root: root(&mut items), items }
    }
    /// Return the number of bounds that were tested.
    pub(super) fn visit(&self, p: &Physics, bounds: Bounds, f: &mut impl FnMut(&str, &Entry)) -> usize {
        let mut near = |id: &str| f(id, &p.0.bodies[id]);
        let visit = |items: &[_], root: &Option<Node>, near: &mut dyn FnMut(&str)| {
            root.as_ref().map_or(0, |root| root.visit(items, bounds, &mut |id: &String| near(id)))
        };
        let still = match &self.still {
            Still::Fixed(fixed) => visit(&fixed.items, &fixed.root, &mut near),
            Still::Resting(rest) => rest.visit(bounds, &mut near),
        };
        still + visit(&self.items, &self.root, &mut near)
    }
}
impl FrameQueries {
    /// Small scenes and individual queries avoid the index construction cost.
    const MIN_BODIES: usize = 32;
    const MIN_QUERIES: usize = 6;
    /// Whether the tree costs less than going through all bodies once.
    pub(in crate::physics) fn cheap(p: &Physics) -> bool {
        p.0.few()
    }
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
            && (self.many.get() || stats.scans >= Self::MIN_QUERIES as u64 || Self::cheap(p))
        {
            let tree = self.tree.get_or_init(|| FrameTree::build(p));
            stats.builds = 1;
            stats.bounds_tests += tree.visit(p, bounds, &mut |id, e| {
                stats.candidates += 1;
                f(id, e)
            }) as u64;
        } else {
            stats.candidates += p.len() as u64;
            for (id, e) in &p.0.bodies {
                f(id, e)
            }
        }
        self.stats.set(stats);
    }
}

#[cfg(test)]
mod ray_tests {
    use super::*;

    #[test]
    fn probe_rays_follow_sparse_changes_to_fixed_bodies() {
        let t = Terrain { form: crate::Landform::Void, ..Default::default() };
        let mut p = Physics::default();
        let wall = Body { kind: BodyKind::Static, shape: Shape::Box { half_extents: [0.5; 3] }, ..Default::default() };
        for k in 0..160 {
            p.insert(&format!("w{k:03}"), &wall, [k as f32 * 2., 0., 0.], IDENTITY).unwrap();
        }
        // The renderer receives a clone while the tick worker already
        // owns the next frame. Neither frame has needed a tree yet.
        let mut earlier = p.clone();
        let initial = earlier.probe_index().fixed.unwrap();
        assert!(std::sync::Arc::ptr_eq(&initial, p.query_index().fixed.as_ref().unwrap()));
        earlier.remove("w000").unwrap();
        assert!(!std::sync::Arc::ptr_eq(&initial, earlier.query_index().fixed.as_ref().unwrap()));
        let original = p.clone();
        assert!(p.probe_index().changed.is_none());
        p.remove("w000").unwrap();
        // No replacement bounds to add, but the old wall must be skipped.
        let removed = p.probe_index();
        let ray = PhysicsQuery::Ray {
            origin: [-1., 0., 0.],
            direction: [1., 0., 0.],
            distance: 5.,
            filter: QueryFilter::default(),
        };
        assert!(removed.changed.as_ref().unwrap().is_empty());
        assert_eq!(removed.query(&t, &ray).unwrap(), p.query(&t, &ray).unwrap());
        p.apply("w001", BodyAction::Enabled(false)).unwrap();
        p.apply("w002", BodyAction::Teleport { translation: [4., 0., 10.], rotation: IDENTITY }).unwrap();
        p.remove("w003").unwrap();
        p.insert("w003", &Body { kind: BodyKind::Kinematic, ..wall.clone() }, [6., 0., 0.], IDENTITY).unwrap();
        p.remove("w004").unwrap();
        p.insert("w004", &Body { shape: Shape::Box { half_extents: [1., 1., 3.] }, ..wall.clone() }, [8., 0., 0.], IDENTITY).unwrap();
        // An extra wall at the exact same distance as one in the old tree.
        p.insert("new", &wall, [10., 0., 0.], IDENTITY).unwrap();
        p.remove("w159").unwrap();
        let index = p.probe_index();
        assert!(std::sync::Arc::ptr_eq(&initial, index.fixed.as_ref().unwrap()));
        assert_eq!(index.changed.as_ref().unwrap().as_slice(), ["new", "w002", "w004"]);
        for (origin, direction) in [
            ([-1., 0., 0.], [1., 0., 0.]),
            ([9.25, 0., 0.], [1., 0., 0.]), // The equal-distance walls straddle a limit of one.
            ([321., 0., 0.], [-1., 0., 0.]),
            ([-1., 0., 10.], [1., 0., 0.]),
            ([8., 0., -4.], [0., 0., 1.]),
            ([-1., 0., 3.], [1., 0., -0.2]),
        ] {
            for limit in [1, 8, 200] {
                let q = PhysicsQuery::Ray { origin, direction, distance: 330., filter: QueryFilter { limit, ..Default::default() } };
                assert_eq!(index.query(&t, &q).unwrap(), p.query(&t, &q).unwrap(), "{q:?}");
            }
        }
        for k in 10..30 {
            p.apply(&format!("w{k:03}"), BodyAction::Enabled(false)).unwrap();
        }
        let rebuilt = p.probe_index();
        assert!(rebuilt.changed.is_none());
        assert!(!std::sync::Arc::ptr_eq(&initial, rebuilt.fixed.as_ref().unwrap()));
        assert!(std::sync::Arc::ptr_eq(&initial, original.probe_index().fixed.as_ref().unwrap()));
    }

    #[test]
    fn a_diagonal_tests_only_the_bodies_on_its_way() {
        let mut p = Physics::default();
        for z in 0..24 {
            for x in 0..24 {
                let body = Body {
                    kind: if x % 3 == 0 { BodyKind::Kinematic } else { BodyKind::Static },
                    shape: Shape::Box { half_extents: [0.5; 3] },
                    ..Default::default()
                };
                p.insert(&format!("wall{x}r{z}"), &body, [x as f32 * 3., 0., z as f32 * 3.], IDENTITY).unwrap();
            }
        }
        let index = p.query_index();
        let point = Shape::Sphere { radius: 0. };
        let motion = Motion {
            collider: Collider { shape: &point, hull: None, tree: None, p: dvec3(-1., 0., -1.), q: Q::IDENTITY },
            travel: dvec3(71., 0., 71.),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let region = motion.bounds().grow(CAST_EPS);
        let (mut boxed, mut crossed) = (0, 0);
        index.visit(region, &mut |_, _| boxed += 1);
        index.visit_motion(motion, region, &mut |_, _| crossed += 1);
        assert_eq!((boxed, crossed), (24 * 24, 24));

        let terrain = Terrain { form: crate::Landform::Void, ..Default::default() };
        for (origin, direction, distance) in [
            ([-50_000., 35_000., 40_000.], [50_000., -35_000., -40_000.], 75_000.),
            ([-1., 0., -1.], [1., 0., 1.], 101.),
            ([70., 0.5, 70.], [-1., 0., -1.], 101.),
            ([-1., 0.5_f32.next_up(), -1.], [1., 0., 1.], 101.),
            ([0., 0., 0.], [1., 0., 1.], 0.),
            ([0., 0., 0.], [0., -1., 0.], 1.),
            ([-1., 0., 0.5], [1., 0., 0.], 0.5),
            ([0., 0., -1.], [f32::from_bits(1), 0., 1.], 101.),
            ([0., 0., -1.], [-1., 0., 1.], 2.),
        ] {
            let q = PhysicsQuery::Ray { origin, direction, distance, filter: QueryFilter { limit: 8, ..Default::default() } };
            let hits = p.query(&terrain, &q).unwrap();
            assert!(!hits.is_empty(), "{q:?}");
            assert_eq!(index.query(&terrain, &q).unwrap(), hits, "{q:?}");
        }
    }
}
