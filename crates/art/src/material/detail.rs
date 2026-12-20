//! Optional Standard-only packets. The legacy three-tier MAT1 stream and
//! startup edge stay valid verbatim. One extra packet supplies its own mips.
use super::{EDGES, Encoded, Layer, MAX_LAYERS};

pub const DETAIL_EDGES: [u32; 2] = [1024, 2048];
pub const DETAIL_LIMIT: usize = 64 * 1024 * 1024;

pub fn paired_bytes(edge: u32) -> usize {
    (0..=edge.ilog2())
        .map(|m| 8 * ((edge >> m) as usize).pow(2))
        .sum()
}

/// Also the size under ASTC 4x4 and ETC2 RGBA8, which share BC7's 16-byte block.
pub fn paired_bc7_bytes(edge: u32) -> usize {
    (0..=edge.ilog2())
        .map(|m| 2 * super::bc7::encoded_bytes((edge >> m).max(1), (edge >> m).max(1)))
        .sum()
}

impl Layer {
    pub fn streamed_edges(&self) -> impl Iterator<Item = u32> {
        EDGES.into_iter().skip(1).chain(self.detail_edge)
    }
    /// Every streamed file of this layer, relative to its level folder:
    /// the 256 and 512 packets, any extra detail and every virtual page.
    pub fn streamed_files(&self) -> Vec<String> {
        let slot = self.slot;
        self.streamed_edges()
            .map(|edge| format!("materials/{slot}-{edge}.mat"))
            .chain(self.virtual_edge.into_iter().flat_map(move |edge| {
                super::tiled::pages(edge).map(move |(l, x, y)| super::tiled::page_file(slot, l, x, y))
            }))
            .collect()
    }
}

/// Validate one complete cooked material stack before remapping any slots.
pub fn stack(tiles: &[Encoded<'_>]) -> Result<Option<u32>, String> {
    if !(EDGES.len()..=EDGES.len() + 1).contains(&tiles.len()) {
        return Err("expected 64, 256, 512 and at most one extra material tile".into());
    }
    let edge = tiles.get(EDGES.len()).map(|tile| tile.edge);
    if edge.is_some_and(|n| !DETAIL_EDGES.contains(&n))
        || tiles
            .iter()
            .zip(EDGES.into_iter().chain(edge))
            .any(|(t, n)| t.edge != n || t.flags != tiles[0].flags || t.slot != tiles[0].slot)
    {
        return Err("invalid material stack order, slot or flags".into());
    }
    Ok(edge)
}

/// A separate array per requested resolution. Each logical map occupies
/// consecutive base and response slices. Unrequested slots consume neither.
#[derive(Clone)]
pub struct Layout {
    pub pairs: [u8; MAX_LAYERS],
    pub edges: [u16; MAX_LAYERS],
    pub count: [u32; 2],
    pub bytes: usize,
}

impl Layout {
    pub fn new(layers: &[Layer]) -> Result<Self, String> {
        let mut out = Self {
            pairs: [0; MAX_LAYERS],
            edges: [0; MAX_LAYERS],
            count: [0; 2],
            bytes: 0,
        };
        let mut occupied = [false; MAX_LAYERS];
        for layer in layers {
            let slot = layer.slot as usize;
            if slot >= MAX_LAYERS || std::mem::replace(&mut occupied[slot], true) {
                return Err("invalid or duplicate material slot".into());
            }
            if let Some(edge) = layer.detail_edge {
                let bank = Self::bank(edge)?;
                out.bytes += paired_bytes(edge);
                if out.bytes > DETAIL_LIMIT {
                    return Err(format!(
                        "extra material detail exceeds 64 MiB at {}. Use textureEdge on at most six 1024 maps or one 2048 and two 1024 maps per level",
                        layer.id
                    ));
                }
                out.pairs[slot] = out.count[bank] as u8;
                out.edges[slot] = edge as u16;
                out.count[bank] += 1;
            }
        }
        Ok(out)
    }
    pub fn bank(edge: u32) -> Result<usize, String> {
        DETAIL_EDGES
            .iter()
            .position(|n| *n == edge)
            .ok_or_else(|| "expected 1024 or 2048 material detail".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn layer(slot: u32, edge: u32) -> Layer {
        Layer {
            slot,
            detail_edge: (edge > 512).then_some(edge),
            ..Default::default()
        }
    }
    #[test]
    fn sparse_slots_pack_into_independent_arrays() {
        let layers = [
            layer(127, 1024),
            layer(90, 512),
            layer(3, 2048),
            layer(33, 1024),
        ];
        let out = Layout::new(&layers).unwrap();
        assert_eq!(out.count, [2, 1]);
        assert_eq!(out.pairs[127], 0);
        assert_eq!(out.pairs[33], 1);
        assert_eq!(out.pairs[3], 0);
        assert_eq!(out.edges[90], 0);
        assert_eq!(out.bytes, DETAIL_LIMIT - 8);
    }

    #[test]
    fn reject_over_budget_and_invalid_slots() {
        let mut maps = (0..6).map(|s| layer(s, 1024)).collect::<Vec<_>>();
        assert!(Layout::new(&maps).is_ok());
        maps.push(layer(12, 1024));
        assert!(Layout::new(&maps).is_err());
        assert!(Layout::new(&[layer(0, 2048), layer(4, 2048)]).is_err());
        assert!(Layout::new(&[layer(4, 512), layer(4, 1024)]).is_err());
        assert!(Layout::new(&[layer(128, 1024)]).is_err());
        assert!(Layout::new(&[layer(4, 600)]).is_err());
    }

    #[test]
    fn old_metadata_has_no_detail() {
        let src = r#"{"slot":19,"id":"iron","flags":0}"#;
        let layer: Layer = serde_json::from_str(src).unwrap();
        assert_eq!(layer.detail_edge, None);
        assert_eq!(layer.streamed_edges().collect::<Vec<_>>(), [256, 512]);
        assert_eq!(serde_json::to_string(&layer).unwrap(), src);
        assert_eq!(Layout::new(&[layer]).unwrap().bytes, 0);
    }

    #[test]
    fn virtual_layers_list_every_page_after_their_packets() {
        let src = r#"{"virtualEdge":2048,"slot":5,"id":"cliff","flags":32}"#;
        let layer: Layer = serde_json::from_str(src).unwrap();
        assert_eq!(serde_json::to_string(&layer).unwrap(), src);
        let files = layer.streamed_files();
        assert_eq!(&files[..3], ["materials/5-256.mat", "materials/5-512.mat", "materials/5-v0-0-0.mat"]);
        assert_eq!(files.len(), 2 + 16 + 4);
        assert_eq!(files.last().unwrap(), "materials/5-v1-1-1.mat");
        // A virtual layer takes no space in the detail arrays.
        assert_eq!(Layout::new(&[layer]).unwrap().bytes, 0);
    }
}
