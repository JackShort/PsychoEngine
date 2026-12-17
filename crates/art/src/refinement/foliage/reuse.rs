//! Share exact vertices with this same coarse prototype. References
//! use offsets in its index buffer, so relocation during later packing
//! cannot make them point at another object.
use super::{Expansion, Geometry, Mesh, VERTEX_BYTES, Vertex, cost};
use crate::refinement::Group;
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

pub(super) struct Shared {
    packet: Mesh,
    // Local corner in the support packet, relative corner in the coarse mesh.
    aliases: Vec<(usize, usize)>,
}

pub(super) struct Savings {
    original: Mesh,
    anchors: Vec<Option<usize>>,
    pub(super) bytes: usize,
}

impl Savings {
    // Match every byte, including UVs, material slot, normal, wind response
    // and object tag. Identical positions alone do not establish identity.
    pub(super) fn find(low: &Mesh, first: usize, original: Mesh) -> Option<Self> {
        let key = |vertex: &Vertex| bytemuck::cast::<_, [u8; VERTEX_BYTES]>(*vertex);
        let mut wanted = original
            .verts
            .iter()
            .map(|v| (key(v), None))
            .collect::<BTreeMap<_, _>>();
        for (offset, &i) in low.indices[first..].iter().enumerate() {
            if let Some(anchor) = wanted.get_mut(&key(&low.verts[i as usize])) {
                anchor.get_or_insert(offset);
            }
        }
        let anchors = original
            .verts
            .iter()
            .map(|v| wanted[&key(v)])
            .collect::<Vec<_>>();
        let bytes = anchors.iter().flatten().count() * VERTEX_BYTES;
        (bytes > 0).then_some(Self {
            original,
            anchors,
            bytes,
        })
    }

    pub(super) fn add(self, extra: &Mesh) -> Option<Shared> {
        let bytes = cost(extra);
        if bytes > self.bytes || extra.indices.is_empty() {
            return None;
        }
        // Redirect only the required vertices, retaining the longest
        // possible prefix of the original source packet.
        let mut keep = (self.bytes - bytes) / VERTEX_BYTES;
        let original = self.original;
        let mut map = Vec::with_capacity(original.verts.len());
        let mut compact = Mesh::default();
        for (vertex, target) in original.verts.into_iter().zip(self.anchors) {
            if let Some(anchor) = target {
                if keep == 0 {
                    map.push(Err(anchor));
                    continue;
                }
                keep -= 1;
            }
            map.push(Ok(compact.verts.len() as u32));
            compact.verts.push(vertex);
        }
        let mut aliases = Vec::new();
        for (slot, &i) in original.indices.iter().enumerate() {
            match map[i as usize] {
                Ok(v) => compact.indices.push(v),
                Err(anchor) => {
                    aliases.push((slot, anchor));
                    compact.indices.push(0);
                }
            }
        }
        compact.join(extra);
        Some(Shared {
            packet: compact,
            aliases,
        })
    }
}

impl Shared {
    // All grants and offsets are resolved as for the original packet. If
    // its denser index list would not fit, commit the original unchanged.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn commit(
        self,
        base: &mut Geometry,
        groups: &mut [Group],
        cluster: usize,
        first_vertex: usize,
        original: &Mesh,
        max_v: usize,
        max_i: usize,
    ) -> bool {
        let c = base.clusters[cluster];
        let first = c.coarse[0] as usize;
        let end = first + c.fallback_indices() as usize;
        if cost(&self.packet) > cost(original)
            || base.mesh.verts.len() + original.verts.len() > max_v
            || self.aliases.iter().any(|&(_, q)| q >= c.coarse[1] as usize)
        {
            return false;
        }
        let append = Expansion {
            cluster,
            first_vertex,
            old_vertices: 0,
            replacement: self.packet,
        };
        if !append.commit(base, groups, max_v, max_i) {
            return false;
        }
        for (slot, anchor) in self.aliases {
            base.mesh.indices[end + slot] = base.mesh.indices[first + anchor];
        }
        true
    }
}
