//! Script-mediated sampled airflow filter.
//!
//! Only the horizontal mean feeds spectral sea-state forcing; gusts and vertical
//! components are retained for diagnostics without altering wave energy.

use crate::waves::{Sea, bearing};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AirState {
    pub active: bool,
    pub source_tick: u32,
    pub received_tick: u32,
    pub response_ticks: u32,
    pub mean: [f32; 3],
    pub gust: [f32; 3],
    pub applied: [f32; 2],
    pub clipped: bool,
    pub rain: f32,
}

impl Default for AirState {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl AirState {
    pub const EMPTY: Self = Self {
        active: false,
        source_tick: 0,
        received_tick: 0,
        response_ticks: 0,
        mean: [0.0; 3],
        gust: [0.0; 3],
        applied: [0.0; 2],
        clipped: false,
        rain: -1.0,
    };

    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        &mut self,
        tick: u32,
        sea: &Sea,
        enabled: bool,
        source_tick: u32,
        mean: [f32; 3],
        gust: [f32; 3],
        rain: f32,
        response_ticks: u32,
    ) -> bool {
        let ok = !enabled || (source_tick <= tick && (!self.active || source_tick >= self.source_tick));
        if ok {
            if !self.active {
                self.applied = [sea[0][2] * sea[1][0], sea[0][2] * sea[1][1]];
            }
            self.received_tick = tick.saturating_add(1);
            self.source_tick = source_tick;
            self.active = enabled;
            self.mean = mean;
            self.gust = gust;
            self.rain = rain;
            self.response_ticks = response_ticks;
        }
        ok
    }

    pub fn update(&mut self, sea: &mut Sea) {
        self.clipped = false;
        if !self.active {
            self.applied = [sea[0][2] * sea[1][0], sea[0][2] * sea[1][1]];
            return;
        }
        if self.rain >= 0.0 {
            sea[5][3] = self.rain.clamp(0.0, 1.0);
        }
        let [dx, dz, v] = bearing(self.mean[0], self.mean[2]);
        let cap = if v > 50.0 {
            self.clipped = true;
            [dx * 50.0, dz * 50.0]
        } else {
            [self.mean[0], self.mean[2]]
        };
        let gain = 1.0 / (1.0 + self.response_ticks as f32);
        for (i, target) in cap.iter().enumerate() {
            self.applied[i] = if self.response_ticks == 0 {
                *target
            } else {
                self.applied[i] + (*target - self.applied[i]) * gain
            };
        }
        let [u, w, speed] = bearing(self.applied[0], self.applied[1]);
        sea[0][2] = speed.min(50.0);
        sea[1][0] = u;
        sea[1][1] = w;
    }

    pub fn inspect(&self, tick: u32, sea: &Sea) -> Value {
        json!({
            "active": self.active,
            "tick": tick,
            "sourceTick": self.source_tick,
            "receivedTick": self.received_tick,
            "responseTicks": self.response_ticks,
            "mean": self.mean,
            "gust": self.gust,
            "requested": [self.mean[0], 0.0, self.mean[2]],
            "wind": [sea[1][0] * sea[0][2], 0.0, sea[1][1] * sea[0][2]],
            "rain": sea[5][3],
            "rainApplied": self.active && self.rain >= 0.0,
            "clipped": self.clipped,
            "verticalApplied": false,
            "gustApplied": false,
        })
    }
}
