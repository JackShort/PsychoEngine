//! Fixed-clock crowd and journey actors. Geometry stays in the art crate.
//! The optional ACT1 binding holds only its shared motion profile.
use crate as world;
use crate::terrain as landscape;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4, vec2, vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

mod assets;
mod links;
pub mod solver;

pub use assets::*;
pub use links::*;

fn sin(x: f32) -> f32 {
    Vec2::from_angle(x).y
}
fn rot(yaw: f32) -> Mat4 {
    Mat4::from_rotation_y(yaw)
}
fn tr(x: f32, y: f32, z: f32) -> Mat4 {
    Mat4::from_translation(vec3(x, y, z))
}

pub const PART: &str = "Cast";

#[derive(Clone, Debug, Serialize)]
pub struct Placement {
    pub entity: String,
    pub source: String,
    pub part: String,
    pub asset: String,
    pub kind: String,
    pub tag: u32,
    pub partner: Option<String>,
    #[serde(skip)]
    pub(crate) slot: usize,
}

/// Stable IDs follow the logical actors, irrespective of camera visibility,
/// draw order, mesh tier or which clip is currently active. An empty asset
/// identifies a generated fallback with no authenticated rig.
pub fn placements(project: &crate::Project) -> crate::Result<Vec<Placement>> {
    let mut human = None;
    let mut horse = None;
    for (id, asset) in &project.assets {
        if asset.format != "actor" {
            continue;
        }
        let slot = match asset.settings["actor"].as_str() {
            Some("human") => &mut human,
            Some("horse") => &mut horse,
            None => continue,
            _ => return Err(format!("unknown actor kind for {id}")),
        };
        if slot.replace(id.as_str()).is_some() {
            return Err(format!("duplicate actor profile at {id}"));
        }
    }
    let mut rows = vec![];
    let mut index = 0;
    for e in &project.scene.entities {
        if let Some(group) = &e.components.formation {
            let mounted = group.kind == crate::Role::Cavalry;
            for i in 0..group.count {
                if index >= crate::MAX_SOLDIERS {
                    return Err("actor source exceeds scene capacity".into());
                }
                let member = format!("{}-{i:02}", e.id);
                let partner = mounted.then(|| format!("mount-{member}"));
                rows.push(Placement {
                    entity: member.clone(),
                    part: PART.into(),
                    source: e.id.clone(),
                    asset: human.unwrap_or_default().into(),
                    kind: "human".into(),
                    tag: index as u32 + 1,
                    partner: partner.clone(),
                    slot: index,
                });
                if let Some(mount) = partner {
                    rows.push(Placement {
                        entity: mount,
                        part: PART.into(),
                        source: e.id.clone(),
                        asset: horse.unwrap_or_default().into(),
                        kind: "horse".into(),
                        tag: index as u32 + 10001,
                        partner: Some(member),
                        slot: index,
                    });
                }
                index += 1;
            }
        } else if e.components.player.is_some() {
            rows.push(Placement {
                entity: e.id.clone(),
                part: PART.into(),
                source: e.id.clone(),
                asset: human.unwrap_or_default().into(),
                kind: "human".into(),
                tag: 1,
                partner: None,
                slot: 0,
            });
        }
    }
    Ok(rows)
}
impl Info {
    pub fn parents(&self) -> crate::Result<&'static [usize]> {
        match self.kind.as_str() {
            "human" if self.names.len() == HUMAN_LINKS.len() && self.clips.len() >= 4 => {
                Ok(&HUMAN_LINKS)
            }
            "horse" if self.names.len() == HORSE_LINKS.len() && !self.clips.is_empty() => {
                Ok(&HORSE_LINKS)
            }
            _ => Err("unsupported ACT1 animation profile".into()),
        }
    }
}

mod controlled;
mod tracks;
pub use tracks::{Binding, Drive, Slot, Tracks};

#[cfg(test)]
mod tests;
