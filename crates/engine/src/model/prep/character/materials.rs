//! Cook the same material into both LODs without altering the body. Texture
//! references resolve through project assets and participate in source pins.
use super::*;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Paint {
    pub surface: Option<String>,
    surface_digest: Option<String>,
    color: Option<String>,
    roughness: Option<f32>,
    metallic: Option<f32>,
    wetness: Option<f32>,
    repeat: Option<f32>,
    glow: Option<[f32; 3]>,
}
impl Paint {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.surface.is_some() || self.surface_digest.is_none(),
            "surfaceDigest requires surface"
        );
        if let Some(name) = &self.surface {
            id(name)?;
        }
        ensure!(
            self.color.as_deref().is_none_or(world::valid_color),
            "invalid region color. Use #RRGGBB"
        );
        ensure!(
            self.glow
                .is_none_or(|rgb| rgb.iter().all(|v| (0.0..=4096.).contains(v))),
            "region glow must be linear RGB in 0..4096"
        );
        ensure!(
            [self.roughness, self.metallic, self.wetness]
                .into_iter()
                .flatten()
                .all(|v| (0.0..=1.).contains(&v)),
            "region roughness, metallic and wetness must be in 0..1"
        );
        ensure!(
            self.repeat.is_none_or(|s| s > 0. && s <= 4096.),
            "region repeat must be positive and at most 4096"
        );
        Ok(())
    }
    pub fn apply<'a>(
        &mut self,
        root: &DiskPath,
        p: &Project,
        maps: &mut Vec<Vec<u8>>,
        items: impl Iterator<Item = &'a mut RawPiece>,
        budget: &mut usize,
    ) -> Result<()> {
        self.validate()?;
        let tile = if let Some(name) = &self.surface {
            let asset = p
                .assets
                .get(name)
                .with_context(|| format!("unknown region surface {name}"))?;
            ensure!(
                self.surface_digest
                    .as_ref()
                    .is_none_or(|v| *v == asset.digest),
                "surface {name} has changed. Supply a new material to accept the replacement"
            );
            *budget = budget
                .checked_sub(asset.bytes)
                .context("surface reads exceed assembly input budget")?;
            let (bytes, flags) = replace::surface_bytes(root, asset, 0, None, true)?;
            let average = pixels::Maps::read(std::slice::from_ref(&bytes), 64)?.average(0);
            let i = maps.iter().position(|m| *m == bytes).unwrap_or_else(|| {
                maps.push(bytes);
                maps.len() - 1
            });
            self.surface_digest = Some(asset.digest.clone());
            Some((i as u32, flags, average))
        } else {
            None
        };
        let color = self
            .color
            .as_ref()
            .map(|c| art::linear(art::to_rgb(c)).to_array());
        for item in items {
            let mat = &mut item.material;
            if let Some((index, flags, average)) = tile {
                mat.texture = Some(index);
                mat.average = average;
                mat.metallic = 1.;
                mat.roughness = 1.;
                mat.cutoff = if flags & material::ALPHA != 0 {
                    0.5
                } else {
                    0.
                };
                mat.blend = false;
            }
            if let Some(rgb) = color {
                mat.color[..3].copy_from_slice(&rgb);
            }
            if let Some(v) = self.roughness {
                mat.roughness = v;
            }
            if let Some(v) = self.metallic {
                mat.metallic = v;
            }
            if let Some(v) = self.wetness {
                mat.wetness = v;
            }
            if let Some(v) = self.repeat {
                mat.repeat = v;
            }
            if let Some(v) = self.glow {
                mat.glow = v;
            }
        }
        Ok(())
    }
}
