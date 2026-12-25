//! The game and its clock. The next ticks are worked out beside the picture that shows the last
//! one, so a frame takes as long as the slower of the two and not as long as both.
//!
//! A picture between two ticks needs the state after the later one. That state is there when its
//! time has come, if the tick began a frame earlier, with the input of that frame. Whoever reads
//! the game sees the last tick that was committed. Whoever changes it gets it with all ticks
//! committed that had begun, because these know nothing of the change.
use crate::bundle::Res;
use render::Game;
use std::ops::{Deref, DerefMut};
use world::Ahead;

/// Ticks that begin at once, at most.
const MOST: u32 = 30;
/// How many ticks the game may be late before it slows down instead.
const LATE: f64 = 3.;
/// Milliseconds of ticks that every picture may take.
const ROOM: f64 = 34.;

/// How many ticks may begin when one of them takes `tick` milliseconds and all else in the last
/// picture took `rest`. A game that needs all the time there is would ask for more of them the
/// later each picture gets, and get later still. So the picture hardly waits for them.
fn most(tick: f64, rest: f64) -> u32 {
    (rest.max(ROOM) / tick.max(0.01)).round().clamp(2., f64::from(MOST)) as u32
}

/// What happened to the ticks in one frame.
#[derive(Default)]
pub struct Passed {
    /// Committed after another thread worked them out, or worked out here.
    pub beside: u32,
    pub here: u32,
    /// The next ones began.
    pub begun: bool,
}

pub struct Play {
    game: Game,
    ahead: Option<Ahead>,
    /// Time in ticks since the last committed one. Negative while the game is early.
    pub carry: f64,
    /// Milliseconds that a tick took lately.
    tick_ms: f64,
    /// How long the last picture waited for ticks.
    waited: f64,
}
impl Deref for Play {
    type Target = Game;
    fn deref(&self) -> &Game {
        &self.game
    }
}
impl DerefMut for Play {
    fn deref_mut(&mut self) -> &mut Game {
        self.settle();
        &mut self.game
    }
}
impl Play {
    pub fn new(game: Game) -> Self {
        Self { game, ahead: None, carry: 0., tick_ms: 0., waited: 0. }
    }
    /// Another run of the game.
    pub fn replace(&mut self, game: Game) {
        (self.game, self.ahead) = (game, None);
    }
    /// The last tick that has taken its input.
    pub fn begun(&self) -> u32 {
        self.ahead.as_ref().map_or_else(|| self.game.tick(), |a| a.until)
    }
    /// Commit all that has begun. A tick that fails stops the game, and the next step says why.
    pub fn settle(&mut self) {
        while let Ok(true) = self.commit() {}
    }
    fn commit(&mut self) -> Res<bool> {
        let Some(ahead) = &mut self.ahead else { return Ok(false) };
        let more = self.game.take_ahead(ahead);
        if !matches!(more, Ok(true)) || self.game.ended() || self.game.tick() >= ahead.until {
            self.ahead = None;
        }
        if more? {
            self.carry -= 1.;
            self.measure();
            return Ok(true);
        }
        Ok(false)
    }
    fn measure(&mut self) {
        let [begin, .., end] = self.game.last_tick();
        self.tick_ms += (end - begin - self.tick_ms) * 0.2;
    }
    /// Let `elapsed` ticks pass, but none after the tick `last`. `picture` says how many
    /// milliseconds went by since the last time. `input` comes before a tick begins,
    /// with true for the first of them.
    pub fn pass(&mut self, elapsed: f64, picture: f64, last: u32, mut input: impl FnMut(&mut Game, bool) -> Res<()>) -> Res<Passed> {
        self.carry += elapsed;
        let due = |play: &Self| (play.carry.max(0.) as u32).min(last.saturating_sub(play.game.tick()));
        let whole = due(self);
        let most = most(self.tick_ms, picture - self.waited);
        let begin = std::time::Instant::now();
        let mut passed = Passed::default();
        while due(self) > 0 && self.commit()? {
            passed.beside += 1;
        }
        // Nothing had begun yet, or somebody changed the game.
        if passed.beside == 0 {
            for i in 0..due(self).min(most) {
                if self.game.ended() {
                    break;
                }
                input(&mut self.game, i == 0)?;
                self.game.advance_profiled(1)?;
                self.carry -= 1.;
                self.measure();
                passed.here += 1;
            }
        }
        self.waited = begin.elapsed().as_secs_f64() * 1000.;
        self.carry = self.carry.min(elapsed + LATE);
        let left = last.saturating_sub(self.game.tick());
        if self.ahead.is_none() && left > 0 && !self.game.ended() {
            input(&mut self.game, passed.here == 0)?;
            self.ahead = self.game.begin_ahead(whole.clamp(1, most).min(left));
            passed.begun = self.ahead.is_some();
        }
        Ok(passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Milliseconds of the picture after a while, and ticks per second, when all else in a
    /// picture takes `rest` beside the ticks.
    fn after_a_while(tick: f64, rest: f64) -> (f64, f64) {
        let (mut picture, mut carry, mut ticks, mut time) = (240f64, 0., 0., 0.);
        for i in 0..400 {
            let elapsed = picture.min(240.) * 0.06;
            carry = (carry + elapsed).min(elapsed + LATE);
            let n = (carry as u32).min(most(tick, rest));
            carry -= f64::from(n);
            picture = rest.max(f64::from(n) * tick);
            if i >= 200 {
                ticks += f64::from(n);
                time += picture;
            }
        }
        (picture, ticks / time * 1000.)
    }
    #[test]
    fn a_game_that_needs_all_the_time_slows_down_and_not_the_picture() {
        // One tick takes longer than it stands for: slow motion at 30 pictures a second.
        let (picture, ticks) = after_a_while(18., 16.);
        assert!(picture <= 36.1 && ticks > 50., "{picture} {ticks}");
        // It keeps up when it can, however long the rest of the picture takes.
        for (tick, rest) in [(9., 16.), (9., 70.), (14., 40.), (2., 150.)] {
            let (picture, ticks) = after_a_while(tick, rest);
            assert!(picture <= rest + 0.5 * tick && (ticks - 60.).abs() < 1.5, "{tick} {rest}: {picture} {ticks}");
        }
    }
}
