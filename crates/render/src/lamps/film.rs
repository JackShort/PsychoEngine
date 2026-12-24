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
        if self.overridden || self.rows.count(self.sources.len()) + self.cells.rows() != self.current.len() {
            return Err("invalid film light controls".into());
        }
        let mut seen_names = std::collections::HashSet::with_capacity(operations.len());
        let mut edited = std::collections::HashSet::new();
        for cue in operations {
            if !world::valid_id(cue.name()) || !seen_names.insert(cue.name()) {
                return Err("invalid or repeated film light".into());
            }
            match cue {
                Cue::Dim { source, dimmer, .. } => {
                    let index = match self.sources.iter().position(|v| &v.id == source) {
                        // One that waits for a row has no light to dim.
                        Some(i) if self.rows.of(i).is_none() => continue,
                        Some(i) => self.rows.of(i),
                        None => self.cells.index(source).map(|i| self.rows.count(self.sources.len()) + i),
                    };
                    // A cell that is not live has no lamp to dim.
                    if index.is_none() && self.cells.known() {
                        continue;
                    }
                    let index = index.ok_or("missing film dimmer target")?;
                    if index >= MAX_LAMPS || !edited.insert(index) || !(0.0..=1.).contains(dimmer) {
                        return Err("invalid or duplicate film dimmer".into());
                    }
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
                    if self.current.len() >= MAX_LAMPS
                        || position.iter().any(|v| !v.is_finite())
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
                        source: None,
                        profile: None,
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
    pub(crate) fn film_slots<'a>(&'a self, slots: &'a [u32]) -> impl Iterator<Item = &'a str> {
        let start = self.current.len() - self.film_names.len();
        self.film_names
            .iter()
            .enumerate()
            .filter_map(move |(i, id)| slots.contains(&((start + i) as u32)).then_some(id.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(count: usize) -> Lamps {
        let mut lamps = Lamps {
            sources: Vec::new(),
            rows: Default::default(),
            cells: Default::default(),
            current: Vec::new(),
            film_names: Vec::new(),
            overridden: false,
        };
        for i in 0..count {
            let light = serde_json::from_value(json!({
                "color": "#ffffff", "lumens": 60, "radius": 2
            }))
            .unwrap();
            let rest = Radiance::local(&light, Mat4::IDENTITY);
            lamps.current.push(rest);
            lamps.sources.push(Source {
                id: format!("lamp{i}"),
                mount: Mount {
                    root: "root".into(),
                    direct: true,
                    local: Mat4::IDENTITY,
                },
                light,
                rest,
                profile: None,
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
    fn a_dimmer_uses_no_slot_and_a_key_cannot_displace_the_last_source() {
        let last = MAX_LAMPS - 1;
        let mut lamps = setup(MAX_LAMPS);
        let original = lamps.current.clone();
        assert!(lamps.direct(&[key()]).is_err());
        assert_eq!(lamps.current, original);
        lamps
            .direct(&[Cue::Dim {
                id: "fade".into(),
                source: format!("lamp{last}"),
                dimmer: 0.25,
            }])
            .unwrap();
        assert_eq!(
            lamps.current[last].color_watts[3],
            original[last].color_watts[3] * 0.25
        );
        assert_eq!(lamps.current[..last], original[..last]);
        let all: Vec<u32> = (0..MAX_LAMPS as u32).collect();
        assert!(lamps.film_slots(&all).next().is_none());
    }

    #[test]
    fn fixture_identity_includes_the_last_slot() {
        let last = MAX_LAMPS - 1;
        let mut lamps = setup(last);
        lamps.direct(&[key()]).unwrap();
        assert_eq!(lamps.film_slots(&[last as u32]).next(), Some("key"));
        let earlier: Vec<u32> = (0..last as u32).collect();
        assert!(lamps.film_slots(&earlier).next().is_none());
        let fixture = lamps.current[last];
        assert_eq!(fixture.pos_radius, [1., 2., 3., 8.]);
        assert_eq!(fixture.color_watts[..3], [0.2, 0.6, 1.]);
        assert_eq!(fixture.cone[1], 0.5);
    }

    #[test]
    fn allows_many_film_dims_and_adds_and_unclamped_world_positions() {
        let mut lamps = setup(24);
        let original = lamps.current.clone();
        let mut ops = Vec::new();
        for i in 0..20 {
            ops.push(Cue::Dim {
                id: format!("dim{i}"),
                source: format!("lamp{i}"),
                dimmer: 0.5,
            });
        }
        for i in 0..12 {
            ops.push(Cue::Add {
                id: format!("add{i}"),
                position: [50_000. + i as f32, 25_000., -80_000.],
                linear_rgb: [1., 0.8, 0.6],
                lumens: 300.,
                radius: 10.,
                scattering: 0.,
                spot: None,
            });
        }
        let out = lamps.direct(&ops).unwrap();
        assert_eq!(out.len(), 24 + 12);
        for i in 0..20 {
            assert_eq!(out[i].color_watts[3], original[i].color_watts[3] * 0.5);
        }
        assert_eq!(out[24].pos_radius, [50_000., 25_000., -80_000., 10.]);
        // Non-finite positions are still rejected.
        let mut lamps2 = setup(1);
        let bad = Cue::Add {
            id: "nan".into(),
            position: [f32::NAN, 0., 0.],
            linear_rgb: [1., 1., 1.],
            lumens: 100.,
            radius: 5.,
            scattering: 0.,
            spot: None,
        };
        assert!(lamps2.direct(&[bad]).is_err());
    }
}
