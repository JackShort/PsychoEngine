//! Fixed-step and presented models share the same parent walk, local
//! placement, clip selection, root correction and layered animation controls.
use super::evaluator::Rig;
use super::{Animation, Visual};
use crate::{Entity, Presentation, Project};
use glam::{Mat4, Quat, Vec3};

#[derive(Clone, Debug)]
pub struct Anchor {
    pub controller: Option<String>,
    pub relative: Mat4,
    pub fallback: Mat4,
    pub visible: bool,
}

fn transform(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(s),
        Quat::from_array(q).normalize(),
        Vec3::from_array(t),
    )
}

impl Anchor {
    pub fn new(p: &Project, entity: &Entity) -> Result<Self, String> {
        let mut anchor = Self::resolve(entity, |id| p.by_id(id), |x, z| p.game.terrain().height(x, z))?;
        // What the cells of a streamed world share follows its root, which moves along with the frame origin.
        if anchor.controller.is_none() && crate::levels::stream::enabled(p) {
            let mut root = entity;
            while let Some(parent) = root.parent.as_deref().and_then(|id| p.by_id(id)) {
                root = parent;
            }
            anchor.controller = crate::levels::stream::shares(p, &root.id).then(|| root.id.clone());
        }
        Ok(anchor)
    }
    /// The same walk over any set of entities, for the trees of one cell.
    pub fn resolve<'a>(
        entity: &'a Entity,
        by_id: impl Fn(&str) -> Option<&'a Entity>,
        height: impl Fn(f32, f32) -> f32,
    ) -> Result<Self, String> {
        let mut relative = Mat4::IDENTITY;
        let mut controller = None;
        let mut ancestors = Vec::new();
        let mut visited = std::collections::BTreeSet::new();
        visited.insert(entity.id.as_str());
        let mut current = entity;
        loop {
            let c = &current.components;
            let breaks = c.visual.as_ref().is_some_and(Visual::breaks);
            if controller.is_none() && (c.driver.is_some() || c.body.is_some() || breaks) {
                controller = Some(current.id.clone());
            }
            let t = &c.transform;
            let mut pos = t.translation;
            if current.parent.is_none() {
                pos[1] += height(pos[0], pos[2]);
            }
            let local = transform(pos, t.rotation, t.scale);
            ancestors.push(local);
            let Some(parent) = current.parent.as_deref() else {
                break;
            };
            if !visited.insert(parent) {
                return Err(format!("visual parent cycle detected at {parent}"));
            }
            if controller.is_none() {
                relative = local * relative;
            }
            current = by_id(parent).ok_or("missing visual parent")?;
        }
        let fallback = ancestors.into_iter().rev().reduce(|a, b| a * b).unwrap();
        if !fallback.is_finite() || !relative.is_finite() {
            return Err("nonfinite model parent".into());
        }
        Ok(Self {
            controller,
            relative,
            fallback,
            visible: entity.components.visual.as_ref().is_none_or(|v| v.visible),
        })
    }
}

pub fn driven(p: &Presentation, relative: Mat4) -> Mat4 {
    transform(p.translation, p.rotation, p.scale) * relative
}
pub fn local(parent: Mat4, part: &Visual) -> Mat4 {
    parent * transform(part.translation, part.rotation, part.scale)
}
pub fn fit(local: Mat4, size: [f32; 3], correction: Option<&[f32; 16]>) -> Mat4 {
    local
        * Mat4::from_scale(Vec3::from_array(size))
        * correction.map_or(Mat4::IDENTITY, Mat4::from_cols_array)
}

/// An explicit clip can drive child rigs except when the primary model
/// owns a locomotion graph. A missing target uses that part's authored clip.
#[allow(clippy::too_many_arguments)]
pub fn select<'a>(
    rig: &Rig,
    state: &'a Presentation,
    direct: bool,
    driven: bool,
    primary: bool,
    part_clip: Option<usize>,
    part_looping: bool,
) -> (Option<usize>, Option<&'a Animation>, bool, bool) {
    let controls = direct
        && (primary
            || state
                .animation
                .as_ref()
                .is_none_or(|a| a.locomotion.is_none()));
    let mut missing = false;
    let selected = if let Some(name) = state
        .clip
        .as_ref()
        .filter(|_| controls && !rig.clips.is_empty())
    {
        let found = rig.clips.iter().position(|clip| &clip.name == name);
        missing = found.is_none();
        found.or(part_clip)
    } else if direct && driven && primary {
        None
    } else {
        part_clip
    };
    let animation = state.animation.as_ref().filter(|_| controls);
    let looping = animation
        .and_then(|a| a.locomotion.as_ref())
        .map_or(part_looping, |g| g.looping);
    (selected, animation, looping, missing)
}
