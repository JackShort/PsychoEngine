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
        Self { game, ahead: None, carry: 0. }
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
            return Ok(true);
        }
        Ok(false)
    }
    /// Let `elapsed` ticks pass, but none after the tick `last`. `input` comes before a tick begins,
    /// with true for the first of them.
    pub fn pass(&mut self, elapsed: f64, last: u32, mut input: impl FnMut(&mut Game, bool) -> Res<()>) -> Res<Passed> {
        self.carry += elapsed;
        let due = |play: &Self| (play.carry.max(0.) as u32).min(last.saturating_sub(play.game.tick()));
        let whole = due(self);
        let mut passed = Passed::default();
        while due(self) > 0 && self.commit()? {
            passed.beside += 1;
        }
        // Nothing had begun yet, or somebody changed the game.
        if passed.beside == 0 {
            for i in 0..due(self).min(MOST) {
                if self.game.ended() {
                    break;
                }
                input(&mut self.game, i == 0)?;
                self.game.advance_profiled(1)?;
                self.carry -= 1.;
                passed.here += 1;
            }
        }
        self.carry = self.carry.min(elapsed + LATE);
        let left = last.saturating_sub(self.game.tick());
        if self.ahead.is_none() && left > 0 && !self.game.ended() {
            input(&mut self.game, passed.here == 0)?;
            self.ahead = self.game.begin_ahead(whole.clamp(1, MOST).min(left));
            passed.begun = self.ahead.is_some();
        }
        Ok(passed)
    }
}
