//! Optional local light at the strike point. History belongs to the event,
//! so sorting, eviction and seek cannot swap the previous tick's energy.
use super::*;
use psy::PointLight;

impl State {
    pub fn publish_bolts(&mut self) {
        let visible = self.active != 0 && self.p[3][0] as u32 & 8 != 0;
        let mut lights = [PointLight::default(); CAP];
        let mut count = 0;
        for i in 0..self.n[EVENT] as usize {
            let b = at(EVENT, i);
            let row = self.p[b + 4];
            let peak = row[1];
            if peak <= 0. {
                continue;
            }
            // The flash envelope already includes intensity and flashGain.
            let lumens = if visible { peak * self.p[b + 1][3] } else { 0. };
            self.p[b + 4][3] = lumens;
            if lumens > 0. {
                let position = xyz(self.p[b]);
                lights[count] = PointLight {
                    id: self.p[b][3] as u32,
                    priority: 20,
                    position,
                    radius: row[2],
                    previous: position,
                    previous_lumens: row[3],
                    color: [0.64, 0.78, 1.],
                    lumens,
                    scattering: 0.45,
                    reserved: 0,
                };
                count += 1;
            }
        }
        // An empty publish actively removes the last lamp. No repeated
        // writes once idle. Omission by itself would retain stale lighting.
        if count != 0 || self.light_count != 0 {
            psy::publish(key("bolts"), &lights[..count]);
            self.calls += 1;
            self.light_count = count as u32;
        }
    }
}
