//! The lights of a shot, from an offline film or a cutscene of the running game.
//! Keep scene lights and their atlas indices intact. Extra fixtures use
//! the normal proxy visibility path after the last gameplay light.
use super::*;

pub(crate) use world::sequence::lights::Cue;

impl Lamps {
    /// The same for a game, whose camera is at `view`. A game goes on without a light that has no
    /// room, and without a lamp to dim that isn't there.
    pub(crate) fn direct_live(&mut self, cues: &[Cue], view: &Mat4) -> Result<&[Radiance], String> {
        if cues.is_empty() || self.overridden {
            return Ok(&self.current);
        }
        let camera = view.inverse();
        for cue in cues {
            let Some(cue) = cue.clone().placed(|p| camera.transform_point3(Vec3::new(p.x, p.y, -p.z))) else { continue };
            match &cue {
                Cue::Dim { source, dimmer, .. } => {
                    if let Some(lamp) = self.dimmed(source).and_then(|i| self.current.get_mut(i)) {
                        lamp.color_watts[3] *= dimmer.clamp(0., 1.);
                    }
                }
                Cue::Add { .. } if self.current.len() >= MAX_LAMPS => {}
                Cue::Add { .. } => self.add(&cue)?,
            }
        }
        Ok(&self.current)
    }
    /// The row of a lamp of the scene, if it has one now.
    fn dimmed(&self, source: &str) -> Option<usize> {
        match self.sources.iter().position(|v| v.id == source) {
            Some(i) => self.rows.of(i),
            None => self.cells.index(source).map(|i| self.rows.count(self.sources.len()) + i),
        }
    }
    fn add(&mut self, cue: &Cue) -> Result<(), String> {
        let Cue::Add { id, position, camera_relative: false, linear_rgb, lumens, radius, scattering, spot, target: None } = cue else {
            return Err("a film light needs its place in the world".into());
        };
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
            flicker: None,
        };
        light.edit(Default::default())?;
        let pose = Mat4::from_translation(Vec3::from_array(*position));
        let mut radiance = Radiance::local(&light, pose);
        radiance.color_watts[..3].copy_from_slice(linear_rgb);
        self.current.push(radiance);
        self.film_names.push(id.clone());
        Ok(())
    }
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
            if !world::valid_id(cue.id()) || !seen_names.insert(cue.id()) {
                return Err("invalid or repeated film light".into());
            }
            match cue {
                Cue::Dim { source, dimmer, .. } => {
                    let index = self.dimmed(source);
                    // One that waits for a row has no light to dim.
                    if index.is_none() && self.sources.iter().any(|v| &v.id == source) {
                        continue;
                    }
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
                Cue::Add { .. } => self.add(cue)?,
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
            camera_relative: false,
            target: None,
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
    fn a_game_places_what_rides_on_its_camera_and_goes_on_without_the_rest() {
        let mut lamps = setup(2);
        let rest = lamps.current.clone();
        // To the right of a camera that looks along X is Z.
        let view = Mat4::look_to_rh(Vec3::new(1., 2., 3.), Vec3::X, Vec3::Y);
        let mut held = key();
        let Cue::Add { camera_relative, target, spot, .. } = &mut held else { unreachable!() };
        *camera_relative = true;
        *target = Some([4., 4., 9.]);
        *spot = Some(world::illumination::Spot { direction: [0., 0., -1.], inner: 10., outer: 20. });
        let dim = |source: &str| Cue::Dim { id: "fade".into(), source: source.into(), dimmer: 0.25 };
        // One points at its own place, and one dims a lamp that isn't there.
        let mut lost = key();
        let Cue::Add { target, spot, .. } = &mut lost else { unreachable!() };
        *target = Some([1., 2., 3.]);
        *spot = Some(world::illumination::Spot { direction: [0., 0., -1.], inner: 10., outer: 20. });
        let out = lamps.direct_live(&[held, lost, dim("lamp1"), dim("nothing")], &view).unwrap();
        assert_eq!(out.len(), 3);
        assert!(Vec3::from_slice(&out[2].pos_radius[..3]).distance(Vec3::splat(4.)) < 1e-5);
        assert!(Vec3::from_slice(&out[2].direction[..3]).distance(Vec3::Z) < 1e-5);
        assert_eq!((out[0], out[1].color_watts[3]), (rest[0], rest[1].color_watts[3] * 0.25));
        let mut full = setup(MAX_LAMPS);
        assert_eq!(full.direct_live(&[key()], &view).unwrap().len(), MAX_LAMPS);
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
                camera_relative: false,
                target: None,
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
            camera_relative: false,
            target: None,
            linear_rgb: [1., 1., 1.],
            lumens: 100.,
            radius: 5.,
            scattering: 0.,
            spot: None,
        };
        assert!(lamps2.direct(&[bad]).is_err());
    }
}
