use super::*;
use graph::{Edge, Polygon, Portal};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Grid {
    pub width: usize,
    pub height: usize,
    pub bounds: [f32; 4],
    pub spacing: [f32; 2],
}
impl Grid {
    pub fn new(c: &Config) -> Self {
        Self::sized(c, c.cell)
    }
    /// A volume profile keeps its own, usually coarser, lattice.
    pub fn of(c: &Config, p: &Profile) -> Self {
        Self::sized(c, if p.medium.is_walk() { c.cell } else { p.volume.cell })
    }
    fn sized(c: &Config, cell: f32) -> Self {
        let [x, z, r, b] = c.bounds;
        let width = (((r - x) / cell).ceil() as usize).max(1);
        let height = (((b - z) / cell).ceil() as usize).max(1);
        Self {
            width,
            height,
            bounds: c.bounds,
            spacing: [(r - x) / width as f32, (b - z) / height as f32],
        }
    }
    pub fn count(&self) -> usize {
        self.width * self.height
    }
    pub fn column(&self, p: Point) -> Option<usize> {
        let [x, z, r, b] = self.bounds;
        if p[0] < x || p[0] > r || p[2] < z || p[2] > b {
            return None;
        }
        let col = (((p[0] - x) / self.spacing[0]) as usize).min(self.width - 1);
        let row = (((p[2] - z) / self.spacing[1]) as usize).min(self.height - 1);
        Some(row * self.width + col)
    }
    pub fn offset(&self, i: usize, x: i32, z: i32) -> Option<usize> {
        let col = (i % self.width) as i32 + x;
        let row = (i / self.width) as i32 + z;
        if col < 0 || row < 0 || col >= self.width as i32 || row >= self.height as i32 {
            return None;
        }
        Some(row as usize * self.width + col as usize)
    }
    pub fn centre(&self, i: usize) -> [f32; 2] {
        [
            self.bounds[0] + ((i % self.width) as f32 + 0.5) * self.spacing[0],
            self.bounds[1] + ((i / self.width) as f32 + 0.5) * self.spacing[1],
        ]
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Stats {
    pub samples: usize,
    slope: usize,
    submerged: usize,
    pub boundary: usize,
    ledge: usize,
    pub blocked: usize,
    headroom: usize,
    pub void: usize,
    pub accepted: usize,
    pub connections: usize,
    pub portals: usize,
    /// Generated jump, drop and climb links, and candidates that failed.
    #[serde(skip_serializing_if = "none")]
    pub traversals: usize,
    #[serde(skip_serializing_if = "none")]
    pub rejected: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}
fn none(n: &usize) -> bool {
    *n == 0
}
#[derive(Clone, Debug)]
pub(super) struct Merged {
    pub polygons: Vec<Polygon>,
    pub portals: Vec<Portal>,
    pub polys: Vec<u32>,
}
#[derive(Debug, Default)]
pub(super) struct LazyMerge(pub(super) std::sync::OnceLock<Merged>);
impl Clone for LazyMerge {
    fn clone(&self) -> Self {
        let out = std::sync::OnceLock::new();
        if let Some(m) = self.0.get() {
            let _ = out.set(m.clone());
        }
        Self(out)
    }
}
impl LazyMerge {
    pub fn clear(&mut self) {
        self.0 = std::sync::OnceLock::new();
    }
}
/// A column of `usize::MAX` marks a span removed by a runtime rebake. Its
/// ID stays allocated so that live routes never alias another floor.
#[derive(Clone, Debug)]
pub(super) struct Span {
    pub column: usize,
    pub at: Point,
    pub normal: Point,
    pub support: Arc<str>,
    pub poly: u32,
    pub edges: Edges,
}
/// The steps out of a span. Nearly all spans have the eight steps of a flat floor, so these lie in
/// the span itself.
pub(super) type Edges = smallvec::SmallVec<[Edge; 8]>;
impl Span {
    pub fn dead(&self) -> bool {
        self.column == usize::MAX
    }
}
/// A span as it is read, wherever its layer keeps it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place<'a> {
    pub column: usize,
    pub at: Point,
    pub normal: Point,
    pub support: &'a str,
}
impl Place<'_> {
    pub fn dead(&self) -> bool {
        self.column == usize::MAX
    }
}
/// The spans of one column, highest first.
pub(super) type Stack = smallvec::SmallVec<[Cell; 4]>;
/// Zero-allocation column span list for the common 0- or 1-span floor column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ColSpans {
    #[default]
    Empty,
    One([Cell; 1]),
    Many(Vec<Cell>),
}
impl ColSpans {
    #[inline]
    pub fn push(&mut self, cell: Cell) {
        match self {
            Self::Empty => *self = Self::One([cell]),
            Self::One([a]) => *self = Self::Many(vec![*a, cell]),
            Self::Many(v) => v.push(cell),
        }
    }
    #[inline]
    pub fn from_slice(s: &[Cell]) -> Self {
        match s {
            [] => Self::Empty,
            [a] => Self::One([*a]),
            many => Self::Many(many.to_vec()),
        }
    }
}
impl std::ops::Deref for ColSpans {
    type Target = [Cell];
    #[inline]
    fn deref(&self) -> &[Cell] {
        match self {
            Self::Empty => &[],
            Self::One(a) => a,
            Self::Many(v) => v,
        }
    }
}
impl std::ops::DerefMut for ColSpans {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Cell] {
        match self {
            Self::Empty => &mut [],
            Self::One(a) => a,
            Self::Many(v) => v,
        }
    }
}
impl<'a> IntoIterator for &'a ColSpans {
    type Item = &'a Cell;
    type IntoIter = std::slice::Iter<'a, Cell>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Layer {
    pub grid: Grid,
    pub profile: Profile,
    /// What a bake writes and a repair changes. Both are empty in a streamed region, which keeps its
    /// floors by cell in `mosaic`. Whoever reads a finished layer asks `span`, `at`, `edges` and
    /// `column`, which know both.
    pub spans: Vec<Span>,
    pub columns: Vec<ColSpans>,
    pub mosaic: Option<tiles::Mosaic>,
    pub polygons: Vec<Polygon>,
    pub portals: Vec<Portal>,
    /// Deferred polygon/portal merge for streamed regions (exact same result as `merge()`).
    pub lazy: LazyMerge,
    /// Landing cells per link: the authored ones, then the generated ones.
    pub links: Vec<std::result::Result<[Cell; 2], String>>,
    pub hops: Vec<Link>,
    pub stats: Stats,
    /// Span IDs and generated link slots released by a runtime rebake.
    pub free: BTreeSet<Cell>,
    pub spare: BTreeSet<u16>,
}
impl Layer {
    pub fn empty(grid: Grid, profile: &Profile) -> Self {
        Self {
            grid,
            profile: profile.clone(),
            spans: vec![],
            columns: vec![],
            mosaic: None,
            polygons: vec![],
            portals: vec![],
            lazy: LazyMerge::default(),
            links: vec![],
            hops: vec![],
            stats: Stats::default(),
            free: BTreeSet::new(),
            spare: BTreeSet::new(),
        }
    }
    /// How many IDs there are, with those of removed spans.
    pub fn len(&self) -> usize {
        self.mosaic.as_ref().map_or(self.spans.len(), tiles::Mosaic::len)
    }
    pub fn span(&self, id: Cell) -> Place<'_> {
        if let Some(mosaic) = &self.mosaic {
            return mosaic.span(id);
        }
        let s = &self.spans[id as usize];
        Place { column: s.column, at: s.at, normal: s.normal, support: &s.support }
    }
    #[inline]
    pub fn at(&self, id: Cell) -> Point {
        match &self.mosaic {
            Some(mosaic) => mosaic.at(id),
            None => self.spans[id as usize].at,
        }
    }
    pub fn column_of(&self, id: Cell) -> usize {
        match &self.mosaic {
            Some(mosaic) => mosaic.column_of(id),
            None => self.spans[id as usize].column,
        }
    }
    #[inline]
    pub fn edges(&self, id: Cell) -> tiles::Steps<'_> {
        match &self.mosaic {
            Some(mosaic) => mosaic.edges(id),
            None => tiles::Steps::whole(&self.spans[id as usize].edges),
        }
    }
    pub fn column(&self, column: usize) -> Stack {
        match &self.mosaic {
            Some(mosaic) => mosaic.column(column),
            None => Stack::from_slice(&self.columns[column]),
        }
    }
    pub fn pick(&self, point: Point) -> Option<Cell> {
        let column = self.grid.column(point)?;
        self.column(column)
            .into_iter()
            .map(|n| {
                let dy = (point[1] - self.at(n)[1]).abs();
                (n, dy)
            })
            .filter(|(_, dy)| *dy <= self.height_tolerance())
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|p| p.0)
    }
    pub fn height_tolerance(&self) -> f32 {
        if !self.profile.medium.is_walk() {
            return self.profile.reach();
        }
        let normal = self.profile.floor_normal();
        let grade = (1. - normal * normal).max(0.).sqrt() / normal;
        (0.5 * Vec2::from(self.grid.spacing).length() * grade + 0.06)
            .max(self.profile.step_height + 0.06)
    }
    pub fn links_in_scope(&self, link: &Link) -> std::result::Result<[Cell; 2], String> {
        if !self.profile.medium.is_walk() {
            return Err("walkOnly".into());
        }
        if link.width < 2. * (self.profile.radius + self.profile.padding) {
            return Err("insufficientWidth".into());
        }
        let a = self.pick(link.from).ok_or("missingFromLanding")?;
        let b = self.pick(link.to).ok_or("missingToLanding")?;
        if a == b {
            return Err("sameLanding".into());
        }
        Ok([a, b])
    }
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub config: Config,
    pub revision: String,
    pub(super) water_y: f32,
    /// Shared, since a repair changes one or two of them in a tick and a state is kept beside it.
    pub(super) layers: BTreeMap<String, Arc<Layer>>,
    /// Poses whose geometry is baked into walkability. A moving body
    /// belongs in the live index, never silently on a stale static surface.
    pub(super) fixed: Arc<BTreeMap<String, (Point, [f32; 4])>>,
    /// Baked XZ footprints `[minX, minZ, maxX, maxZ]` of each body in `fixed`, retained so
    /// runtime rebaking can clear columns cleanly even if a breakable static body is completely
    /// demolished (`replace_own(id, None)`).
    pub(super) fixed_bounds: Arc<BTreeMap<String, [f32; 4]>>,
    /// Set when the mesh joins the tiles of a streamed region.
    pub tiled: Option<Arc<super::tiles::Tiled>>,
}
impl Mesh {
    pub fn from_project(p: &Project) -> Result<Option<Arc<Self>>> {
        Self::from_project_with_plugins(p, &world::plugin::global_sim_registry())
    }
    pub fn from_project_with_plugins(
        p: &Project,
        plugins: &world::plugin::PluginRegistry,
    ) -> Result<Option<Arc<Self>>> {
        let Some(play) = p.game.play.as_ref() else {
            return Ok(None);
        };
        let Some(config) = play.navigation.as_ref() else {
            return Ok(None);
        };
        let terrain = p.game.terrain();
        let mut physics =
            Physics::with_body_limit(play.physics.clone(), p.budgets().world.bodies)?;
        for e in &p.scene.entities {
            let Some(body) = &e.components.body else {
                continue;
            };
            let transform = &e.components.transform;
            let mut at = transform.translation;
            at[1] += terrain.height(at[0], at[2]);
            let q = glam::Quat::from_array(transform.rotation)
                .normalize()
                .to_array();
            physics.insert(&e.id, body, at, q)?;
        }
        if play.cell_solids != Default::default() {
            #[derive(Deserialize)]
            struct CellSolidsView {
                nearby: BTreeMap<String, CellPlacement>,
            }
            #[derive(Deserialize)]
            struct CellPlacement {
                at: Point,
                rotation: [f32; 4],
                body: world::Body,
            }
            let raw = serde_json::to_vec(&play.cell_solids).map_err(|e| e.to_string())?;
            let view: CellSolidsView = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            for (id, item) in view.nearby {
                physics.insert(&id, &item.body, item.at, item.rotation)?;
            }
        }
        let water = plugins.build_static_water_field(p, Some(&physics));
        Ok(Some(Arc::new(Self::bake_with_water(
            config,
            terrain,
            p.game.environment.water_y,
            &physics,
            water.as_deref(),
        )?)))
    }
    pub fn bake(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
    ) -> Result<Self> {
        Self::bake_inner(config, terrain, water_y, physics, None, true)
    }
    pub fn bake_with_water(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        water: Option<&dyn world::plugin::services::WaterField>,
    ) -> Result<Self> {
        Self::bake_inner(config, terrain, water_y, physics, water, true)
    }
    /// Bake span surfaces and connections for a streamed tile without wasting
    /// work on per-tile polygon merging or revision hashing.
    pub(super) fn bake_for_tile(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
    ) -> Result<Self> {
        Self::bake_inner(config, terrain, water_y, physics, None, false)
    }
    fn bake_inner(
        config: &Config,
        terrain: &Terrain,
        water_y: f32,
        physics: &Physics,
        water: Option<&dyn world::plugin::services::WaterField>,
        finalize: bool,
    ) -> Result<Self> {
        config.validate()?;
        if physics.config().plane.is_some() {
            return Err(
                "play.navigation requires a 3D physics world. Use moveAndSlide for planar movement"
                    .into(),
            );
        }
        terrain.validate()?;
        if !water_y.is_finite() {
            return Err("invalid navigation water level".into());
        }
        let mut live = BTreeSet::new();
        for id in &config.blockers {
            let body = physics
                .body(id)
                .ok_or_else(|| format!("unknown navigation blocker {id}"))?;
            if body.sensor {
                return Err(format!("navigation ignores sensors, including {id}"));
            }
            live.insert(id.as_str());
        }
        for link in &config.links {
            if let Some(id) = &link.body {
                let b = physics
                    .body(id)
                    .ok_or_else(|| format!("{} references missing body {id}", link.id))?;
                if b.sensor || link.kind == Kind::Platform && b.kind != BodyKind::Kinematic {
                    return Err(format!(
                        "{} needs a solid gate or kinematic platform",
                        link.id
                    ));
                }
                live.insert(id);
            }
        }
        let mut fixed = BTreeMap::new();
        let mut fixed_bounds = BTreeMap::new();
        for (id, pose) in physics.poses() {
            let b = physics.body(id).unwrap();
            if b.kind == BodyKind::Static && !b.sensor && pose.enabled && !live.contains(id) {
                let p = (pose.translation, pose.rotation);
                let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                rebake::footprint(&b.shape, p, &mut rect);
                fixed.insert(id.to_string(), p);
                fixed_bounds.insert(id.to_string(), rect);
            }
        }
        let revision = if finalize {
            let shapes = fixed
                .keys()
                .map(|id| physics.body(id).unwrap())
                .collect::<Vec<_>>();
            world::fingerprint(&(
                if shapes.iter().any(|b| matches!(b.shape,Shape::Compound{..})) { "walk-3-compound" } else { "walk-3" },
                config,
                terrain,
                water_y,
                physics.config().terrain_layer,
                &fixed,
                shapes,
            ))
        } else {
            String::new()
        };
        let index = physics.query_index_where(|id, _, _| fixed.contains_key(id));
        let simple = fixed
            .keys()
            .any(|id| matches!(physics.body(id).unwrap().shape, Shape::Mesh { .. } | Shape::Compound { .. }))
            .then(|| {
                physics.query_index_where(|id, b, _| {
                    fixed.contains_key(id) && !matches!(b.shape, Shape::Mesh { .. } | Shape::Compound { .. })
                })
            });
        let vertical = vertical_bounds(physics, &fixed);
        let fallback = world::plugin::services::TerrainWaterRef { terrain, water_y };
        let water_field: &dyn world::plugin::services::WaterField = water.unwrap_or(&fallback);
        let has_custom_water = water.is_some();
        let mut layers = BTreeMap::new();
        let mut count = 0;
        for (name, profile) in &config.profiles {
            let grid = Grid::of(config, profile);
            let mut layer = Layer { columns: vec![ColSpans::Empty; grid.count()], ..Layer::empty(grid, profile) };
            let context = Context {
                terrain,
                index: &index,
                simple: simple.as_ref(),
                water: water_field,
                has_custom_water,
                empty: fixed.is_empty(),
                ground: profile.mask & physics.config().terrain_layer != 0,
                vertical,
            };
            context.floors(&mut layer, MAX_CELLS - count)?;
            count += layer.spans.len();
            if profile.medium.is_walk() {
                layer.connect(&context, config)?;
                if finalize {
                    layer.merge();
                }
            } else {
                let mut seen = BTreeSet::new();
                for cell in 0..layer.spans.len() as Cell {
                    layer.lattice(&context, cell, &mut seen)?;
                }
                layer.links = config.links.iter().map(|_| Err("walkOnly".into())).collect();
                layer.index();
            }
            layers.insert(name.clone(), Arc::new(layer));
        }
        Ok(Self {
            config: config.clone(),
            revision,
            water_y,
            layers,
            fixed: Arc::new(fixed),
            fixed_bounds: Arc::new(fixed_bounds),
            tiled: None,
        })
    }
    pub(super) fn layer(&self, name: &str) -> Result<&Layer> {
        self.layers
            .get(name)
            .map(Arc::as_ref)
            .ok_or_else(|| format!("unknown navigation profile {name}"))
    }
    /// Read-only lookup of the nearest walkable cell centre on `profile` within
    /// `max_radius` horizontal metres. Ties break by smallest 3D distance, then cell ID.
    pub(crate) fn snap(&self, profile: &str, point: Point, max_radius: f32) -> Result<Option<Point>> {
        let layer = self.layer(profile)?;
        if let Some(cell) = layer.pick(point) {
            return Ok(Some(layer.at(cell)));
        }
        let radius = max_radius.clamp(0., 256.);
        if radius <= 0. {
            return Ok(None);
        }
        let grid = &layer.grid;
        let [x0, z0, x1, z1] = grid.bounds;
        let px = f64::from(point[0]);
        let py = f64::from(point[1]);
        let pz = f64::from(point[2]);
        let r = f64::from(radius);
        if px + r < f64::from(x0)
            || px - r > f64::from(x1)
            || pz + r < f64::from(z0)
            || pz - r > f64::from(z1)
        {
            return Ok(None);
        }
        let cx = (((point[0] - x0) / grid.spacing[0]).floor() as i64).clamp(0, grid.width as i64 - 1);
        let cz = (((point[2] - z0) / grid.spacing[1]).floor() as i64).clamp(0, grid.height as i64 - 1);
        let rx = ((radius / grid.spacing[0]).ceil() as i64 + 1).min(grid.width as i64);
        let rz = ((radius / grid.spacing[1]).ceil() as i64 + 1).min(grid.height as i64);
        let min_x = (cx - rx).max(0) as usize;
        let max_x = (cx + rx).min(grid.width as i64 - 1) as usize;
        let min_z = (cz - rz).max(0) as usize;
        let max_z = (cz + rz).min(grid.height as i64 - 1) as usize;
        let r2 = r * r;
        let max_dy = f64::from((layer.height_tolerance() + radius).max(2.));
        let mut best: Option<(f64, Cell, Point)> = None;
        for row in min_z..=max_z {
            for col in min_x..=max_x {
                let idx = row * grid.width + col;
                for cell in layer.column(idx) {
                    let at = layer.at(cell);
                    let dx = f64::from(at[0]) - px;
                    let dy = f64::from(at[1]) - py;
                    let dz = f64::from(at[2]) - pz;
                    let h2 = dx * dx + dz * dz;
                    if h2 > r2 || dy.abs() > max_dy {
                        continue;
                    }
                    let d2 = h2 + dy * dy;
                    if best.is_none_or(|(bd, bc, _)| d2 < bd || (d2 == bd && cell < bc)) {
                        best = Some((d2, cell, at));
                    }
                }
            }
        }
        Ok(best.map(|(_, _, p)| p))
    }
}
/// Safety ceiling for static colliders overlapping a single navigation grid column.
const MAX_COLUMN_COLLIDERS: usize = 4096;
/// Safety ceiling for vertical-face surface candidates overlapping a single navigation grid column.
const MAX_COLUMN_SURFACES: usize = 16_384;
/// Maximum single downward ray length within the physics engine's 100 km ray cap.
const RAY_CHUNK: f32 = 99_000.;

/// Derive padded `[y_min, y_max]` vertical ray bounds from all static colliders in `fixed`.
pub(super) fn vertical_bounds(
    physics: &Physics,
    fixed: &BTreeMap<String, (Point, [f32; 4])>,
) -> [f32; 2] {
    vertical_range(fixed.keys().filter_map(|id| physics.bounds(id)).map(|(lo, hi)| [lo[1], hi[1]]))
}
/// The same from what is known of each of them.
pub(super) fn vertical_range(bodies: impl Iterator<Item = [f32; 2]>) -> [f32; 2] {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for [low, high] in bodies {
        lo = lo.min(low);
        hi = hi.max(high);
    }
    if !lo.is_finite() || !hi.is_finite() {
        return [-1000., 1000.];
    }
    let pad = 1.0f32;
    [
        (lo - pad).clamp(-100_000., 100_000.),
        (hi + pad).clamp(-100_000., 100_000.),
    ]
}

pub(super) struct Context<'a> {
    pub terrain: &'a Terrain,
    pub index: &'a QueryIndex<'a>,
    pub simple: Option<&'a QueryIndex<'a>>,
    pub water: &'a dyn world::plugin::services::WaterField,
    pub has_custom_water: bool,
    pub empty: bool,
    pub ground: bool,
    pub vertical: [f32; 2],
}

/// A short vertical cast is used both for support along a portal and
/// verifying where a moving platform actually is at the start of the tick.
pub(super) fn support(
    index: &QueryIndex<'_>,
    terrain: &Terrain,
    p: &Profile,
    at: Point,
    depth: f32,
    ignore: Option<&str>,
) -> Result<Option<Hit>> {
    let mut filter = p.filter(ignore);
    filter.limit = 8;
    let query = PhysicsQuery::Ray {
        origin: [at[0], at[1] + depth, at[2]],
        direction: [0., -1., 0.],
        distance: 2. * depth,
        filter,
    };
    Ok(index
        .query(terrain, &query)?
        .into_iter()
        .find(|h| h.normal[1] + 0.0001 >= p.floor_normal()))
}

pub(super) fn blocked(
    index: &QueryIndex<'_>,
    terrain: &Terrain,
    p: &Profile,
    from: Point,
    to: Point,
    ignore: Option<&str>,
) -> Result<Option<Hit>> {
    swept(index, terrain, p.shape(), p.filter(ignore), from, to)
}
/// The first thing in the way of a shape held `lift` above the feet.
pub(super) fn swept(
    index: &QueryIndex<'_>,
    terrain: &Terrain,
    (shape, lift): (Shape, f32),
    filter: QueryFilter,
    from: Point,
    to: Point,
) -> Result<Option<Hit>> {
    let translation = [from[0], from[1] + lift, from[2]];
    let query = if from == to {
        PhysicsQuery::Overlap {
            shape,
            translation,
            rotation: UNIT,
            filter,
        }
    } else {
        PhysicsQuery::Sweep {
            shape,
            translation,
            rotation: UNIT,
            displacement: (Vec3::from(to) - Vec3::from(from)).to_array(),
            filter,
        }
    };
    Ok(index.query(terrain, &query)?.into_iter().next())
}

/// Whether nothing is in the way of a shape held `lift` above the feet. Quicker than `swept`, which
/// looks for the nearest thing.
pub(super) fn free(
    index: &QueryIndex<'_>,
    (shape, lift): (Shape, f32),
    filter: &QueryFilter,
    from: Point,
    to: Point,
) -> Result<bool> {
    let way = (Vec3::from(to) - Vec3::from(from)).to_array();
    Ok(!index.touches(&shape, [from[0], from[1] + lift, from[2]], way, filter)?)
}

impl Context<'_> {
    fn flooded(&self, p: &Profile, at: Point) -> bool {
        let limit = p.wade_depth.unwrap_or(self.terrain.wade_depth);
        self.water
            .rest_height(at[0], at[2])
            .is_some_and(|h| h - at[1] > limit + 0.0001)
    }
    pub fn grade(&self, p: &Profile, at: Point) -> bool {
        if !self.ground || !p.terrain || self.terrain.form == Landform::Void {
            return false;
        }
        let [x, y, z] = at;
        let terrain = self.terrain;
        if terrain.hole(x, z) || !terrain.walkable(x, z) {
            return false;
        }
        let height = terrain.height(x, z);
        let depth = p.step_height.max(0.08) + 0.08;
        (y - height).abs() <= depth
            && terrain.normal(x, z).y + 0.0001 >= p.floor_normal()
            && !self.flooded(p, [x, height, z])
    }
    fn footprint(&self, p: &Profile, at: Point, normal: Point) -> Result<bool> {
        let r = p.support_radius.unwrap_or(p.radius * 0.5);
        if r <= 0. {
            return Ok(true);
        }
        let d = r * std::f32::consts::FRAC_1_SQRT_2;
        // Sample the tread plane on both sides of a seam. Adjacent shapes
        // and nearby ground can supply support under a short stair.
        for [u, v] in [
            [r, 0.],
            [-r, 0.],
            [0., r],
            [0., -r],
            [d, d],
            [d, -d],
            [-d, d],
            [-d, -d],
        ] {
            let y = at[1] - (u * normal[0] + v * normal[2]) / normal[1];
            let point = [at[0] + u, y, at[2] + v];
            if self.grade(p, point) {
                continue;
            }
            let Some(hit) = support(
                self.index,
                self.terrain,
                p,
                point,
                p.step_height.max(0.025) + 0.04,
                None,
            )?
            else {
                return Ok(false);
            };
            if self.flooded(p, hit.point) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn floors(&self, layer: &mut Layer, limit: usize) -> Result<()> {
        let p = layer.profile.clone();
        let grid = layer.grid;
        let mut floors = vec![];
        for column in 0..grid.count() {
            self.column(&p, &grid, column, &mut layer.stats, &mut floors)?;
            for (at, normal, support) in floors.drain(..) {
                if layer.spans.len() >= limit {
                    return Err(format!("navigation exceeds {limit} walkable floor spans"));
                }
                let slot = layer.spans.len() as u32;
                layer.spans.push(Span {
                    column,
                    at,
                    normal,
                    support: Arc::from(support),
                    poly: u32::MAX,
                    edges: Edges::new(),
                });
                layer.columns[column].push(slot);
            }
        }
        Ok(())
    }
    /// The walkable floors of one grid column, highest first. The bake and a
    /// runtime rebake of a single column run this same test.
    pub(super) fn column(
        &self,
        p: &Profile,
        grid: &Grid,
        column: usize,
        stats: &mut Stats,
        floors: &mut Vec<(Point, Point, String)>,
    ) -> Result<()> {
        if !p.medium.is_walk() {
            return self.stack(p, grid, column, stats, floors);
        }
        let t = self.terrain;
        let r = p.radius + p.padding;
        let floor_y = p.floor_normal();
        let mut filter = p.filter(None);
        // A project's own body limit may lie below that of a column
        let index = self.simple.unwrap_or(self.index);
        filter.limit = (MAX_COLUMN_COLLIDERS + 1).min(index.most_hits());
        let mut candidates = Vec::<(Point, Point, String)>::new();
        {
            let [x, z] = grid.centre(column);
            let [l, n, h, b] = grid.bounds;
            if x - l < r || h - x < r || z - n < r || b - z < r {
                stats.boundary += 1;
                return Ok(());
            }
            if self.ground && p.terrain && t.form != Landform::Void && !t.hole(x, z) && t.walkable(x, z) {
                let normal = t.normal(x, z).to_array();
                candidates.push(([x, t.height(x, z), z], normal, GROUND_ID.into()));
            }
            if !self.empty {
                if self.simple.is_some() {
                    self.index
                        .vertical_faces(x, z, &filter, |id, point, normal| {
                            if candidates.len() <= MAX_COLUMN_SURFACES {
                                candidates.push((point, normal, id.into()))
                            }
                        });
                    if candidates.len() > MAX_COLUMN_SURFACES {
                        return Err(format!(
                            "more than {MAX_COLUMN_SURFACES} surfaces overlap a navigation column"
                        ));
                    }
                }
                let [y_lo, y_hi] = self.vertical;
                let mut top = y_hi;
                let mut total_hits = 0usize;
                loop {
                    let span = (top - y_lo).max(1.0);
                    let distance = span.min(RAY_CHUNK);
                    // The end of the ray does not tell: rounding can leave it above the bottom,
                    // time after time.
                    let last = span <= RAY_CHUNK;
                    let q = PhysicsQuery::Ray {
                        origin: [x, top, z],
                        direction: [0., -1., 0.],
                        distance,
                        filter: filter.clone(),
                    };
                    let hits = index.query(t, &q)?;
                    total_hits += hits.len();
                    if total_hits > MAX_COLUMN_COLLIDERS {
                        return Err(format!(
                            "more than {MAX_COLUMN_COLLIDERS} static colliders overlap a navigation column"
                        ));
                    }
                    for h in hits {
                        candidates.push((h.point, h.normal, h.id));
                    }
                    if last {
                        break;
                    }
                    top = (top - distance + 1.0).max(y_lo);
                }
            }
            if candidates.is_empty() {
                stats.void += 1;
                return Ok(());
            }
            candidates.sort_by(|a, b| {
                b.0[1]
                    .total_cmp(&a.0[1])
                    .then(a.2.cmp(&b.2))
                    .then_with(|| b.1[1].total_cmp(&a.1[1]))
            });
            candidates.dedup_by(|a, b| a.2 == b.2 && (a.0[1] - b.0[1]).abs() < 0.0001);
            // Where the body's middle is over a floor, from and to. A face in between is in the way.
            let (Shape::Capsule { radius, half_height }, hold) = p.shape() else { unreachable!() };
            let (low, high) = (hold - radius - half_height + 0.01, hold + radius + half_height - 0.01);
            let faces = candidates.iter().filter(|c| c.2 != GROUND_ID).map(|c| c.0[1]).collect::<Vec<_>>();
            let under = |y: f32, raised: f32| faces.iter().any(|f| *f > y + raised + low && *f < y + high);
            for (mut at, normal, id) in candidates.drain(..) {
                stats.samples += 1;
                if normal[1] + 0.0001 < floor_y {
                    stats.slope += 1;
                    continue;
                }
                if self.flooded(p, at) {
                    stats.submerged += 1;
                    continue;
                }
                if id == GROUND_ID {
                    // Account for the agent's radius on shores and at steep
                    // breaks, not just the elevation under its centre.
                    let mut bad = false;
                    if t.form != Landform::Flat
                        || t.field.is_some()
                        || !t.brushes.is_empty()
                        || t.water != Water::Dry
                        || self.has_custom_water
                    {
                        for [u, v] in [[x - r, z], [x + r, z], [x, z - r], [x, z + r]] {
                            if t.normal(u, v).y + 0.0001 < floor_y
                                || self.flooded(p, [u, t.height(u, v), v])
                                || t.hole(u, v)
                                || !t.walkable(u, v)
                            {
                                bad = true;
                                break;
                            }
                        }
                    }
                    if bad {
                        stats.boundary += 1;
                        continue;
                    }
                } else if self.ground
                    && p.terrain
                    && t.form != Landform::Void
                    && t.floor(x, z) > at[1] + 0.005
                    && !(t.has_holes() && t.height(x, z) > at[1] + p.height)
                {
                    continue;
                }
                // The floor below may still rise by a tread and by the slant under a round foot. Under
                // a ceiling neither helps, and most floors of a building are told by this alone.
                if normal[1] + 0.0001 >= floor_y && under(at[1], p.step_height + p.radius * (1. / normal[1] - 1.)) {
                    stats.headroom += 1;
                    continue;
                }
                if id != GROUND_ID && !self.footprint(p, at, normal)? {
                    stats.ledge += 1;
                    continue;
                }
                // An upright capsule touches an inclined plane at an offset
                // from its centre line. Keep the floor coordinate at the foot.
                at[1] += p.radius * (1. / normal[1] - 1.);
                // A rounded foot may be held above this plane by the corner
                // of an adjacent tread. Record the walkable contact height so
                // the step budget is checked against the actual rise, including
                // on a sideways approach. Do not lift into a wall or ceiling.
                let lift = p.step_height.min(p.height - 2. * p.radius);
                if !self.empty && normal[1] >= 0.99999 && lift > 0.004 {
                    let foot = PhysicsQuery::Sweep {
                        shape: Shape::Sphere { radius: p.radius },
                        translation: [x, at[1] + p.radius + lift, z],
                        rotation: UNIT,
                        // End just above the sampled plane to cull ordinary
                        // flat floor triangles in the broad phase.
                        displacement: [0., 0.003 - lift, 0.],
                        filter: p.filter(None),
                    };
                    if let Some(h) = self.index.query(t, &foot)?.first()
                        && h.normal[1] + 0.0001 >= floor_y
                        && h.distance > 0.
                        && lift - h.distance > 0.004
                    {
                        at[1] += lift - h.distance;
                    }
                }
                if !self.empty && !free(self.index, p.shape(), &p.filter(None), at, at)? {
                    if under(at[1], 0.) { stats.headroom += 1 } else { stats.blocked += 1 }
                    continue;
                }
                if floors
                    .last()
                    .is_some_and(|prev| (prev.0[1] - at[1]).abs() <= p.step_height + 0.005)
                {
                    continue;
                }
                floors.push((at, normal, id));
                stats.accepted += 1;
            }
        }
        Ok(())
    }
}
