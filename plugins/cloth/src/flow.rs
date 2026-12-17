// An optional project-supplied velocity replaces the whole local wind path.
// Guest-to-guest dependencies stay in the project's Psychoscript composition.
use crate::{Config, Metrics, argument, key, math::*, psy};

#[repr(C)]
#[derive(Default)]
pub struct Flow {
    pub active: u32,
    pub pending: u32,
    pub source_tick: u32,
    pub received_tick: u32,
    pub response: u32,
    pub mean: V,
    pub gust: V,
}
impl Flow {
    pub fn set(&mut self) {
        self.active = argument(key("enabled"));
        self.source_tick = argument(key("sourceTick"));
        self.response = argument(key("responseTicks"));
        self.mean = V::from(argument(key("mean")));
        self.gust = V::from(argument(key("gust")));
        self.pending = 1;
    }
    pub fn deliver(&mut self, c: &mut Config, previous: &Metrics, tick: u32) {
        if self.pending != 0 {
            self.received_tick = tick;
            self.pending = 0;
        }
        if self.active == 0 {
            return;
        }
        let target = (self.mean + self.gust).limit(48.);
        c.wind = if self.response == 0 {
            target
        } else {
            previous.wind + (target - previous.wind) * (1. / (1. + self.response as f32))
        };
        c.advection = 0.;
        c.climate = ZERO;
    }
}
pub fn report(f: &Flow, m: &Metrics, tick: u32) {
    let active = f.active != 0;
    let requested = if active { f.mean + f.gust } else { m.requested };
    let clipped = if active {
        u32::from(requested.sq() > 48. * 48.)
    } else {
        m.clipped
    };
    psy::result(key("ready"), &u32::from(tick != 0));
    psy::result(key("tick"), &tick);
    psy::result(key("active"), &f.active);
    psy::result(key("sourceTick"), &f.source_tick);
    psy::result(key("receivedTick"), &f.received_tick);
    psy::result(key("responseTicks"), &f.response);
    psy::result(key("mean"), &f.mean.xyz());
    psy::result(key("gust"), &f.gust.xyz());
    psy::result(key("requested"), &requested.xyz());
    psy::result(key("wind"), &m.wind.xyz());
    psy::result(key("clipped"), &clipped);
}
