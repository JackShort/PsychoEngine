//! Light profiles in the renderer. Each profile a project's spots name is a
//! layer of one sRGB texture array, binding 45, which sources.wgsl samples
//! in source_power. Lamps carry their layer in art::scene::Radiance::profile.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wgpu as w;
use world::{
    Project,
    levels::stream::{World, cell_lights},
    light_profile::{MAX_PROFILES, Mapping, Raster},
};

/// Where a lamp finds its profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub layer: u32,
    pub projected: bool,
}

/// The profile assets that the lights of the project and of the cells of its
/// streamed world name, in asset order, at most MAX_PROFILES. A malformed
/// asset is left out and its lights stay plain.
pub fn used(p: &Project, world: Option<&World>) -> Vec<(String, Raster)> {
    let cells = world.map(cell_lights).unwrap_or_default();
    let named: BTreeSet<&str> = p
        .scene
        .entities
        .iter()
        .filter_map(|e| e.components.light.as_ref())
        .chain(cells.iter().map(|v| &v.0))
        .filter_map(|l| Some(l.profile.as_ref()?.asset.as_str()))
        .collect();
    named
        .into_iter()
        .filter_map(|id| {
            let a = p.assets.get(id).filter(|a| a.format == "profile")?;
            Some((id.to_string(), Raster::from_settings(&a.settings["profile"]).ok()?))
        })
        .take(MAX_PROFILES)
        .collect()
}
pub fn slots(p: &Project, world: Option<&World>) -> BTreeMap<String, Slot> {
    used(p, world)
        .into_iter()
        .enumerate()
        .map(|(layer, (id, r))| (id, Slot { layer: layer as u32, projected: r.mapping == Mapping::Projected }))
        .collect()
}
/// Peak intensity of a profile over that of a uniform source of the same
/// flux. The photometric texture holds the shape at peak one.
pub fn gain(r: &Raster) -> f32 {
    match r.mapping {
        Mapping::Photometric => (4. * std::f32::consts::PI / r.solid_angle).min(256.),
        Mapping::Projected => 1.,
    }
}
/// Texels a side by profile: 128 standard, 64 compact and mobile.
pub fn edge(tier: crate::tier::Tier) -> u32 {
    if !tier.compact() { 128 } else { 64 }
}

pub struct Profiles {
    texture: w::Texture,
    pub view: w::TextureView,
    pending: Option<Vec<u8>>,
    edge: u32,
    capacity: usize,
    names: Vec<(String, &'static str, usize)>,
    gains: Vec<f32>,
}
impl Profiles {
    /// A project without profiles keeps one dark texel, so the binding is
    /// always whole. Runtime layer count clamps to the device's
    /// `max_texture_array_layers` so 256-layer WebGPU and 2048-layer native
    /// adapters both work cleanly.
    pub fn new(d: &w::Device, p: &Project, world: Option<&World>, tier: crate::tier::Tier) -> Self {
        let capacity = MAX_PROFILES.min(d.limits().max_texture_array_layers as usize).max(1);
        let mut list = used(p, world);
        list.truncate(capacity);
        let edge = if list.is_empty() { 1 } else { edge(tier) };
        let layers = list.len().max(1) as u32;
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("light profiles"),
            size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8UnormSrgb,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() });
        let pending = if list.is_empty() { vec![0, 0, 0, 255] } else { list.iter().flat_map(|(_, r)| r.rgba(edge as usize)).collect() };
        let names = list.iter().map(|(id, r)| (id.clone(), r.mapping.name(), r.channels)).collect();
        let gains = list.iter().map(|(_, r)| gain(r)).collect();
        Self { texture, view, pending: Some(pending), edge, capacity, names, gains }
    }
    /// Write the layers once, on the first frame that has a queue.
    pub fn upload(&mut self, q: &w::Queue) {
        let Some(data) = self.pending.take() else { return };
        let layers = self.names.len().max(1) as u32;
        q.write_texture(
            w::TexelCopyTextureInfo { texture: &self.texture, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            &data,
            w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.edge * 4), rows_per_image: Some(self.edge) },
            w::Extent3d { width: self.edge, height: self.edge, depth_or_array_layers: layers },
        );
    }
    pub fn bytes(&self) -> usize {
        (self.edge * self.edge * 4) as usize * self.names.len().max(1)
    }
    /// The book's gain table: 4π over the solid angle of each photometric
    /// layer at peak one, bounded like a small spot, and one for a
    /// projected layer, which keeps its spot's cone normalization.
    pub fn gains(&self) -> [[f32; 4]; MAX_PROFILES / 4] {
        let mut out = [[0.; 4]; MAX_PROFILES / 4];
        for (layer, gain) in self.gains.iter().enumerate() {
            out[layer / 4][layer % 4] = *gain;
        }
        out
    }
    pub fn report(&self) -> Value {
        json!({"layers":self.names.iter().zip(&self.gains).enumerate().map(|(i,((id,mapping,channels),gain))|json!({"asset":id,"layer":i,"mapping":mapping,"channels":channels,"gain":gain})).collect::<Vec<_>>(),
            "texels":self.edge,"bytes":self.bytes(),"capacity":self.capacity,"maxProfiles":MAX_PROFILES,"format":"rgba8unorm-srgb"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_up_to_256_profiles() {
        assert_eq!(MAX_PROFILES, 256);
        let mut p = world::fixtures::example();
        let raster = Raster {
            mapping: Mapping::Projected,
            channels: 1,
            texels: vec![255; world::light_profile::SIZE * world::light_profile::SIZE],
            solid_angle: 0.,
            peak_candela: 0.,
            lumens: 0.,
        };
        let settings = json!({"profile": raster.settings()});
        p.scene.entities.clear();
        for i in 0..MAX_PROFILES + 10 {
            let id = format!("prof_{i:03}");
            p.assets.insert(
                id.clone(),
                world::Asset {
                    digest: "0".repeat(64),
                    format: "profile".into(),
                    source: String::new(),
                    license: "test".into(),
                    author: "test".into(),
                    distribute: false,
                    bytes: 1,
                    settings: settings.clone(),
                },
            );
            let entity = json!({
                "id": format!("spot_{i:03}"),
                "name": format!("Spot {i}"),
                "components": {
                    "Transform": {"translation": [0, 3, 0]},
                    "Light": {
                        "color": "#ffffff",
                        "lumens": 400,
                        "radius": 6,
                        "spot": {"inner": 10, "outer": 35, "direction": [0, -1, 0]},
                        "profile": {"asset": id}
                    }
                }
            });
            p.scene.entities.push(serde_json::from_value(entity).unwrap());
        }
        let found = used(&p, None);
        assert_eq!(found.len(), MAX_PROFILES);
        let mapped = slots(&p, None);
        assert_eq!(mapped.len(), MAX_PROFILES);
        assert_eq!(mapped["prof_255"].layer, 255);
    }
}
