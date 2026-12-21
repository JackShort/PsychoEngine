//! Project inputs are separate from the signed package. They can change on
//! project revisions, never during a guest invocation. Guest validation and
//! gameplay use exactly the same decoded bytes on native and WebAssembly.
use super::*;
pub const MAX_CONFIG: usize = 64 * 1024 * 1024;
pub const MAX_CONFIG_TOTAL: usize = 256 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    pub version: u32,
    pub module: String,
    pub digest: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub buffers: Map<String, String>,
}
impl Input {
    pub fn new(plugin: &Plugin, bytes: &[u8], source: Option<String>) -> Result<Self> {
        let out = Self {
            version: 1,
            module: plugin.digest.clone(),
            digest: digest(bytes),
            data: STANDARD.encode(bytes),
            source,
            buffers: Map::new(),
        };
        out.checked(plugin)?;
        Ok(out)
    }
    pub(super) fn checked(&self, plugin: &Plugin) -> Result<Vec<u8>> {
        if self.version != 1
            || self.module != plugin.digest
            || plugin.manifest.abi != ABI
            || !plugin.manifest.imports.contains("psy_v2.config")
        {
            return Err(
                "cooked input needs its pinned simulation-v2 guest and psy_v2.config".into(),
            );
        }
        if self.data.is_empty()
            || self.data.len() > MAX_CONFIG.div_ceil(3) * 4
            || self.source.as_ref().is_some_and(|id| !valid_id(id))
        {
            return Err("expected 1..262144 bytes and an optional source asset ID".into());
        }
        let plain = STANDARD
            .decode(&self.data)
            .map_err(|_| "invalid input base64")?;
        self.verify_buffers(plugin)?;
        if plain.len() > MAX_CONFIG || self.fingerprint(&plain) != self.digest {
            return Err("cooked input size or BLAKE3 mismatch".into());
        }
        Ok(plain)
    }
}
pub const MAX_BUFFER: usize = 256 * 1024 * 1024;
pub const MAX_BUFFERS_TOTAL: usize = 1024 * 1024 * 1024;
impl Input {
    /// Signed graph declarations and immutable cooked bytes are independent.
    /// The guest still sees only the CPU configuration. Renderer inputs are
    /// verified here as well so a headless run rejects invalid projects.
    pub fn with_buffers(mut self, plugin: &Plugin, data: Map<String, Vec<u8>>) -> Result<Self> {
        self.buffers = data
            .into_iter()
            .map(|(name, bytes)| (name, STANDARD.encode(bytes)))
            .collect();
        let raw = STANDARD
            .decode(&self.data)
            .map_err(|_| "invalid config base64")?;
        self.digest = self.fingerprint(&raw);
        self.checked(plugin)?;
        Ok(self)
    }
    fn fingerprint(&self, raw: &[u8]) -> String {
        if self.buffers.is_empty() {
            digest(raw)
        } else {
            crate::fingerprint(&("gpu.inputs/1", digest(raw), &self.buffers))
        }
    }
    pub fn buffer_bytes(&self) -> usize {
        self.buffers
            .values()
            .map(|s| {
                let padding = usize::from(s.ends_with('=')) + usize::from(s.ends_with("=="));
                (s.len() / 4 * 3).saturating_sub(padding)
            })
            .sum()
    }
    fn verify_buffers(&self, plugin: &Plugin) -> Result<()> {
        if self.buffers.is_empty() {
            return Ok(());
        }
        let g = plugin
            .manifest
            .gpu
            .as_ref()
            .ok_or("GPU products need an installed graph")?;
        if self.buffers.len() > g.resources.len() || self.buffer_bytes() > MAX_BUFFERS_TOTAL {
            return Err("project GPU bindings exceed declared limits".into());
        }
        for (key, value) in &self.buffers {
            use crate::extension_gpu::{Element, Resource};
            let Some(Resource::Buffer {
                bytes,
                format,
                product: Some(_),
                channel: None,
                ..
            }) = g.resources.get(key)
            else {
                return Err(format!("{key}: missing read-only GPU product slot"));
            };
            let limit = MAX_BUFFER.min(*bytes as usize);
            if *format == Element::Atomic || value.is_empty() || value.len() > limit.div_ceil(3) * 4
            {
                return Err(format!(
                    "{key}: expected a nonempty initializer of at most {limit} bytes"
                ));
            }
            let data = STANDARD
                .decode(value)
                .map_err(|_| format!("{key}: invalid buffer base64"))?;
            for pass in &g.passes {
                if let Some(rows) = &pass.vertex_rows {
                    if rows.resource == *key {
                        rows.count(data.len(), pass.vertices)?;
                    }
                }
            }
            if data.len() > limit || data.len() % format.stride() as usize != 0 {
                return Err(format!(
                    "{key}: expected whole {} elements fitting {limit} bytes",
                    format.name()
                ));
            }
        }
        Ok(())
    }
}
