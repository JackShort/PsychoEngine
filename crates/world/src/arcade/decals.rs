//! Deterministic runtime decals stored inside `Arcade` and streamed to the
//! renderer's projected decal buffer after static scene decals.
use crate::{Result, valid_id};
use glam::Quat;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum concurrent runtime decals retained in `Arcade`. Exceeding this
/// evicts the oldest decal deterministically by `(born_tick, serial)`.
pub const MAX_RUNTIME_DECALS: usize = 2048;
/// Maximum decal mutation operations (`clear`, `remove`, `spawn`, `set`) per tick.
pub const MAX_DECAL_OPS_PER_TICK: usize = 4096;

fn unit_quat() -> [f32; 4] {
    [0., 0., 0., 1.]
}
fn is_unit_quat(q: &[f32; 4]) -> bool {
    *q == [0., 0., 0., 1.]
}
fn default_color() -> [f32; 3] {
    [1., 1., 1.]
}
fn default_opacity() -> f32 {
    1.
}
fn is_one(v: &f32) -> bool {
    *v == 1.
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_false(b: &bool) -> bool {
    !*b
}
fn valid_bone_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128
}
fn default_shape() -> String {
    "box".into()
}
fn is_box_shape(s: &str) -> bool {
    s == "box"
}
fn default_edge() -> f32 {
    0.1
}
fn default_normal() -> f32 {
    1.
}

fn valid_decal_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
}

fn normalize_quat(raw: [f32; 4]) -> Result<[f32; 4]> {
    let q = Quat::from_array(raw);
    if !q.is_finite() || q.length_squared() < 1e-6 {
        return Err("decals: degenerate rotation quaternion".into());
    }
    Ok(q.normalize().to_array())
}

fn deserialize_decal_color<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<[f32; 3], D::Error> {
    super::deserialize_tint(d)?
        .ok_or_else(|| serde::de::Error::custom("decal color must be #RRGGBB or [r, g, b]"))
}

/// Authoritative runtime decal state persisted in `Arcade` and snapshots.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeDecal {
    pub translation: [f32; 3],
    #[serde(default = "unit_quat", skip_serializing_if = "is_unit_quat")]
    pub rotation: [f32; 4],
    pub size: [f32; 3],
    pub color: [f32; 3],
    #[serde(default = "default_opacity", skip_serializing_if = "is_one")]
    pub opacity: f32,
    #[serde(default = "default_shape", skip_serializing_if = "is_box_shape")]
    pub shape: String,
    #[serde(default = "default_edge")]
    pub edge: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(default = "default_normal", skip_serializing_if = "is_one")]
    pub normal: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub emission: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    /// Optional animated rig bone or socket name on `attach` (1–128 bytes).
    /// Requires `attach` to be set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    /// When true, restrict projection strictly to fragments belonging to `attach`.
    /// Requires `attach` to be set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub target_only: bool,
    /// When true, project in the attached mesh's undeformed bind/local vertex space
    /// so decals deform across skinned joints. Implies `targetOnly` and requires `attach`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_space: bool,
    pub born_tick: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_ticks: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_ticks: Option<u32>,
    pub serial: u32,
}

crate::refill!(RuntimeDecal {
    translation, rotation, size, color, opacity, shape, edge, roughness, metallic, normal, emission,
    texture, emissive, attach, bone, target_only, local_space, born_tick, ttl_ticks, fade_ticks, serial,
});

impl RuntimeDecal {
    pub fn validate(&self) -> Result<()> {
        let ok = |a: &[f32], lo: f32, hi: f32| a.iter().all(|v| (lo..=hi).contains(v));
        if !ok(&self.translation, -100_000., 100_000.) {
            return Err("decals: translation out of bounds (±100000 m)".into());
        }
        let q = Quat::from_array(self.rotation);
        if !q.is_finite() || !(0.999..=1.001).contains(&q.length_squared()) {
            return Err("decals: rotation must be a unit quaternion".into());
        }
        if !ok(&self.size, 0.01, 64.) {
            return Err("decals: size axes must be within 0.01..=64 m".into());
        }
        if !ok(&self.color, 0., 1.) {
            return Err("decals: color channels must be finite within 0..=1".into());
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err("decals: opacity must be within 0..=1".into());
        }
        if !matches!(self.shape.as_str(), "box" | "disc") {
            return Err("decals: shape must be 'box' or 'disc'".into());
        }
        if !(0.0..=1.0).contains(&self.edge) {
            return Err("decals: edge must be within 0..=1".into());
        }
        if self.roughness.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
            return Err("decals: roughness must be within 0..=1".into());
        }
        if self.metallic.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
            return Err("decals: metallic must be within 0..=1".into());
        }
        if !(0.0..=2.0).contains(&self.normal) {
            return Err("decals: normal strength must be within 0..=2".into());
        }
        if !(0.0..=128.0).contains(&self.emission) {
            return Err("decals: emission must be within 0..=128".into());
        }
        if self.texture.as_deref().is_some_and(|s| !valid_id(s)) {
            return Err("decals: invalid texture surface ID".into());
        }
        if self.emissive.as_deref().is_some_and(|s| !valid_id(s)) {
            return Err("decals: invalid emissive surface ID".into());
        }
        if self.attach.as_deref().is_some_and(|s| !valid_id(s)) {
            return Err("decals: invalid attach actor ID".into());
        }
        if let Some(bone) = &self.bone {
            if self.attach.is_none() {
                return Err("decals: bone requires attach".into());
            }
            if !valid_bone_name(bone) {
                return Err("decals: bone name must be 1..=128 bytes".into());
            }
        }
        if (self.target_only || self.local_space) && self.attach.is_none() {
            return Err("decals: targetOnly and localSpace require attach".into());
        }
        if self.ttl_ticks == Some(0) {
            return Err("decals: ttlTicks must be at least 1".into());
        }
        Ok(())
    }
}

/// Deterministic container of active runtime decals on `Arcade`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RuntimeDecals {
    /// A footstep or an expiring scorch copies only the blocks it changes.
    /// Snapshots still serialize as one map in ascending ID order.
    #[serde(skip_serializing_if = "crate::Blocks::is_empty")]
    pub items: crate::Blocks<RuntimeDecal>,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub serial: u32,
}

impl RuntimeDecals {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.serial == 0
    }
    pub fn validate(&self) -> Result<()> {
        if self.items.len() > MAX_RUNTIME_DECALS {
            return Err(format!(
                "decals: exceeds maximum runtime capacity ({MAX_RUNTIME_DECALS})"
            ));
        }
        for (id, decal) in &self.items {
            if !valid_decal_id(id) {
                return Err(format!("decals: invalid decal id {id:?}"));
            }
            decal.validate()?;
        }
        Ok(())
    }
    /// Remove decals whose `ttl_ticks` has elapsed (`tick >= born_tick + ttl_ticks`).
    pub fn expire(&mut self, tick: u32) {
        // Keep the snapshot shared until at least one mark actually expires.
        let expired = |d: &RuntimeDecal| d.ttl_ticks.is_some_and(|ttl| tick >= d.born_tick.saturating_add(ttl));
        let gone: Vec<_> = self.items.iter().filter(|(_, decal)| expired(decal)).map(|(id, _)| id.clone()).collect();
        if !gone.is_empty() && gone.len() == self.items.len() {
            self.items.clear();
        } else {
            for id in gone {
                self.items.remove(&id);
            }
        }
    }
    /// Rebase unattached world-space runtime decals during open-world origin shifts.
    pub(crate) fn shift(&mut self, delta: [f32; 3]) {
        for decal in self.items.values_mut() {
            if decal.attach.is_none() {
                for i in 0..3 {
                    decal.translation[i] += delta[i];
                }
            }
        }
    }
    pub(crate) fn apply(
        &mut self,
        changes: DecalChanges,
        tick: u32,
        has_actor: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let ops = usize::from(changes.clear)
            + changes.remove.len()
            + changes.spawn.len()
            + changes.set.len();
        if ops > MAX_DECAL_OPS_PER_TICK {
            return Err(format!(
                "decals: at most {MAX_DECAL_OPS_PER_TICK} decal operations per tick (got {ops})"
            ));
        }
        if changes.clear {
            self.items.clear();
        }
        for id in changes.remove {
            if !valid_decal_id(&id) {
                return Err(format!("decals.remove: invalid id {id:?}"));
            }
            self.items.remove(&id);
        }
        for spec in changes.spawn {
            let id = match spec.id {
                Some(id) => {
                    if !valid_decal_id(&id) {
                        return Err(format!("decals.spawn: invalid id {id:?}"));
                    }
                    id
                }
                None => loop {
                    let candidate = format!("_d{}", self.serial);
                    if !self.items.contains_key(&candidate) {
                        break candidate;
                    }
                    self.serial = self
                        .serial
                        .checked_add(1)
                        .ok_or("decals: serial counter exhausted")?;
                },
            };
            let serial = self.serial;
            self.serial = self
                .serial
                .checked_add(1)
                .ok_or("decals: serial counter exhausted")?;
            if let Some(actor) = &spec.attach {
                if !has_actor(actor) {
                    return Err(format!("decals.{id}: unknown attach actor {actor}"));
                }
            }
            let decal = RuntimeDecal {
                translation: spec.translation,
                rotation: normalize_quat(spec.rotation)?,
                size: spec.size,
                color: spec.color,
                opacity: spec.opacity,
                shape: spec.shape,
                edge: spec.edge,
                roughness: spec.roughness,
                metallic: spec.metallic,
                normal: spec.normal,
                emission: spec.emission,
                texture: spec.texture,
                emissive: spec.emissive,
                attach: spec.attach,
                bone: spec.bone,
                target_only: spec.target_only,
                local_space: spec.local_space,
                born_tick: tick,
                ttl_ticks: spec.ttl_ticks,
                fade_ticks: spec.fade_ticks,
                serial,
            };
            decal
                .validate()
                .map_err(|e| format!("decals.{id}: {e}"))?;
            self.items.insert(id, decal);
            while self.items.len() > MAX_RUNTIME_DECALS {
                let oldest = self
                    .items
                    .iter()
                    .min_by_key(|(_, d)| (d.born_tick, d.serial))
                    .map(|(k, _)| k.clone());
                if let Some(key) = oldest {
                    self.items.remove(&key);
                } else {
                    break;
                }
            }
        }
        for (id, patch) in changes.set {
            let decal = self
                .items
                .get_mut(&id)
                .ok_or_else(|| format!("decals.set.{id}: unknown runtime decal"))?;
            if let Some(v) = patch.translation {
                decal.translation = v;
            }
            if let Some(v) = patch.rotation {
                decal.rotation = normalize_quat(v)?;
            }
            if let Some(v) = patch.size {
                decal.size = v;
            }
            if let Some(v) = patch.color {
                decal.color = v;
            }
            if let Some(v) = patch.opacity {
                decal.opacity = v;
            }
            if let Some(v) = patch.shape {
                decal.shape = v;
            }
            if let Some(v) = patch.edge {
                decal.edge = v;
            }
            if let Some(v) = patch.roughness {
                decal.roughness = v;
            }
            if let Some(v) = patch.metallic {
                decal.metallic = v;
            }
            if let Some(v) = patch.normal {
                decal.normal = v;
            }
            if let Some(v) = patch.emission {
                decal.emission = v;
            }
            if let Some(v) = patch.texture {
                decal.texture = v;
            }
            if let Some(v) = patch.emissive {
                decal.emissive = v;
            }
            if let Some(v) = patch.attach {
                if let Some(actor) = &v {
                    if !has_actor(actor) {
                        return Err(format!("decals.set.{id}: unknown attach actor {actor}"));
                    }
                }
                decal.attach = v;
            }
            if let Some(v) = patch.bone {
                decal.bone = v;
            }
            if let Some(v) = patch.target_only {
                decal.target_only = v;
            }
            if let Some(v) = patch.local_space {
                decal.local_space = v;
            }
            if let Some(v) = patch.ttl_ticks {
                decal.ttl_ticks = v;
            }
            if let Some(v) = patch.fade_ticks {
                decal.fade_ticks = v;
            }
            decal
                .validate()
                .map_err(|e| format!("decals.set.{id}: {e}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DecalChanges {
    pub clear: bool,
    pub remove: Vec<String>,
    pub spawn: Vec<RuntimeDecalSpec>,
    pub set: BTreeMap<String, RuntimeDecalPatch>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RuntimeDecalSpec {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "unit_quat")]
    pub rotation: [f32; 4],
    pub size: [f32; 3],
    #[serde(
        default = "default_color",
        deserialize_with = "deserialize_decal_color"
    )]
    pub color: [f32; 3],
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default = "default_shape")]
    pub shape: String,
    #[serde(default = "default_edge")]
    pub edge: f32,
    #[serde(default)]
    pub roughness: Option<f32>,
    #[serde(default)]
    pub metallic: Option<f32>,
    #[serde(default = "default_normal")]
    pub normal: f32,
    #[serde(default)]
    pub emission: f32,
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(default)]
    pub emissive: Option<String>,
    #[serde(default)]
    pub attach: Option<String>,
    #[serde(default)]
    pub bone: Option<String>,
    #[serde(default)]
    pub target_only: bool,
    #[serde(default)]
    pub local_space: bool,
    #[serde(default)]
    pub ttl_ticks: Option<u32>,
    #[serde(default)]
    pub fade_ticks: Option<u32>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RuntimeDecalPatch {
    pub translation: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub size: Option<[f32; 3]>,
    #[serde(default, deserialize_with = "super::deserialize_tint")]
    pub color: Option<[f32; 3]>,
    pub opacity: Option<f32>,
    pub shape: Option<String>,
    pub edge: Option<f32>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub roughness: Option<Option<f32>>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub metallic: Option<Option<f32>>,
    pub normal: Option<f32>,
    pub emission: Option<f32>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub texture: Option<Option<String>>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub emissive: Option<Option<String>>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub attach: Option<Option<String>>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub bone: Option<Option<String>>,
    pub target_only: Option<bool>,
    pub local_space: Option<bool>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub ttl_ticks: Option<Option<u32>>,
    #[serde(default, deserialize_with = "super::deserialize_nullable")]
    pub fade_ticks: Option<Option<u32>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_decals_expire_across_blocks_without_changing_previous_ticks() {
        let spawn: Vec<_> = (0..720)
            .map(|i| serde_json::json!({
                "id": format!("burn-{i:04}"), "size": [1, 1, 1], "ttlTicks": 1 + i % 3,
            }))
            .collect();
        let mut marks = RuntimeDecals::default();
        let changes = serde_json::from_value(serde_json::json!({ "spawn": spawn })).unwrap();
        marks.apply(changes, 12, |_| false).unwrap();
        let original = marks.clone();
        marks.expire(12);
        assert!(original.items.shares(&marks.items));
        marks.expire(13);
        let middle = marks.clone();
        marks.expire(14);
        assert_eq!(marks.items.len(), 240);
        marks.expire(15);
        assert!(marks.items.is_empty());
        assert_eq!(marks.serial, original.serial);
        assert_eq!(original.items.len(), 720);
        assert_eq!(middle.items.len(), 480);
        let wire = serde_json::to_string(&middle).unwrap();
        let restored: RuntimeDecals = serde_json::from_str(&wire).unwrap();
        assert_eq!(restored, middle);
        for (i, (key, value)) in original.items.iter().enumerate() {
            assert_eq!(restored.items.get(key), (i % 3 != 0).then_some(value));
        }
    }
}
