//! Named terrain surface roles. Asset IDs persist while physical array
//! layers are allocated by each level's cooker.
use crate::{Project, Result, valid_id};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tile {
    pub material: String,
    pub meters: f32,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Cover {
    pub material: String,
    pub rects: Vec<[f32; 4]>,
    pub density: f32,
    pub height: [f32; 2],
    pub width: f32,
    pub seed: u32,
    pub path_clearance: f32,
    pub max_slope: f32,
    pub tint: String,
    pub min_elevation: f32,
    pub max_elevation: f32,
    /// A painted landscape layer to grow on. Without one, plants keep to
    /// unpainted ground.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
}
impl Default for Cover {
    fn default() -> Self {
        Self {
            material: String::new(),
            rects: vec![[0., 0., 1., 1.]],
            density: 1.,
            height: [0.12, 0.34],
            width: 1.6,
            seed: 1,
            path_clearance: 1.,
            max_slope: 42.,
            tint: "#ffffff".into(),
            min_elevation: -512.,
            max_elevation: 512.,
            layer: None,
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Surfaces {
    pub ground: Tile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trail: Option<Tile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation: Option<Tile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rock: Option<Tile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shore: Option<Tile>,
    #[serde(default)]
    pub cover: Vec<Cover>,
}
impl Surfaces {
    pub fn tiles(&self) -> [Option<&Tile>; 5] {
        [
            Some(&self.ground),
            self.trail.as_ref(),
            self.variation.as_ref(),
            self.rock.as_ref(),
            self.shore.as_ref(),
        ]
    }
    pub fn users(&self, id: &str) -> Vec<String> {
        let mut uses = vec![];
        for (key, tile) in ["ground", "trail", "variation", "rock", "shore"]
            .into_iter()
            .zip(self.tiles())
        {
            if tile.is_some_and(|t| t.material == id) {
                uses.push(format!("terrain.{key}"))
            }
        }
        for (i, c) in self.cover.iter().enumerate() {
            if c.material == id {
                uses.push(format!("terrain.cover.{i}"))
            }
        }
        uses
    }
    pub fn validate(&self) -> Result<()> {
        for t in self.tiles().into_iter().flatten() {
            if !valid_id(&t.material) || !(0.05..=500.).contains(&t.meters) {
                return Err("Supply a surface asset and repeat size of 0.05..500 meters".into());
            }
        }
        if self.cover.len() > 3 || self.cover.iter().map(|c| c.density).sum::<f32>() > 8. {
            return Err("Use up to three cover species and a combined density of at most 8 per square metre".into());
        }
        for c in &self.cover {
            if !valid_id(&c.material)
                || !crate::valid_color(&c.tint)
                || c.rects.is_empty()
                || c.rects.len() > 64
                || c.rects.iter().any(|r| {
                    r.iter().any(|v| !(0.0..=1.).contains(v)) || r[0] >= r[2] || r[1] >= r[3]
                })
            {
                return Err(
                    "Cover needs an atlas material, tint and 1..64 ordered UV rectangles".into(),
                );
            }
            if !(0.0..=8.).contains(&c.density)
                || !(0.01..=4.).contains(&c.height[0])
                || !(c.height[0]..=4.).contains(&c.height[1])
                || !(0.05..=5.).contains(&c.width)
                || !(0.0..=16.).contains(&c.path_clearance)
                || !(0.0..=90.).contains(&c.max_slope)
                || !(-4000.0..=4000.).contains(&c.min_elevation)
                || !(c.min_elevation..=4000.).contains(&c.max_elevation)
            {
                return Err("Check cover density, height range, relative width, slope, path clearance or elevation".into());
            }
        }
        Ok(())
    }
    pub fn check_assets(&self, p: &Project) -> Result<()> {
        for t in self.tiles().into_iter().flatten() {
            let id = &t.material;
            let is_surface = p.assets.get(id).is_some_and(|a| a.format == "surface");
            let is_material = crate::materials::resolve(p, id).is_some();
            if !is_surface && !is_material {
                return Err(format!("Missing terrain surface {id}"));
            }
        }
        for c in &self.cover {
            let id = &c.material;
            if let Some(asset) = p.assets.get(id).filter(|a| a.format == "surface") {
                let flags = &asset.settings["flags"];
                if flags.as_u64().is_some_and(|v| v & 1 == 0) {
                    return Err(format!(
                        "Cover {} needs an alpha cutout surface",
                        c.material
                    ));
                }
            } else if let Some(resolved) = crate::materials::resolve(p, id) {
                if resolved.blend != crate::materials::BlendMode::Masked {
                    return Err(format!(
                        "Cover {} needs an alpha cutout surface or Masked material",
                        c.material
                    ));
                }
            } else {
                return Err(format!("Missing terrain surface {id}"));
            }
        }
        Ok(())
    }
}
impl crate::Terrain {
    /// Where the ground names an asset: its surfaces and painted layers.
    pub fn users(&self, id: &str) -> Vec<String> {
        let mut uses = self.surfaces.as_ref().map(|s| s.users(id)).unwrap_or_default();
        for l in self.landscape.iter().flat_map(|l| &l.layers) {
            if l.material == id {
                uses.push(format!("terrain.landscape.{}", l.id))
            }
        }
        uses
    }
    pub fn check_assets(&self, p: &Project) -> Result<()> {
        if let Some(s) = &self.surfaces {
            s.check_assets(p)?;
            for c in &s.cover {
                if let Some(id) = &c.layer
                    && !self.landscape.iter().flat_map(|l| &l.layers).any(|l| l.id == *id)
                {
                    return Err(format!("Cover names the missing landscape layer {id}"));
                }
            }
        }
        for l in self.landscape.iter().flat_map(|l| &l.layers) {
            if !p.assets.get(&l.material).is_some_and(|a| a.format == "surface") {
                return Err(format!("Missing terrain surface {}", l.material));
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_roles_and_bounded_cover() {
        let mut s: Surfaces = serde_json::from_value(serde_json::json!({
     "ground":{"material":"deep","meters":3},"shore":{"material":"sand","meters":8},
     "cover":[{"material":"reeds","density":5.0,"height":[0.1,0.3]}]}))
        .unwrap();
        s.validate().unwrap();
        assert_eq!(s.users("sand"), ["terrain.shore"]);
        assert_eq!(s.users("reeds"), ["terrain.cover.0"]);
        assert!(
            s.check_assets(&crate::fixtures::example())
                .unwrap_err()
                .contains("deep")
        );
        s.cover.push(s.cover[0].clone());
        assert!(s.validate().is_err());
        s.cover[1].density = 1.;
        s.cover[1].rects[0][0] = 1.;
        assert!(s.validate().is_err());
    }
}
