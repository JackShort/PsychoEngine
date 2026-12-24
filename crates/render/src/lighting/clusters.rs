//! World-space 3D height-stratified froxel light clusters. Match lamp_list() in sources.wgsl.
//!
//! Each level is a 16 x Y_SLICES x 16 grid of froxel cells around the camera
//! focus, four times wider than the one before. Standard profiles stratify
//! vertical height into `Y_SLICES = 4` bands per level (4 m, 16 m, 64 m) so
//! multi-storey interiors do not steal each other's light slots; compact and
//! disabled cluster layouts, plus 2D callers such as decals, use `y_slices = 1`.
//! A point reads the finest level that contains it. The widest level saturates
//! to its edge cells in XZ and Y, so a light beyond every level is still found
//! by a point beside it. A cell wholly inside the next finer level is never
//! read and stays empty, so a crowd near the camera cannot fill the wide cells.
use serde_json::{Value, json};

/// Rows in the native light buffer: lamps that shine in one picture. A level
/// may place any number, see `lamps::rows`. Cluster lists store 16-bit indices.
pub const MAX_LAMPS: usize = 1024;
/// Lamps and tile slots of the fixed grid that GPU extensions read.
pub const TILE_LAMPS: usize = 64;
pub const LEVELS: usize = 3;
/// Vertical height slices per level on 3D froxel light clusters.
pub const Y_SLICES: usize = 4;
const SIDE: usize = 16;
const CELLS: usize = SIDE * SIDE;
const MAX_CELLS: usize = LEVELS * Y_SLICES * CELLS;
/// Maximum lights listed per froxel cell (8-bit count in `sources.wgsl`).
pub const CELL_LIMIT: usize = 255;
/// Shared packed index pool entries across all cells (`262,144 * 4 B = 1 MiB`),
/// mirroring `decals.rs` so dense hotspots take up to 255 lights while empty
/// cells consume zero pool words.
pub const POOL: usize = 262_144;
/// One header word per cell, followed by the shared packed index pool.
pub const WORDS: usize = MAX_CELLS + POOL;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub levels: usize,
    /// Lights kept per cell, in list order.
    pub limit: usize,
    /// Leading lights that take part.
    pub lamps: usize,
}
impl Layout {
    /// A draw that switches clusters off gets the previous fixed grid:
    /// one 128 m level, eight lights per cell and the first 64 lights.
    pub fn new(compact: bool, enabled: bool) -> Self {
        match (enabled, compact) {
            (false, _) => Self { levels: 1, limit: 8, lamps: TILE_LAMPS },
            (true, true) => Self { levels: 2, limit: 16, lamps: MAX_LAMPS },
            (true, false) => Self { levels: LEVELS, limit: CELL_LIMIT, lamps: MAX_LAMPS },
        }
    }
    pub fn cell(level: usize) -> f32 {
        8. * 4f32.powi(level as i32)
    }
    /// Vertical slice height of one level (4 m, 16 m, 64 m).
    pub fn y_cell(level: usize) -> f32 {
        Self::cell(level) * 0.5
    }
    /// Snapped vertical origin for one level around `focus_y`.
    pub fn y_origin(level: usize, focus_y: f32) -> f32 {
        let yc = Self::y_cell(level);
        (focus_y / yc).round() * yc
    }
    /// Snapped vertical origins for every level (`[0.; LEVELS]` when 2D).
    pub fn y_origins(&self, focus_y: f32, y_slices: usize) -> [f32; LEVELS] {
        if y_slices <= 1 {
            [0.; LEVELS]
        } else {
            std::array::from_fn(|level| Self::y_origin(level.min(self.levels - 1), focus_y))
        }
    }
    /// Origin x and z, cell size and half extent of one level.
    pub fn grid(level: usize, [x, z]: [f32; 2]) -> [f32; 4] {
        let cell = Self::cell(level);
        [(x / cell).round() * cell, (z / cell).round() * cell, cell, cell * 8.]
    }
    pub fn grids(&self, focus: [f32; 2]) -> [[f32; 4]; LEVELS] {
        std::array::from_fn(|level| Self::grid(level.min(self.levels - 1), focus))
    }
    /// Side of the square, in metres, inside which cells do not saturate.
    pub fn extent(&self) -> f32 {
        Self::cell(self.levels - 1) * SIDE as f32
    }
}
fn column(position: f32, [origin, cell, half]: [f32; 3]) -> usize {
    ((position - origin + half) / cell).floor().clamp(0., 15.) as usize
}
fn y_slice_index(y: f32, origin: f32, y_cell: f32, y_half: f32, y_slices: usize) -> usize {
    if y_slices <= 1 {
        return 0;
    }
    ((y - origin + y_half) / y_cell)
        .floor()
        .clamp(0., (y_slices - 1) as f32) as usize
}

pub struct Clusters {
    pub layout: Layout,
    pub grids: [[f32; 4]; LEVELS],
    /// Vertical height slices per level (1 for 2D columns, `Y_SLICES` for 3D froxels).
    pub y_slices: usize,
    /// Snapped vertical origin per level.
    pub y_origins: [f32; LEVELS],
    /// Cell headers (`offset << 8 | count`) followed by the packed lists.
    pub words: Vec<u32>,
    /// Cell insertions refused because the cell was full.
    pub overflow: u32,
    /// Lights refused by some cells, and by every cell they touch.
    pub partial: Vec<u32>,
    pub omitted: Vec<u32>,
    pub assigned: usize,
    scratch: Vec<Vec<u16>>,
    counts: Vec<u8>,
}
impl Default for Clusters {
    fn default() -> Self {
        let layout = Layout::new(false, true);
        Self {
            layout,
            grids: layout.grids([0.; 2]),
            y_slices: 1,
            y_origins: [0.; LEVELS],
            words: vec![0; LEVELS * CELLS],
            overflow: 0,
            partial: vec![],
            omitted: vec![],
            assigned: 0,
            scratch: vec![Vec::new(); MAX_CELLS],
            counts: vec![0; MAX_CELLS],
        }
    }
}
/// Maximum overlapping `mode == 0` proxy-shadowed lights per cluster cell that
/// engage triangle-BVH tracing (`MESH_LAMPS`) in interactive draws. Crowded
/// lower-power lights keep box-proxy shadows (`mode == 3`) instead of walking
/// the full triangle hierarchy per pixel.
pub const MAX_MESH_LAMPS_PER_CELL: usize = 2;

/// Perceptual luminous power of a local light for cell overflow prioritization
/// (`power / dist²`).
pub fn light_power(light: &art::scene::Radiance) -> f32 {
    let lum = 0.2126 * light.color_watts[0] + 0.7152 * light.color_watts[1] + 0.0722 * light.color_watts[2];
    let p = lum * light.color_watts[3];
    if p.is_finite() { p.max(0.) } else { 0. }
}

fn light_rank(light: &art::scene::Radiance) -> f32 {
    light_power(light) * light.pos_radius[3].max(0.)
}

impl Clusters {
    /// 2D column build (`y_slices = 1`), kept for backward compatibility with
    /// compact/disabled layouts and 2D callers such as `decals.rs`.
    pub fn build(&mut self, layout: Layout, focus: [f32; 2], lights: &[[f32; 4]]) {
        self.build_3d(layout, [focus[0], 0., focus[1]], 1, lights);
    }
    /// 3D height-stratified froxel build. `lights` holds `[x, y, z, radius]`.
    /// A zero radius marks a dark row that keeps its index without entering
    /// any cell. Passing `y_slices = 1` reduces identically to 2D columns.
    pub fn build_3d(&mut self, layout: Layout, focus: [f32; 3], y_slices: usize, lights: &[[f32; 4]]) {
        self.build_3d_inner(layout, focus, y_slices, lights, None);
    }
    /// 3D height-stratified froxel build with per-light luminous `powers`.
    /// When a cell exceeds `layout.limit` (up to 255) or the shared index pool
    /// reaches capacity, candidates are ranked by `power / dist²` at the cell
    /// centre instead of dropping lights in declaration order.
    pub fn build_3d_weighted(
        &mut self,
        layout: Layout,
        focus: [f32; 3],
        y_slices: usize,
        lights: &[[f32; 4]],
        powers: &[f32],
    ) {
        self.build_3d_inner(layout, focus, y_slices, lights, Some(powers));
    }
    fn build_3d_inner(
        &mut self,
        layout: Layout,
        focus: [f32; 3],
        y_slices: usize,
        lights: &[[f32; 4]],
        powers: Option<&[f32]>,
    ) {
        let ys = y_slices.clamp(1, Y_SLICES);
        let cell_limit = layout.limit.min(CELL_LIMIT);
        self.layout = Layout { limit: cell_limit, ..layout };
        self.y_slices = ys;
        self.grids = layout.grids([focus[0], focus[2]]);
        self.y_origins = layout.y_origins(focus[1], ys);
        let active_cells = layout.levels * ys * CELLS;
        self.counts[..active_cells].fill(0);
        for bucket in &mut self.scratch[..active_cells] {
            bucket.clear();
        }
        self.overflow = 0;
        self.partial.clear();
        self.omitted.clear();
        let active_lamps = lights.len().min(layout.lamps).min(MAX_LAMPS);
        for (index, &[x, y, z, r]) in lights.iter().take(active_lamps).enumerate() {
            if r <= 0. {
                continue;
            }
            for level in 0..layout.levels {
                let [ox, oz, cell, half] = self.grids[level];
                let oy = self.y_origins[level];
                let y_cell = cell * 0.5;
                let y_half = y_cell * (ys as f32 * 0.5);
                let outside_xz = (x - ox).abs() - r >= half || (z - oz).abs() - r >= half;
                let outside_y = ys > 1 && (y - oy).abs() - r >= y_half;
                if (outside_xz || outside_y) && level + 1 < layout.levels {
                    continue;
                }
                let (gx, gz) = ([ox, cell, half], [oz, cell, half]);
                let finer = level.checked_sub(1).map(|l| (self.grids[l], self.y_origins[l]));
                // A cell C at `level` only needs light L = [p-r, p+r] if (L ∩ C)
                // extends outside the finer level's strict containment box (f - fh, f + fh).
                let hidden_span = |i: usize, last: usize, o: f32, c: f32, h: f32, p: f32, f: f32, fh: f32| {
                    let lo = if i == 0 { p - r } else { (o - h + i as f32 * c).max(p - r) };
                    let hi = if i == last { p + r } else { (o - h + (i + 1) as f32 * c).min(p + r) };
                    lo > f - fh && hi < f + fh
                };
                if let Some(([fx, fz, fc, fh], foy)) = finer {
                    let inside_xz = (x - fx).abs() + r < fh && (z - fz).abs() + r < fh;
                    let inside_y = ys <= 1 || (y - foy).abs() + r < fc * 0.25 * ys as f32;
                    if inside_xz && inside_y {
                        continue;
                    }
                }
                let (sy_lo, sy_hi) = if ys > 1 {
                    (
                        y_slice_index(y - r, oy, y_cell, y_half, ys),
                        y_slice_index(y + r, oy, y_cell, y_half, ys),
                    )
                } else {
                    (0, 0)
                };
                for sy in sy_lo..=sy_hi {
                    let y_hidden = finer.is_some_and(|([_, _, fc, _], foy)| {
                        ys <= 1 || hidden_span(sy, ys - 1, oy, y_cell, y_half, y, foy, fc * 0.25 * ys as f32)
                    });
                    for b in column(z - r, gz)..=column(z + r, gz) {
                        for a in column(x - r, gx)..=column(x + r, gx) {
                            if y_hidden
                                && finer.is_some_and(|([fx, fz, _, fh], _)| {
                                    hidden_span(a, SIDE - 1, ox, cell, half, x, fx, fh)
                                        && hidden_span(b, SIDE - 1, oz, cell, half, z, fz, fh)
                                })
                            {
                                continue;
                            }
                            let k = (level * ys + sy) * CELLS + b * SIDE + a;
                            self.scratch[k].push(index as u16);
                        }
                    }
                }
            }
        }
        let grids = self.grids;
        let y_origins = self.y_origins;
        let rank_cell = |k: usize, bucket: &mut Vec<u16>, keep: usize, refused: &mut [bool; MAX_LAMPS], overflow: &mut u32| {
            if bucket.len() <= keep {
                return;
            }
            if keep == 0 {
                for &idx in bucket.iter() {
                    refused[idx as usize] = true;
                }
                *overflow = overflow.saturating_add(bucket.len() as u32);
                bucket.clear();
                return;
            }
            let level = k / (ys * CELLS);
            let rem = k % (ys * CELLS);
            let sy = rem / CELLS;
            let cell_2d = rem % CELLS;
            let b = cell_2d / SIDE;
            let a = cell_2d % SIDE;
            let [ox, oz, cell, half] = grids[level];
            let cx = ox - half + (a as f32 + 0.5) * cell;
            let cz = oz - half + (b as f32 + 0.5) * cell;
            let cy = if ys > 1 {
                let y_cell = cell * 0.5;
                let y_half = y_cell * (ys as f32 * 0.5);
                y_origins[level] - y_half + (sy as f32 + 0.5) * y_cell
            } else {
                focus[1]
            };
            let score = |idx: u16| -> f32 {
                let [lx, ly, lz, _] = lights[idx as usize];
                let dx = lx - cx;
                let dz = lz - cz;
                let dy = if ys > 1 { ly - cy } else { 0. };
                let dist2 = (dx * dx + dy * dy + dz * dz).max(0.25);
                let power = powers.map_or(1., |p| {
                    let v = p.get(idx as usize).copied().unwrap_or(1.);
                    if v.is_finite() { v.max(0.) } else { 0. }
                });
                power / dist2
            };
            bucket.select_nth_unstable_by(keep, |&lhs, &rhs| {
                score(rhs).total_cmp(&score(lhs)).then_with(|| lhs.cmp(&rhs))
            });
            for &idx in &bucket[keep..] {
                refused[idx as usize] = true;
            }
            *overflow = overflow.saturating_add((bucket.len() - keep) as u32);
            bucket.truncate(keep);
            bucket.sort_unstable();
        };
        let mut accepted = [false; MAX_LAMPS];
        let mut refused = [false; MAX_LAMPS];
        let header_cells = LEVELS * ys * CELLS;
        self.words.clear();
        self.words.resize(header_cells, 0);
        for k in 0..active_cells {
            let bucket = &mut self.scratch[k];
            if bucket.len() > cell_limit {
                rank_cell(k, bucket, cell_limit, &mut refused, &mut self.overflow);
            }
            let pool_room = POOL.saturating_sub(self.words.len() - header_cells);
            if bucket.len() > pool_room {
                rank_cell(k, bucket, pool_room, &mut refused, &mut self.overflow);
            }
            let n = bucket.len();
            self.counts[k] = n as u8;
            self.words[k] = (self.words.len() as u32) << 8 | n as u32;
            for &idx in bucket.iter() {
                accepted[idx as usize] = true;
                self.words.push(idx as u32);
            }
        }
        for index in 0..active_lamps {
            match (accepted[index], refused[index]) {
                (true, true) => self.partial.push(index as u32),
                (false, true) => self.omitted.push(index as u32),
                _ => {}
            }
        }
        self.assigned = self.words.len() - header_cells;
    }
    /// Slice of light indices packed for cell `k` in `self.words`.
    fn cell_slice(&self, k: usize) -> &[u32] {
        let word = self.words[k];
        let (start, count) = ((word >> 8) as usize, (word & 255) as usize);
        &self.words[start..start + count]
    }
    /// The frame uniform's cluster header.
    pub fn header(&self) -> [u32; 4] {
        [self.layout.levels as u32, self.layout.limit as u32, self.layout.lamps as u32, self.assigned as u32]
    }
    /// The frame uniform's 3D vertical stratification parameters:
    /// `[y_origin_0, y_origin_1, y_origin_2, y_slices]`.
    pub fn y_header(&self) -> [f32; 4] {
        [self.y_origins[0], self.y_origins[1], self.y_origins[2], self.y_slices as f32]
    }
    /// The same 2D lookup as `lamp_list()` when `y_slices == 1`, for tests and decals.
    #[cfg(any(test, feature = "verification"))]
    pub fn lookup(&self, x: f32, z: f32) -> &[u32] {
        self.lookup_3d(x, 0., z)
    }
    /// The same 3D froxel lookup as `lamp_list()` in `sources.wgsl`.
    #[cfg(any(test, feature = "verification"))]
    pub fn lookup_3d(&self, x: f32, y: f32, z: f32) -> &[u32] {
        let k = self.cell_index_3d(x, y, z);
        let (start, count) = ((self.words[k] >> 8) as usize, (self.words[k] & 255) as usize);
        &self.words[start..start + count]
    }
    /// The finest 3D froxel cell index holding world position `(x, y, z)`,
    /// matching `lamp_list()` in `sources.wgsl`.
    fn cell_index_3d(&self, x: f32, y: f32, z: f32) -> usize {
        let ys = self.y_slices;
        let mut level = 0;
        while level + 1 < self.layout.levels {
            let [ox, oz, cell, half] = self.grids[level];
            let in_xz = (x - ox).abs() < half && (z - oz).abs() < half;
            let in_y = ys <= 1 || (y - self.y_origins[level]).abs() < cell * 0.25 * ys as f32;
            if in_xz && in_y {
                break;
            }
            level += 1;
        }
        let [ox, oz, cell, half] = self.grids[level];
        let sy = if ys > 1 {
            let y_cell = cell * 0.5;
            let y_half = y_cell * (ys as f32 * 0.5);
            y_slice_index(y, self.y_origins[level], y_cell, y_half, ys)
        } else {
            0
        };
        (level * ys + sy) * CELLS + column(z, [oz, cell, half]) * SIDE + column(x, [ox, cell, half])
    }
    /// Budget `MESH_LAMPS` triangle tracing across crowded cluster cells.
    /// In every cell with more than `limit` active `mode == 0` lights, only
    /// the strongest `limit` lights (by power * radius) keep `mode == 0`.
    /// Any `mode == 0` light that fails to place in the top `limit` of its
    /// home cell (or of every cell it touches) is downgraded to `mode == 3`
    /// (box-proxy shadows without triangle tracing).
    pub fn budget_mesh_lamps(
        &self,
        modes: &mut [u8; MAX_LAMPS],
        active_lights: &[art::scene::Radiance],
        limit: usize,
    ) {
        if limit == 0 {
            return;
        }
        let n_lights = self.layout.lamps.min(active_lights.len());
        let mut home_cell = [usize::MAX; MAX_LAMPS];
        for (i, l) in active_lights[..n_lights].iter().enumerate() {
            if modes[i] == 0 && l.color_watts[3] > 0. && l.pos_radius[3] > 0. {
                home_cell[i] = self.cell_index_3d(l.pos_radius[0], l.pos_radius[1], l.pos_radius[2]);
            }
        }
        let mut eligible = [false; MAX_LAMPS];
        let mut has_crowded = [false; MAX_LAMPS];
        let mut home_crowded = [false; MAX_LAMPS];
        let cells = self.layout.levels * self.y_slices * CELLS;
        let mut cell_proxy = [0usize; CELL_LIMIT];
        for k in 0..cells {
            let mut m = 0usize;
            for &idx in self.cell_slice(k) {
                let i = idx as usize;
                if i < n_lights && modes[i] == 0 && active_lights[i].color_watts[3] > 0. {
                    cell_proxy[m] = i;
                    m += 1;
                }
            }
            if m == 0 {
                continue;
            }
            if m <= limit {
                for &i in &cell_proxy[..m] {
                    eligible[i] = true;
                }
            } else {
                cell_proxy[..m].sort_unstable_by(|&a, &b| {
                    light_rank(&active_lights[b])
                        .total_cmp(&light_rank(&active_lights[a]))
                        .then_with(|| a.cmp(&b))
                });
                for &i in &cell_proxy[..limit] {
                    eligible[i] = true;
                }
                for &i in &cell_proxy[limit..m] {
                    has_crowded[i] = true;
                    if home_cell[i] == k {
                        home_crowded[i] = true;
                    }
                }
            }
        }
        for i in 0..n_lights {
            if modes[i] == 0 && (home_crowded[i] || (has_crowded[i] && !eligible[i])) {
                modes[i] = 3;
            }
        }
    }
    /// Per-shadow-mode counts, traced-light overlap, and performance advisory
    /// for `renderer.report().shading.lightClusters` (parallel to `clusterAdvice`).
    pub fn shadow_telemetry(
        &self,
        modes: &[u8; MAX_LAMPS],
        active_lights: &[art::scene::Radiance],
        local_maps_enabled: bool,
        mapped_fallback_lamps: &[bool],
        proxy_nodes: usize,
        traced_mesh_rows: usize,
        traced_mesh_active: bool,
    ) -> Value {
        let limit = self.layout.lamps.min(active_lights.len());
        let mut unshadowed = 0usize;
        let mut proxy_traced = 0usize;
        let mut mesh_traced = 0usize;
        let mut proxy_budgeted = 0usize;
        let mut mapped = 0usize;
        let mut mapped_fallback = 0usize;
        let mut is_traced = [false; MAX_LAMPS];
        for (i, l) in active_lights[..limit].iter().enumerate() {
            if l.color_watts[3] <= 0. || l.pos_radius[3] <= 0. {
                continue;
            }
            match modes[i] {
                2 => unshadowed += 1,
                1 => {
                    mapped += 1;
                    let fallback = !local_maps_enabled || mapped_fallback_lamps.get(i).copied().unwrap_or(false);
                    if fallback {
                        mapped_fallback += 1;
                        is_traced[i] = true;
                    }
                }
                3 => {
                    proxy_traced += 1;
                    proxy_budgeted += 1;
                    is_traced[i] = true;
                }
                _ => {
                    proxy_traced += 1;
                    if traced_mesh_active {
                        mesh_traced += 1;
                    }
                    is_traced[i] = true;
                }
            }
        }
        let cells = self.layout.levels * self.y_slices * CELLS;
        let mut max_traced_per_cell = 0usize;
        let mut traced_assignments = 0usize;
        let mut cells_with_overlapping_traced = 0usize;
        for k in 0..cells {
            let traced = self.cell_slice(k).iter().filter(|&&idx| is_traced[idx as usize]).count();
            if traced > max_traced_per_cell {
                max_traced_per_cell = traced;
            }
            traced_assignments += traced;
            if traced >= 2 {
                cells_with_overlapping_traced += 1;
            }
        }
        const OVERLAP_THRESHOLD: usize = 2;
        const DENSE_PROXY_NODES: usize = 1024;
        const DENSE_MESH_ROWS: usize = 4096;
        let dense_mesh = traced_mesh_active && traced_mesh_rows >= DENSE_MESH_ROWS;
        let dense_proxy = proxy_nodes >= DENSE_PROXY_NODES;
        let warn = max_traced_per_cell >= OVERLAP_THRESHOLD && (dense_mesh || dense_proxy || max_traced_per_cell >= 4);
        let advice = if warn {
            if dense_mesh {
                format!(
                    "{proxy_traced} proxy-traced lights ({mesh_traced} mesh-traced, {proxy_budgeted} cell-budgeted to proxy-only; up to {max_traced_per_cell} overlapping in one cluster cell, {traced_assignments} traced assignments) walk a {proxy_nodes}-node proxy hierarchy and a {traced_mesh_rows}-row mesh BVH per pixel; set shadow:'none' on small decorative/fill lights or shadow:'map' on key casters."
                )
            } else {
                format!(
                    "{proxy_traced} proxy-traced lights (up to {max_traced_per_cell} overlapping in one cluster cell, {traced_assignments} traced assignments) walk a {proxy_nodes}-node proxy hierarchy per pixel; set shadow:'none' on small decorative/fill lights or shadow:'map' on key casters."
                )
            }
        } else if proxy_traced == 0 && mapped_fallback == 0 {
            "No active lights trace the proxy or mesh shadow hierarchy.".into()
        } else {
            format!(
                "{proxy_traced} proxy-traced lights (max {max_traced_per_cell} per cluster cell) within normal overlap and hierarchy bounds."
            )
        };
        json!({
            "shadowModes": {
                "unshadowed": unshadowed,
                "proxyTraced": proxy_traced,
                "meshTraced": mesh_traced,
                "proxyOnlyBudgeted": proxy_budgeted,
                "mapped": mapped,
                "mappedFallback": mapped_fallback,
            },
            "maxTracedLightsPerCell": max_traced_per_cell,
            "tracedAssignments": traced_assignments,
            "cellsWithOverlappingTraced": cells_with_overlapping_traced,
            "shadowAdvice": {
                "status": if warn { "warn" } else { "ok" },
                "proxyTracedLights": proxy_traced,
                "meshTracedLights": mesh_traced,
                "maxTracedLightsPerCell": max_traced_per_cell,
                "proxyNodes": proxy_nodes,
                "tracedMeshRows": traced_mesh_rows,
                "tracedMeshActive": traced_mesh_active,
                "guidance": {
                    "overlapThreshold": OVERLAP_THRESHOLD,
                    "denseProxyNodes": DENSE_PROXY_NODES,
                    "denseMeshRows": DENSE_MESH_ROWS,
                    "maxMeshLightsPerCell": MAX_MESH_LAMPS_PER_CELL,
                    "details": "docs/local-shadows.md",
                },
                "advice": advice,
            },
        })
    }
    pub fn report(&self) -> Value {
        let cells = self.layout.levels * self.y_slices * CELLS;
        let mut report = json!({"levels":self.layout.levels,"cellsPerLevel":[SIDE,SIDE],
            "heightSlices":self.y_slices,
            "heightSliceSizesM":(0..self.layout.levels).map(Layout::y_cell).collect::<Vec<_>>(),
            "cellSizesM":(0..self.layout.levels).map(Layout::cell).collect::<Vec<_>>(),
            "extentM":self.layout.extent(),"lightLimit":self.layout.lamps,"cellLimit":self.layout.limit,
            "poolCapacity":POOL,"assignments":self.assigned,"largestCell":self.counts[..cells].iter().max(),
            "stochasticManyLightRis":self.y_slices > 1,
            "bytes":WORDS*4,"overflow":self.overflow});
        if self.overflow > 0 {
            report["partialLightSlots"] = json!(self.partial);
            report["omittedLightSlots"] = json!(self.omitted);
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::Dice;

    fn reaches(light: [f32; 4], x: f32, z: f32) -> bool {
        (light[0] - x).abs() < light[3] && (light[2] - z).abs() < light[3]
    }
    #[test]
    fn every_point_finds_each_light_whose_column_reaches_it() {
        let mut dice = Dice::new(7);
        let layout = Layout::new(false, true);
        for focus in [[0., 0.], [130.3, -77.9], [-4096.5, 2200.]] {
            let lights: Vec<[f32; 4]> = (0..MAX_LAMPS)
                .map(|_| [focus[0] + dice.f(-1000., 1000.), dice.f(0., 9.), focus[1] + dice.f(-1000., 1000.), dice.f(2., 18.)])
                .collect();
            let mut clusters = Clusters::default();
            clusters.build(layout, focus, &lights);
            assert_eq!((clusters.overflow, clusters.omitted.len()), (0, 0));
            assert!(clusters.words.len() <= WORDS);
            for _ in 0..4000 {
                let (x, z) = (focus[0] + dice.f(-1100., 1100.), focus[1] + dice.f(-1100., 1100.));
                let found = clusters.lookup(x, z);
                let mut sorted = found.to_vec();
                sorted.dedup();
                assert_eq!(sorted.len(), found.len(), "a cell lists a light twice");
                for (i, &light) in lights.iter().enumerate() {
                    if reaches(light, x, z) {
                        assert!(found.contains(&(i as u32)), "light {i} missing at {x} {z}");
                    }
                }
            }
        }
    }
    #[test]
    fn levels_keep_lists_short_where_the_fixed_grid_overflowed() {
        // 150 lamps along a 900 m street, well past the old 128 m square.
        let lights: Vec<[f32; 4]> = (0..150).map(|i| [70. + i as f32 * 6., 3., (i % 3) as f32 * 4., 7.]).collect();
        let mut clusters = Clusters::default();
        clusters.build(Layout::new(false, false), [0., 0.], &lights);
        assert_eq!(clusters.layout.extent(), 128.);
        assert!(clusters.overflow > 0 && !clusters.omitted.is_empty());
        assert!(clusters.lookup(900., 0.).iter().all(|&i| i < 8), "the edge cell keeps the first eight");
        clusters.build(Layout::new(false, true), [0., 0.], &lights);
        assert_eq!((clusters.layout.extent(), clusters.overflow), (2048., 0));
        let far = clusters.lookup(70. + 140. * 6., 0.);
        assert!(far.contains(&140) && far.len() < 32);
        // The compact profile reaches 512 m and saturates beyond it.
        clusters.build(Layout::new(true, true), [0., 0.], &lights);
        assert_eq!(clusters.layout.extent(), 512.);
        assert!(clusters.lookup(200., 0.).contains(&22));
    }
    #[test]
    fn list_order_gives_priority_and_dark_rows_keep_their_index() {
        let mut lights = vec![[4., 0., 4., 1.]; CELL_LIMIT + 8];
        lights[3][3] = 0.;
        let mut clusters = Clusters::default();
        clusters.build(Layout::new(false, true), [0., 0.], &lights);
        let found = clusters.lookup(4., 4.);
        assert_eq!(found.len(), CELL_LIMIT);
        assert_eq!(&found[..4], &[0, 1, 2, 4]);
        assert_eq!(clusters.omitted, (CELL_LIMIT as u32 + 1..CELL_LIMIT as u32 + 8).collect::<Vec<u32>>());
        // The 32 m and 128 m cells around the crowd lie inside a finer level.
        assert_eq!(clusters.header(), [3, CELL_LIMIT as u32, MAX_LAMPS as u32, CELL_LIMIT as u32]);
        assert_eq!(clusters.overflow, 7);
        // Beyond every level the edge cell still pairs a light with nearby points.
        clusters.build(Layout::new(false, true), [0., 0.], &[[5000., 0., -3000., 6.]]);
        assert_eq!(clusters.lookup(5003., -3002.), &[0]);
        assert!(clusters.lookup(0., 0.).is_empty());
    }
    #[test]
    fn cluster_indices_preserve_full_1024_lamp_range_without_u8_wrap() {
        assert_eq!(MAX_LAMPS, 1024);
        let mut lights = vec![[500., 0., 500., 1.]; MAX_LAMPS];
        lights[256] = [4., 2., 4., 3.];
        lights[511] = [4., 2., 4., 3.];
        lights[1023] = [4., 2., 4., 3.];
        let mut clusters = Clusters::default();
        clusters.build_3d(Layout::new(false, true), [0., 2., 0.], Y_SLICES, &lights);
        assert_eq!(clusters.lookup_3d(4., 2., 4.), &[256, 511, 1023]);
    }
    #[test]
    fn origins_snap_to_each_level_so_lists_change_only_on_a_cell_step() {
        let layout = Layout::new(false, true);
        assert_eq!(layout.grids([3.9, -3.9])[0], [0., -0., 8., 64.]);
        assert_eq!(layout.grids([4.1, 20.])[0][..2], [8., 24.]);
        assert_eq!(layout.grids([4.1, 20.])[1], [0., 32., 32., 256.]);
        assert_eq!(layout.grids([70., 20.])[2], [128., 0., 128., 1024.]);
        let compact = Layout::new(true, true);
        assert_eq!(compact.grids([70., 20.])[2], compact.grids([70., 20.])[1]);
    }
    #[test]
    fn shadow_telemetry_counts_modes_overlap_and_warns_on_dense_traced_cells() {
        let mut lights = vec![];
        let mut reach = vec![];
        let mut modes = [0u8; MAX_LAMPS];
        // 5 overlapping proxy-traced lights, 2 unshadowed, 1 mapped.
        for i in 0..8 {
            let l = art::scene::Radiance::point(art::vec3(i as f32 * 0.5, 2., 0.), 5., art::Vec3::ONE, 200., 0.);
            reach.push(l.pos_radius);
            lights.push(l);
            modes[i] = if i < 5 { 0 } else if i < 7 { 2 } else { 1 };
        }
        let mut clusters = Clusters::default();
        clusters.build(Layout::new(false, true), [0., 0.], &reach);
        let t = clusters.shadow_telemetry(&modes, &lights, true, &[false; 8], 6381, 24972, true);
        assert_eq!(t["shadowModes"]["proxyTraced"], 5);
        assert_eq!(t["shadowModes"]["unshadowed"], 2);
        assert_eq!(t["shadowModes"]["mapped"], 1);
        assert_eq!(t["shadowModes"]["mappedFallback"], 0);
        assert_eq!(t["maxTracedLightsPerCell"], 5);
        assert_eq!(t["shadowAdvice"]["status"], "warn");
        assert!(t["shadowAdvice"]["advice"].as_str().unwrap().contains("24972-row mesh BVH"));
        // Switching those 5 to unshadowed clears the advisory.
        for m in &mut modes[..5] {
            *m = 2;
        }
        let clean = clusters.shadow_telemetry(&modes, &lights, true, &[false; 8], 6381, 24972, true);
        assert_eq!(clean["shadowModes"]["unshadowed"], 7);
        assert_eq!(clean["shadowModes"]["proxyTraced"], 0);
        assert_eq!(clean["maxTracedLightsPerCell"], 0);
        assert_eq!(clean["shadowAdvice"]["status"], "ok");
    }
    #[test]
    fn mesh_lamp_budget_keeps_strongest_lights_per_cell_and_downgrades_crowded_fills() {
        let mut lights = vec![];
        let mut reach = vec![];
        let mut modes = [0u8; MAX_LAMPS];
        // Five overlapping proxy lights in one cell: two bright braziers (indices 2, 4)
        // and three dim fills (indices 0, 1, 3), including one whose radius pokes into
        // an adjacent quiet cell (x = 7.5, r = 4.0) — still downgraded because its home
        // cell is crowded.
        let xs = [0.0, 0.2, 0.4, 7.5, 0.8];
        for (i, lumens) in [25., 40., 350., 30., 320.].into_iter().enumerate() {
            let l = art::scene::Radiance::point(art::vec3(xs[i], 2., 0.), 4., art::Vec3::ONE, lumens, 0.);
            reach.push(l.pos_radius);
            lights.push(l);
        }
        let mut clusters = Clusters::default();
        clusters.build(Layout::new(false, true), [0., 0.], &reach);
        clusters.budget_mesh_lamps(&mut modes, &lights, MAX_MESH_LAMPS_PER_CELL);
        assert_eq!(&modes[..5], &[3, 3, 0, 3, 0]);
        let t = clusters.shadow_telemetry(&modes, &lights, true, &[false; 5], 2000, 10000, true);
        assert_eq!(t["shadowModes"]["proxyTraced"], 5);
        assert_eq!(t["shadowModes"]["meshTraced"], 2);
        assert_eq!(t["shadowModes"]["proxyOnlyBudgeted"], 3);
    }

    #[test]
    fn froxel_3d_covers_every_light_in_3d_and_isolates_multi_storey_floors() {
        let mut dice = Dice::new(19);
        let layout = Layout::new(false, true);
        let reaches_3d = |l: [f32; 4], x: f32, y: f32, z: f32| {
            (l[0] - x).abs() < l[3] && (l[1] - y).abs() < l[3] && (l[2] - z).abs() < l[3]
        };
        for focus in [[0., 2., 0.], [130.3, 19.4, -77.9], [-512.5, -14.2, 220.]] {
            let lights: Vec<[f32; 4]> = (0..MAX_LAMPS)
                .map(|_| {
                    [
                        focus[0] + dice.f(-600., 600.),
                        focus[1] + dice.f(-120., 120.),
                        focus[2] + dice.f(-600., 600.),
                        dice.f(1.5, 16.),
                    ]
                })
                .collect();
            let mut clusters = Clusters::default();
            clusters.build_3d(layout, focus, Y_SLICES, &lights);
            assert_eq!((clusters.overflow, clusters.omitted.len()), (0, 0));
            assert!(clusters.words.len() <= WORDS);
            for _ in 0..6000 {
                let x = focus[0] + dice.f(-700., 700.);
                let y = focus[1] + dice.f(-140., 140.);
                let z = focus[2] + dice.f(-700., 700.);
                let found = clusters.lookup_3d(x, y, z);
                let mut sorted = found.to_vec();
                sorted.dedup();
                assert_eq!(sorted.len(), found.len(), "a 3D froxel lists a light twice");
                for (i, &light) in lights.iter().enumerate() {
                    if reaches_3d(light, x, y, z) {
                        assert!(found.contains(&(i as u32)), "light {i} missing at ({x}, {y}, {z})");
                    }
                }
            }
        }
        // Multi-storey interior isolation: 3 storeys stacked at the exact same XZ
        // (y = -2m, +2m, +6m, each with 90 lamps of radius 1.5m -> 270 lights total).
        // 2D columns overflow past the 255-light per-cell limit (270 > 255); 3D
        // height-stratified froxels isolate each storey into its own 4 m slice with
        // ZERO overflow!
        let mut storey_lights = Vec::new();
        for floor in 0..3 {
            let y = -2. + floor as f32 * 4.;
            for i in 0..90 {
                storey_lights.push([3.5 + (i % 10) as f32 * 0.1, y, 3.5 + (i / 10) as f32 * 0.1, 1.5]);
            }
        }
        let mut flat = Clusters::default();
        flat.build(layout, [0., 0.], &storey_lights);
        assert!(flat.overflow > 0 && !flat.omitted.is_empty(), "2D columns must overflow 270 stacked lights");

        let mut froxel = Clusters::default();
        froxel.build_3d(layout, [0., 2., 0.], Y_SLICES, &storey_lights);
        assert_eq!((froxel.overflow, froxel.omitted.len()), (0, 0), "3D froxels must isolate storeys with zero overflow");
        assert_eq!(froxel.lookup_3d(3.5, -2., 3.5).len(), 90);
        assert_eq!(froxel.lookup_3d(3.5, 2., 3.5).len(), 90);
        assert_eq!(froxel.lookup_3d(3.5, 6., 3.5).len(), 90);
        // Each storey sees only its own 90 lamps.
        assert!(froxel.lookup_3d(3.5, -2., 3.5).iter().all(|&i| i < 90));
        assert!(froxel.lookup_3d(3.5, 2., 3.5).iter().all(|&i| (90..180).contains(&i)));
        assert!(froxel.lookup_3d(3.5, 6., 3.5).iter().all(|&i| (180..270).contains(&i)));
    }

    #[test]
    fn shared_pool_holds_255_lights_per_cell_and_ranks_overflow_by_power_over_dist2() {
        let layout = Layout::new(false, true);
        assert_eq!(layout.limit, 255);
        // 255 lights inside one cell fit with ZERO overflow.
        let dense = vec![[4., 2., 4., 2.]; 255];
        let mut clusters = Clusters::default();
        clusters.build_3d(layout, [0., 2., 0.], Y_SLICES, &dense);
        assert_eq!((clusters.overflow, clusters.omitted.len()), (0, 0));
        assert_eq!(clusters.lookup_3d(4., 2., 4.).len(), 255);

        // 300 overlapping lights in one cell: dim distant lights declared first,
        // bright close hero lights declared last (indices 260..300) must beat dim
        // lights via power / dist² ranking!
        let mut lights = Vec::with_capacity(300);
        let mut powers = Vec::with_capacity(300);
        for i in 0..300 {
            if i < 260 {
                // Near the corner of cell [0..8, 0..4, 0..8] with weak power,
                // radius 0.9 stays strictly inside this single froxel cell.
                lights.push([7.0, 2., 7.0, 0.9]);
                powers.push(1.0);
            } else {
                // Directly at cell center with strong power.
                lights.push([4., 2., 4., 0.9]);
                powers.push(500.0);
            }
        }
        clusters.build_3d_weighted(layout, [0., 2., 0.], Y_SLICES, &lights, &powers);
        let found = clusters.lookup_3d(4., 2., 4.);
        assert_eq!(found.len(), 255);
        assert_eq!(clusters.overflow, 45);
        for hero in 260u32..300 {
            assert!(found.contains(&hero), "bright close light {hero} must win over dim far lights");
        }
        assert!(clusters.words.len() <= WORDS);
    }

    #[test]
    fn ris_two_reservoir_many_light_estimator_is_unbiased() {
        // Mirror the exact streaming 2-reservoir RIS algorithm in main.wgsl::lamp_light
        // over 12 overlapping proxy lights with heterogeneous intensities and visibilities.
        fn pcg(v: u32) -> u32 {
            let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
            let w = ((s >> ((s >> 28).wrapping_add(4))) ^ s).wrapping_mul(277_803_737);
            (w >> 22) ^ w
        }
        let weights = [120.0f64, 45., 8., 220., 15., 60., 3., 95., 18., 35., 5., 72.];
        let vis = [1.0f64, 0.0, 1.0, 0.5, 1.0, 0.0, 1.0, 1.0, 0.25, 1.0, 0.0, 0.75];
        let exact: f64 = weights.iter().zip(&vis).map(|(w, v)| w * v).sum();
        let samples = 200_000u32;
        let mut mean = 0.0f64;
        for frame in 0..samples {
            let mut w_sum = 0.0f64;
            let (mut r0, mut w0) = (0usize, 0.0f64);
            let (mut r1, mut w1) = (0usize, 0.0f64);
            for (i, &w) in weights.iter().enumerate() {
                w_sum += w;
                let h0 = pcg(frame.wrapping_mul(374_761_393) ^ (i as u32).wrapping_mul(668_265_263));
                let h1 = pcg(h0 ^ 0x9e37_79b9);
                let u0 = (h0 & 0x00ff_ffff) as f64 / 16_777_216.0;
                let u1 = (h1 & 0x00ff_ffff) as f64 / 16_777_216.0;
                if u0 * w_sum < w {
                    r0 = i;
                    w0 = w;
                }
                if u1 * w_sum < w {
                    r1 = i;
                    w1 = w;
                }
            }
            let est = if r0 == r1 {
                (weights[r0] * vis[r0]) * (w_sum / w0)
            } else {
                0.5 * (weights[r0] * vis[r0]) * (w_sum / w0)
                    + 0.5 * (weights[r1] * vis[r1]) * (w_sum / w1)
            };
            mean += est;
        }
        mean /= samples as f64;
        let rel_err = (mean - exact).abs() / exact;
        assert!(rel_err < 0.005, "2-reservoir RIS estimator must be unbiased: exact={exact:.3} mean={mean:.3} rel_err={rel_err:.5}");
    }
}
