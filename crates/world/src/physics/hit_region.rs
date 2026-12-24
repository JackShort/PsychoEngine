//! Gameplay-accessible animated hit regions attached to skeletal rig bones
//! (or actor roots when an actor has no pose binding). Evaluated deterministically
//! at 60 Hz against the same CPU skeletal pose evaluator used by presentation.
use super::*;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Most actors with hit-region links in one world.
pub const MAX_HIT_REGION_LINKS: usize = 4096;
/// Most hit regions attached to one actor.
pub const MAX_REGIONS_PER_LINK: usize = 1024;
/// Maximum UTF-8 byte length of a rig bone/node name.
pub(super) const MAX_BONE_LEN: usize = 512;
const MAX_OFFSET: f32 = 1000.;

fn default_layer() -> u32 {
    1
}

/// Validates a non-empty rig node/bone name (up to 512 bytes, not whitespace-only).
pub(super) fn valid_bone_name(s: &str) -> bool {
    (1..=MAX_BONE_LEN).contains(&s.len()) && !s.trim().is_empty()
}

/// Maps one actor's animated bones (or root) to gameplay hit volumes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Link {
    pub actor: String,
    #[serde(default = "default_layer")]
    pub layer: u32,
    #[serde(default)]
    pub replace_body: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    pub regions: Vec<Region>,
}

/// One primitive hit volume mounted in a bone's local frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Region {
    pub name: String,
    pub bone: String,
    pub shape: Shape,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default = "identity")]
    pub rotation: [f32; 4],
    /// Size the offset and shape with the actor's scale. Both are otherwise
    /// world metres at any scale.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inherit_scale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
}

/// World-space transform of a single evaluated rig bone or socket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoneTransform {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub matrix: [f32; 16],
    pub visible: bool,
    pub socket: bool,
}

/// One hit region evaluated in current world space at a specific tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PosedHitRegion {
    pub name: String,
    pub bone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    pub layer: u32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub shape: Shape,
}

/// Evaluated world-space hit regions for one active actor at a single tick.
#[derive(Clone, Debug)]
pub struct ActorRegions {
    pub actor: String,
    pub replace_body: bool,
    pub regions: Arc<Vec<PosedHitRegion>>,
}

impl Region {
    pub fn validate(&self) -> Result<()> {
        if !valid_surface(&self.name) {
            return Err(format!(
                "invalid hit region name {:?} (expected 1–64 ASCII alphanumeric, '-', '_' or '.' characters starting with alphanumeric)",
                self.name
            ));
        }
        if !valid_bone_name(&self.bone) {
            return Err(format!(
                "region {:?}: bone name must be non-empty and at most {MAX_BONE_LEN} bytes",
                self.name
            ));
        }
        if !matches!(
            self.shape,
            Shape::Sphere { .. }
                | Shape::Capsule { .. }
                | Shape::Box { .. }
                | Shape::Cylinder { .. }
        ) {
            return Err(format!(
                "region {:?}: hit region shape must be sphere, capsule, box or cylinder",
                self.name
            ));
        }
        self.shape
            .validate()
            .map_err(|e| format!("region {:?}: {e}", self.name))?;
        if !bounded(self.offset, MAX_OFFSET) {
            return Err(format!(
                "region {:?}: offset must be finite and within ±{MAX_OFFSET} m",
                self.name
            ));
        }
        if !valid_rotation(self.rotation) {
            return Err(format!(
                "region {:?}: rotation must be a unit XYZW quaternion",
                self.name
            ));
        }
        if let Some(s) = &self.surface
            && !valid_surface(s)
        {
            return Err(format!(
                "region {:?}: invalid surface identifier {s:?}",
                self.name
            ));
        }
        if self.layer == Some(0) {
            return Err(format!(
                "region {:?}: layer override must be nonzero",
                self.name
            ));
        }
        Ok(())
    }
}

impl Link {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.actor) {
            return Err(format!(
                "hitRegions: invalid actor identifier {:?}",
                self.actor
            ));
        }
        let fail = |e: String| format!("hitRegions.{}: {e}", self.actor);
        if self.layer == 0 {
            return Err(fail("layer must be nonzero".into()));
        }
        if let Some(s) = &self.surface
            && !valid_surface(s)
        {
            return Err(fail(format!("invalid surface identifier {s:?}")));
        }
        if !(1..=MAX_REGIONS_PER_LINK).contains(&self.regions.len()) {
            return Err(fail(format!(
                "expected 1–{MAX_REGIONS_PER_LINK} hit regions, got {}",
                self.regions.len()
            )));
        }
        let mut names = BTreeSet::new();
        for region in &self.regions {
            region.validate().map_err(&fail)?;
            if !names.insert(region.name.as_str()) {
                return Err(fail(format!(
                    "duplicate hit region name {:?}",
                    region.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn validate_planar(&self, plane: Plane) -> Result<()> {
        for region in &self.regions {
            if region.shape.solid() {
                return Err(format!(
                    "hitRegions.{}.{}: planar {:?} physics supports sphere, box and capsule hit regions",
                    self.actor, region.name, plane
                ));
            }
        }
        Ok(())
    }
}

/// Normalize signed zeros on all floating-point fields of a hit-region link
/// so serialized checkpoints and hashes are canonical.
pub(super) fn canonicalize(link: &mut Link) {
    for region in &mut link.regions {
        region.offset = region.offset.map(zero);
        region.rotation = region.rotation.map(zero);
        match &mut region.shape {
            Shape::Capsule { half_height, .. } => *half_height = zero(*half_height),
            Shape::Cylinder { center, axis, .. } => {
                *center = center.map(zero);
                *axis = axis.map(zero);
            }
            _ => {}
        }
    }
}
