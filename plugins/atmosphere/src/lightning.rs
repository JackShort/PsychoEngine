//! Dynamic lightning point light feed (`LightFeed`).
//!
//! Emits up to 8 active strike point lights directly into PsychoEngine's core
//! clustered lighting system. Previous-tick energy is stored per event row so
//! sorting, eviction, and seek never swap history between strikes.

use crate::field::{at, smooth, xyz};
use crate::schema::{EVENT, effect_bits};
use crate::sim::AtmosphereState;
use glam::Vec3;
use world::plugin::services::PluginLight;

pub const LIGHTNING_LIGHT_PRIORITY: u32 = 20;
pub const LIGHTNING_LIGHT_COLOR: Vec3 = Vec3::new(0.64, 0.78, 1.0);
pub const LIGHTNING_LIGHT_SCATTERING: f32 = 0.45;

impl AtmosphereState {
    pub fn update_strikes(&mut self, tick: u32) {
        let active_f = if self.active { 1.0 } else { 0.0 };
        for j in 0..self.n[EVENT] as usize {
            let b = at(&self.p, EVENT, j);
            let elapsed = tick as f32 - self.p[b + 1][0];
            let [v, a, d, _] = self.p[b + 2];
            let env = if elapsed < 0.0 {
                0.0
            } else if elapsed < a {
                if a <= 0.0 { 1.0 } else { smooth(elapsed / a) }
            } else {
                1.0 - smooth((elapsed - a) / d.max(1.0))
            };
            self.p[b + 1][3] = env * v * self.p[3][1] * active_f;
        }
    }

    pub fn update_bolts(&mut self) {
        let visible = self.active && (self.p[3][0] as u32 & effect_bits::LIGHTNING) != 0;
        self.lights.clear();
        for i in 0..self.n[EVENT] as usize {
            let b = at(&self.p, EVENT, i);
            let row = self.p[b + 4];
            let peak = row[1];
            if peak <= 0.0 {
                self.p[b + 4][3] = 0.0;
                continue;
            }
            // The flash envelope already includes intensity, flashGain, and active.
            let lumens = if visible { peak * self.p[b + 1][3] } else { 0.0 };
            let previous_lumens = row[3];
            self.p[b + 4][3] = lumens;
            if lumens > 0.0 {
                let position = Vec3::from_array(xyz(self.p[b]));
                self.lights.push(PluginLight {
                    id: self.p[b][3] as u32,
                    priority: LIGHTNING_LIGHT_PRIORITY,
                    position,
                    previous_position: position,
                    radius: row[2],
                    color: LIGHTNING_LIGHT_COLOR,
                    lumens,
                    previous_lumens,
                    scattering: LIGHTNING_LIGHT_SCATTERING,
                });
            }
        }
        self.light_count = self.lights.len() as u32;
    }

    /// Rebuild `self.lights` from current packet rows without mutating `p[b + 4][3]`
    /// (used after binary `restore()` so `previous_lumens` remains exact).
    pub fn rebuild_lights_readonly(&mut self) {
        let visible = self.active && (self.p[3][0] as u32 & effect_bits::LIGHTNING) != 0;
        self.lights.clear();
        for i in 0..self.n[EVENT] as usize {
            let b = at(&self.p, EVENT, i);
            let row = self.p[b + 4];
            let peak = row[1];
            let lumens = row[3];
            if visible && peak > 0.0 && lumens > 0.0 {
                let position = Vec3::from_array(xyz(self.p[b]));
                self.lights.push(PluginLight {
                    id: self.p[b][3] as u32,
                    priority: LIGHTNING_LIGHT_PRIORITY,
                    position,
                    previous_position: position,
                    radius: row[2],
                    color: LIGHTNING_LIGHT_COLOR,
                    lumens,
                    previous_lumens: lumens,
                    scattering: LIGHTNING_LIGHT_SCATTERING,
                });
            }
        }
        self.light_count = self.lights.len() as u32;
    }

    pub fn collect_active_lights(&self, out: &mut Vec<PluginLight>) {
        out.extend_from_slice(&self.lights);
    }
}
