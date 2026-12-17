//! Optional script-mediated sampled wind. This guest never reads another
//! package's memory. Only the horizontal mean feeds sea-state forcing.
//! The gust input is separately observable for diagnostics.
use super::{Sea, bearing, key, param, result};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Air {
    active: u32,
    source_tick: u32,
    received_tick: u32,
    response_ticks: u32,
    mean: [f32; 3],
    gust: [f32; 3],
    applied: [f32; 2],
    clipped: u32,
    rain: f32,
}

impl Air {
    pub const EMPTY: Self = Self {
        active: 0,
        source_tick: 0,
        received_tick: 0,
        response_ticks: 0,
        mean: [0.; 3],
        gust: [0.; 3],
        applied: [0.; 2],
        clipped: 0,
        rain: -1.,
    };

    pub fn bind(&mut self, tick: u32, sea: &Sea) {
        let (mut enabled, mut source) = (0_u32, 0_u32);
        param(key("enabled"), &mut enabled);
        param(key("sourceTick"), &mut source);
        // Commands are staged before the next prePhysics. Reject callbacks
        // from a future or superseded source without changing any state.
        let ok =
            enabled == 0 || (source <= tick && (self.active == 0 || source >= self.source_tick));
        if ok {
            if self.active == 0 {
                self.applied = [sea[0][2] * sea[1][0], sea[0][2] * sea[1][1]];
            }
            self.received_tick = tick.saturating_add(1);
            self.source_tick = source;
            self.active = enabled;
            param(key("mean"), &mut self.mean);
            param(key("gust"), &mut self.gust);
            param(key("rain"), &mut self.rain);
            param(key("responseTicks"), &mut self.response_ticks);
        }
        result(key("accepted"), &u32::from(ok));
    }

    pub fn update(&mut self, sea: &mut Sea) {
        self.clipped = 0;
        if self.active == 0 {
            self.applied = [sea[0][2] * sea[1][0], sea[0][2] * sea[1][1]];
            return;
        }
        if self.rain >= 0. {
            sea[5][3] = self.rain;
        }
        let [dx, dz, v] = bearing(self.mean[0], self.mean[2]);
        let cap = if v > 50. {
            self.clipped = 1;
            [dx * 50., dz * 50.]
        } else {
            [self.mean[0], self.mean[2]]
        };
        let gain = 1. / (1. + self.response_ticks as f32);
        for (i, target) in cap.iter().enumerate() {
            self.applied[i] = if self.response_ticks == 0 {
                *target
            } else {
                self.applied[i] + (*target - self.applied[i]) * gain
            };
        }
        let [u, w, speed] = bearing(self.applied[0], self.applied[1]);
        sea[0][2] = speed.min(50.);
        sea[1][0] = u;
        sea[1][1] = w;
    }
    pub fn inspect(&self, tick: u32, sea: &Sea) {
        result(key("active"), &self.active);
        result(key("tick"), &tick);
        result(key("sourceTick"), &self.source_tick);
        result(key("receivedTick"), &self.received_tick);
        result(key("responseTicks"), &self.response_ticks);
        result(key("mean"), &self.mean);
        result(key("gust"), &self.gust);
        result(key("requested"), &[self.mean[0], 0., self.mean[2]]);
        result(
            key("wind"),
            &[sea[1][0] * sea[0][2], 0., sea[1][1] * sea[0][2]],
        );
        result(key("rain"), &sea[5][3]);
        result(
            key("rainApplied"),
            &u32::from(self.active != 0 && self.rain >= 0.),
        );
        result(key("clipped"), &self.clipped);
        result(key("verticalApplied"), &0_u32);
        result(key("gustApplied"), &0_u32);
    }
}
