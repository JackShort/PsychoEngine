//! Public presentation snapshot used by native headless checks and the WebGPU worker.
use super::*;
impl Run {
    pub fn hud(&self) -> Value {
        let s = &self.state;
        let play = s.play.as_ref().map(Arcade::hud).unwrap_or(Value::Null);
        json!({"tick":s.tick,"seed":s.seed,"seat":0,"horizon":self.horizon,"play":play,"outcome":s.result,"receipt":self.receipts.last(),"groups":[]})
    }
}
