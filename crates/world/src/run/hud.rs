//! Public presentation snapshot used by native headless checks and the WebGPU worker.
use super::*;
impl Run {
    pub fn hud(&self) -> Value {
        let s = &self.state;
        let mut play = s.play.as_ref().map(Arcade::hud).unwrap_or(Value::Null);
        // Sound events count from where the level opened, so the players put the listener there too.
        let (shift, carried) = (self.frame_shift(), self.carried());
        let first = s.play.is_some() && s.tick == 1;
        if shift != [0.; 3] || carried || first {
            let back = shift.map(|v| 0. - f64::from(v));
            for row in play["soundCursors"].as_object_mut().into_iter().flat_map(|rows| rows.values_mut()) {
                crate::audio::carry(row, back)
            }
            play["soundFrame"] = json!({"offset":back,"carried":carried});
            if first {
                play["soundFrame"]["cut"] = json!(self.jumps())
            }
        }
        json!({"tick":s.tick,"seed":s.seed,"seat":0,"horizon":self.horizon,"play":play,"outcome":s.result,"receipt":self.receipts.last(),"groups":[]})
    }
}
