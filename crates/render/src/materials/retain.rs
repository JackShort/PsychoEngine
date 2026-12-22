//! Transfer complete pyramids across level-local material indices.
use super::{Layer, MAX_LAYERS, Materials, w};
type Slots = [[f32; 4]; MAX_LAYERS];

// Match a full cooked stack. Neither the name, the array index nor the
// coarse pixels can distinguish a replacement with different fine detail.
fn transfers(old: &[Layer], current: &Slots, new: &[Layer], base: &Slots) -> Vec<[u32; 3]> {
    let mut plan = Vec::new();
    for to in new {
        let Some(digest) = to.digest.as_deref() else {
            continue;
        };
        if digest.len() != 64 || !digest.bytes().all(|x| x.is_ascii_hexdigit()) {
            continue;
        }
        let Some(next) = base.get(to.slot as usize) else {
            continue;
        };
        if next[0] <= 0. || next[2] as u32 != to.flags & 255 {
            continue;
        }
        let mut best = None;
        for from in old {
            if from.digest.as_deref() != Some(digest) || from.flags != to.flags {
                continue;
            }
            let Some(prev) = current.get(from.slot as usize) else {
                continue;
            };
            let edge = prev[0] as u32;
            let compatible = if edge > 512 {
                next[3] == 512.
                    && prev[3] == prev[0]
                    && from.detail_edge >= Some(edge)
                    && to.detail_edge == from.detail_edge
            } else {
                prev[3] == next[3]
            };
            if (prev[2] as u32 & 255) != from.flags & 255 || !compatible || prev[0] <= next[0] {
                continue;
            }
            if best.is_none_or(|(_, n)| edge > n) {
                best = Some((from.slot, edge));
            }
        }
        if let Some((slot, edge)) = best {
            plan.push([slot, to.slot, edge]);
        }
    }
    plan
}
impl Materials {
    pub(crate) fn inherit(
        &mut self,
        d: &w::Device,
        q: &w::Queue,
        src: &Self,
        old: &[Layer],
        new: &[Layer],
    ) {
        if self.dim != src.dim || self.dim == 1 || self.format != src.format {
            return;
        }
        let plan = transfers(old, &src.parameters, new, &self.parameters);
        if plan.is_empty() {
            return;
        }
        let mut encoder = d.create_command_encoder(&w::CommandEncoderDescriptor {
            label: Some("resident material transfer"),
        });
        for &[from, to, edge] in &plan {
            let params = src.parameters[from as usize];
            let mut parts = vec![];
            if edge > 512 {
                // The maps it would fall back to come along.
                let (fine, coarse) = (src.base_of(from), self.parameters[to as usize]);
                if fine[0] > coarse[0] && fine[3] == coarse[3] {
                    parts.push((fine, true));
                    self.parameters[to as usize] = fine;
                }
                if self.adopt(d, to, edge, params[2] as u32) {
                    parts.push((params, false));
                }
            } else {
                parts.push((params, true));
                self.parameters[to as usize] = params;
            }
            for (params, common) in parts {
              let dim = params[3] as u32;
              for map in 0..2 {
                let place = |set: &Self, slot| if common { (set.textures[map].clone(), slot) } else {
                    let (t, layer) = set.location(slot, map);
                    (t.clone(), layer)
                };
                let (a, src_layer) = place(src, from);
                let (b, dst_layer) = place(self, to);
                for mip_level in params[1] as u32..=dim.ilog2() {
                    let side = dim >> mip_level;
                    let copy_side = if self.format.compressed() { side.max(4) } else { side };
                    let origin = |z| w::Origin3d { x: 0, y: 0, z };
                    encoder.copy_texture_to_texture(
                        w::TexelCopyTextureInfo {
                            texture: &a,
                            mip_level,
                            origin: origin(src_layer),
                            aspect: w::TextureAspect::All,
                        },
                        w::TexelCopyTextureInfo {
                            texture: &b,
                            mip_level,
                            origin: origin(dst_layer),
                            aspect: w::TextureAspect::All,
                        },
                        w::Extent3d {
                            width: copy_side,
                            height: copy_side,
                            depth_or_array_layers: 1,
                        },
                    );
                }
              }
            }
        }
        q.write_buffer(&self.settings, 0, bytemuck::cast_slice(&self.parameters));
        // All writes go to staged textures. Cancellation cannot mutate src.
        q.submit(Some(encoder.finish()));
        self.inherited = plan;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tile(slot: u32, digest: &str) -> Layer {
        Layer {
            slot,
            digest: Some(digest.repeat(64)),
            flags: 32,
            ..Layer::default()
        }
    }
    #[test]
    fn detail_transfer_accepts_reordered_pairs_only_for_matching_tiers() {
        let mut a = tile(3, "a");
        let mut b = tile(4, "a");
        a.detail_edge = Some(1024);
        b.detail_edge = a.detail_edge;
        let mut old = [[0.; 4]; MAX_LAYERS];
        old[3] = [1024., 0., (32 + 256 * 3) as f32, 1024.];
        let base = [[64., 3., 32., 512.]; MAX_LAYERS];
        assert_eq!(
            transfers(&[a.clone()], &old, &[b.clone()], &base),
            vec![[3, 4, 1024]]
        );
        b.detail_edge = Some(2048);
        assert!(transfers(&[a.clone()], &old, &[b.clone()], &base).is_empty());
        b.detail_edge = Some(1024);
        let compact = [[64., 2., 32., 256.]; MAX_LAYERS];
        assert!(transfers(&[a], &old, &[b], &compact).is_empty());
    }
    #[test]
    fn remapping_keeps_the_best_pyramid() {
        let old = [tile(5, "a"), tile(6, "a"), tile(1, "b")];
        let new = [tile(1, "a"), tile(3, "b"), tile(2, "d")];
        let mut current = [[0.; 4]; MAX_LAYERS];
        current[5] = [256., 1., 32., 512.];
        current[6] = [512., 0., 32., 512.];
        current[1] = [64., 3., 32., 512.];
        let base = [[64., 3., 32., 512.]; MAX_LAYERS];
        assert_eq!(transfers(&old, &current, &new, &base), vec![[6, 1, 512]]);
    }
    #[test]
    fn legacy_malformed_replaced_or_other_profile_tiles_require_streaming() {
        let mut wrong = tile(0, "a");
        wrong.flags = 8;
        let old = [tile(0, "a")];
        let mut current = [[0.; 4]; MAX_LAYERS];
        current[0] = [512., 0., 32., 512.];
        let base = [[64., 3., 32., 512.]; MAX_LAYERS];
        let mut legacy = tile(1, "a");
        legacy.digest = None;
        let candidates = [
            wrong,
            legacy,
            tile(0, "f"),
            tile(0, "q"),
            tile(MAX_LAYERS as u32, "a"),
        ];
        assert!(transfers(&old, &current, &candidates, &base).is_empty());
        let compact = [[64., 2., 32., 256.]; MAX_LAYERS];
        assert!(transfers(&old, &current, &[tile(0, "a")], &compact).is_empty());
    }
}
