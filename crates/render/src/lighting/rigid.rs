//! Optional transformed planes share the existing traversal allocation.
//! Only the visual planner may mint row references. Author tags from
//! manifests, animation and diagnostic volumes never reach this channel.
use super::{BoxProxy, Vec3};

/// Total rows reserved before `TRACE_BASE` for static + dynamic box proxy BVH
/// nodes and oriented plane records (`196_608 * 48 B = 9 MiB`). A forest has
/// about 55,000 boxes that may move and 16,000 planes, which is 126,000 rows.
/// Boxes beyond the room are left out by size and distance, so none reaches the
/// traced rows.
pub(super) const ROWS: usize = 196_608;
#[derive(Default)]
pub(super) struct Records {
    pub rows: Vec<BoxProxy>,
    previous: Vec<BoxProxy>,
    /// Whether the rows are other ones than those of the last frame.
    renewed: bool,
    pub fallbacks: usize,
}

impl Records {
    pub fn prepare(
        &mut self,
        static_len: usize,
        dynamic: &mut [BoxProxy],
        offset: usize,
        source: &[(usize, BoxProxy)],
    ) {
        std::mem::swap(&mut self.previous, &mut self.rows);
        self.rows.clear();
        let tree = dynamic.len().saturating_mul(2).saturating_sub(1);
        let room = ROWS.saturating_sub(static_len).saturating_sub(tree);
        for leaf in &mut *dynamic {
            leaf.min[3] = 0.;
        }
        for &(index, row) in source {
            if self.rows.len() >= room {
                break;
            }
            let Some(leaf) = dynamic.get_mut(offset.saturating_add(index)) else {
                continue;
            };
            if leaf.min[3] != 0. || leaf.albedo[3] < 0. {
                continue;
            }
            leaf.min[3] = -((2 + self.rows.len()) as f32);
            self.rows.push(row)
        }
        self.fallbacks = source.len() - self.rows.len();
    }
    /// Whether these are other rows than those of the last frame.
    pub fn renewed(&self) -> bool {
        self.renewed
    }
    /// Find that out after `prepare`. When it is known which leaves can differ and the others have
    /// the planes they had, only the rows of those are compared.
    pub fn compare(&mut self, dynamic: &[BoxProxy], fresh: Option<&[std::ops::Range<usize>]>) {
        let same = |a: &BoxProxy, b: &BoxProxy| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
        self.renewed = self.rows.len() != self.previous.len()
            || match fresh {
                Some(fresh) => fresh.iter().cloned().flatten().any(|at| {
                    let row = dynamic[at].min[3];
                    row != 0. && !same(&self.rows[(-row) as usize - 2], &self.previous[(-row) as usize - 2])
                }),
                None => bytemuck::cast_slice::<_, u8>(&self.rows) != bytemuck::cast_slice::<_, u8>(&self.previous),
            };
        debug_assert!(self.renewed || bytemuck::cast_slice::<_, u8>(&self.rows) == bytemuck::cast_slice::<_, u8>(&self.previous));
    }
    /// The world box can be identical before and after a rotation. Dirty
    /// nearby probes when a plane moves by roughly two centimetres.
    pub fn changed(&self, old: &BoxProxy, new: &BoxProxy) -> bool {
        let a = old.min[3];
        let b = new.min[3];
        if a == 0. || b == 0. {
            return a != b;
        }
        let l = &self.previous[(-a) as usize - 2];
        let r = &self.rows[(-b) as usize - 2];
        if l.min == r.min && l.max == r.max && l.albedo == r.albedo {
            return false;
        }
        let radius2 =
            (Vec3::from_slice(&new.max) - Vec3::from_slice(&new.min)).length_squared() * 0.25;
        [(l.min, r.min), (l.max, r.max), (l.albedo, r.albedo)]
            .into_iter()
            .any(|(x, y)| {
                (x[3] - y[3]).abs() >= 0.019
                    || Vec3::from_slice(&x).distance_squared(Vec3::from_slice(&y)) * radius2
                        >= 0.00036
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::flatten;
    use super::*;
    fn plane() -> BoxProxy {
        BoxProxy {
            min: [1., 0., 0., 3.],
            max: [0., 1., 0., 0.07],
            albedo: [0., 0., 1., 0.07],
        }
    }
    #[test]
    fn untrusted_tags_cannot_point_past_tree_or_read_last_frame() {
        let mut proxy = BoxProxy::bounds(Vec3::ZERO, Vec3::ONE, Vec3::ONE, 1, 1.75);
        proxy.min[3] = -2.;
        let mut nodes = vec![];
        flatten(&mut nodes, &[proxy], 0);
        assert_eq!(nodes[0].max[3], 1.);
        assert_eq!(nodes[0].albedo[3], 1.75);
        let mut side = Records::default();
        let mut input = [proxy; 4];
        input[2].albedo[3] = -0.35;
        side.prepare(
            0,
            &mut input,
            1,
            &[(0, plane()), (1, plane()), (usize::MAX, plane())],
        );
        assert_eq!(side.rows.len(), 1);
        assert_eq!(input.map(|p| p.min[3]), [0., -2., 0., 0.]);
        let old = input;
        side.prepare(0, &mut input, 1, &[]);
        assert_eq!(input.map(|p| p.min[3]), [0.; 4]);
        assert!(side.changed(&old[1], &input[1]));
    }
    #[test]
    fn never_remove_base_leaves_under_pressure() {
        let mut side = Records::default();
        let mut input = [BoxProxy::default(); 4];
        let planes = [(0, plane()), (2, plane()), (3, plane())];
        // ROWS - ((ROWS - 9) static + 7 dynamic nodes) = 2 plane rows.
        let static_len = ROWS - 9;
        side.prepare(static_len, &mut input, 0, &planes);
        let mut nodes = vec![BoxProxy::default(); static_len];
        flatten(&mut nodes, &input, side.rows.len());
        assert_eq!((nodes.len() + side.rows.len(), side.fallbacks), (ROWS, 1));
        let mut tags: Vec<_> = nodes[static_len..].iter().map(|p| p.max[3] as u32).collect();
        tags.sort_unstable();
        assert_eq!(tags, [0, 0, 0, 1, 1, 2, 3]);
    }
    #[test]
    fn full_manifest_static_proxies_leave_room_for_dynamic_actors_and_planes() {
        let mut side = Records::default();
        // 32,768 static proxies (65,535 BVH rows) fit comfortably inside ROWS = 196,608
        // alongside dynamic actor BVH rows and oriented planes. Larger manifests (up to
        // art::scene::MAX_PROXIES = 262,144) are prioritized into <= 96,256 static proxies
        // by lighting::prioritize_proxies before reaching rigid::prepare.
        let static_bvh_rows = 2 * 32_768 - 1;
        let mut dynamic = vec![BoxProxy::default(); 512];
        let planes: Vec<_> = (0..128).map(|i| (i, plane())).collect();
        side.prepare(static_bvh_rows, &mut dynamic, 0, &planes);
        let dyn_bvh_rows = 2 * dynamic.len() - 1;
        assert_eq!(side.rows.len(), 128);
        assert_eq!(side.fallbacks, 0);
        assert!(static_bvh_rows + dyn_bvh_rows + side.rows.len() <= ROWS);
    }
    #[test]
    fn turned_in_place_refreshes_history_and_shifted_row_number_does_not() {
        let mut side = Records::default();
        let mut input = [BoxProxy::bounds(-Vec3::ONE, Vec3::ONE, Vec3::ONE, 1, 0.); 2];
        side.prepare(1, &mut input, 0, &[(0, plane()), (1, plane())]);
        let a = input;
        side.prepare(1, &mut input, 0, &[(1, plane())]);
        assert!(side.changed(&a[0], &input[0]));
        assert!(!side.changed(&a[1], &input[1]));
        let mut rotated = plane();
        rotated.min = [0., 1., 0., 3.];
        rotated.max = [1., 0., 0., 0.07];
        let a = input;
        side.prepare(1, &mut input, 0, &[(1, rotated)]);
        assert!(side.changed(&a[1], &input[1]));
    }
}
