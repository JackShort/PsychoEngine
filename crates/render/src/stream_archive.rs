//! Signed cell pages. Keep one owned buffer plus ranges into it. The page
//! header is decoded without materializing the JSON of all its cells.
use super::stream_cells::{
    CellBundleHeader, PageManifest, cell_key, extract_json_object_slices, page_name, page_of,
};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::wasm_bindgen;
use world::network_view::patch::sha256_hex;

struct Bundle {
    raw: Vec<u8>,
    offsets: BTreeMap<String, (usize, usize)>,
}

/// The manifest survives a bundle eviction. Changing a level discards the
/// entire archive, even if the new level happens to reuse the same names.
#[wasm_bindgen]
#[derive(Default)]
pub struct StreamArchive {
    manifests: BTreeMap<String, PageManifest>,
    bundles: BTreeMap<String, Bundle>,
}

fn signed(data: &[u8], size: u64, digest: &str) -> bool {
    data.len() as u64 == size && digest.len() == 64 && sha256_hex(data) == digest
}

#[wasm_bindgen]
impl StreamArchive {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// The renderer and both IO hosts use Euclidean coordinates, including
    /// negative and stacked pages.
    pub fn region(&self, path: &str) -> String {
        Self::address(path)
            .map(|(_, page)| page)
            .unwrap_or_default()
    }

    /// The renderer installs a received page only after matching its path
    /// and any available manifest pin. Inline cells have their own pin.
    pub fn accept(&mut self, path: &str, bytes: &[u8]) -> bool {
        let Some(stem) = path.strip_suffix(".json") else {
            return false;
        };
        if let Some(name) = stem.strip_prefix("stream/manifests/") {
            return std::str::from_utf8(bytes).is_ok_and(|raw| self.manifest(name, raw));
        }
        if let Some(name) = stem.strip_prefix("stream/pages/") {
            return self.page(name, bytes);
        }
        stem.starts_with("stream/cells/")
    }

    pub fn bundle(&mut self, name: &str, raw: Vec<u8>) -> bool {
        let Some(m) = self.manifests.get(name) else {
            return false;
        };
        let Some(pin) = &m.bundle else { return false };
        if !signed(&raw, pin.bytes, &pin.sha256) {
            return false;
        }
        let Ok(h) = serde_json::from_slice::<CellBundleHeader>(&raw) else {
            return false;
        };
        if h.version != 1 || h.name != name || h.page != m.page || h.y != m.y || h.partial {
            return false;
        }
        let Some(offsets) = extract_json_object_slices(&raw, "cells") else {
            return false;
        };
        if offsets.is_empty()
            || offsets.len() != m.cells.len()
            || !offsets.keys().all(|id| m.cells.contains_key(id))
        {
            return false;
        }
        self.bundles
            .insert(name.to_owned(), Bundle { raw, offsets });
        true
    }

    pub fn discard(&mut self, name: &str) {
        self.bundles.remove(name);
    }

    /// Check an individual member without installing it in a renderer.
    pub fn valid(&self, name: &str, key: &str) -> bool {
        self.member(name, key).is_some()
    }
}

impl StreamArchive {
    pub fn manifest(&mut self, name: &str, text: &str) -> bool {
        let Ok(m) = serde_json::from_str::<PageManifest>(text) else {
            return false;
        };
        if m.version != 1
            || m.name != name
            || page_name(m.page, m.y) != name
            || !matches!(m.mode.as_str(), "paged" | "inline")
            || m.page_file.path != format!("stream/pages/{name}.json")
            || m.page_file.bytes == 0
            || m.page_file.sha256.len() != 64
            || (m.mode == "paged"
                && !m.bundle.as_ref().is_some_and(|b| {
                    b.path == format!("stream/bundles/{name}.json")
                        && b.bytes > 0
                        && b.sha256.len() == 64
                }))
        {
            return false;
        }
        self.discard(name);
        self.manifests.insert(name.to_owned(), m);
        true
    }

    pub fn page(&self, name: &str, bytes: &[u8]) -> bool {
        self.manifests
            .get(name)
            .is_none_or(|m| signed(bytes, m.page_file.bytes, &m.page_file.sha256))
    }

    pub fn address(path: &str) -> Option<(&str, String)> {
        let key = path.strip_prefix("stream/cells/")?.strip_suffix(".json")?;
        let mut parts = key.strip_prefix('c')?.split('_');
        let cell = [
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        ];
        if parts.next().is_some() || cell_key(cell) != key {
            return None;
        }
        let (p, y) = page_of(cell);
        Some((key, page_name(p, y)))
    }

    /// A bad member must not prevent a verified sibling from arriving.
    pub fn member(&self, name: &str, key: &str) -> Option<&[u8]> {
        let meta = self.manifests.get(name)?.cells.get(key)?;
        let (page, y) = page_of(meta.cell);
        if cell_key(meta.cell) != key || page_name(page, y) != name {
            return None;
        }
        let bundle = self.bundles.get(name)?;
        let &(low, high) = bundle.offsets.get(key)?;
        let bytes = bundle.raw.get(low..high)?;
        signed(bytes, meta.bytes, &meta.sha256).then_some(bytes)
    }

    /// Desktop reader installations are queued as text between frames.
    pub fn envelope(&self, name: &str, key: &str) -> Option<String> {
        let bytes = self.member(name, key)?;
        let raw = std::str::from_utf8(bytes).ok()?;
        let m = self.manifests.get(name)?;
        Some(format!(
            "{{\"version\":1,\"partial\":true,\"page\":[{},{}],\"y\":{},\"name\":\"{}\",\"cells\":{{\"{}\":{}}}}}",
            m.page[0], m.page[1], m.y, name, key, raw
        ))
    }
}
