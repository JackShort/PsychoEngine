//! Public presentation snapshot used by native headless checks and the WebGPU worker.
use super::*;
impl Run {
    pub fn hud(&self) -> Value {
        let s = &self.state;
        if let Some(game) = &s.play {
            return json!({"tick":s.tick,"seed":s.seed,"seat":0,"horizon":self.horizon,"play":game.hud(),"outcome":s.result,"receipt":self.receipts.last(),"groups":[]});
        }
        if let (Some(w), Some(level)) = (&s.walker, &self.nav.level) {
            return json!({"tick":s.tick,"seed":s.seed,"seat":0,"horizon":self.horizon,"journey":w.summary(level,&self.nav),"outcome":s.result,"receipt":self.receipts.last(),"groups":[]});
        }
        let groups=s.groups.iter().map(|g|json!({"id":g.id,"t":g.owner,"k":g.role,"n":g.active,"total":g.count,"morale":g.morale,
           "status":g.state(),"p":g.center.xy(),"dir":g.dir,"contact":g.in_contact,"cd":g.cooldown,"blocked":g.blocked_ticks(s.tick),"goal":g.goal,"queue":g.queue.len(),"focus":g.focus})).collect::<Vec<Value>>();
        json!({"tick":s.tick,"seed":s.seed,"seat":s.player,"horizon":self.horizon,"armies":s.counts(),"outcome":s.result,
           "thresholds":{"shaken":s.battle.shaken_below,"routing":s.battle.route_below},
           "groups":groups,"receipt":self.receipts.last()})
    }
}
