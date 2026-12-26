//! The game and its clock. The next ticks are worked out beside the picture that shows the last
//! one, so a frame takes as long as the slower of the two and not as long as both.
//!
//! A picture between two ticks needs the state after the later one. That state is there when its
//! time has come, if the tick began a frame earlier, with the input of that frame. A picture that
//! took long owes several ticks. The next one waits for the first of them, and takes the others
//! when they are finished. Waiting for all would make it late too, and so on for as long as a tick
//! needs most of the time that it stands for. Whoever reads the game sees the last tick that was
//! committed. Whoever changes it gets it with all ticks committed that had begun, because these
//! know nothing of the change.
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

/// How many ticks may be on their way when one of them takes `tick` milliseconds and all else in
/// the last picture took `rest`. Input waits for as long as the ticks before it take.
fn most(tick: f64, rest: f64) -> u32 {
    (rest.max(ROOM) / tick.max(0.01)).round().clamp(2., f64::from(MOST)) as u32
}
/// How many of them there should be after a picture, for the next one that comes after `elapsed`.
fn wanted(carry: f64, elapsed: f64, most: u32) -> u32 {
    ((carry + elapsed).max(0.) as u32).clamp(1, most)
}

/// Keep shader time on the same two committed ticks as the camera and poses. The
/// backlog can include several ticks, and shrinks abruptly after a slow frame.
pub(crate) fn presentation_clock(tick: u32, carry: f64, moving: bool) -> (f64, f64) {
    let alpha = if moving { carry.clamp(0., 1.) } else { 1. };
    (alpha, world::particles::trail_seconds(tick, alpha as f32))
}

/// What happened to the ticks in one frame.
#[derive(Default)]
pub struct Passed {
    /// Committed after another thread worked them out, or worked out here.
    pub beside: u32,
    pub here: u32,
    /// The first tick that began in this frame. It got what happened only once, like a click.
    pub first: Option<u32>,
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
    /// Commit the next tick. False when none has begun, and then nobody is at work on any.
    fn commit(&mut self) -> Res<bool> {
        let Some(ahead) = &mut self.ahead else { return Ok(false) };
        let more = self.game.take_ahead(ahead);
        if !matches!(more, Ok(true)) || self.game.ended() {
            let ahead = self.ahead.take().expect("ticks on their way");
            self.game.end_ahead(ahead);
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
    /// milliseconds went by since the last time. `input` comes before a tick begins, with the
    /// tick before it, and with true for the first of them.
    pub fn pass(&mut self, elapsed: f64, picture: f64, last: u32, mut input: impl FnMut(&mut Game, u32, bool) -> Res<()>) -> Res<Passed> {
        self.carry += elapsed;
        let due = |play: &Self| (play.carry.max(0.) as u32).min(last.saturating_sub(play.game.tick()));
        let most = most(self.tick_ms, picture - self.waited);
        let begin = std::time::Instant::now();
        let mut passed = Passed::default();
        while due(self) > 0 && (passed.beside == 0 || self.ahead.as_mut().is_some_and(Ahead::ready)) && self.commit()? {
            passed.beside += 1;
        }
        // Nothing had begun yet, or somebody changed the game.
        if passed.beside == 0 {
            for _ in 0..due(self).min(most) {
                if self.game.ended() {
                    break;
                }
                let tick = self.game.tick();
                input(&mut self.game, tick, passed.first.is_none())?;
                passed.first.get_or_insert(tick + 1);
                self.game.advance_profiled(1)?;
                self.carry -= 1.;
                self.measure();
                passed.here += 1;
            }
        }
        self.waited = begin.elapsed().as_secs_f64() * 1000.;
        self.carry = self.carry.min(elapsed + LATE);
        for _ in self.begun() - self.game.tick()..wanted(self.carry, elapsed, most) {
            let begun = self.begun();
            if begun >= last || self.game.ended() {
                break;
            }
            match &mut self.ahead {
                Some(ahead) if self.game.may_extend(ahead) => {
                    input(&mut self.game, begun, passed.first.is_none())?;
                    self.game.extend_ahead(ahead);
                }
                // These have to be over before the next one can begin.
                Some(_) if begun > self.game.tick() => break,
                _ => {
                    self.settle();
                    input(&mut self.game, begun, passed.first.is_none())?;
                    self.ahead = self.game.begin_ahead(1);
                    if self.ahead.is_none() {
                        break;
                    }
                }
            }
            passed.first.get_or_insert(begun + 1);
        }
        Ok(passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_follow_the_displayed_tick_when_play_falls_behind() {
        assert_eq!(presentation_clock(0, 0.5, true), (0.5, 0.));
        assert_eq!(presentation_clock(61, -2., true), (0., 1.));
        assert_eq!(presentation_clock(61, 0.5, true), (0.5, 60.5 / 60.));
        assert_eq!(presentation_clock(61, 0.5, false), (1., 61. / 60.));
        // A 240 ms frame, then 17 ms. The cap in pass discards part of the
        // backlog. Using tick + carry here made effects rewind by 142 ms.
        assert_eq!(presentation_clock(411, 13.54, true), (1., 411. / 60.));
        assert_eq!(presentation_clock(412, 4.02, true), (1., 412. / 60.));
    }

    /// Milliseconds of a picture and ticks per second after a while, when a tick takes `tick` and
    /// all else in a picture `rest`. One picture in between took a quarter of a second.
    fn after_a_while(tick: f64, rest: f64) -> (f64, f64) {
        let (mut picture, mut carry, mut now) = (rest, 0f64, 0f64);
        // When each tick on its way is finished, and when the thread is.
        let (mut flying, mut free) = (std::collections::VecDeque::from([tick]), tick);
        let (mut ticks, mut time, mut pictures) = (0., 0., 0.);
        for i in 0..600 {
            let elapsed = picture.min(240.) * 0.06;
            carry += elapsed;
            let (begin, mut taken) = (now, 0);
            while carry >= 1. && (taken == 0 || flying.front().is_some_and(|at| *at <= now)) && let Some(at) = flying.pop_front() {
                now = now.max(at);
                carry -= 1.;
                taken += 1;
            }
            carry = carry.min(elapsed + LATE);
            for _ in flying.len() as u32..wanted(carry, elapsed, most(tick, picture)) {
                free = free.max(now) + tick;
                flying.push_back(free);
            }
            now += if i == 200 { 250. } else { rest };
            picture = now - begin;
            if i >= 300 {
                ticks += f64::from(taken);
                time += picture;
                pictures += 1.;
            }
        }
        (time / pictures, ticks / time * 1000.)
    }
    #[test]
    fn a_game_that_needs_all_the_time_slows_down_and_not_the_picture() {
        // One tick takes longer than it stands for: slow motion.
        let (picture, ticks) = after_a_while(18., 16.);
        assert!(picture <= 18.1 && ticks > 55., "{picture} {ticks}");
        // It keeps up when it can, however long the rest of the picture takes, and no picture
        // waits because an earlier one was late.
        for (tick, rest) in [(9., 16.6), (15., 16.6), (9., 70.), (14., 40.), (15., 25.), (2., 150.)] {
            let (picture, ticks) = after_a_while(tick, rest);
            assert!(picture <= rest + 0.1 && (ticks - 60.).abs() < 1.5, "{tick} {rest}: {picture} {ticks}");
        }
    }
}
