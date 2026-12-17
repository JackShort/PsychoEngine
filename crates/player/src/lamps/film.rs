//! Only the offline camera can supply these bounded, resolved operations.
//! Keep scene lights and their atlas indices intact. Extra fixtures use
//! the normal proxy visibility path after the last gameplay light.
use super::*;

#[derive(serde::Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Cue {
    Dim {
        id: String,
        source: String,
        dimmer: f32,
    },
    Add {
        id: String,
        position: [f32; 3],
        linear_rgb: [f32; 3],
        lumens: f32,
        radius: f32,
        scattering: f32,
        spot: Option<world::illumination::Spot>,
    },
}

impl Cue {
    fn name(&self) -> &str {
        match self {
            Self::Dim { id, .. } | Self::Add { id, .. } => id,
        }
    }
}

impl Lamps {
    pub(crate) fn direct(&mut self, operations: &[Cue]) -> Result<&[Radiance], String> {
        if operations.is_empty() {
            return Ok(&self.current);
        }
        if operations.len() > 8 || self.overridden || self.sources.len() != self.current.len() {
            return Err("invalid film light controls".into());
        }
        let mut edited = 0u64;
        for (i, cue) in operations.iter().enumerate() {
            if !world::valid_id(cue.name())
                || operations[..i].iter().any(|v| v.name() == cue.name())
            {
                return Err("invalid or repeated film light".into());
            }
            match cue {
                Cue::Dim { source, dimmer, .. } => {
                    let index = self
                        .sources
                        .iter()
                        .position(|v| &v.id == source)
                        .ok_or("missing film dimmer target")?;
                    if index >= 64 || edited & (1 << index) != 0 || !(0.0..=1.).contains(dimmer) {
                        return Err("invalid or duplicate film dimmer".into());
                    }
                    edited |= 1 << index;
                    self.current[index].color_watts[3] *= *dimmer;
                }
                Cue::Add {
                    id,
                    position,
                    linear_rgb,
                    lumens,
                    radius,
                    scattering,
                    spot,
                } => {
                    if self.current.len() >= 64
                        || position.iter().any(|v| !(-10000.0..=10000.).contains(v))
                        || linear_rgb.iter().any(|v| !(0.0..=1.).contains(v))
                    {
                        return Err("invalid film light or renderer capacity exceeded".into());
                    }
                    let mut light = world::Light {
                        color: "#ffffff".into(),
                        lumens: *lumens,
                        radius: *radius,
                        scattering: Some(*scattering),
                        spot: spot.clone(),
                        shadow: None,
                        when_complete: None,
                        emissive: None,
                    };
                    light.edit(Default::default())?;
                    let pose = Mat4::from_translation(Vec3::from_array(*position));
                    let mut radiance = Radiance::local(&light, pose);
                    radiance.color_watts[..3].copy_from_slice(linear_rgb);
                    self.current.push(radiance);
                    self.film_names.push(id.clone());
                }
            }
        }
        Ok(&self.current)
    }
}

impl Lamps {
    /// Map GPU slots only for the additions at the end of the current list.
    /// Existing scene lights keep their original precedence and diagnostics.
    pub(crate) fn film_slots(&self, mask: u64) -> impl Iterator<Item = &str> {
        let start = self.current.len() - self.published.added - self.film_names.len();
        self.film_names
            .iter()
            .enumerate()
            .filter_map(move |(i, id)| (mask & (1u64 << (start + i)) != 0).then_some(id.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(count: usize) -> Lamps {
        let mut lamps = Lamps {
            sources: Vec::new(),
            current: Vec::new(),
            film_names: Vec::new(),
            published: Default::default(),
            overridden: false,
        };
        for i in 0..count {
            let light = serde_json::from_value(json!({
                "color": "#ffffff", "lumens": 60, "radius": 2
            }))
            .unwrap();
            lamps.current.push(Radiance::local(&light, Mat4::IDENTITY));
            lamps.sources.push(Source {
                id: format!("lamp{i}"),
                mount: Mount {
                    root: "root".into(),
                    direct: true,
                    local: Mat4::IDENTITY,
                },
                light,
            });
        }
        lamps
    }

    fn key() -> Cue {
        Cue::Add {
            id: "key".into(),
            position: [1., 2., 3.],
            linear_rgb: [0.2, 0.6, 1.],
            radius: 8.,
            lumens: 100.,
            spot: None,
            scattering: 0.5,
        }
    }

    #[test]
    fn a_dimmer_uses_no_slot_and_a_key_cannot_displace_source_64() {
        let mut lamps = setup(64);
        let original = lamps.current.clone();
        assert!(lamps.direct(&[key()]).is_err());
        assert_eq!(lamps.current, original);
        lamps
            .direct(&[Cue::Dim {
                id: "fade".into(),
                source: "lamp63".into(),
                dimmer: 0.25,
            }])
            .unwrap();
        assert_eq!(
            lamps.current[63].color_watts[3],
            original[63].color_watts[3] * 0.25
        );
        assert_eq!(lamps.current[..63], original[..63]);
        assert!(lamps.film_slots(u64::MAX).next().is_none());
    }

    #[test]
    fn fixture_identity_includes_the_last_slot() {
        let mut lamps = setup(63);
        lamps.direct(&[key()]).unwrap();
        assert_eq!(lamps.film_slots(1 << 63).next(), Some("key"));
        assert!(lamps.film_slots((1 << 63) - 1).next().is_none());
        let fixture = lamps.current[63];
        assert_eq!(fixture.pos_radius, [1., 2., 3., 8.]);
        assert_eq!(fixture.color_watts[..3], [0.2, 0.6, 1.]);
        assert_eq!(fixture.cone[1], 0.5);
    }
}
