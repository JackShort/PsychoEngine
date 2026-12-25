//! Public presentation snapshot used by native headless checks and the WebGPU worker.
use super::*;
impl Run {
    /// The line of the sequence that the game plays, for the picture of this tick.
    pub fn subtitle(&self) -> Option<&crate::caption::Caption> {
        let playing = self.state.play.as_ref()?.cutscene.as_ref()?.playing.as_ref()?;
        let program = self.nav.stage.as_ref()?.sequences.get(&playing.name)?;
        program.sequence.subtitle(program.frame(self.state.tick.saturating_sub(playing.began), playing.options.speed))
    }
    /// Where the picture can stand soon although it doesn't yet: at the shots whose world loads
    /// already, and back with the game, which a skip can do at any time.
    pub fn views_ahead(&self) -> impl Iterator<Item = [f32; 3]> {
        let game = self.state.play.as_ref();
        let playing = game.filter(|g| g.cutscene.as_ref().is_some_and(|c| c.playing.is_some()));
        let places = game.and_then(|g| g.cutscene.as_ref()).into_iter().flat_map(|c| c.places.iter().copied());
        places.chain(playing.map(|g| g.own_camera().eye))
    }
    pub fn hud(&self) -> Value {
        let s = &self.state;
        let mut play = s.play.as_ref().map(Arcade::hud).unwrap_or(Value::Null);
        if let Some(line) = self.subtitle() {
            play["subtitle"] = json!(line)
        }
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
