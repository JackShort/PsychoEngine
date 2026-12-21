//! World-space light clusters. Match lamp_list() in sources.wgsl.
//!
//! Each level is a 16 x 16 grid of vertical columns around the camera
//! focus, four times wider than the one before. A point reads the finest
//! level that contains it. The widest level saturates to its edge cells,
//! so a light beyond every level is still found by a point beside it.
//! A cell that lies wholly inside the next finer level is never read and
//! stays empty, so a crowd near the camera cannot fill the wide cells.
use serde_json::{Value, json};

/// Rows in the native light buffer. Mesh emitters refer to a lamp by 8 bits.
pub const MAX_LAMPS: usize = 256;
/// Lamps and tile slots of the fixed grid that GPU extensions read.
pub const TILE_LAMPS: usize = 64;
pub const LEVELS: usize = 3;
const SIDE: usize = 16;
const CELLS: usize = SIDE * SIDE;
const CELL_LIMIT: usize = 32;
/// One header word per cell, then every list at its full length.
pub const WORDS: usize = LEVELS * CELLS * (1 + CELL_LIMIT);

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

pub struct Clusters {
    pub layout: Layout,
    pub grids: [[f32; 4]; LEVELS],
    /// Cell headers (`offset << 8 | count`) followed by the packed lists.
    pub words: Vec<u32>,
    /// Cell insertions refused because the cell was full.
    pub overflow: u32,
    /// Lights refused by some cells, and by every cell they touch.
    pub partial: Vec<u32>,
    pub omitted: Vec<u32>,
    pub assigned: usize,
    lists: Vec<[u16; CELL_LIMIT]>,
    counts: Vec<u8>,
}
impl Default for Clusters {
    fn default() -> Self {
        let layout = Layout::new(false, true);
        Self {
            layout,
            grids: layout.grids([0.; 2]),
            words: vec![0; LEVELS * CELLS],
            overflow: 0,
            partial: vec![],
            omitted: vec![],
            assigned: 0,
            lists: vec![[0; CELL_LIMIT]; LEVELS * CELLS],
            counts: vec![0; LEVELS * CELLS],
        }
    }
}
/// Maximum overlapping `mode == 0` proxy-shadowed lights per cluster cell that
/// engage triangle-BVH tracing (`MESH_LAMPS`) in interactive draws. Crowded
/// lower-power lights keep box-proxy shadows (`mode == 3`) instead of walking
/// the full triangle hierarchy per pixel.
pub const MAX_MESH_LAMPS_PER_CELL: usize = 2;

fn light_rank(light: &art::scene::Radiance) -> f32 {
    let lum = 0.2126 * light.color_watts[0] + 0.7152 * light.color_watts[1] + 0.0722 * light.color_watts[2];
    lum * light.color_watts[3].max(0.) * light.pos_radius[3].max(0.)
}

impl Clusters {
    /// `lights` holds position and radius. A zero radius marks a dark row
    /// that keeps its index without entering any cell.
    pub fn build(&mut self, layout: Layout, focus: [f32; 2], lights: &[[f32; 4]]) {
        self.layout = layout;
        self.grids = layout.grids(focus);
        self.counts.fill(0);
        self.overflow = 0;
        self.partial.clear();
        self.omitted.clear();
        for (index, &[x, _, z, r]) in lights.iter().take(layout.lamps).enumerate() {
            if r <= 0. {
                continue;
            }
            let (mut accepted, mut refused) = (false, false);
            for level in 0..layout.levels {
                let [ox, oz, cell, half] = self.grids[level];
                let outside = (x - ox).abs() - r >= half || (z - oz).abs() - r >= half;
                if outside && level + 1 < layout.levels {
                    continue;
                }
                let (gx, gz) = ([ox, cell, half], [oz, cell, half]);
                let finer = level.checked_sub(1).map(|l| self.grids[l]);
                // Open at the low edge like the shader's containment test.
                let hidden = |i: usize, o: f32, f: f32, h: f32| {
                    let low = o - half + i as f32 * cell;
                    low > f - h && low + cell <= f + h
                };
                for b in column(z - r, gz)..=column(z + r, gz) {
                    for a in column(x - r, gx)..=column(x + r, gx) {
                        if finer.is_some_and(|[fx, fz, _, h]| hidden(a, ox, fx, h) && hidden(b, oz, fz, h)) {
                            continue;
                        }
                        let k = level * CELLS + b * SIDE + a;
                        let n = self.counts[k] as usize;
                        if n < layout.limit {
                            self.lists[k][n] = index as u16;
                            self.counts[k] += 1;
                            accepted = true;
                        } else {
                            refused = true;
                            self.overflow += 1;
                        }
                    }
                }
            }
            match (accepted, refused) {
                (true, true) => self.partial.push(index as u32),
                (false, true) => self.omitted.push(index as u32),
                _ => {}
            }
        }
        let cells = layout.levels * CELLS;
        self.words.clear();
        self.words.resize(LEVELS * CELLS, 0);
        for k in 0..cells {
            let n = self.counts[k] as usize;
            self.words[k] = (self.words.len() as u32) << 8 | n as u32;
            self.words.extend(self.lists[k][..n].iter().map(|&v| v as u32));
        }
        self.assigned = self.words.len() - LEVELS * CELLS;
    }
    /// The frame uniform's cluster header.
    pub fn header(&self) -> [u32; 4] {
        [self.layout.levels as u32, self.layout.limit as u32, self.layout.lamps as u32, self.assigned as u32]
    }
    /// The same lookup as the shader, for tests and inspection.
    #[cfg(any(test, feature = "verification"))]
    pub fn lookup(&self, x: f32, z: f32) -> &[u32] {
        let mut level = 0;
        while level + 1 < self.layout.levels {
            let [ox, oz, _, half] = self.grids[level];
            if (x - ox).abs() < half && (z - oz).abs() < half {
                break;
            }
            level += 1;
        }
        let [ox, oz, cell, half] = self.grids[level];
        let k = level * CELLS + column(z, [oz, cell, half]) * SIDE + column(x, [ox, cell, half]);
        let (start, count) = ((self.words[k] >> 8) as usize, (self.words[k] & 255) as usize);
        &self.words[start..start + count]
    }
    /// The finest cell index holding world position `(x, z)`, matching `lamp_list()` in `sources.wgsl`.
    fn cell_index(&self, x: f32, z: f32) -> usize {
        let mut level = 0;
        while level + 1 < self.layout.levels {
            let [ox, oz, _, half] = self.grids[level];
            if (x - ox).abs() < half && (z - oz).abs() < half {
                break;
            }
            level += 1;
        }
        let [ox, oz, cell, half] = self.grids[level];
        level * CELLS + column(z, [oz, cell, half]) * SIDE + column(x, [ox, cell, half])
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
                home_cell[i] = self.cell_index(l.pos_radius[0], l.pos_radius[2]);
            }
        }
        let mut eligible = [false; MAX_LAMPS];
        let mut has_crowded = [false; MAX_LAMPS];
        let mut home_crowded = [false; MAX_LAMPS];
        let cells = self.layout.levels * CELLS;
        let mut cell_proxy = [0usize; CELL_LIMIT];
        for k in 0..cells {
            let n = self.counts[k] as usize;
            let mut m = 0usize;
            for &idx in &self.lists[k][..n] {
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
        let cells = self.layout.levels * CELLS;
        let mut max_traced_per_cell = 0usize;
        let mut traced_assignments = 0usize;
        let mut cells_with_overlapping_traced = 0usize;
        for k in 0..cells {
            let n = self.counts[k] as usize;
            let traced = self.lists[k][..n].iter().filter(|&&idx| is_traced[idx as usize]).count();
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
        let cells = self.layout.levels * CELLS;
        let mut report = json!({"levels":self.layout.levels,"cellsPerLevel":[SIDE,SIDE],
            "cellSizesM":(0..self.layout.levels).map(Layout::cell).collect::<Vec<_>>(),
            "extentM":self.layout.extent(),"lightLimit":self.layout.lamps,"cellLimit":self.layout.limit,
            "assignments":self.assigned,"largestCell":self.counts[..cells].iter().max(),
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
        let mut lights = vec![[4., 0., 4., 1.]; 40];
        lights[3][3] = 0.;
        let mut clusters = Clusters::default();
        clusters.build(Layout::new(false, true), [0., 0.], &lights);
        let found = clusters.lookup(4., 4.);
        assert_eq!(found.len(), 32);
        assert_eq!(&found[..4], &[0, 1, 2, 4]);
        assert_eq!(clusters.omitted, (33..40).collect::<Vec<u32>>());
        // The 32 m and 128 m cells around the crowd lie inside a finer level.
        assert_eq!(clusters.header(), [3, 32, 256, 32]);
        assert_eq!(clusters.overflow, 7);
        // Beyond every level the edge cell still pairs a light with nearby points.
        clusters.build(Layout::new(false, true), [0., 0.], &[[5000., 0., -3000., 6.]]);
        assert_eq!(clusters.lookup(5003., -3002.), &[0]);
        assert!(clusters.lookup(0., 0.).is_empty());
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
}
