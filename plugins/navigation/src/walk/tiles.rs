//! Per-cell walk tiles for streamed worlds. A tile is baked in its cell's
//! own frame over the cell plus a margin, with the ground and static bodies
//! of the neighbouring cells, then cropped to the cell into a compact packed
//! representation. A region (across any live strata) holds the tiles of its
//! cells by reference and adds the seam edges and authored links. An update
//! from the previous region works out only the seams around cells that came or
//! went, and is bit-identical to a fresh assembly.
use super::*;
use bake::{Edges, Grid, Layer};
use graph::Edge;

/// Spans in an assembled region, across profiles.
pub const MAX_TILED: usize = usize::MAX / 2;
/// Height tolerance when a seam edge resolves into the neighbouring tile.
const SEAM: f32 = 0.02;

/// 8-connected neighbour offsets packed into a single `u8` bitmask per span.
/// Bits 0..4 are orthogonal; bits 4..8 are diagonal.
const DIRS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (-1, 1),
    (1, -1),
    (-1, -1),
];
/// `DIRS` in the order of the columns that they lead to, so that the steps come out sorted.
const BY_COLUMN: [usize; 8] = [7, 3, 6, 1, 0, 5, 2, 4];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) enum PackedTarget {
    Local(u32),
    /// Tile-local column (may lie outside `[0, side)`) and tile-local floor Y.
    Remote([i32; 2], f32),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct ExtraEdge {
    pub from: u32,
    pub to: u32,
    pub cost: u32,
    pub sides: Option<[u32; 2]>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct OrthoSeam {
    pub from: u32,
    pub col: [i32; 2],
    pub y: f32,
    pub cost: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct DiagSeam {
    pub from: u32,
    pub to: PackedTarget,
    pub cost: u32,
    pub sides: [PackedTarget; 2],
}

mod cache;
mod mosaic;
pub(in crate::walk) use mosaic::{Mosaic, Steps};
#[cfg(test)]
pub(crate) use mosaic::RIMS;
use mosaic::Piece;

fn deserialize_supports<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Arc<str>>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?.into_iter().map(Arc::from).collect())
}

fn serialize_supports<S: serde::Serializer>(
    supports: &[Arc<str>],
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = s.serialize_seq(Some(supports.len()))?;
    for item in supports {
        seq.serialize_element(item.as_ref())?;
    }
    seq.end()
}

/// Packed walk-surface storage for one profile inside a cell tile.
/// Common single-floor terrain encodes all 8 local neighbour edges in a
/// single `u8` bitmask per span, shrinking tile RAM by ~15–20x.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PackedLayer {
    #[serde(serialize_with = "serialize_supports", deserialize_with = "deserialize_supports")]
    pub supports: Vec<Arc<str>>,
    pub columns: Vec<u32>,
    pub support_idx: Vec<u32>,
    pub mask: Vec<u8>,
    pub ys: Vec<f32>,
    pub xy_overrides: Vec<(u32, [f32; 2])>,
    pub normals: Vec<[f32; 3]>,
    pub extra: Vec<ExtraEdge>,
    pub seams_ortho: Vec<OrthoSeam>,
    pub seams_diag: Vec<DiagSeam>,
    /// Steps out of the tile that a low ceiling leaves open in this direction
    /// only. The neighbouring tile holds those that lead in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seams_once: Vec<OrthoSeam>,
}

impl PackedLayer {
    fn len(&self) -> usize {
        self.columns.len()
    }
    fn bytes(&self) -> usize {
        let supports_bytes: usize = self
            .supports
            .iter()
            .map(|s| std::mem::size_of::<Arc<str>>() + s.len())
            .sum();
        supports_bytes
            + self.columns.len() * std::mem::size_of::<u32>()
            + self.support_idx.len() * std::mem::size_of::<u32>()
            + self.mask.len() * std::mem::size_of::<u8>()
            + self.ys.len() * std::mem::size_of::<f32>()
            + self.xy_overrides.len() * std::mem::size_of::<(u32, [f32; 2])>()
            + self.normals.len() * std::mem::size_of::<[f32; 3]>()
            + self.extra.len() * std::mem::size_of::<ExtraEdge>()
            + self.seams_ortho.len() * std::mem::size_of::<OrthoSeam>()
            + self.seams_diag.len() * std::mem::size_of::<DiagSeam>()
            + self.seams_once.len() * std::mem::size_of::<OrthoSeam>()
    }
    fn seams(&self) -> usize {
        self.seams_ortho.len()
            + self.seams_once.len()
            + self
                .seams_diag
                .iter()
                .filter(|e| matches!(e.to, PackedTarget::Remote(..)))
                .count()
    }
    #[inline]
    fn local_at(&self, i: usize, side: u32, margin: u32, grid_min: f32, spacing: f32) -> Point {
        let col = self.columns[i];
        let x = col % side;
        let z = col / side;
        let mut px = grid_min + ((x + margin) as f32 + 0.5) * spacing;
        let mut pz = grid_min + ((z + margin) as f32 + 0.5) * spacing;
        if !self.xy_overrides.is_empty()
            && let Ok(idx) = self.xy_overrides.binary_search_by_key(&(i as u32), |v| v.0)
        {
            [px, pz] = self.xy_overrides[idx].1;
        }
        [px, self.ys[i], pz]
    }
}

/// One cell's walk surface for every profile, in cell-local metres.
#[derive(Debug, Serialize, Deserialize)]
#[serde(try_from = "Stored")]
pub struct Tile {
    pub side: u32,
    pub margin: u32,
    pub grid_min: f32,
    pub spacing: f32,
    #[serde(serialize_with = "serialize_layers")]
    layers: BTreeMap<String, Arc<Piece>>,
    pub digest: String,
}
/// A tile as it lies in a file.
#[derive(Deserialize)]
struct Stored {
    side: u32,
    margin: u32,
    grid_min: f32,
    spacing: f32,
    layers: BTreeMap<String, PackedLayer>,
    digest: String,
}
impl TryFrom<Stored> for Tile {
    type Error = &'static str;
    fn try_from(s: Stored) -> std::result::Result<Self, Self::Error> {
        // A damaged file must not ask for more memory than a tile can need.
        if !(4..=256).contains(&s.side) || s.margin > s.side {
            return Err("damaged navigation tile");
        }
        let layers = s.layers.into_iter().map(|(name, packed)| {
            Some((name, Arc::new(Piece::new(packed, s.side, s.margin, s.grid_min, s.spacing)?)))
        });
        Ok(Self {
            layers: layers.collect::<Option<_>>().ok_or("damaged navigation tile")?,
            side: s.side,
            margin: s.margin,
            grid_min: s.grid_min,
            spacing: s.spacing,
            digest: s.digest,
        })
    }
}
fn serialize_layers<S: serde::Serializer>(
    layers: &BTreeMap<String, Arc<Piece>>,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_map(layers.iter().map(|(name, piece)| (name, &piece.packed)))
}
impl Tile {
    pub fn spans(&self) -> usize {
        self.layers.values().map(|p| p.len()).sum()
    }
    /// Approximate heap size in bytes.
    pub fn bytes(&self) -> usize {
        self.layers.values().map(|p| p.bytes()).sum()
    }
    pub fn seams(&self) -> usize {
        self.layers.values().map(|p| p.packed.seams()).sum()
    }
}

/// Columns per cell edge, and the margin baked around the cell.
pub use world::navigation::walk::tiles::side;

/// Bake one tile with unbounded vertical ownership (single-stratum default).
/// `terrain` and `physics` are in the cell's frame and cover the cell and its margin.
pub fn bake(
    config: &Config,
    size: u32,
    terrain: &Terrain,
    water_y: f32,
    physics: &Physics,
) -> Result<Tile> {
    bake_in(
        config,
        size,
        terrain,
        water_y,
        physics,
        [f32::NEG_INFINITY, f32::INFINITY],
    )
}

/// Bake one tile with optional vertical ownership bounds `[y_min, y_max)` for
/// multi-stratum streamed worlds. Live blockers and link bodies should already
/// be omitted from `physics` so floor spans under doors/blockers are baked.
pub fn bake_in(
    config: &Config,
    size: u32,
    terrain: &Terrain,
    water_y: f32,
    physics: &Physics,
    y_bounds: [f32; 2],
) -> Result<Tile> {
    let (k, m) = side(config, size)?;
    let h = size as f32 * 0.5 + (m as f32) * config.cell;
    let mut local = config.clone();
    local.bounds = [-h, -h, h, h];
    // Links and blockers are resolved across the live region at assembly / query time.
    local.links.clear();
    local.blockers.clear();
    let mesh = Mesh::bake_for_tile(&local, terrain, water_y, physics)?;
    let width = (k + 2 * m) as i32;
    let tile_col = |column: usize| [(column as i32 % width) - m as i32, (column as i32 / width) - m as i32];
    let inside = |c: [i32; 2], y: f32| {
        (0..k as i32).contains(&c[0])
            && (0..k as i32).contains(&c[1])
            && y >= y_bounds[0]
            && y < y_bounds[1]
    };
    let grid = Grid::new(&local);
    let grid_min = grid.bounds[0];
    let spacing = grid.spacing[0];
    let mut layers = BTreeMap::new();
    let col_count = (k as usize)
        .checked_mul(k as usize)
        .filter(|&n| n <= u32::MAX as usize)
        .ok_or_else(|| "streamed navigation tile column count overflows u32".to_string())?;
    for (name, layer) in &mesh.layers {
        let mut index = vec![u32::MAX; layer.spans.len()];
        let mut kept: u32 = 0;
        for (i, s) in layer.spans.iter().enumerate() {
            if inside(tile_col(s.column), s.at[1]) {
                if kept as usize >= world::budgets::SAFE_MAX_COUNT {
                    return Err(format!(
                        "streamed navigation tile exceeds {} spans",
                        world::budgets::SAFE_MAX_COUNT
                    ));
                }
                index[i] = kept;
                kept += 1;
            }
        }
        let n = kept as usize;
        let mut supports: Vec<Arc<str>> = Vec::new();
        let mut support_map: BTreeMap<Arc<str>, u32> = BTreeMap::new();
        let mut columns = Vec::with_capacity(n);
        let mut support_idx = Vec::with_capacity(n);
        let mut mask = vec![0u8; n];
        let mut ys = Vec::with_capacity(n);
        let mut xy_overrides = Vec::new();
        let mut normals = Vec::with_capacity(n);
        let mut col_first = vec![u32::MAX; col_count];
        let mut col_multi = vec![false; col_count];
        let mut kept_src = Vec::with_capacity(n);

        for (src_i, s) in layer.spans.iter().enumerate() {
            if index[src_i] == u32::MAX {
                continue;
            }
            let local_i = index[src_i];
            let [x, z] = tile_col(s.column);
            let col = z as u32 * k + x as u32;
            if col_first[col as usize] == u32::MAX {
                col_first[col as usize] = local_i;
            } else {
                col_multi[col as usize] = true;
            }
            let sid = match support_map.get(&s.support) {
                Some(&id) => id,
                None => {
                    let id = supports.len() as u32;
                    supports.push(s.support.clone());
                    support_map.insert(s.support.clone(), id);
                    id
                }
            };
            let cx = grid_min + ((x as u32 + m) as f32 + 0.5) * spacing;
            let cz = grid_min + ((z as u32 + m) as f32 + 0.5) * spacing;
            if s.at[0] != cx || s.at[2] != cz {
                xy_overrides.push((local_i, [s.at[0], s.at[2]]));
            }
            columns.push(col);
            support_idx.push(sid);
            ys.push(s.at[1]);
            normals.push(s.normal);
            kept_src.push(src_i);
        }

        let target = |n: Cell| match index[n as usize] {
            u32::MAX => {
                let c = tile_col(layer.spans[n as usize].column);
                PackedTarget::Remote([c[0], c[1]], layer.spans[n as usize].at[1])
            }
            v => PackedTarget::Local(v),
        };
        let mut extra = Vec::new();
        let mut seams_ortho = Vec::new();
        let mut seams_diag = Vec::new();
        let mut seams_once = Vec::new();
        for (u, &src_i) in kept_src.iter().enumerate() {
            let s = &layer.spans[src_i];
            let u_idx = u as u32;
            let ucol = columns[u];
            let ux = (ucol % k) as i32;
            let uz = (ucol / k) as i32;
            for e in s.edges.iter().filter(|e| e.link.is_none()) {
                let to = target(e.to);
                let sides = e.sides.map(|v| v.map(target));
                match (to, sides) {
                    (PackedTarget::Local(v), None) => {
                        let vcol = columns[v as usize];
                        let dx = (vcol % k) as i32 - ux;
                        let dz = (vcol / k) as i32 - uz;
                        let dir = DIRS[..4].iter().position(|&d| d == (dx, dz));
                        let expected_cost = graph::mm(s.at, layer.spans[kept_src[v as usize]].at).max(1);
                        if let Some(bit) = dir
                            && !col_multi[vcol as usize]
                            && col_first[vcol as usize] == v
                            && e.cost == expected_cost
                        {
                            mask[u] |= 1u8 << bit;
                        } else {
                            extra.push(ExtraEdge {
                                from: u_idx,
                                to: v,
                                cost: e.cost,
                                sides: None,
                            });
                        }
                    }
                    (PackedTarget::Local(v), Some([PackedTarget::Local(sa), PackedTarget::Local(sb)])) => {
                        let vcol = columns[v as usize];
                        let dx = (vcol % k) as i32 - ux;
                        let dz = (vcol / k) as i32 - uz;
                        let dir = DIRS[4..].iter().position(|&d| d == (dx, dz));
                        let expected_cost = graph::mm(s.at, layer.spans[kept_src[v as usize]].at).max(1);
                        let packed = if let Some(d_off) = dir
                            && !col_multi[vcol as usize]
                            && col_first[vcol as usize] == v
                            && e.cost == expected_cost
                        {
                            let (ax_col, bz_col) = if dz > 0 {
                                (
                                    (uz as u32 * k + (ux + dx) as u32) as usize,
                                    ((uz + dz) as u32 * k + ux as u32) as usize,
                                )
                            } else {
                                (
                                    ((uz + dz) as u32 * k + ux as u32) as usize,
                                    (uz as u32 * k + (ux + dx) as u32) as usize,
                                )
                            };
                            if !col_multi[ax_col]
                                && !col_multi[bz_col]
                                && col_first[ax_col] == sa
                                && col_first[bz_col] == sb
                            {
                                mask[u] |= 1u8 << (4 + d_off);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if !packed {
                            extra.push(ExtraEdge {
                                from: u_idx,
                                to: v,
                                cost: e.cost,
                                sides: Some([sa, sb]),
                            });
                        }
                    }
                    (PackedTarget::Remote(col, y), None) => {
                        let both = layer.joined(e.to, src_i as Cell);
                        let seams = if both { &mut seams_ortho } else { &mut seams_once };
                        seams.push(OrthoSeam {
                            from: u_idx,
                            col,
                            y,
                            cost: e.cost,
                        });
                    }
                    (to, Some(sides)) => {
                        seams_diag.push(DiagSeam {
                            from: u_idx,
                            to,
                            cost: e.cost,
                            sides,
                        });
                    }
                }
            }
        }
        layers.insert(
            name.clone(),
            PackedLayer {
                supports,
                columns,
                support_idx,
                mask,
                ys,
                xy_overrides,
                normals,
                extra,
                seams_ortho,
                seams_diag,
                seams_once,
            },
        );
    }
    let digest = world::fingerprint(&("tile-4", k, m, grid_min.to_bits(), spacing.to_bits(), &layers));
    Ok(Stored { side: k, margin: m, grid_min, spacing, layers, digest }.try_into()?)
}

/// What the follower needs to know about a tiled region.
pub struct Tiled {
    pub origin: [i32; 3],
    pub size: u32,
    pub side: u32,
    /// Live cells across all live strata, sorted.
    pub cells: Vec<[i32; 3]>,
    /// Adjacent live cells joined by at least one seam edge or authored link.
    pub joined: BTreeSet<([i32; 3], [i32; 3])>,
    /// Adjacent live cells, from and to, with a seam edge open that way only.
    pub once: BTreeSet<([i32; 3], [i32; 3])>,
    /// Span ranges of each cell per profile.
    pub ranges: BTreeMap<String, Vec<([i32; 3], u32, u32)>>,
    pub exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
}
impl std::fmt::Debug for Tiled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tiled")
            .field("origin", &self.origin)
            .field("cells", &self.cells.len())
            .field("joined", &self.joined.len())
            .finish()
    }
}
impl Tiled {
    pub fn live(&self, c: [i32; 3]) -> bool {
        self.cells.binary_search(&c).is_ok()
    }
    /// Whether an edge leads from one live cell into the adjacent one.
    pub fn leads(&self, from: [i32; 3], to: [i32; 3]) -> bool {
        self.joined.contains(&(from.min(to), from.max(to))) || self.once.contains(&(from, to))
    }
    /// Frame offset of a cell centre.
    pub fn offset(&self, c: [i32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| {
            ((i64::from(c[i]) - i64::from(self.origin[i])) * i64::from(self.size)) as f32
        })
    }
    pub fn cell_of(&self, p: Point) -> [i32; 3] {
        std::array::from_fn(|i| {
            let s = f64::from(self.size);
            (i64::from(self.origin[i]) + ((f64::from(p[i]) + s * 0.5) / s).floor() as i64)
                .clamp(i32::MIN.into(), i32::MAX.into()) as i32
        })
    }
}

fn shift_point(p: Point, d: [f32; 3]) -> Point {
    [p[0] + d[0], p[1] + d[1], p[2] + d[2]]
}

fn cell_offset(c: [i32; 3], origin: [i32; 3], size: u32) -> [f32; 3] {
    std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(origin[i])) * i64::from(size)) as f32)
}

/// Attach shifted authored links to a region layer.
fn attach_region_links(
    layer: &mut Layer,
    region: &Config,
    terrain: Option<&Terrain>,
    joined: &mut BTreeSet<([i32; 3], [i32; 3])>,
) {
    if region.links.is_empty() {
        return;
    }
    let grid = layer.grid;
    let radius = layer.profile.radius;
    // The spans whose steps the links change, with all of these.
    let mut changed = BTreeMap::<Cell, Edges>::new();
    // Suppress ordinary floor passages crossing non-hop link apertures.
    for link in region.links.iter().filter(|l| !l.kind.hop()) {
        let pad = link.width * 0.5 + radius + grid.spacing[0].max(grid.spacing[1]) * 2. + 0.5;
        let min_x = link.from[0].min(link.to[0]) - pad;
        let max_x = link.from[0].max(link.to[0]) + pad;
        let min_z = link.from[2].min(link.to[2]) - pad;
        let max_z = link.from[2].max(link.to[2]) + pad;
        let [bx, bz, br, bb] = grid.bounds;
        if max_x < bx || min_x > br || max_z < bz || min_z > bb {
            continue;
        }
        let col_x0 = (((min_x - bx) / grid.spacing[0]).floor() as i64).clamp(0, grid.width as i64 - 1) as usize;
        let col_x1 = (((max_x - bx) / grid.spacing[0]).floor() as i64).clamp(0, grid.width as i64 - 1) as usize;
        let col_z0 = (((min_z - bz) / grid.spacing[1]).floor() as i64).clamp(0, grid.height as i64 - 1) as usize;
        let col_z1 = (((max_z - bz) / grid.spacing[1]).floor() as i64).clamp(0, grid.height as i64 - 1) as usize;
        let mut to_strip = Vec::new();
        for rz in col_z0..=col_z1 {
            for cx in col_x0..=col_x1 {
                for u in layer.column(rz * grid.width + cx) {
                    let a_at = layer.at(u);
                    let mut look = |e: Edge| {
                        if e.link.is_none() && link.crosses(a_at, layer.at(e.to), radius) {
                            to_strip.push((u, e.to));
                        }
                    };
                    match changed.get(&u) {
                        Some(edges) => edges.iter().copied().for_each(&mut look),
                        None => layer.edges(u).for_each(&mut look),
                    }
                }
            }
        }
        for (u, v) in to_strip {
            for (from, to) in [(u, v), (v, u)] {
                let edges = changed.entry(from).or_insert_with(|| layer.edges(from).collect());
                edges.retain(|e| !(e.link.is_none() && e.to == to));
            }
        }
    }

    let mut links = Vec::with_capacity(region.links.len());
    for (i, link) in region.links.iter().enumerate() {
        let mut pair = layer.links_in_scope(link);
        if let Ok([a, b]) = pair {
            let start = layer.at(a);
            let end = layer.at(b);
            let cost_res: std::result::Result<u32, &'static str> = if link.kind.hop() {
                (|| {
                    let fwd = hop::Course::new(&layer.profile.traversal, link.kind, start, end)?;
                    if let Some(t) = terrain
                        && layer.profile.terrain
                        && t.form != Landform::Void
                    {
                        for w in fwd.path().windows(2) {
                            let pieces = (dist(w[0], w[1]) / 0.25).ceil().max(1.) as u32;
                            for k in 1..pieces {
                                let q = Vec3::from(w[0]).lerp(Vec3::from(w[1]), k as f32 / pieces as f32);
                                if t.between(w[0].into(), q, 0.01) {
                                    return Err("terrainClearance");
                                }
                            }
                        }
                    }
                    if link.bidirectional {
                        let back = hop::Course::new(&layer.profile.traversal, link.kind, end, start)?;
                        if let Some(t) = terrain
                            && layer.profile.terrain
                            && t.form != Landform::Void
                        {
                            for w in back.path().windows(2) {
                                let pieces = (dist(w[0], w[1]) / 0.25).ceil().max(1.) as u32;
                                for k in 1..pieces {
                                    let q = Vec3::from(w[0]).lerp(Vec3::from(w[1]), k as f32 / pieces as f32);
                                    if t.between(w[0].into(), q, 0.01) {
                                        return Err("terrainClearance");
                                    }
                                }
                            }
                        }
                    }
                    let path_len: f32 = fwd
                        .path()
                        .windows(2)
                        .map(|w| (Vec3::from(w[1]) - Vec3::from(w[0])).length())
                        .sum();
                    let extra = match link.kind {
                        Kind::Jump => layer.profile.traversal.jump_cost,
                        Kind::Drop => layer.profile.traversal.drop_cost,
                        _ => layer.profile.traversal.climb_cost * (start[1] - end[1]).abs(),
                    } + link.extra_cost;
                    Ok(graph::mm(start, end)
                        .max((path_len * 1000.).round() as u32)
                        .max(1)
                        + (extra * 1000.).round() as u32)
                })()
            } else {
                let d = if let Some(r) = &link.ride {
                    graph::mm(start, r.board) + graph::mm(r.board, r.exit) + graph::mm(r.exit, end)
                } else {
                    graph::mm(start, end)
                };
                Ok(d.max(graph::mm(start, end)).max(1) + (link.extra_cost * 1000.).round() as u32)
            };
            match cost_res {
                Err(reason) => pair = Err(reason.into()),
                Ok(cost) => {
                    let edge = Edge {
                        to: b,
                        cost,
                        link: Some(i as u16),
                        sides: None,
                    };
                    changed.entry(a).or_insert_with(|| layer.edges(a).collect()).push(edge);
                    if link.bidirectional {
                        changed.entry(b).or_insert_with(|| layer.edges(b).collect()).push(Edge { to: a, ..edge });
                    }
                    if let Some([ca, cb]) = layer.mosaic.as_ref().map(|m| [a, b].map(|id| m.cell(id)))
                        && ca != cb
                    {
                        joined.insert((ca.min(cb), ca.max(cb)));
                    }
                }
            }
        }
        links.push(pair);
    }
    for edges in changed.values_mut() {
        edges.sort_by_key(|e| (e.to, e.link, e.sides));
        edges.dedup_by_key(|e| (e.to, e.link, e.sides));
    }
    layer.links = links;
    if let Some(mosaic) = &mut layer.mosaic {
        mosaic.relist(&changed);
    }
}

fn prepare_region_config(
    config: &Config,
    size: u32,
    origin: [i32; 3],
    initial: [i32; 3],
    cells: &[[i32; 3]],
) -> Result<(Config, Grid, i32, i32)> {
    // Far from every cell the region is one column of cells without ground.
    let range = |i: usize| {
        let along = || cells.iter().map(move |c| c[i]);
        (along().min().unwrap_or(origin[i]), along().max().unwrap_or(origin[i]))
    };
    let ((x0, x1), (z0, z1)) = (range(0), range(2));
    let s = size as f32;
    let corner = |c: i32, o: i32| (i64::from(c) - i64::from(o)) as f32 * s - s * 0.5;
    let mut region = config.clone();
    region.bounds = [
        corner(x0, origin[0]),
        corner(z0, origin[2]),
        corner(x1, origin[0]) + s,
        corner(z1, origin[2]) + s,
    ];
    if !region.links.is_empty() {
        let shift = cell_offset(initial, origin, size);
        for link in &mut region.links {
            link.from = shift_point(link.from, shift);
            link.to = shift_point(link.to, shift);
            if let Some(ride) = &mut link.ride {
                ride.board = shift_point(ride.board, shift);
                ride.exit = shift_point(ride.exit, shift);
            }
        }
    }
    let grid = Grid::new(&region);
    let (k, _) = side(config, size)?;
    if grid.width as i64 != (i64::from(x1) - i64::from(x0) + 1) * i64::from(k) {
        return Err("streamed navigation grid does not align with cells".into());
    }
    Ok((region, grid, x0, z0))
}

/// Join the tiles of the live cells (across all live strata) into a region mesh.
pub fn assemble(
    config: &Config,
    size: u32,
    origin: [i32; 3],
    water_y: f32,
    tiles: &[([i32; 3], Arc<Tile>)],
    exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
) -> Result<Mesh> {
    assemble_in(config, size, origin, origin, water_y, None, tiles, exists)
}

/// Join live tiles across all strata with explicit `initial` origin for link framing.
pub fn assemble_in(
    config: &Config,
    size: u32,
    origin: [i32; 3],
    initial: [i32; 3],
    water_y: f32,
    terrain: Option<&Terrain>,
    tiles: &[([i32; 3], Arc<Tile>)],
    exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
) -> Result<Mesh> {
    join(None, config, size, origin, initial, water_y, terrain, tiles, exists)
}

/// Join the same tiles as `assemble_in` into the same mesh, sharing with `prev` what the cells hold
/// that are live in both. The work is that of the cells that came and went and their neighbours.
pub fn update_in(
    prev: &Mesh,
    config: &Config,
    size: u32,
    origin: [i32; 3],
    initial: [i32; 3],
    water_y: f32,
    terrain: Option<&Terrain>,
    tiles: &[([i32; 3], Arc<Tile>)],
    exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
) -> Result<Mesh> {
    join(Some(prev), config, size, origin, initial, water_y, terrain, tiles, exists)
}

fn join(
    prev: Option<&Mesh>,
    config: &Config,
    size: u32,
    origin: [i32; 3],
    initial: [i32; 3],
    water_y: f32,
    terrain: Option<&Terrain>,
    tiles: &[([i32; 3], Arc<Tile>)],
    exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
) -> Result<Mesh> {
    let (k, _) = side(config, size)?;
    let cells = tiles.iter().map(|(c, _)| *c).collect::<Vec<_>>();
    if cells.windows(2).any(|w| w[0] >= w[1]) || tiles.iter().any(|(_, t)| t.side != k) {
        return Err("navigation tiles must be sorted, unique and baked for this grid".into());
    }
    let prev = prev.filter(|p| p.tiled.as_ref().is_some_and(|t| t.size == size && t.side == k));
    let (region, grid, x0, z0) = prepare_region_config(config, size, origin, initial, &cells)?;
    let mut layers = BTreeMap::new();
    let mut joined = BTreeSet::new();
    let mut once = BTreeSet::new();
    let mut ranges = BTreeMap::new();
    let mut total = 0;

    for (name, profile) in &config.profiles {
        let mut pieces = Vec::with_capacity(tiles.len());
        for (c, tile) in tiles {
            let piece = tile.layers.get(name).ok_or("navigation tile lacks a profile")?;
            total += piece.len();
            pieces.push((*c, piece.clone()));
        }
        if total > MAX_TILED {
            return Err(format!(
                "a streamed region exceeds {MAX_TILED} walk spans. Lower cells.stream budget.maxLive or raise navigation.cell"
            ));
        }
        let known = prev.and_then(|p| p.layers.get(name)?.mosaic.as_ref());
        let mosaic = Mosaic::new(known, pieces, &grid, k, origin, size, [x0, z0]);
        mosaic.joins(&mut joined, &mut once);
        ranges.insert(name.clone(), mosaic.ranges());
        let mut layer = Layer { mosaic: Some(mosaic), ..Layer::empty(grid, profile) };
        attach_region_links(&mut layer, &region, terrain, &mut joined);
        layer.stats.accepted = layer.len();
        layer.stats.connections = layer.mosaic.as_ref().map_or(0, Mosaic::steps);
        layers.insert(name.clone(), Arc::new(layer));
    }

    let digests = tiles.iter().map(|(c, t)| (c, &t.digest)).collect::<Vec<_>>();
    let revision = world::fingerprint(&("tiled-1", &region, origin, digests));
    Ok(Mesh {
        config: region,
        revision,
        layers,
        fixed: Default::default(),
        fixed_bounds: Default::default(),
        water_y,
        tiled: Some(Arc::new(Tiled {
            origin,
            size,
            side: k,
            cells,
            joined,
            once,
            ranges,
            exists,
        })),
    })
}
