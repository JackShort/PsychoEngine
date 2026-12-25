//! Check all indices that a tile looks up while the game runs. A malformed or
//! obsolete cache is a miss, never authority.
use super::*;

impl Tile {
    pub(crate) fn valid_cache(&self, config: &Config, size: u32) -> bool {
        let Ok((k, m)) = side(config, size) else {
            return false;
        };
        let h = size as f32 * 0.5 + m as f32 * config.cell;
        let mut local = config.clone();
        local.bounds = [-h, -h, h, h];
        let grid = Grid::new(&local);
        self.side == k
            && self.margin == m
            && self.grid_min == grid.bounds[0]
            && self.spacing == grid.spacing[0]
            && self.layers.keys().eq(config.profiles.keys())
            && self.digest
                == world::fingerprint(&(
                    "tile-4",
                    k,
                    m,
                    self.grid_min.to_bits(),
                    self.spacing.to_bits(),
                    self.layers.iter().map(|(name, piece)| (name, &piece.packed)).collect::<BTreeMap<_, _>>(),
                ))
    }
}

impl PackedLayer {
    pub(crate) fn valid_cache(&self, k: u32) -> bool {
        let n = self.len();
        let span = |i: u32| (i as usize) < n;
        let Some(col_count) = (k as usize)
            .checked_mul(k as usize)
            .filter(|&c| c <= u32::MAX as usize)
        else {
            return false;
        };
        if n > world::budgets::SAFE_MAX_COUNT
            || [
                self.support_idx.len(),
                self.mask.len(),
                self.ys.len(),
                self.normals.len(),
            ] != [n; 4]
            || self
                .support_idx
                .iter()
                .any(|&i| i as usize >= self.supports.len())
            // The spans of a column lie side by side.
            || !self.columns.is_sorted()
            || self.xy_overrides.iter().any(|&(i, _)| !span(i))
            || self
                .xy_overrides
                .windows(2)
                .any(|pair| pair[0].0 >= pair[1].0)
        {
            return false;
        }
        let mut present = vec![false; col_count];
        for &col in &self.columns {
            let Some(slot) = present.get_mut(col as usize) else {
                return false;
            };
            *slot = true;
        }
        let occupied = |x: i32, z: i32| {
            (x as u32) < k && (z as u32) < k && present[(z as u32 * k + x as u32) as usize]
        };
        for (&col, &mask) in self.columns.iter().zip(&self.mask) {
            let x = (col % k) as i32;
            let z = (col / k) as i32;
            for (bit, &(dx, dz)) in DIRS.iter().enumerate() {
                if mask & (1 << bit) != 0
                    && (!occupied(x + dx, z + dz)
                        || bit >= 4 && !(occupied(x + dx, z) && occupied(x, z + dz)))
                {
                    return false;
                }
            }
        }
        let remote = |c: [i32; 2]| c.into_iter().all(|x| (-1..=k as i32).contains(&x));
        let target = |t| match t {
            PackedTarget::Local(i) => span(i),
            PackedTarget::Remote(c, _) => remote(c),
        };
        self.extra
            .iter()
            .all(|e| span(e.from) && span(e.to) && e.sides.is_none_or(|s| s.into_iter().all(span)))
            && self
                .seams_ortho
                .iter()
                .chain(&self.seams_once)
                .all(|s| span(s.from) && remote(s.col))
            && self
                .seams_diag
                .iter()
                .all(|s| span(s.from) && target(s.to) && s.sides.into_iter().all(target))
    }
}
