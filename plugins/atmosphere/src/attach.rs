//! Optional attachment of a weather region, cloud volume, or surface receiver
//! to a live scene actor (`world::Physics` or `Presentation` pose).
//!
//! Access is read-only. World offsets are metres and ignore actor scale.

use crate::field::{Vec3, add, at, key, rotate_by, row};
use crate::schema::{CAP, CLOUD, REGION, SURFACE};
use crate::sim::AtmosphereState;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Physics, arcade::Presentation};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub id: u32,
    pub target: Option<String>,
    pub offset: Vec3,
    pub orient: bool,
    pub available: bool,
}

pub fn resolve_entity_pose(
    target: &str,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
) -> Option<(Vec3, [f32; 4])> {
    if let Some(p) = physics.pose(target)
        && p.enabled
    {
        return Some((p.translation, p.rotation));
    }
    poses.get(target).map(|p| (p.translation, p.rotation))
}

impl AtmosphereState {
    pub fn link_index(&self, g: usize, id: u32) -> Option<usize> {
        if id == 0 || g >= 3 {
            return None;
        }
        self.links[g].iter().position(|a| a.id == id)
    }

    pub fn detach(&mut self, g: usize, id: u32) {
        if let Some(i) = self.link_index(g, id) {
            self.links[g][i] = Link::default();
        }
    }

    pub fn controlled(&self, g: usize, id: u32) -> u32 {
        if let Some(i) = self.link_index(g, id) {
            let rotate = self.links[g][i].orient;
            match g {
                REGION => 8192 | if rotate { 65536 } else { 0 },
                CLOUD => 1 | 1024,
                _ => 1 | if rotate { 4 } else { 0 },
            }
        } else {
            0
        }
    }

    pub fn attach_direct(
        &mut self,
        g: usize,
        id: u32,
        target: Option<String>,
        offset: Vec3,
        orient: bool,
        available: bool,
    ) -> Result<(), (u32, u32, u32)> {
        if g >= 3 {
            return Err((2, key("kind"), 3));
        }
        if self.find(g, id).is_none() {
            return Err((3, key("id"), id));
        }
        let Some(target_id) = target.filter(|s| !s.is_empty()) else {
            self.detach(g, id);
            return Ok(());
        };
        if !offset.iter().all(|v| v.is_finite() && v.abs() <= 100_000.0) {
            return Err((2, key("offset"), 100_000));
        }
        let link = Link {
            id,
            target: Some(target_id),
            offset,
            orient,
            available,
        };
        if let Some(slot) = self
            .link_index(g, id)
            .or_else(|| self.links[g].iter().position(|a| a.id == 0))
        {
            self.links[g][slot] = link;
        } else if self.links[g].len() < CAP {
            self.links[g].push(link);
        } else {
            return Err((4, key("id"), CAP as u32));
        }
        let mask = self.controlled(g, id);
        self.cancel(g, id, mask);
        Ok(())
    }

    pub fn attach_cmd(
        &mut self,
        args: &Value,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) -> Result<(), (u32, u32, u32)> {
        let kind = crate::edit::arg_u32(args, "kind", 1);
        if !(1..=3).contains(&kind) {
            return Err((2, key("kind"), 3));
        }
        let g = (kind - 1) as usize;
        let id = crate::edit::arg_u32(args, "id", 0);
        if id == 0 || self.find(g, id).is_none() {
            return Err((3, key("id"), id));
        }
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if target.is_none() {
            self.detach(g, id);
            return Ok(());
        }
        let target_id = target.unwrap();
        if resolve_entity_pose(&target_id, physics, poses).is_none() {
            return Err((3, key("target"), 0));
        }
        let offset = crate::edit::arg_vec3(args, "offset", [0.0; 3]);
        let orient = crate::edit::arg_bool(args, "orient", true);
        self.attach_direct(g, id, Some(target_id), offset, orient, true)
    }

    pub fn attachment_query(&self, args: &Value) -> Value {
        let kind = crate::edit::arg_u32(args, "kind", 1).clamp(1, 3);
        let g = (kind - 1) as usize;
        let id = crate::edit::arg_u32(args, "id", 0);
        let link = self
            .link_index(g, id)
            .map(|i| self.links[g][i].clone())
            .unwrap_or_default();
        let target_val = if link.available {
            link.target.map(Value::String).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        json!({
            "tick": self.tick,
            "id": id,
            "kind": kind,
            "found": self.find(g, id).is_some(),
            "attached": link.id != 0,
            "available": link.available,
            "target": target_val,
            "offset": link.offset,
            "orient": link.orient,
        })
    }

    pub fn update_anchors(
        &mut self,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) {
        for g in 0..3 {
            for i in 0..self.links[g].len() {
                let id = self.links[g][i].id;
                if id == 0 {
                    continue;
                }
                let Some(slot) = self.find(g, id) else {
                    continue;
                };
                self.calls = self.calls.saturating_add(1);
                let Some(target) = self.links[g][i].target.as_deref() else {
                    self.links[g][i].available = false;
                    continue;
                };
                let Some((translation, rotation)) = resolve_entity_pose(target, physics, poses)
                else {
                    // Freeze the last valid pose. A script can detach or rebind.
                    self.links[g][i].available = false;
                    continue;
                };
                let b = at(&self.p, g, slot);
                let pos = b + if g == SURFACE { 0 } else { 1 };
                let offset = if self.links[g][i].orient {
                    rotate_by(self.links[g][i].offset, rotation)
                } else {
                    self.links[g][i].offset
                };
                let world_xyz = add(translation, offset);
                if world_xyz.iter().any(|v| !v.is_finite() || v.abs() > 100_000.0) {
                    self.links[g][i].available = false;
                    continue;
                }
                self.links[g][i].available = true;
                let next = row(world_xyz, self.p[pos][3]);
                if self.p[pos] != next {
                    self.p[pos] = next;
                    self.dirty = true;
                }
                if g != CLOUD && self.links[g][i].orient {
                    let rot = b + if g == REGION { 3 } else { 2 };
                    if self.p[rot] != rotation {
                        self.p[rot] = rotation;
                        self.dirty = true;
                    }
                }
            }
        }
    }
}
