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

/// A complete proxy occupies three 16-byte vectors. Compare its bits directly
/// without a libc memcmp call per row on WebAssembly.
#[inline]
pub(super) fn identical(a: &BoxProxy, b: &BoxProxy) -> bool {
    let words = bytemuck::cast_ref::<BoxProxy, [u32; 12]>;
    words(a).iter().zip(words(b)).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

impl Records {
    /// Return whether previously packed slots still index the same boxes.
    pub fn prepare(
        &mut self,
        static_len: usize,
        dynamic: &mut [BoxProxy],
        offset: usize,
        source: &[(usize, BoxProxy)],
        prior: Option<(&[BoxProxy], &[BoxProxy], &[BoxProxy])>,
    ) -> bool {
        std::mem::swap(&mut self.previous, &mut self.rows);
        let tree = dynamic.len().saturating_mul(2).saturating_sub(1);
        let room = ROWS.saturating_sub(static_len).saturating_sub(tree);
        for leaf in &mut *dynamic {
            leaf.min[3] = 0.;
        }
        // Write straight into the final slots when every plane fits. If the
        // source isn't one-to-one, discard all tentative tags and pack only
        // the valid entries in source order as on the first frame.
        if let Some((last, seen, raw)) = prior
            && !last.is_empty() && last.len() == seen.len() && raw.len() == dynamic.len()
            && source.len() <= room
        {
            self.rows.resize(source.len(), BoxProxy::default());
            if let Some(kept) = self.retain_slots(last, seen, raw, dynamic, offset, source) {
                self.fallbacks = 0;
                return kept;
            }
            for leaf in &mut *dynamic {
                leaf.min[3] = 0.;
            }
        }
        self.rows.clear();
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
        false
    }
    /// A plane's row number is part of its BVH leaf. Removing one early plane
    /// would otherwise invalidate every later leaf, often forcing a full cut.
    /// Reuse the previous slots where possible and put new planes in the holes.
    /// Returns whether comparing just the known changed places is still safe.
    fn retain_slots(
        &mut self,
        last: &[BoxProxy],
        seen: &[BoxProxy],
        raw: &[BoxProxy],
        dynamic: &mut [BoxProxy],
        offset: usize,
        source: &[(usize, BoxProxy)],
    ) -> Option<bool> {
        // A replacement at one end and a removal at the other keep the count
        // but shift all the owners in between. Match by owner in that case too.
        let aligned = last.len() == dynamic.len()
            && raw.iter().zip(seen).all(|(a, b)| a.min[3] == b.min[3]);
        let mut old = seen.iter().zip(last).filter(|(_, b)| b.min[3] != 0.).peekable();
        let mut taken = vec![false; self.rows.len()];
        let mut pending = Vec::new();
        for (packed, &(index, row)) in source.iter().enumerate() {
            let i = offset.checked_add(index)?;
            let leaf = dynamic.get_mut(i)?;
            if leaf.min[3] != 0. || leaf.albedo[3] < 0. {
                return None;
            }
            let tag = if aligned {
                last[i].min[3]
            } else {
                // When boxes came or went, match ordered owner runs. This is
                // just a placement hint. Unordered runs can miss, never alias.
                let owner = raw[i].min[3];
                while old.peek().is_some_and(|(b, _)| b.min[3] < owner) {
                    old.next();
                }
                old.next_if(|(b, _)| b.min[3] == owner).map_or(0., |(_, b)| b.min[3])
            };
            let Some(slot) = ((-tag) as usize).checked_sub(2).filter(|&k| k < taken.len()) else {
                // Reserved until holes are assigned. A duplicate must still fail.
                leaf.min[3] = -1.;
                pending.push(packed);
                continue;
            };
            debug_assert!(!taken[slot]);
            taken[slot] = true;
            leaf.min[3] = tag;
            self.rows[slot] = row;
        }
        let kept = aligned && pending.is_empty();
        let holes = taken.iter().enumerate().filter_map(|(k, used)| (!used).then_some(k));
        for (packed, slot) in pending.into_iter().zip(holes) {
            let (index, row) = source[packed];
            dynamic[offset + index].min[3] = -((slot + 2) as f32);
            self.rows[slot] = row;
        }
        Some(kept)
    }
    /// Whether these are other rows than those of the last frame.
    pub fn renewed(&self) -> bool {
        self.renewed
    }
    /// Find that out after `prepare`. When it is known which leaves can differ and the others have
    /// the planes they had, only the rows of those are compared.
    pub fn compare(&mut self, dynamic: &[BoxProxy], fresh: Option<&[std::ops::Range<usize>]>) {
        self.renewed = self.rows.len() != self.previous.len()
            || match fresh {
                Some(fresh) => fresh.iter().cloned().flatten().any(|at| {
                    let row = dynamic[at].min[3];
                    row != 0. && !identical(&self.rows[(-row) as usize - 2], &self.previous[(-row) as usize - 2])
                }),
                // Moving actors often follow the scenery. A changed tail
                // suffices to request the upload for the whole set.
                None => self.rows.iter().zip(&self.previous).rev().any(|(a, b)| !identical(a, b)),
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
        if identical(l, r) {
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
            None,
        );
        assert_eq!(side.rows.len(), 1);
        assert_eq!(input.map(|p| p.min[3]), [0., -2., 0., 0.]);
        let old = input;
        side.prepare(0, &mut input, 1, &[], None);
        assert_eq!(input.map(|p| p.min[3]), [0.; 4]);
        assert!(side.changed(&old[1], &input[1]));
    }
    #[test]
    fn invalid_reuse_restarts_dense_packing_and_clears_tentative_tags() {
        let mut raw = [BoxProxy::default(); 5];
        raw[4].albedo[3] = -0.5;
        let (mut last, mut now) = (raw, raw);
        let mut side = Records::default();
        side.prepare(0, &mut last, 1, &[(2, plane()), (0, plane())], None);
        // Index 1 has no previous slot. Duplicating it must reject reuse even
        // though the first copy hasn't yet been assigned its final position.
        let mut other = plane();
        other.min[3] = 81.;
        let input = [(0, other), (1, plane()), (1, other), (3, plane()), (usize::MAX, plane())];
        assert!(!side.prepare(0, &mut now, 1, &input, Some((&last, &raw, &raw))));
        assert_eq!(now.map(|b| b.min[3]), [0., -2., -3., 0., 0.]);
        assert_eq!(side.fallbacks, 3);
        assert!(identical(&side.rows[0], &other) && identical(&side.rows[1], &plane()));
    }

    #[test]
    fn upload_comparison_checks_every_word_even_when_only_its_sign_differs() {
        let mut side = Records::default();
        let mut input = [BoxProxy::default(); 64];
        let mut source: Vec<_> = (0..input.len()).map(|k| (k, BoxProxy::default())).collect();
        side.prepare(0, &mut input, 0, &source, None);
        side.prepare(0, &mut input, 0, &source, None);
        side.compare(&input, None);
        assert!(!side.renewed());
        for i in 0..12 {
            let index = if i % 2 == 0 { 0 } else { input.len() - 1 };
            bytemuck::cast_mut::<_, [u32; 12]>(&mut source[index].1)[i] ^= 1 << 31;
            side.prepare(0, &mut input, 0, &source, None);
            side.compare(&input, None);
            assert!(side.renewed());
        }
    }

    #[test]
    fn never_remove_base_leaves_under_pressure() {
        let mut side = Records::default();
        let mut input = [BoxProxy::default(); 4];
        let planes = [(0, plane()), (2, plane()), (3, plane())];
        // ROWS - ((ROWS - 9) static + 7 dynamic nodes) = 2 plane rows.
        let static_len = ROWS - 9;
        side.prepare(static_len, &mut input, 0, &planes, None);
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
        side.prepare(static_bvh_rows, &mut dynamic, 0, &planes, None);
        let dyn_bvh_rows = 2 * dynamic.len() - 1;
        assert_eq!(side.rows.len(), 128);
        assert_eq!(side.fallbacks, 0);
        assert!(static_bvh_rows + dyn_bvh_rows + side.rows.len() <= ROWS);
    }
    #[test]
    fn turned_in_place_refreshes_history_and_shifted_row_number_does_not() {
        let mut side = Records::default();
        let mut input = [BoxProxy::bounds(-Vec3::ONE, Vec3::ONE, Vec3::ONE, 1, 0.); 2];
        side.prepare(1, &mut input, 0, &[(0, plane()), (1, plane())], None);
        let a = input;
        side.prepare(1, &mut input, 0, &[(1, plane())], None);
        assert!(side.changed(&a[0], &input[0]));
        assert!(!side.changed(&a[1], &input[1]));
        let mut rotated = plane();
        rotated.min = [0., 1., 0., 3.];
        rotated.max = [1., 0., 0., 0.07];
        let a = input;
        side.prepare(1, &mut input, 0, &[(1, rotated)], None);
        assert!(side.changed(&a[1], &input[1]));
    }

    #[test]
    fn losing_an_early_plane_only_moves_the_last_plane_into_its_hole() {
        let raw = [BoxProxy::default(); 512];
        let mut source: Vec<_> = (0..raw.len()).map(|i| (i, plane())).collect();
        let mut side = Records::default();
        let mut last = raw;
        side.prepare(0, &mut last, 0, &source, None);
        source.remove(3);
        let mut now = raw;
        assert!(!side.prepare(0, &mut now, 0, &source, Some((&last, &raw, &raw))));
        assert_eq!(now[3].min[3], 0.);
        assert_eq!(now[511].min[3], last[3].min[3]);
        for i in 4..511 {
            assert_eq!(now[i].min[3], last[i].min[3]);
        }
        // On the next frame only the leaf in the relocated slot turns.
        source.last_mut().unwrap().1.max[3] += 1.;
        last = now;
        assert!(side.prepare(0, &mut now, 0, &source, Some((&last, &raw, &raw))));
        side.compare(&now, Some(&[511..512]));
        assert!(side.renewed() && side.changed(&last[511], &now[511]));
    }

    #[test]
    fn packed_planes_stay_attached_across_owner_and_box_changes() {
        let mut side = Records::default();
        let mut tree = art::trace::boxes::BoxTree::default();
        let (mut last, mut seen, mut nodes) = (vec![], vec![], vec![]);
        for frame in 0..24 {
            let mut raw = vec![BoxProxy::default()];
            let mut source = vec![];
            for i in (1..160).filter(|i| (i + frame) % 27 != 0) {
                let lo = Vec3::splat(i as f32);
                let owner = if frame % 4 == 0 { 160 - i } else { i / 3 };
                if (i + frame) % 5 != 0 {
                    let mut row = plane();
                    row.min[3] = i as f32;
                    source.push((raw.len() - 1, row));
                }
                raw.push(BoxProxy::bounds(lo, lo + Vec3::ONE, Vec3::ONE, owner, 0.));
            }
            let mut now = raw.clone();
            side.prepare(0, &mut now, 1, &source, Some((&last, &seen, &raw)));
            tree.follow(&mut nodes, &[], false, &now, side.rows.len(), &[]);
            let mut used = vec![false; source.len()];
            for b in nodes.iter().filter(|b| b.max[3] >= 2.) {
                let slot = b.max[3] as usize - 2;
                assert!(!std::mem::replace(&mut used[slot], true));
                assert_eq!(side.rows[slot].min[3], b.min[0]);
                assert_ne!((b.min[0] as u32 + frame) % 5, 0);
            }
            assert!(used.into_iter().all(|v| v));
            (last, seen) = (now, raw);
        }
    }
}
