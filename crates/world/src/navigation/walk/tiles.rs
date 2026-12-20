//! Per-cell walk tiles for streamed worlds. A tile is baked in its cell's
//! own frame over the cell plus a margin, with the ground and static bodies
//! of the neighbouring cells, then cropped to the cell. Edges that leave the
//! cell keep the target column and height. Assembly offsets the tiles of all
//! live cells into one region layer and resolves those seam edges against
//! the neighbouring tile, so a path crosses live cells without a break.
use super::*;
use bake::{Grid, Layer, Span, Stats};
use graph::Edge;

/// Spans in an assembled region, across profiles.
pub const MAX_TILED: usize = 262_144;
/// Height tolerance when a seam edge resolves into the neighbouring tile.
const SEAM: f32 = 0.02;

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub(crate) enum Target {
    Local(u32),
    /// Tile-local column (may lie outside the tile) and floor height.
    Remote([i32; 2], f32),
}
#[derive(Debug, Serialize)]
pub(crate) struct Floor {
    column: u32,
    at: Point,
    normal: Point,
    support: String,
    edges: Vec<(Target, u32, Option<[Target; 2]>)>,
}
/// One cell's walk surface for every profile, in cell-local metres.
#[derive(Debug, Serialize)]
pub struct Tile {
    pub side: u32,
    layers: BTreeMap<String, Vec<Floor>>,
    pub digest: String,
}
impl Tile {
    pub fn spans(&self) -> usize {
        self.layers.values().map(Vec::len).sum()
    }
    /// Approximate heap size in bytes.
    pub fn bytes(&self) -> usize {
        let edge = std::mem::size_of::<(Target, u32, Option<[Target; 2]>)>();
        self.layers.values().flatten().map(|f| std::mem::size_of::<Floor>() + f.support.len() + f.edges.len() * edge).sum()
    }
    pub fn seams(&self) -> usize {
        self.layers.values().flatten().flat_map(|f| &f.edges).filter(|e| matches!(e.0, Target::Remote(..))).count()
    }
}
/// Columns per cell edge, and the margin baked around the cell.
pub fn side(config: &Config, size: u32) -> Result<(u32, u32)> {
    let k = f64::from(size) / f64::from(config.cell);
    if k.fract().abs() > 1e-6 || !(4. ..=256.).contains(&k) {
        return Err(format!("streamed navigation needs a cell size that divides {size} m into 4–256 columns"));
    }
    let reach = config.profiles.values().map(|p| p.radius + p.padding).fold(0f32, f32::max);
    Ok((k as u32, (reach / config.cell).ceil() as u32 + 2))
}
/// Bake one tile. `terrain` and `physics` are in the cell's frame and cover
/// the cell and its margin.
pub fn bake(config: &Config, size: u32, terrain: &Terrain, water_y: f32, physics: &Physics) -> Result<Tile> {
    if !config.links.is_empty() || !config.blockers.is_empty() {
        return Err("streamed navigation does not support links or blockers yet".into());
    }
    let (k, m) = side(config, size)?;
    let h = size as f32 * 0.5 + (m as f32) * config.cell;
    let mut local = config.clone();
    local.bounds = [-h, -h, h, h];
    let mesh = Mesh::bake(&local, terrain, water_y, physics)?;
    let width = (k + 2 * m) as i32;
    let tile = |column: usize| [(column as i32 % width) - m as i32, (column as i32 / width) - m as i32];
    let inside = |c: [i32; 2]| (0..k as i32).contains(&c[0]) && (0..k as i32).contains(&c[1]);
    let mut layers = BTreeMap::new();
    for (name, layer) in &mesh.layers {
        let mut index = vec![u32::MAX; layer.spans.len()];
        let mut kept = 0;
        for (i, s) in layer.spans.iter().enumerate() {
            if inside(tile(s.column)) {
                index[i] = kept;
                kept += 1;
            }
        }
        let target = |n: Cell| match index[n as usize] {
            u32::MAX => Target::Remote(tile(layer.spans[n as usize].column), layer.spans[n as usize].at[1]),
            v => Target::Local(v),
        };
        let mut floors = vec![];
        for s in layer.spans.iter().filter(|s| inside(tile(s.column))) {
            let [x, z] = tile(s.column);
            let edges = s.edges.iter().filter(|e| e.link.is_none()).map(|e| (target(e.to), e.cost, e.sides.map(|v| v.map(target)))).collect();
            floors.push(Floor { column: z as u32 * k + x as u32, at: s.at, normal: s.normal, support: s.support.clone(), edges });
        }
        layers.insert(name.clone(), floors);
    }
    let digest = crate::fingerprint(&("tile-1", k, &layers));
    Ok(Tile { side: k, layers, digest })
}

/// What the follower needs to know about a tiled region.
pub struct Tiled {
    pub origin: [i32; 3],
    pub size: u32,
    pub side: u32,
    /// Live cells of this stratum, sorted.
    pub cells: Vec<[i32; 3]>,
    /// Adjacent live cells joined by at least one seam edge.
    pub joined: BTreeSet<([i32; 3], [i32; 3])>,
    /// Span ranges of each cell per profile.
    pub ranges: BTreeMap<String, Vec<([i32; 3], u32, u32)>>,
    pub exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>,
}
impl std::fmt::Debug for Tiled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tiled").field("origin", &self.origin).field("cells", &self.cells.len()).field("joined", &self.joined.len()).finish()
    }
}
impl Tiled {
    pub fn live(&self, c: [i32; 3]) -> bool {
        self.cells.binary_search(&c).is_ok()
    }
    /// Frame offset of a cell centre.
    pub fn offset(&self, c: [i32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| ((i64::from(c[i]) - i64::from(self.origin[i])) * i64::from(self.size)) as f32)
    }
    pub fn cell_of(&self, p: Point) -> [i32; 3] {
        std::array::from_fn(|i| {
            let s = f64::from(self.size);
            (i64::from(self.origin[i]) + ((f64::from(p[i]) + s * 0.5) / s).floor() as i64).clamp(i32::MIN.into(), i32::MAX.into()) as i32
        })
    }
}

/// Join the tiles of the live cells of one stratum into a region mesh.
pub fn assemble(config: &Config, size: u32, origin: [i32; 3], water_y: f32, tiles: &[([i32; 3], Arc<Tile>)], exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync>) -> Result<Mesh> {
    let (k, _) = side(config, size)?;
    let tiles = tiles.iter().filter(|(c, _)| c[1] == origin[1]).collect::<Vec<_>>();
    let cells = tiles.iter().map(|(c, _)| *c).collect::<Vec<_>>();
    if cells.windows(2).any(|w| w[0] >= w[1]) || tiles.iter().any(|(_, t)| t.side != k) {
        return Err("navigation tiles must be sorted, unique and baked for this grid".into());
    }
    let (Some(x0), Some(z0)) = (cells.iter().map(|c| c[0]).min(), cells.iter().map(|c| c[2]).min()) else {
        return Err("streamed navigation needs at least one live cell".into());
    };
    let x1 = cells.iter().map(|c| c[0]).max().unwrap();
    let z1 = cells.iter().map(|c| c[2]).max().unwrap();
    let s = size as f32;
    let corner = |c: i32, o: i32| (i64::from(c) - i64::from(o)) as f32 * s - s * 0.5;
    let mut region = config.clone();
    region.bounds = [corner(x0, origin[0]), corner(z0, origin[2]), corner(x1, origin[0]) + s, corner(z1, origin[2]) + s];
    let grid = Grid::new(&region);
    let width = grid.width as i64;
    if grid.width as i64 != (i64::from(x1) - i64::from(x0) + 1) * i64::from(k) {
        return Err("streamed navigation grid does not align with cells".into());
    }
    let place = |c: [i32; 3], t: [i32; 2]| -> Option<usize> {
        let x = (i64::from(c[0]) - i64::from(x0)) * i64::from(k) + i64::from(t[0]);
        let z = (i64::from(c[2]) - i64::from(z0)) * i64::from(k) + i64::from(t[1]);
        (x >= 0 && z >= 0 && x < width && z < grid.height as i64).then(|| (z * width + x) as usize)
    };
    let mut layers = BTreeMap::new();
    let mut joined = BTreeSet::new();
    let mut ranges = BTreeMap::new();
    let mut total = 0;
    for (name, profile) in &config.profiles {
        let mut layer = Layer { grid, profile: profile.clone(), spans: vec![], columns: vec![vec![]; grid.count()], polygons: vec![], portals: vec![], links: vec![], hops: vec![], free: BTreeSet::new(), spare: BTreeSet::new(), stats: Stats::default() };
        let mut bases = vec![];
        let mut range = vec![];
        for (c, tile) in &tiles {
            let floors = tile.layers.get(name).ok_or("navigation tile lacks a profile")?;
            let base = layer.spans.len() as u32;
            bases.push(base);
            range.push((*c, base, base + floors.len() as u32));
            let off = [corner(c[0], origin[0]) + s * 0.5, 0., corner(c[2], origin[2]) + s * 0.5];
            for f in floors {
                let column = place(*c, [(f.column % k) as i32, (f.column / k) as i32]).ok_or("tile column outside its region")?;
                layer.columns[column].push(layer.spans.len() as u32);
                layer.spans.push(Span {
                    column,
                    at: [f.at[0] + off[0], f.at[1], f.at[2] + off[2]],
                    normal: f.normal,
                    support: f.support.clone(),
                    poly: u32::MAX,
                    first_edge: 0,
                    edges: vec![],
                });
            }
        }
        total += layer.spans.len();
        if total > MAX_TILED {
            return Err(format!("a streamed region exceeds {MAX_TILED} walk spans. Lower cells.stream budget.maxLive or raise navigation.cell"));
        }
        for (t, (c, tile)) in tiles.iter().enumerate() {
            let floors = &tile.layers[name];
            let resolve = |v: Target, layer: &Layer| -> Option<(u32, [i32; 3])> {
                match v {
                    Target::Local(i) => Some((bases[t] + i, *c)),
                    Target::Remote(col, y) => {
                        let column = place(*c, col)?;
                        let n = layer.columns[column]
                            .iter()
                            .copied()
                            .map(|n| (n, (layer.spans[n as usize].at[1] - y).abs()))
                            .filter(|v| v.1 <= SEAM)
                            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?
                            .0;
                        let at = range.partition_point(|r: &([i32; 3], u32, u32)| r.2 <= n);
                        Some((n, range[at].0))
                    }
                }
            };
            for (i, f) in floors.iter().enumerate() {
                let from = bases[t] + i as u32;
                let mut edges = vec![];
                for &(to, cost, sides) in &f.edges {
                    let Some((to, cell)) = resolve(to, &layer) else { continue };
                    let sides = match sides {
                        Some([a, b]) => match (resolve(a, &layer), resolve(b, &layer)) {
                            (Some(a), Some(b)) => Some([a.0, b.0]),
                            _ => continue,
                        },
                        None => None,
                    };
                    if cell != *c {
                        joined.insert((*c.min(&cell), *c.max(&cell)));
                    }
                    edges.push(Edge { to, cost, link: None, sides });
                }
                layer.spans[from as usize].edges = edges;
            }
        }
        // A seam edge baked on one side only still joins both directions.
        let mut extra = vec![];
        for (i, s) in layer.spans.iter().enumerate() {
            for e in &s.edges {
                if !layer.spans[e.to as usize].edges.iter().any(|f| f.to == i as u32 && f.sides.is_some() == e.sides.is_some()) {
                    extra.push((e.to, Edge { to: i as u32, sides: e.sides, ..*e }));
                }
            }
        }
        for (from, e) in extra {
            layer.spans[from as usize].edges.push(e)
        }
        let mut offset = 0;
        for span in &mut layer.spans {
            span.edges.sort_by_key(|e| (e.to, e.link, e.sides));
            span.edges.dedup_by_key(|e| (e.to, e.link, e.sides));
            span.first_edge = offset;
            offset += span.edges.len() as u32;
        }
        layer.stats.accepted = layer.spans.len();
        layer.stats.connections = offset as usize;
        layer.merge();
        layers.insert(name.clone(), layer);
        ranges.insert(name.clone(), range);
    }
    let digests = tiles.iter().map(|(c, t)| (c, &t.digest)).collect::<Vec<_>>();
    let revision = crate::fingerprint(&("tiled-1", &region, origin, digests));
    Ok(Mesh {
        config: region,
        revision,
        layers,
        fixed: BTreeMap::new(),
        water_y,
        tiled: Some(Arc::new(Tiled { origin, size, side: k, cells, joined, ranges, exists })),
    })
}
