//! Attach local sources to the same interpolated poses used for drawing.
//! The project remains the authority for parent links. Rebuild mounts only
//! when a level changes. GPU assignments can then reuse stable source indices.
use art::{
    scene::{Manifest, Radiance, entity_matrix},
    *,
};
use serde_json::{Value, json};
use world::{Entity, Presentation, Project, State};

mod film;
mod published;
pub(crate) use film::Cue;

pub(crate) struct Mount {
    pub root: String,
    pub direct: bool,
    local: Mat4,
}
impl Mount {
    pub fn new(project: &Project, entity: &Entity) -> Self {
        let mut root = entity;
        while let Some(parent) = root.parent.as_ref().and_then(|id| project.by_id(id)) {
            root = parent
        }
        let direct = root.id == entity.id;
        let local = if direct {
            Mat4::IDENTITY
        } else {
            entity_matrix(project, root).inverse() * entity_matrix(project, entity)
        };
        Self {
            root: root.id.clone(),
            local,
            direct,
        }
    }
    pub fn model(&self, pose: &Presentation) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::from_array(pose.scale),
            Quat::from_array(pose.rotation),
            Vec3::from_array(pose.translation),
        ) * self.local
    }
}

struct Source {
    id: String,
    mount: Mount,
    light: world::Light,
    /// The light's profile layer and roll, and its matrix at rest for a
    /// lamp that never moves.
    profile: Option<(crate::light_profiles::Slot, f32, Mat4)>,
}
pub(crate) struct Lamps {
    sources: Vec<Source>,
    current: Vec<Radiance>,
    overridden: bool,
    film_names: Vec<String>,
    published: published::Published,
}
impl Lamps {
    pub fn new(p: &Project) -> Self {
        let slots = crate::light_profiles::slots(p);
        let sources = p
            .scene
            .entities
            .iter()
            .filter_map(|e| {
                let light = e.components.light.clone()?;
                let profile = light.profile.as_ref().and_then(|q| Some((*slots.get(&q.asset)?, q.roll, entity_matrix(p, e))));
                Some(Source {
                    id: e.id.clone(),
                    mount: Mount::new(p, e),
                    light,
                    profile,
                })
            })
            .collect();
        Self {
            sources,
            current: vec![],
            overridden: false,
            film_names: vec![],
            published: published::Published::new(p),
        }
    }
    pub fn sample(
        &mut self,
        manifest: &Manifest,
        state: &State,
        alpha: f32,
        overrides: Option<&[Radiance]>,
    ) -> &[Radiance] {
        self.overridden = overrides.is_some();
        self.current.clear();
        self.film_names.clear();
        self.published.clear();
        if let Some(lights) = overrides {
            self.current.extend_from_slice(lights);
            return &self.current;
        }
        self.current.extend_from_slice(&manifest.lights);
        for (index, (source, lamp)) in self.sources.iter().zip(self.current.iter_mut()).enumerate()
        {
            if let Some(pose) = state.presentation(&source.mount.root, alpha) {
                let changed = if source.mount.direct {
                    pose.light.as_ref()
                } else {
                    None
                };
                let light = changed.unwrap_or(&source.light);
                let m = source.mount.model(&pose);
                *lamp = Radiance::local(light, m);
                if let Some((slot, roll, _)) = source.profile {
                    lamp.profile(m, slot.layer, slot.projected, roll);
                }
                if !pose.visible {
                    lamp.color_watts[3] = 0.;
                }
            } else if let Some((slot, roll, rest)) = source.profile {
                lamp.profile(rest, slot.layer, slot.projected, roll);
            }
            if let Some(target) = manifest.switches.get(&index)
                && !state
                    .walker
                    .as_ref()
                    .is_some_and(|w| w.completed.contains(target))
            {
                lamp.color_watts[3] = 0.;
            }
        }
        &self.current
    }
    pub fn report(&self) -> Value {
        let mut list = vec![];
        for (i, l) in self.current.iter().enumerate() {
            let source = self.sources.get(i).filter(|_| !self.overridden);
            let spot = l.cone[0] > 0.;
            let mut v = json!({"id":source.map(|s|&s.id),"index":i,"root":source.map(|s|&s.mount.root),
                "position":&l.pos_radius[..3],"radius":l.pos_radius[3],"linearRgb":&l.color_watts[..3],
                "scattering":l.cone[1],"intensity":l.color_watts[3],"kind":if spot{"spot"}else{"point"},"override":self.overridden});
            if spot {
                v["direction"] = json!(&l.direction[..3]);
                v["inner"] = json!(l.cone[0].clamp(-1., 1.).acos().to_degrees());
                v["outer"] = json!(l.direction[3].clamp(-1., 1.).acos().to_degrees());
            }
            if let Some(id) = i.checked_sub(self.current.len() - self.published.added - self.film_names.len())
                .and_then(|j| self.film_names.get(j))
            {
                v["filmLight"] = json!(id);
            }
            self.published.annotate(i, &mut v);
            list.push(v)
        }
        Value::Array(list)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pose_carries_asset_axis_and_offset() {
        let light: world::Light = serde_json::from_value(
            json!({"lumens":200,"color":"#ffaa44","radius":12,"spot":{"inner":10,"outer":30}}),
        )
        .unwrap();
        let mount = Mount {
            root: "hero".into(),
            direct: false,
            local: tr(1., 2., 0.),
        };
        let pose = Presentation {
            translation: [1., 2., 3.],
            scale: [2.; 3],
            rotation: Quat::from_rotation_y(FRAC_PI_2).to_array(),
            ..Default::default()
        };
        let l = Radiance::local(&light, mount.model(&pose));
        assert!(Vec4::from_array(l.pos_radius).distance(vec4(1., 6., 1., 12.)) < 1e-5);
        assert!(Vec4::from_array(l.direction).distance(vec4(-1., 0., 0., (PI / 6.).cos())) < 1e-5);
        assert!(l.direction[3] < l.cone[0]);
        let legacy = json!({"pos_radius":[1,2,3,4],"color_watts":[1,1,1,10]});
        let l = serde_json::from_value::<Radiance>(legacy.clone()).unwrap();
        assert_eq!(
            json!(l),
            json!({"pos_radius":[1.,2.,3.,4.],"color_watts":[1.,1.,1.,10.]})
        );
        assert_eq!(std::mem::size_of::<Radiance>(), 64);
    }
}
