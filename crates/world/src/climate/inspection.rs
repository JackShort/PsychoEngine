//! Shared by SDK scene queries, CLI/MCP inspection and native acceptance tests.
use super::{Weather, light};
use glam::Vec3;
use serde_json::{Value, json};

impl crate::Stage {
    pub fn sample_atmosphere(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        tick: u32,
        w: &Weather,
    ) -> Value {
        let origin = Vec3::from_array(from);
        let optics = self.atmosphere.optics.unwrap_or_default();
        let s = light::Source::evaluate(&optics, w, from[1], tick as f32 / 60., self.day_cycle);
        let aerial = light::aerial(&optics, w);
        let depth = light::optical_depth(origin, Vec3::from_array(to), aerial);
        let direct = light::direct(&s, w);
        let ambient = light::ambient_gain(w);
        let transmission = self.atmosphere.visibility(from, to, tick, w);
        json!({
            "from":from,"to":to,"tick":tick,
            "sample":{"wind":w.wind,"clouds":w.clouds,"rain":w.rain,"snow":w.snow},"altitudeM":s.altitude,"solar":s.sun.to_array(),"lunar":s.moon.to_array(),
            "primary":if s.is_moon{"moon"}else{"sun"},"shadowDirection":s.primary.to_array(),
            "direct":direct.to_array(),"ambientGain":ambient,
            "solarVisibility":s.solar_visibility,"phase":s.phase,"moonVisibility":s.lunar_visibility,
            "solarDepth":s.solar_tau.to_array(),
            "solarTransmission":((-s.solar_tau).exp()*s.solar_visibility).to_array(),
            "aerial":aerial.to_array(), "clearDepth":depth,"clearTransmittance":light::attenuation(depth),
            "transmittance":transmission
        })
    }
}
