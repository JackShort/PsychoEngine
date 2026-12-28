//! Each presentation consumes the simulation's news independently of save,
//! replay, and prediction. Advancing a clock never consumes an event.
use crate::Game;
use serde::Serialize;
use serde_json::Value;

/// HUD delivery and event history for one consumer of a game.
#[derive(Default)]
pub struct FrameFeedback {
    last: Option<u32>,
    told: usize,
}

#[derive(Serialize)]
struct Picture<'a> {
    hud: Value,
    events: &'a [world::Event],
    all: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<Value>,
}

impl FrameFeedback {
    /// Reserve one update. A repeated draw of the same tick needs an
    /// explicit refresh. The caller can delay delivery until submission.
    pub fn due(&mut self, tick: u32, play: bool, stopped: bool, refresh: bool) -> bool {
        if !refresh && let Some(last) = self.last {
            if tick == last || (!play && !stopped && tick.abs_diff(last) < 3) {
                return false;
            }
        }
        self.last = Some(tick);
        true
    }

    fn start(&mut self, count: usize, all: bool) -> usize {
        // A seek that replaces history explicitly sends the entire log.
        // Shorter incremental reads retain the previous high water mark.
        let start = if all { 0 } else { self.told.min(count) };
        self.told = if all { count } else { self.told.max(count) };
        start
    }

    pub(crate) fn picture(
        &mut self,
        game: &mut Game,
        play: bool,
        paused: bool,
        timeline: bool,
        refresh: bool,
        all: bool,
    ) -> Option<String> {
        let tick = game.tick();
        let rewind = timeline && self.last.is_some_and(|last| tick < last);
        if !self.due(tick, play, paused || game.ended(), refresh || all) {
            return None;
        }
        let all = all || rewind;
        let start = self.start(game.run.events.len(), all);
        let hud = game.run.hud();
        let progress = game.run.take_progress();
        let picture = Picture {
            hud,
            events: &game.run.events[start..],
            all,
            progress,
        };
        Some(serde_json::to_string(&picture).unwrap())
    }

    /// Desktop sound may annotate events before delivery. Give it an owned
    /// copy while sharing event selection with the browser.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn state(&mut self, game: &Game, all: bool) -> (Value, Vec<Value>) {
        self.last = Some(game.tick());
        let start = self.start(game.run.events.len(), all);
        let events = game.run.events[start..]
            .iter()
            .map(|event| serde_json::to_value(event).unwrap())
            .collect();
        (game.hud_value(), events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_follows_real_ticks_and_explicit_refreshes() {
        let mut news = FrameFeedback::default();
        assert!(news.due(0, false, false, false));
        assert!(!news.due(0, false, true, false));
        assert!(!news.due(2, false, false, false));
        assert!(news.due(3, false, false, false));
        assert!(news.due(4, true, false, false));
        assert!(!news.due(4, true, true, false));
        assert!(news.due(4, true, true, true));
        assert!(news.due(5, false, true, false));
        assert!(news.due(1, false, false, false));
        assert!(news.due(u32::MAX, false, false, false));
    }

    #[test]
    fn incremental_events_are_new_once_until_an_explicit_rewind() {
        let mut news = FrameFeedback::default();
        assert_eq!(news.start(6, false), 0);
        assert_eq!(news.start(6, false), 6);
        assert_eq!(news.start(2, false), 2);
        assert_eq!(news.start(7, false), 6);
        assert_eq!(news.start(3, true), 0);
        assert_eq!(news.start(4, false), 3);
    }

    #[test]
    fn feedback_shares_native_selection_without_consuming_reads_or_progress_twice() {
        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.kits.clear();
        project.game.requirements.clear();
        project
            .scene
            .entities
            .retain(|e| e.components.camera.is_some());
        let rules = "return {step(f){return {state:f.state,progress:{sections:{score:{version:1,data:{n:17}}}}}}}";
        project
            .scripts
            .insert(project.game.rules.clone(), rules.into());
        let mut game = Game::new(
            &serde_json::to_string(&project).unwrap(),
            &world::cook_rules(rules).unwrap(),
        )
        .unwrap();
        let mut clock = crate::frame_clock::WebFrameClock::new();
        let mut native = FrameFeedback::default();
        game.advance(1).unwrap();
        game.run
            .events
            .push(world::Event::new(1, "once", "\"quoted\""));
        let hud: Value = serde_json::from_str(&game.hud()).unwrap();
        let events: Value = serde_json::from_str(&game.events(0)).unwrap();
        let (native_hud, native_events) = native.state(&game, false);
        assert_eq!(native_hud, hud);
        assert_eq!(Value::Array(native_events), events);
        let picture: Value =
            serde_json::from_str(&clock.feedback(&mut game, false, false).unwrap()).unwrap();
        assert_eq!(picture["hud"], hud);
        assert_eq!(picture["events"], events);
        assert_eq!(picture["progress"]["sections"]["score"]["data"]["n"], 17);
        assert_eq!(picture["all"], false);
        assert!(game.take_progress().is_none());
        assert!(clock.feedback(&mut game, false, false).is_none());
        clock.reset(false);
        let redraw: Value =
            serde_json::from_str(&clock.feedback(&mut game, true, false).unwrap()).unwrap();
        assert!(redraw.get("progress").is_none());
        assert_eq!(redraw["events"], serde_json::json!([]));
        assert!(native.state(&game, false).1.is_empty());
        let replacement: Value =
            serde_json::from_str(&clock.feedback(&mut game, false, true).unwrap()).unwrap();
        assert_eq!(replacement["all"], true);
        assert_eq!(replacement["events"], events);
        assert_eq!(Value::Array(native.state(&game, true).1), events);
    }
}
