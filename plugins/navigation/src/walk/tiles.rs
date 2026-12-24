//! Per-cell walk tiles for streamed worlds. A tile is baked in its cell's
//! own frame over the cell plus a margin, with the ground and static bodies
//! of the neighbouring cells, then cropped to the cell into a compact packed
//! representation. Assembly offsets the tiles of all live cells (across any
//! live strata) into one region layer, resolves seam edges and authored links,
//! and supports incremental updates from the previous region mesh that are
//! bit-identical to a fresh assembly.
use super::*;
use bake::{Edges, Grid, Layer, LazyMerge, Span, Stats};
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
pub struct Tile {
    pub side: u32,
    pub margin: u32,
    pub grid_min: f32,
    pub spacing: f32,
    layers: BTreeMap<String, PackedLayer>,
    pub digest: String,
}
impl Tile {
    pub fn spans(&self) -> usize {
        self.layers.values().map(PackedLayer::len).sum()
    }
    /// Approximate heap size in bytes.
    pub fn bytes(&self) -> usize {
        self.layers.values().map(PackedLayer::bytes).sum()
    }
    pub fn seams(&self) -> usize {
        self.layers.values().map(PackedLayer::seams).sum()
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
    Ok(Tile {
        side: k,
        margin: m,
        grid_min,
        spacing,
        layers,
        digest,
    })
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
    /// Per profile and sorted, the only spans that can have steps out of their cell.
    pub touched: BTreeMap<String, Vec<u32>>,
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

#[cfg(test)]
thread_local! {
    /// Spans this thread has unpacked from tiles, to compare the work of two builds.
    pub(crate) static UNPACKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Unpack a single tile's local spans and local edges into `layer` starting at `base`.
fn unpack_tile_local(
    tile: &Tile,
    packed: &PackedLayer,
    c: [i32; 3],
    origin: [i32; 3],
    size: u32,
    x0: i32,
    z0: i32,
    grid: &Grid,
    layer: &mut Layer,
    base: u32,
    touched: &mut Vec<u32>,
) -> Result<()> {
    let k = tile.side;
    let width = grid.width as i64;
    let height = grid.height as i64;
    let off = cell_offset(c, origin, size);
    let col_count = (k as usize)
        .checked_mul(k as usize)
        .ok_or_else(|| "tile column count overflow".to_string())?;
    let mut col_first = vec![u32::MAX; col_count];
    let n = packed.len();
    #[cfg(test)]
    UNPACKED.set(UNPACKED.get() + n);
    let mut local_ats = Vec::with_capacity(n);

    for i in 0..n {
        let lcol = packed.columns[i];
        if col_first[lcol as usize] == u32::MAX {
            col_first[lcol as usize] = i as u32;
        }
        let lx = (lcol % k) as i64;
        let lz = (lcol / k) as i64;
        let gx = (i64::from(c[0]) - i64::from(x0)) * i64::from(k) + lx;
        let gz = (i64::from(c[2]) - i64::from(z0)) * i64::from(k) + lz;
        if gx < 0 || gz < 0 || gx >= width || gz >= height {
            return Err("tile column outside its region".into());
        }
        let column = (gz * width + gx) as usize;
        let lat = packed.local_at(i, k, tile.margin, tile.grid_min, tile.spacing);
        local_ats.push(lat);
        let at = [lat[0] + off[0], lat[1] + off[1], lat[2] + off[2]];
        let span_id = base + i as u32;
        layer.columns[column].push(span_id);
        layer.spans.push(Span {
            column,
            at,
            normal: packed.normals[i],
            support: packed.supports[packed.support_idx[i] as usize].clone(),
            poly: u32::MAX,
            first_edge: 0,
            edges: Edges::new(),
        });
    }

    for i in 0..n {
        let bits = packed.mask[i];
        if bits == 0 {
            continue;
        }
        let lcol = packed.columns[i];
        let ux = (lcol % k) as i32;
        let uz = (lcol / k) as i32;
        let a_at = local_ats[i];
        let edges = &mut layer.spans[(base + i as u32) as usize].edges;
        for bit in BY_COLUMN {
            if bits & (1u8 << bit) == 0 {
                continue;
            }
            let (dx, dz) = DIRS[bit];
            let nx = (ux + dx) as u32;
            let nz = (uz + dz) as u32;
            let v_local = col_first[(nz * k + nx) as usize];
            let cost = graph::mm(a_at, local_ats[v_local as usize]).max(1);
            let sides = if bit >= 4 {
                let (sa, sb) = if dz > 0 {
                    (
                        col_first[(uz as u32 * k + nx) as usize],
                        col_first[(nz * k + ux as u32) as usize],
                    )
                } else {
                    (
                        col_first[(nz * k + ux as u32) as usize],
                        col_first[(uz as u32 * k + nx) as usize],
                    )
                };
                Some([base + sa, base + sb])
            } else {
                None
            };
            edges.push(Edge {
                to: base + v_local,
                cost,
                link: None,
                sides,
            });
        }
        edges.sort_by_key(|e| (e.to, e.link, e.sides));
    }

    for e in &packed.extra {
        let from = base + e.from;
        layer.spans[from as usize].edges.push(Edge {
            to: base + e.to,
            cost: e.cost,
            link: None,
            sides: e.sides.map(|[a, b]| [base + a, base + b]),
        });
        touched.push(from);
    }
    Ok(())
}

/// Attach shifted authored links to an assembled/updated region layer.
fn attach_region_links(
    layer: &mut Layer,
    region: &Config,
    terrain: Option<&Terrain>,
    range: &[([i32; 3], u32, u32)],
    joined: &mut BTreeSet<([i32; 3], [i32; 3])>,
    touched: &mut Vec<u32>,
) -> Result<()> {
    layer.links.clear();
    if region.links.is_empty() {
        return Ok(());
    }
    let grid = layer.grid;
    let radius = layer.profile.radius;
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
                for &u in &layer.columns[rz * grid.width + cx] {
                    let a_at = layer.spans[u as usize].at;
                    for e in &layer.spans[u as usize].edges {
                        if e.link.is_none() && link.crosses(a_at, layer.spans[e.to as usize].at, radius) {
                            to_strip.push((u, e.to));
                        }
                    }
                }
            }
        }
        for (u, v) in to_strip {
            layer.spans[u as usize].edges.retain(|e| !(e.link.is_none() && e.to == v));
            layer.spans[v as usize].edges.retain(|e| !(e.link.is_none() && e.to == u));
            touched.push(u);
            touched.push(v);
        }
    }

    for (i, link) in region.links.iter().enumerate() {
        let mut pair = layer.links_in_scope(link);
        if let Ok([a, b]) = pair {
            let start = layer.spans[a as usize].at;
            let end = layer.spans[b as usize].at;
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
                    layer.spans[a as usize].edges.push(edge);
                    touched.push(a);
                    if link.bidirectional {
                        layer.spans[b as usize].edges.push(Edge { to: a, ..edge });
                        touched.push(b);
                    }
                    let ca = range[range.partition_point(|r| r.2 <= a)].0;
                    let cb = range[range.partition_point(|r| r.2 <= b)].0;
                    if ca != cb {
                        joined.insert((ca.min(cb), ca.max(cb)));
                    }
                }
            }
        }
        layer.links.push(pair);
    }
    Ok(())
}

/// Resolve all tile seams, mirror one-sided seam edges, attach links, and finalize indices.
fn finish_layer_seams(
    layer: &mut Layer,
    name: &str,
    tiles: &[([i32; 3], Arc<Tile>)],
    bases: &[u32],
    range: &[([i32; 3], u32, u32)],
    origin: [i32; 3],
    size: u32,
    k: u32,
    x0: i32,
    z0: i32,
    region: &Config,
    terrain: Option<&Terrain>,
    joined: &mut BTreeSet<([i32; 3], [i32; 3])>,
    once: &mut BTreeSet<([i32; 3], [i32; 3])>,
    touched: &mut Vec<u32>,
) -> Result<()> {
    let width = layer.grid.width as i64;
    let height = layer.grid.height as i64;
    let place = |c: [i32; 3], col: [i32; 2]| -> Option<usize> {
        let x = (i64::from(c[0]) - i64::from(x0)) * i64::from(k) + i64::from(col[0]);
        let z = (i64::from(c[2]) - i64::from(z0)) * i64::from(k) + i64::from(col[1]);
        (x >= 0 && z >= 0 && x < width && z < height).then(|| (z * width + x) as usize)
    };

    let mut resolved_seams: Vec<(u32, Edge)> = Vec::new();
    for (t, (c, tile)) in tiles.iter().enumerate() {
        let packed = &tile.layers[name];
        let base = bases[t];
        let off_y = ((i64::from(c[1]) - i64::from(origin[1])) * i64::from(size)) as f32;
        let resolve = |v: PackedTarget, layer: &Layer| -> Option<(u32, [i32; 3])> {
            match v {
                PackedTarget::Local(i) => Some((base + i, *c)),
                PackedTarget::Remote(col, local_y) => {
                    let column = place(*c, col)?;
                    let world_y = local_y + off_y;
                    let n = layer.columns[column]
                        .iter()
                        .copied()
                        .map(|n| (n, (layer.spans[n as usize].at[1] - world_y).abs()))
                        .filter(|v| v.1 <= SEAM)
                        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?
                        .0;
                    let at = range.partition_point(|r| r.2 <= n);
                    Some((n, range[at].0))
                }
            }
        };

        let ortho = packed.seams_ortho.iter().map(|s| (s, true));
        for (s, both) in ortho.chain(packed.seams_once.iter().map(|s| (s, false))) {
            let Some((to, cell)) = resolve(PackedTarget::Remote(s.col, s.y), layer) else {
                continue;
            };
            let from = base + s.from;
            if cell != *c {
                if both {
                    joined.insert((*c.min(&cell), *c.max(&cell)));
                } else {
                    once.insert((*c, cell));
                }
            }
            let edge = Edge {
                to,
                cost: s.cost,
                link: None,
                sides: None,
            };
            layer.spans[from as usize].edges.push(edge);
            if both {
                resolved_seams.push((from, edge));
            }
            touched.push(from);
        }
        for s in &packed.seams_diag {
            let Some((to, cell)) = resolve(s.to, layer) else {
                continue;
            };
            let (Some(sa), Some(sb)) = (resolve(s.sides[0], layer), resolve(s.sides[1], layer)) else {
                continue;
            };
            let from = base + s.from;
            if cell != *c {
                joined.insert((*c.min(&cell), *c.max(&cell)));
            }
            let edge = Edge {
                to,
                cost: s.cost,
                link: None,
                sides: Some([sa.0, sb.0]),
            };
            layer.spans[from as usize].edges.push(edge);
            resolved_seams.push((from, edge));
            touched.push(from);
        }
    }

    // A seam edge baked on one side only still joins both directions, unless
    // its bake found the way back closed.
    let mut extra_rev = Vec::new();
    for (from, e) in resolved_seams {
        if !layer.spans[e.to as usize]
            .edges
            .iter()
            .any(|f| f.to == from && f.link.is_none() && f.sides.is_some() == e.sides.is_some())
        {
            extra_rev.push((
                e.to,
                Edge {
                    to: from,
                    cost: e.cost,
                    link: None,
                    sides: e.sides,
                },
            ));
        }
    }
    for (from, e) in extra_rev {
        layer.spans[from as usize].edges.push(e);
        touched.push(from);
    }

    attach_region_links(layer, region, terrain, range, joined, touched)?;

    // Sort and dedup only spans whose edge lists were mutated by seams, extra local edges, or links.
    touched.sort_unstable();
    touched.dedup();
    for &id in touched.iter() {
        let edges = &mut layer.spans[id as usize].edges;
        edges.sort_by_key(|e| (e.to, e.link, e.sides));
        edges.dedup_by_key(|e| (e.to, e.link, e.sides));
    }

    let mut offset = 0u32;
    for span in &mut layer.spans {
        span.first_edge = offset;
        offset += span.edges.len() as u32;
    }
    layer.stats.accepted = layer.spans.len();
    layer.stats.connections = offset as usize;
    Ok(())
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

fn sort_stacked_columns(layer: &mut Layer) {
    let spans = &layer.spans;
    for col in &mut layer.columns {
        if col.len() > 1 {
            col.sort_by(|&a, &b| {
                spans[b as usize].at[1]
                    .total_cmp(&spans[a as usize].at[1])
                    .then(a.cmp(&b))
            });
        }
    }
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
    let (k, _) = side(config, size)?;
    let cells = tiles.iter().map(|(c, _)| *c).collect::<Vec<_>>();
    if cells.windows(2).any(|w| w[0] >= w[1]) || tiles.iter().any(|(_, t)| t.side != k) {
        return Err("navigation tiles must be sorted, unique and baked for this grid".into());
    }
    let (region, grid, x0, z0) = prepare_region_config(config, size, origin, initial, &cells)?;
    let mut layers = BTreeMap::new();
    let mut joined = BTreeSet::new();
    let mut once = BTreeSet::new();
    let mut ranges = BTreeMap::new();
    let mut touches = BTreeMap::new();
    let mut total = 0;

    for (name, profile) in &config.profiles {
        let expected: usize = tiles
            .iter()
            .map(|(_, t)| t.layers.get(name).map_or(0, PackedLayer::len))
            .sum();
        total += expected;
        if total > MAX_TILED {
            return Err(format!(
                "a streamed region exceeds {MAX_TILED} walk spans. Lower cells.stream budget.maxLive or raise navigation.cell"
            ));
        }
        let mut layer = Layer {
            grid,
            profile: profile.clone(),
            spans: Vec::with_capacity(expected),
            columns: vec![bake::ColSpans::Empty; grid.count()],
            polygons: vec![],
            portals: vec![],
            lazy: LazyMerge::default(),
            links: vec![],
            hops: vec![],
            free: BTreeSet::new(),
            spare: BTreeSet::new(),
            stats: Stats::default(),
        };
        let mut bases = Vec::with_capacity(tiles.len());
        let mut range = Vec::with_capacity(tiles.len());
        let mut touched = Vec::new();
        for (c, tile) in tiles {
            let packed = tile
                .layers
                .get(name)
                .ok_or("navigation tile lacks a profile")?;
            let base = layer.spans.len() as u32;
            bases.push(base);
            range.push((*c, base, base + packed.len() as u32));
            unpack_tile_local(
                tile, packed, *c, origin, size, x0, z0, &grid, &mut layer, base, &mut touched,
            )?;
        }
        sort_stacked_columns(&mut layer);
        finish_layer_seams(
            &mut layer,
            name,
            tiles,
            &bases,
            &range,
            origin,
            size,
            k,
            x0,
            z0,
            &region,
            terrain,
            &mut joined,
            &mut once,
            &mut touched,
        )?;
        layers.insert(name.clone(), Arc::new(layer));
        ranges.insert(name.clone(), range);
        touches.insert(name.clone(), touched);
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
            touched: touches,
            exists,
        })),
    })
}

#[inline]
fn intra_cell_edge(e: &Edge, base: u32, end: u32) -> bool {
    e.link.is_none()
        && e.to >= base
        && e.to < end
        && e.sides
            .is_none_or(|[a, b]| a >= base && a < end && b >= base && b < end)
}

/// Incrementally update a tiled region mesh from `prev`, reusing retained cells'
/// interior spans and sorted local edges and unpacking only newly added cells.
/// Produces a mesh bit-identical to `assemble_in`.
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
    let Some(prev_tiled) = prev.tiled.as_ref() else {
        return assemble_in(config, size, origin, initial, water_y, terrain, tiles, exists);
    };
    let (k, _) = side(config, size)?;
    if prev_tiled.size != size || prev_tiled.side != k {
        return assemble_in(config, size, origin, initial, water_y, terrain, tiles, exists);
    }
    let cells = tiles.iter().map(|(c, _)| *c).collect::<Vec<_>>();
    if cells.windows(2).any(|w| w[0] >= w[1]) || tiles.iter().any(|(_, t)| t.side != k) {
        return Err("navigation tiles must be sorted, unique and baked for this grid".into());
    }
    let (region, grid, x0, z0) = prepare_region_config(config, size, origin, initial, &cells)?;
    let same_origin = prev_tiled.origin == origin;
    let prev_x0 = prev_tiled.cells.iter().map(|c| c[0]).min().unwrap_or(x0);
    let prev_z0 = prev_tiled.cells.iter().map(|c| c[2]).min().unwrap_or(z0);
    let col_x_shift = (i64::from(prev_x0) - i64::from(x0)) * i64::from(k);
    let col_z_shift = (i64::from(prev_z0) - i64::from(z0)) * i64::from(k);
    let width = grid.width as i64;
    let height = grid.height as i64;

    let mut layers = BTreeMap::new();
    let mut joined = BTreeSet::new();
    let mut once = BTreeSet::new();
    let mut ranges = BTreeMap::new();
    let mut touches = BTreeMap::new();
    let mut total = 0;

    for (name, profile) in &config.profiles {
        let Some(prev_layer) = prev.layers.get(name) else {
            return assemble_in(config, size, origin, initial, water_y, terrain, tiles, exists);
        };
        let Some(prev_range) = prev_tiled.ranges.get(name) else {
            return assemble_in(config, size, origin, initial, water_y, terrain, tiles, exists);
        };
        let expected: usize = tiles
            .iter()
            .map(|(_, t)| t.layers.get(name).map_or(0, PackedLayer::len))
            .sum();
        total += expected;
        if total > MAX_TILED {
            return Err(format!(
                "a streamed region exceeds {MAX_TILED} walk spans. Lower cells.stream budget.maxLive or raise navigation.cell"
            ));
        }
        let prev_touched = prev_tiled.touched.get(name).map_or(&[][..], |v| v);
        let prev_w = prev_layer.grid.width;
        let same_grid = prev_x0 == x0 && prev_z0 == z0 && prev_w == grid.width;
        let mut layer = Layer {
            grid,
            profile: profile.clone(),
            spans: Vec::with_capacity(expected),
            columns: vec![bake::ColSpans::Empty; grid.count()],
            polygons: vec![],
            portals: vec![],
            lazy: LazyMerge::default(),
            links: vec![],
            hops: vec![],
            free: BTreeSet::new(),
            spare: BTreeSet::new(),
            stats: Stats::default(),
        };
        let mut bases = Vec::with_capacity(tiles.len());
        let mut range = Vec::with_capacity(tiles.len());
        let mut touched = Vec::new();

        for (c, tile) in tiles {
            let packed = tile
                .layers
                .get(name)
                .ok_or("navigation tile lacks a profile")?;
            let new_base = layer.spans.len() as u32;
            let len = packed.len() as u32;
            bases.push(new_base);
            range.push((*c, new_base, new_base + len));

            // Check if this cell was present in `prev` and can reuse its interior spans & edges.
            if let Ok(pi) = prev_range.binary_search_by_key(c, |r| r.0)
                && prev_range[pi].2 - prev_range[pi].1 == len
            {
                let old_base = prev_range[pi].1;
                let old_end = prev_range[pi].2;
                let delta = i64::from(new_base) - i64::from(old_base);
                let off = if same_origin {
                    [0.; 3]
                } else {
                    cell_offset(*c, origin, size)
                };
                let moved = |v: u32| (i64::from(v) + delta) as u32;
                let first = prev_touched.partition_point(|&s| s < old_base);
                let mut touched = prev_touched[first..].iter().copied().peekable();
                for i in 0..len as usize {
                    let prev_s = &prev_layer.spans[old_base as usize + i];
                    let column = if same_grid {
                        prev_s.column
                    } else {
                        let gx = (prev_s.column % prev_w) as i64 + col_x_shift;
                        let gz = (prev_s.column / prev_w) as i64 + col_z_shift;
                        if gx < 0 || gz < 0 || gx >= width || gz >= height {
                            return Err("tile column outside its region".into());
                        }
                        (gz * width + gx) as usize
                    };
                    // On rebase, recompute `at` directly from tile-local + new_off so
                    // binary32 rounding is bit-identical to a fresh `assemble_in`.
                    let at = if same_origin {
                        prev_s.at
                    } else {
                        let lat = packed.local_at(i, k, tile.margin, tile.grid_min, tile.spacing);
                        [lat[0] + off[0], lat[1] + off[1], lat[2] + off[2]]
                    };
                    let mut edges = Edges::from_slice(&prev_s.edges);
                    if touched.next_if_eq(&(old_base + i as u32)).is_some() {
                        edges.retain(|e| intra_cell_edge(e, old_base, old_end));
                    }
                    if delta != 0 {
                        for e in &mut edges {
                            e.to = moved(e.to);
                            e.sides = e.sides.map(|v| v.map(moved));
                        }
                    }
                    let span_id = new_base + i as u32;
                    layer.columns[column].push(span_id);
                    layer.spans.push(Span {
                        column,
                        at,
                        normal: prev_s.normal,
                        support: prev_s.support.clone(),
                        poly: u32::MAX,
                        first_edge: 0,
                        edges,
                    });
                }
            } else {
                unpack_tile_local(
                    tile, packed, *c, origin, size, x0, z0, &grid, &mut layer, new_base, &mut touched,
                )?;
            }
        }
        sort_stacked_columns(&mut layer);
        finish_layer_seams(
            &mut layer,
            name,
            tiles,
            &bases,
            &range,
            origin,
            size,
            k,
            x0,
            z0,
            &region,
            terrain,
            &mut joined,
            &mut once,
            &mut touched,
        )?;
        layers.insert(name.clone(), Arc::new(layer));
        ranges.insert(name.clone(), range);
        touches.insert(name.clone(), touched);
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
            touched: touches,
            exists,
        })),
    })
}
