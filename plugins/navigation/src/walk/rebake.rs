//! Repairs the bake while the game runs. When a baked body moves or is
//! disabled, the grid columns under its old and new footprint are emptied at
//! once and rebuilt a few per tick with the tests of the bake itself. The
//! repaired mesh is a cache. A snapshot stores the patch: every span that
//! differs from the bake, from which the cache is rebuilt exactly.
use super::*;
use bake::{Context, Layer, Span, Stats};
use graph::Edge;

type Pose = (Point, [f32; 4]);
/// A baked body that is not as the patch has it: its id, the pose it had and has, the version of
/// its shape, and the parts that changed if it is otherwise the same.
type Moved<'a> = (&'a str, Option<Pose>, Option<Pose>, u64, Option<Vec<[Point; 2]>>);
type Pair = std::result::Result<[Cell; 2], String>;
/// to, cost in millimetres, link, sides.
type Compact = (Cell, u32, Option<u16>, Option<[Cell; 2]>);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Record {
    column: usize,
    at: Point,
    normal: Point,
    support: String,
    edges: Vec<Compact>,
}
/// A map by cell or column, held in parts that states share. A repair writes a few columns in a
/// tick, and copies the parts they lie in rather than all that was repaired before.
#[derive(Clone, Debug, PartialEq)]
struct Parts<V>(BTreeMap<u32, Arc<BTreeMap<u32, V>>>);
impl<V> Default for Parts<V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}
impl<V: Clone> Parts<V> {
    fn insert(&mut self, key: u32, value: V) {
        Arc::make_mut(self.0.entry(key >> 6).or_default()).insert(key, value);
    }
}
impl<V> Parts<V> {
    fn iter(&self) -> impl Iterator<Item = (&u32, &V)> {
        self.0.values().flat_map(|part| part.iter())
    }
}
impl<V: Serialize> Serialize for Parts<V> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_map(self.iter())
    }
}
impl<'de, V: Clone + Deserialize<'de>> Deserialize<'de> for Parts<V> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let mut out = Self::default();
        for (key, value) in BTreeMap::deserialize(d)? {
            out.insert(key, value);
        }
        Ok(out)
    }
}
/// One profile's difference from the bake.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Strip {
    len: usize,
    spans: Parts<Option<Record>>,
    columns: Parts<Vec<Cell>>,
    links: Vec<Pair>,
    /// Generated links by slot: kind and landing cells.
    hops: Vec<Option<(Kind, Cell, Cell)>>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Patch {
    /// Counts every tick on which the mesh changed. Zero is the bake.
    epoch: u32,
    /// Baked bodies away from their baked pose. None is a disabled or demolished body.
    fixed: BTreeMap<String, Option<Pose>>,
    /// Latest applied physics `shape_version` for baked bodies whose collider shape changed in
    /// place (e.g. a breakable building losing wall pieces or settling rubble).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shape_versions: BTreeMap<String, u64>,
    /// Emptied columns that still wait for their floors, by profile order.
    dirty: BTreeSet<(u8, usize)>,
    /// Columns whose spans offer their generated links again.
    sources: BTreeSet<(u8, usize)>,
    relink: bool,
    layers: BTreeMap<String, Strip>,
    jobs: u32,
    columns: u64,
}
impl Patch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    fn busy(&self) -> bool {
        self.relink || !self.dirty.is_empty() || !self.sources.is_empty()
    }
    pub fn summary(&self) -> Value {
        json!({"epoch":self.epoch,"jobs":self.jobs,"columns":self.columns,
            "pending":self.dirty.len()+self.sources.len(),"busy":self.busy(),
            "moved":self.fixed.keys().collect::<Vec<_>>()})
    }
}
/// A patch in a snapshot, as if it were not shared.
pub(super) mod whole {
    use super::*;
    pub fn serialize<S: serde::Serializer>(patch: &Arc<Patch>, s: S) -> std::result::Result<S::Ok, S::Error> {
        patch.as_ref().serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Arc<Patch>, D::Error> {
        Patch::deserialize(d).map(Arc::new)
    }
}
pub(super) fn untouched(patch: &Arc<Patch>) -> bool {
    patch.is_empty()
}
pub(super) fn never(tick: &u32) -> bool {
    *tick == 0
}

/// A mesh with a patch applied, and how high each of its bodies reaches, once that was asked.
#[derive(Clone)]
struct Built {
    mesh: Arc<Mesh>,
    world: Arc<WorldMesh>,
    tall: Arc<BTreeMap<String, [f32; 2]>>,
}
impl Built {
    fn new(mesh: Arc<Mesh>, tall: Arc<BTreeMap<String, [f32; 2]>>) -> Self {
        let world = Arc::new(WorldMesh::from_handle(Box::new(MeshHandle(mesh.clone()))));
        Self { mesh, world, tall }
    }
}
/// The repaired mesh. It never takes part in equality or in a snapshot.
#[derive(Clone, Default)]
pub(super) struct Cache(std::sync::OnceLock<Built>);
impl Cache {
    fn get_or_init(&self, build: impl FnOnce() -> Mesh) -> &Built {
        self.0.get_or_init(|| Built::new(Arc::new(build()), Arc::default()))
    }
}
/// One step of a repair, from the patch before it to the one after. The engine and a plugin may
/// each have followers in the same world, and all of them walk on the same floor: whoever comes
/// first repairs it and leaves this for the others.
struct Repair {
    base: String,
    budget: usize,
    /// Whether columns were to be rebuilt, not just emptied.
    due: bool,
    moved: Vec<(String, Option<Pose>, u64)>,
    before: Arc<Patch>,
    after: Arc<Patch>,
    built: Built,
    touched: BTreeMap<String, BTreeSet<Cell>>,
    worked: bool,
}
impl Repair {
    fn starts_from(&self, patch: &Arc<Patch>) -> bool {
        let brief = |p: &Patch| (p.epoch, p.jobs, p.columns, p.dirty.len(), p.sources.len());
        // Two states that were read from a snapshot come together again here.
        Arc::ptr_eq(&self.before, patch) || brief(&self.before) == brief(patch) && self.before == *patch
    }
}
impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.get().is_some() { "Cache(built)" } else { "Cache(empty)" })
    }
}

fn blank() -> Span {
    Span {
        column: usize::MAX,
        at: [0.; 3],
        normal: [0.; 3],
        support: Arc::from(""),
        poly: u32::MAX,
        edges: Default::default(),
    }
}
fn removed() -> Link {
    hop::generated(Kind::Passage, 0, 0, [0.; 3], [0.; 3], 0.)
}
/// Grow [minX,minZ,maxX,maxZ] over a shape at a pose.
pub(super) fn footprint(shape: &Shape, pose: Pose, out: &mut [f32; 4]) {
    let q = glam::Quat::from_array(pose.1).normalize();
    let o = Vec3::from(pose.0);
    let mut add = |p: Vec3, r: f32| {
        let w = o + q * p;
        *out = [out[0].min(w.x - r), out[1].min(w.z - r), out[2].max(w.x + r), out[3].max(w.z + r)];
    };
    match shape {
        Shape::Sphere { radius } => add(Vec3::ZERO, *radius),
        Shape::Capsule { radius, half_height } => {
            add(Vec3::Y * *half_height, *radius);
            add(Vec3::NEG_Y * *half_height, *radius)
        }
        Shape::Box { half_extents: [x, y, z] } => {
            for i in 0..8 {
                let sign = |bit: u32| if i & bit == 0 { -1. } else { 1. };
                add(vec3(sign(1) * x, sign(2) * y, sign(4) * z), 0.)
            }
        }
        Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => {
            for v in vertices {
                add(Vec3::from(*v), 0.)
            }
        }
        Shape::Compound { parts } => {
            for part in parts {
                footprint(part, pose, out)
            }
        }
        // Each end disc lies within its radius of its centre in X and Z,
        // whatever its tilt. A cone's apex is covered by the same bound.
        Shape::Cylinder { radius, half_height, center, axis } | Shape::Cone { radius, half_height, center, axis } => {
            let (c, a) = (Vec3::from(*center), Vec3::from(*axis));
            add(c - a * *half_height, *radius);
            add(c + a * *half_height, *radius)
        }
    }
}

impl Layer {
    /// Empty these columns. Their spans die and every edge that used one,
    /// as an end or as the side of a diagonal, goes with them.
    fn clear(&mut self, columns: &BTreeSet<usize>, authored: usize, touched: &mut BTreeSet<Cell>) {
        let mut dead = BTreeSet::new();
        for &c in columns {
            dead.extend(std::mem::take(&mut self.columns[c]).iter().copied());
        }
        if dead.is_empty() {
            return;
        }
        let mut near = BTreeSet::new();
        for &c in columns {
            for (dx, dz) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                if let Some(n) = self.grid.offset(c, dx, dz) {
                    near.extend(self.columns[n].iter().copied());
                }
            }
        }
        for id in near {
            let edges = &mut self.spans[id as usize].edges;
            let before = edges.len();
            edges.retain(|e| {
                e.link.is_some()
                    || !(dead.contains(&e.to) || e.sides.is_some_and(|s| s.iter().any(|k| dead.contains(k))))
            });
            if edges.len() != before {
                touched.insert(id);
            }
        }
        for i in 0..self.links.len() {
            let Ok([a, b]) = self.links[i] else {
                continue;
            };
            if !dead.contains(&a) && !dead.contains(&b) {
                continue;
            }
            for end in [a, b] {
                if !dead.contains(&end) {
                    self.spans[end as usize].edges.retain(|e| e.link != Some(i as u16));
                    touched.insert(end);
                }
            }
            if i >= authored {
                self.links[i] = Err("removed".into());
                self.hops[i - authored] = removed();
                self.spare.insert((i - authored) as u16);
            } else {
                self.links[i] = Err("rebaking".into());
            }
        }
        for id in dead {
            self.spans[id as usize] = blank();
            self.free.insert(id);
            touched.insert(id);
        }
    }
    /// A diagonal passage between two spans of diagonal columns, where both
    /// orthogonal ways round exist. Oriented from the lower row like the bake.
    fn cross(&mut self, c: &Context<'_>, links: &[Link], m: Cell, n: Cell, touched: &mut BTreeSet<Cell>) -> Result<()> {
        let w = self.grid.width;
        let row = |k: Cell| self.spans[k as usize].column / w;
        let (a, b) = if row(m) < row(n) { (m, n) } else { (n, m) };
        if self.spans[a as usize].edges.iter().any(|e| e.to == b && e.sides.is_some()) {
            return Ok(());
        }
        let (from, to) = (self.spans[a as usize].column, self.spans[b as usize].column);
        let dx = (to % w) as i32 - (from % w) as i32;
        let (Some(x), Some(z)) = (
            self.through(a, b, self.grid.offset(from, dx, 0).unwrap()),
            self.through(a, b, self.grid.offset(from, 0, 1).unwrap()),
        ) else {
            return Ok(());
        };
        let open = c.connect(&self.profile, &self.span(a), &self.span(b), links)?;
        if graph::edges(a, b, self, Some([x, z]), open) {
            touched.extend([a, b]);
        }
        Ok(())
    }
    /// Give one emptied column its floors and passages back.
    fn rebuild(
        &mut self,
        c: &Context<'_>,
        config: &Config,
        column: usize,
        room: &mut usize,
        touched: &mut BTreeSet<Cell>,
    ) -> Result<()> {
        let mut floors = vec![];
        c.column(&self.profile, &self.grid, column, &mut Stats::default(), &mut floors)?;
        let walk = self.profile.medium.is_walk();
        let mut fresh = vec![];
        for (at, normal, support) in floors {
            let id = match self.free.pop_first() {
                Some(id) => id,
                None if *room == 0 => {
                    return Err(format!("navigation exceeds {MAX_CELLS} walkable floor spans"));
                }
                None => {
                    *room -= 1;
                    self.spans.push(blank());
                    self.spans.len() as Cell - 1
                }
            };
            self.spans[id as usize] = Span { column, at, normal, support: Arc::from(support), ..blank() };
            self.columns[column].push(id);
            fresh.push(id);
            touched.insert(id);
        }
        if !walk {
            for &m in &fresh {
                self.lattice(c, m, touched)?;
            }
            return Ok(());
        }
        let links = &config.links;
        // The bake tests a passage from the lower column of the pair.
        for (dx, dz, forward) in [(1, 0, true), (-1, 0, false), (0, 1, true), (0, -1, false)] {
            let Some(next) = self.grid.offset(column, dx, dz) else {
                continue;
            };
            for &m in &fresh {
                for slot in 0..self.columns[next].len() {
                    let n = self.columns[next][slot];
                    let (a, b) = if forward { (m, n) } else { (n, m) };
                    let open = c.connect(&self.profile, &self.span(a), &self.span(b), links)?;
                    if graph::edges(a, b, self, None, open) {
                        touched.insert(n);
                    }
                }
            }
        }
        for (dx, dz) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
            // Diagonals that start here, then the one that cuts this corner.
            if let Some(next) = self.grid.offset(column, dx, dz) {
                for &m in &fresh {
                    for slot in 0..self.columns[next].len() {
                        self.cross(c, links, m, self.columns[next][slot], touched)?;
                    }
                }
            }
            let (Some(p), Some(q)) = (self.grid.offset(column, dx, 0), self.grid.offset(column, 0, dz)) else {
                continue;
            };
            for i in 0..self.columns[p].len() {
                for j in 0..self.columns[q].len() {
                    self.cross(c, links, self.columns[p][i], self.columns[q][j], touched)?;
                }
            }
        }
        Ok(())
    }
    /// Withdraw and offer again the generated links that start in a column.
    fn reoffer(&mut self, c: &Context<'_>, config: &Config, column: usize, touched: &mut BTreeSet<Cell>) -> Result<()> {
        let base = config.links.len();
        for slot in 0..self.columns[column].len() {
            let from = self.columns[column][slot];
            let before = self.spans[from as usize].edges.clone();
            let mut gone = vec![];
            self.spans[from as usize].edges.retain(|e| match e.link {
                Some(k) if k as usize >= base => {
                    gone.push(k as usize);
                    false
                }
                _ => true,
            });
            for k in gone {
                self.links[k] = Err("removed".into());
                self.hops[k - base] = removed();
                self.spare.insert((k - base) as u16);
            }
            self.offer(c, config, from)?;
            let after = &mut self.spans[from as usize].edges;
            after.sort_by_key(|e| (e.to, e.link));
            if *after != before {
                touched.insert(from);
            }
        }
        Ok(())
    }
    /// Resolve every authored link again once the floor is whole.
    fn relink(&mut self, c: &Context<'_>, config: &Config, touched: &mut BTreeSet<Cell>) -> Result<()> {
        for i in 0..config.links.len() {
            let tag = Some(i as u16);
            let held = |layer: &Self, pair: &Pair| {
                pair.iter()
                    .flatten()
                    .flat_map(|&k| layer.spans[k as usize].edges.iter().filter(|e| e.link == tag).copied())
                    .collect::<Vec<_>>()
            };
            let old = self.links[i].clone();
            let before = held(self, &old);
            for &end in old.iter().flatten() {
                self.spans[end as usize].edges.retain(|e| e.link != tag);
            }
            self.links[i] = self.attach(c, config, i)?;
            let new = self.links[i].clone();
            if new != old || held(self, &new) != before {
                touched.extend(old.iter().flatten());
                touched.extend(new.iter().flatten());
            }
        }
        Ok(())
    }
    fn unmerge(&mut self) {
        self.lazy.clear();
        if !self.polygons.is_empty() {
            self.polygons.clear();
            self.portals.clear();
            for span in &mut self.spans {
                span.poly = u32::MAX
            }
        }
        self.stats.portals = 0;
    }
    fn strip(&self, strip: &mut Strip, authored: usize, touched: &BTreeSet<Cell>, columns: &BTreeSet<usize>) {
        strip.len = self.spans.len();
        for &id in touched {
            let s = &self.spans[id as usize];
            let record = (!s.dead()).then(|| Record {
                column: s.column,
                at: s.at,
                normal: s.normal,
                support: s.support.to_string(),
                edges: s.edges.iter().map(|e| (e.to, e.cost, e.link, e.sides)).collect(),
            });
            strip.spans.insert(id, record);
        }
        for &c in columns {
            strip.columns.insert(c as u32, self.columns[c].to_vec());
        }
        strip.links = self.links[..authored].to_vec();
        strip.hops = (0..self.hops.len())
            .map(|k| self.links[authored + k].as_ref().ok().map(|&[a, b]| (self.hops[k].kind, a, b)))
            .collect();
    }
}

impl Patch {
    /// The baked bodies, in order, that can matter to the columns whose turn is next. A town has
    /// hundreds and a tick repairs a corner of one of them.
    fn near<'a>(
        &self,
        base: &'a Mesh,
        layers: &BTreeMap<String, Arc<Layer>>,
        fixed: &'a BTreeMap<String, Pose>,
        budget: usize,
    ) -> Vec<&'a str> {
        // Links reach further than a step does.
        let mut all = self.dirty.len() <= budget
            && (!self.sources.is_empty() || self.relink && !base.config.links.is_empty());
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &(ordinal, column) in self.dirty.iter().take(budget) {
            let Some(layer) = layers.values().nth(ordinal as usize) else {
                continue;
            };
            let (grid, p) = (&layer.grid, &layer.profile);
            all |= !p.medium.is_walk();
            let reach = 3. * p.radius + p.padding + 2. * Vec2::from(grid.spacing).length() + 0.5;
            let [x, z] = grid.centre(column);
            rect = [rect[0].min(x - reach), rect[1].min(z - reach), rect[2].max(x + reach), rect[3].max(z + reach)];
        }
        let apart = |b: &[f32; 4]| b[0] > rect[2] || b[2] < rect[0] || b[1] > rect[3] || b[3] < rect[1];
        fixed
            .keys()
            .filter(|id| {
                all || self.fixed.contains_key(*id)
                    || self.shape_versions.contains_key(*id)
                    || base.fixed_bounds.get(*id).is_none_or(|b| !apart(b))
            })
            .map(String::as_str)
            .collect()
    }
    /// The bake with this patch applied. The cache holds exactly this.
    pub fn rebuild(&self, base: &Mesh) -> Mesh {
        let mut mesh = base.clone();
        mesh.revision = world::fingerprint(&(&base.revision, self.epoch));
        for (id, pose) in &self.fixed {
            match pose {
                Some(pose) => Arc::make_mut(&mut mesh.fixed).insert(id.clone(), *pose),
                None => Arc::make_mut(&mut mesh.fixed).remove(id),
            };
        }
        let authored = base.config.links.len();
        for (name, strip) in &self.layers {
            let Some(layer) = mesh.layers.get_mut(name).filter(|l| l.mosaic.is_none()).map(Arc::make_mut) else {
                continue;
            };
            layer.spans.resize_with(strip.len.max(layer.spans.len()), blank);
            for (&id, record) in strip.spans.iter() {
                if id as usize >= layer.spans.len() {
                    continue;
                }
                layer.spans[id as usize] = match record {
                    Some(r) => Span {
                        column: r.column,
                        at: r.at,
                        normal: r.normal,
                        support: Arc::from(r.support.as_str()),
                        edges: r.edges.iter().map(|&(to, cost, link, sides)| Edge { to, cost, link, sides }).collect(),
                        ..blank()
                    },
                    None => blank(),
                }
            }
            for (&c, list) in strip.columns.iter() {
                if let Some(column) = layer.columns.get_mut(c as usize) {
                    *column = bake::ColSpans::from_slice(list)
                }
            }
            layer.free = (0..layer.spans.len() as Cell).filter(|&k| layer.spans[k as usize].dead()).collect();
            layer.links = strip.links.clone();
            layer.links.resize(authored, Err("rebaking".into()));
            let width = 2. * (layer.profile.radius + layer.profile.padding);
            layer.hops.clear();
            layer.spare.clear();
            for (slot, hop) in strip.hops.iter().enumerate() {
                let live = hop.filter(|&(_, a, b)| (a.max(b) as usize) < layer.spans.len());
                layer.hops.push(match live {
                    Some((kind, a, b)) => {
                        hop::generated(kind, a, b, layer.spans[a as usize].at, layer.spans[b as usize].at, width)
                    }
                    None => removed(),
                });
                layer.links.push(match live {
                    Some((_, a, b)) => Ok([a, b]),
                    None => Err("removed".into()),
                });
                if live.is_none() {
                    layer.spare.insert(slot as u16);
                }
            }
            layer.index();
            layer.unmerge()
        }
        mesh
    }
}

impl Agents {
    /// The bake as repaired so far. Every reader of the mesh during play
    /// should come through here.
    pub fn mesh<'a>(&'a self, base: &'a Mesh) -> &'a Mesh {
        if self.patch.is_empty() {
            return base;
        }
        &self.cache.get_or_init(|| self.patch.rebuild(base)).mesh
    }
    pub(super) fn world_mesh<'a>(&'a self, base: &'a WorldMesh) -> &'a WorldMesh {
        if self.patch.is_empty() {
            return base;
        }
        let Ok(inner) = unwrap_mesh(base) else {
            return base;
        };
        &self.cache.get_or_init(|| self.patch.rebuild(inner)).world
    }
    pub(super) fn current(&self, base: &Mesh) -> Option<Arc<Mesh>> {
        (!self.patch.is_empty())
            .then(|| self.cache.get_or_init(|| self.patch.rebuild(base)).mesh.clone())
    }
    /// Notice baked bodies that moved, then spend this tick's rebuild budget.
    pub(super) fn sync(
        &mut self,
        base: &Mesh,
        t: &Terrain,
        physics: &Physics,
        water: Option<&dyn world::plugin::services::WaterField>,
    ) -> Result<()> {
        let budget = base.config.rebake_per_tick;
        // Tiles keep no poses of bodies, so a streamed region has nothing to repair.
        if budget == 0 || base.tiled.is_some() {
            return Ok(());
        }
        let mut moved = Vec::<Moved<'_>>::new();
        let mut bodies = physics.bodies().peekable();
        for (id, baked) in base.fixed.iter() {
            while bodies.next_if(|(key, ..)| *key < id.as_str()).is_some() {}
            let applied = self.patch.fixed.get(id).copied().unwrap_or(Some(*baked));
            let applied_ver = self.patch.shape_versions.get(id).copied().unwrap_or(0);
            let now = bodies
                .next_if(|(key, ..)| *key == id.as_str())
                .filter(|(_, _, p)| p.enabled)
                .map(|(_, _, p)| (p.translation, p.rotation));
            let now_ver = physics.shape_version(id);
            if now != applied || now_ver != applied_ver {
                // A wall that lost a stone in its place changed only there.
                let parts = (now == applied && now.is_some())
                    .then(|| physics.reshaped(id, applied_ver))
                    .flatten();
                moved.push((id.as_str(), applied, now, now_ver, parts));
            }
        }
        let due = self.worked != self.tick;
        if moved.is_empty() && !(due && self.patch.busy()) {
            return Ok(());
        }
        let news = moved.iter().map(|m| (m.0.to_string(), m.2, m.3)).collect::<Vec<_>>();
        // Water that a plugin moves may stand elsewhere by the time the next one asks.
        let note = water.is_none().then(|| physics.note::<Repair>()).flatten().filter(|r| {
            (&r.base, r.budget, r.due) == (&base.revision, budget, due)
                && r.moved == news
                && r.starts_from(&self.patch)
        });
        let repair = match note {
            Some(repair) => repair,
            None => {
                let repair = Arc::new(self.repair(base, t, physics, water, moved, news, due)?);
                if water.is_none() {
                    physics.leave_note(repair.clone());
                }
                repair
            }
        };
        let changed = repair.after.epoch != self.patch.epoch;
        self.patch = repair.after.clone();
        self.cache = Cache(repair.built.clone().into());
        if repair.worked {
            self.worked = self.tick;
        }
        if changed {
            for agent in self.followers.values_mut() {
                agent.remesh(&repair.built.mesh.revision, &repair.touched)
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn repair(
        &self,
        base: &Mesh,
        t: &Terrain,
        physics: &Physics,
        water: Option<&dyn world::plugin::services::WaterField>,
        moved: Vec<Moved<'_>>,
        news: Vec<(String, Option<Pose>, u64)>,
        due: bool,
    ) -> Result<Repair> {
        let budget = base.config.rebake_per_tick;
        let Built { mesh: mut arc, mut tall, .. } = self.cache.get_or_init(|| self.patch.rebuild(base)).clone();
        let mut next = self.patch.clone();
        let patch = Arc::make_mut(&mut next);
        let Mesh { layers, fixed, revision, .. } = Arc::make_mut(&mut arc);
        let authored = base.config.links.len();
        let stats = layers.values().map(|l| l.stats.clone()).collect::<Vec<_>>();
        let mut touched = layers.keys().map(|k| (k.clone(), BTreeSet::new())).collect::<BTreeMap<_, _>>();
        let mut cleared = layers.keys().map(|k| (k.clone(), BTreeSet::new())).collect::<BTreeMap<_, _>>();
        if !moved.is_empty() {
            let mut rects = vec![];
            let fixed = Arc::make_mut(fixed);
            for (id, old, new, now_ver, parts) in moved {
                if !tall.is_empty() {
                    let tall = Arc::make_mut(&mut tall);
                    match new.and_then(|_| physics.bounds(id)) {
                        Some((lo, hi)) => tall.insert(id.to_string(), [lo[1], hi[1]]),
                        None => tall.remove(id),
                    };
                }
                if let Some(parts) = parts {
                    rects.extend(parts.iter().map(|[lo, hi]| [lo[0], lo[2], hi[0], hi[2]]));
                } else {
                    let mut rect = base
                        .fixed_bounds
                        .get(id)
                        .copied()
                        .unwrap_or([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
                    if let Some(body) = physics.body(id) {
                        for pose in [old, new].into_iter().flatten() {
                            footprint(&body.shape, pose, &mut rect)
                        }
                    }
                    if rect[0] <= rect[2] && rect[1] <= rect[3] {
                        rects.push(rect);
                    }
                }
                match new {
                    Some(pose) => fixed.insert(id.to_string(), pose),
                    None => fixed.remove(id),
                };
                if new == Some(base.fixed[id]) {
                    patch.fixed.remove(id);
                } else {
                    patch.fixed.insert(id.to_string(), new);
                }
                if now_ver == 0 {
                    patch.shape_versions.remove(id);
                } else {
                    patch.shape_versions.insert(id.to_string(), now_ver);
                }
            }
            if !patch.busy() {
                patch.jobs += 1;
            }
            for (ordinal, (name, layer)) in layers.iter_mut().enumerate() {
                let grid = layer.grid;
                let [l, n, r, b] = grid.bounds;
                // Far enough that every passage the body can touch has an
                // end in a cleared column.
                let reach = layer.profile.radius + layer.profile.padding + Vec2::from(grid.spacing).length() + 0.01;
                let set = cleared.get_mut(name).unwrap();
                let index = |v: f32, origin: f32, pitch: f32, count: usize| {
                    (((v - origin) / pitch).floor() as i64).clamp(0, count as i64 - 1) as usize
                };
                for rect in &rects {
                    if rect[0] - reach > r || rect[2] + reach < l || rect[1] - reach > b || rect[3] + reach < n {
                        continue;
                    }
                    let x = [rect[0] - reach, rect[2] + reach].map(|v| index(v, l, grid.spacing[0], grid.width));
                    let z = [rect[1] - reach, rect[3] + reach].map(|v| index(v, n, grid.spacing[1], grid.height));
                    for row in z[0]..=z[1] {
                        set.extend((x[0]..=x[1]).map(|col| row * grid.width + col));
                    }
                }
                if set.is_empty() {
                    continue;
                }
                Arc::make_mut(layer).clear(set, authored, touched.get_mut(name).unwrap());
                let ordinal = ordinal as u8;
                patch.dirty.extend(set.iter().map(|&c| (ordinal, c)));
                if layer.profile.medium.is_walk() && layer.profile.traversal.generates() {
                    // A generated link runs straight along one grid axis.
                    for &c in set.iter() {
                        patch.sources.insert((ordinal, c));
                        for (axis, (dx, dz)) in [(1, 0), (0, 1)].into_iter().enumerate() {
                            for k in 1..=layer.scan(axis).1 {
                                for side in [layer.grid.offset(c, dx * k, dz * k), layer.grid.offset(c, -dx * k, -dz * k)] {
                                    patch.sources.extend(side.map(|c| (ordinal, c)));
                                }
                            }
                        }
                    }
                }
            }
            patch.relink = true;
        }
        let mut relinked = false;
        let worked = patch.busy() && due;
        if worked {
            let near = patch.near(base, layers, fixed, budget);
            // Bodies come in the order of their ids.
            let is_near = || {
                let at = std::cell::Cell::new(0);
                let near = &near;
                move |id: &str| {
                    while near.get(at.get()).is_some_and(|k| *k < id) {
                        at.set(at.get() + 1)
                    }
                    near.get(at.get()).is_some_and(|k| *k == id)
                }
            };
            let solid = is_near();
            let index = physics.query_index_where(|id, _, _| solid(id));
            let soup = |b: &world::Body| matches!(b.shape, Shape::Mesh { .. } | Shape::Compound { .. });
            let solid = is_near();
            let simple = fixed
                .keys()
                .any(|id| physics.body(id).is_some_and(soup))
                .then(|| physics.query_index_where(|id, b, _| solid(id) && !soup(b)));
            let fallback = world::plugin::services::TerrainWaterRef {
                terrain: t,
                water_y: base.water_y,
            };
            let water_field: &dyn world::plugin::services::WaterField =
                water.unwrap_or(&fallback);
            let has_custom_water = water.is_some();
            if tall.is_empty() {
                let reach = |id: &String| physics.bounds(id).map(|(lo, hi)| (id.clone(), [lo[1], hi[1]]));
                tall = Arc::new(fixed.keys().filter_map(reach).collect());
            }
            let vertical = bake::vertical_range(tall.values().copied());
            let context = |layer: &Layer| Context {
                terrain: t,
                index: &index,
                simple: simple.as_ref(),
                water: water_field,
                has_custom_water,
                empty: fixed.is_empty(),
                ground: layer.profile.mask & physics.config().terrain_layer != 0,
                vertical,
            };
            let mut room = MAX_CELLS.saturating_sub(layers.values().map(|l| l.spans.len()).sum());
            let mut left = budget;
            while left > 0
                && let Some((ordinal, column)) = patch.dirty.pop_first()
            {
                left -= 1;
                patch.columns += 1;
                let (name, layer) = layers.iter_mut().nth(ordinal as usize).ok_or("navigation patch names a missing profile")?;
                cleared.get_mut(name).unwrap().insert(column);
                let c = context(layer);
                Arc::make_mut(layer).rebuild(&c, &base.config, column, &mut room, touched.get_mut(name).unwrap())?;
            }
            while left > 0
                && patch.dirty.is_empty()
                && let Some((ordinal, column)) = patch.sources.pop_first()
            {
                left -= 1;
                let (name, layer) = layers.iter_mut().nth(ordinal as usize).ok_or("navigation patch names a missing profile")?;
                let c = context(layer);
                Arc::make_mut(layer).reoffer(&c, &base.config, column, touched.get_mut(name).unwrap())?;
            }
            if patch.dirty.is_empty() && patch.sources.is_empty() && patch.relink {
                patch.relink = false;
                relinked = authored > 0;
                for (name, layer) in layers.iter_mut().filter(|_| authored > 0) {
                    if !layer.profile.medium.is_walk() {
                        continue;
                    }
                    let c = context(layer);
                    Arc::make_mut(layer).relink(&c, &base.config, touched.get_mut(name).unwrap())?;
                }
            }
        }
        let changed = touched.values().any(|set| !set.is_empty());
        if changed {
            patch.epoch += 1;
            *revision = world::fingerprint(&(&base.revision, patch.epoch));
        }
        for ((name, layer), stats) in layers.iter_mut().zip(stats) {
            if layer.stats != stats {
                Arc::make_mut(layer).stats = stats;
            }
            let set = &touched[name];
            if set.is_empty() && !patch.layers.contains_key(name) {
                continue;
            }
            // The other profiles wait for their turn as they are.
            if !set.is_empty() || !cleared[name].is_empty() || relinked {
                let layer = Arc::make_mut(layer);
                layer.index();
                layer.strip(patch.layers.entry(name.clone()).or_default(), authored, set, &cleared[name]);
                // Its areas are merged again when someone looks at them.
                layer.unmerge()
            }
        }
        Ok(Repair {
            base: base.revision.clone(),
            budget,
            due,
            moved: news,
            before: self.patch.clone(),
            after: next,
            built: Built::new(arc, tall),
            touched,
            worked,
        })
    }
}
