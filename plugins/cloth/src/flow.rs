//! Script-mediated airflow override state for cloth panels and indexed sheets.

use crate::schema::{Metrics, PanelFabric, vec_limit};
use glam::Vec3;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flow {
    pub active: bool,
    pub pending: bool,
    pub source_tick: u32,
    pub received_tick: u32,
    pub response: u32,
    pub mean: Vec3,
    pub gust: Vec3,
}

impl Flow {
    pub fn set(&mut self, active: bool, mean: Vec3, gust: Vec3, source_tick: u32, response: u32) {
        self.active = active;
        self.source_tick = source_tick;
        self.response = response;
        self.mean = mean;
        self.gust = gust;
        self.pending = true;
    }

    pub fn deliver(&mut self, c: &mut PanelFabric, previous: &Metrics, tick: u32) {
        if self.pending {
            self.received_tick = tick;
            self.pending = false;
        }
        if !self.active {
            return;
        }
        let target = vec_limit(self.mean + self.gust, 48.0);
        c.wind = if self.response == 0 {
            target
        } else {
            previous.wind + (target - previous.wind) * (1.0 / (1.0 + self.response as f32))
        };
        c.advection = 0.0;
        c.climate = Vec3::ZERO;
    }

    pub fn report(&self, m: &Metrics, tick: u32) -> Value {
        let requested = if self.active {
            self.mean + self.gust
        } else {
            m.requested
        };
        let clipped = if self.active {
            requested.length_squared() > 48.0 * 48.0
        } else {
            m.clipped != 0
        };
        json!({
            "ready": tick != 0,
            "tick": tick,
            "active": self.active,
            "sourceTick": self.source_tick,
            "receivedTick": self.received_tick,
            "responseTicks": self.response,
            "mean": self.mean.to_array(),
            "gust": self.gust.to_array(),
            "requested": requested.to_array(),
            "wind": m.wind.to_array(),
            "clipped": clipped,
        })
    }
}
