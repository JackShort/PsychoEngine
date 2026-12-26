//! Ranges in the concatenated catalog are distinct from the piece-local
//! indices exposed by the cooker. Older catalogs carry no binding metadata
//! and may render, but cannot opt into address-based deformation.
use super::*;

pub(super) fn zero(n: &u32) -> bool {
    *n == 0
}
pub(super) fn zero_f32(n: &f32) -> bool {
    *n == 0.
}

impl Model {
    pub(super) fn validate_address(&self, stream: &Stream) -> Result<(), String> {
        if self.mesh_id.is_empty() {
            if self.vertex_base != 0 || self.vertex_count != 0 || self.detail_vertex_count != 0 {
                return Err("missing visual mesh ID".into());
            }
            return Ok(());
        }
        if self.mesh_id.len() != 64
            || !self
                .mesh_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || self.vertex_count == 0
            || self
                .vertex_base
                .checked_add(self.vertex_count)
                .is_none_or(|n| n as usize > stream.vertices.len())
            || self.detail.is_some() != (self.detail_vertex_count > 0)
            || self.detail_vertex_count as usize > ADDRESS_LIMIT
        {
            return Err("invalid visual mesh ID or vertex range".into());
        }
        Ok(())
    }
}

impl Catalog {
    pub(super) fn validate_addresses(&self, stream: &Stream) -> Result<(), String> {
        // Model::validate has checked the range arithmetic. Catalog::validate
        // has checked the ordered partition of indices, including support
        // triangles. Ensure that no piece can address a neighbouring model.
        if self.models.iter().all(|m| m.mesh_id.is_empty()) {
            return Ok(());
        }
        let mut next = 0u32;
        let mut vertices = 0usize;
        let own: Vec<_> = self.models.iter().filter(|m| m.page.is_none()).collect();
        for (i, m) in own.iter().enumerate() {
            // A large model has whole groups of vertices, which its last one fills up.
            let border = next.next_multiple_of(pack::GROUP as u32);
            if m.mesh_id.is_empty() || m.vertex_base != next && m.vertex_base != border {
                return Err("missing or overlapping visual vertex range".into());
            }
            next = m.vertex_base + m.vertex_count;
            vertices = vertices.saturating_add(m.detail_vertex_count as usize);
            let start = m.pieces[0].first as usize;
            let end = own
                .get(i + 1)
                .map_or(stream.indices.len(), |n| n.pieces[0].first as usize);
            if stream.indices[start..end]
                .iter()
                .any(|&j| j < m.vertex_base || j >= next)
            {
                return Err("visual vertex index escapes its model".into());
            }
        }
        if ![next as usize, (next as usize).next_multiple_of(pack::GROUP)].contains(&stream.vertices.len())
            || vertices.saturating_add(next as usize) > ADDRESS_LIMIT
        {
            return Err("incomplete or excessive visual vertex ranges".into());
        }
        Ok(())
    }
}
