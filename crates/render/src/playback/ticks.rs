//! When the sounds of a tick are heard. The game steps on the frames it draws
//! and the mix goes on by the device's periods, so a batch reaches the mix
//! sooner or later by many milliseconds. Every tick keeps its distance to the
//! next, and all of them wait about as long as the latest batch of the last
//! two seconds needed.
use std::collections::VecDeque;

/// The least time from now to a sound. The mix may start another part while
/// the game prepares its batch.
pub const SOON: f64 = 0.003;
/// How long a late batch is remembered.
const MEMORY: f64 = 2.;
/// What the first batches are allowed on top, before anything is known.
const GUESS: f64 = 0.012;
const KNOWN: f64 = 0.25;
/// Ticks without a new sound after which the wait may shrink. By a sixteenth
/// of the time that passes, which moves no sound audibly against the last one.
const SILENT: i64 = 6;
const SHRINK: f64 = 1. / 16.;
/// A wait only this much too long stays as it is.
const ROOM: f64 = 0.004;
/// More than this comes from another speed of the game, not from a late batch.
const FAR: f64 = 0.25;
/// Ticks an event may lie behind its batch.
const OLD: i64 = 12;
/// More ticks at once are a jump.
const JUMP: i64 = 30;

#[derive(Default)]
pub struct Ticks {
    /// When tick zero would sound, in the mix's seconds.
    base: Option<f64>,
    /// The earliest base that each recent batch allows, where no later batch
    /// needs a later one: when it came, and the base.
    needs: VecDeque<(f64, f64)>,
    first: f64,
    /// The tick and the need of the last batch.
    batch: Option<(i64, f64)>,
    /// The last tick with a new sound.
    sounded: i64,
    /// How often a batch came too late for the wait at the time.
    pub grown: u64,
}
impl Ticks {
    /// The game went somewhere else.
    pub fn reset(&mut self) {
        *self = Self { grown: self.grown, ..Default::default() };
    }
    /// The game has reached `tick`. `oldest` is the first tick of its events.
    pub fn batch(&mut self, tick: i64, oldest: Option<i64>, now: f64) {
        if tick < 0 {
            return;
        }
        if self.batch.is_some_and(|(before, _)| !(before..=before + JUMP).contains(&tick)) {
            self.reset();
        }
        let before = self.batch.map(|(tick, _)| tick);
        // A game that stands still says nothing about how late it is.
        if before == Some(tick) && oldest.is_none() {
            return;
        }
        let from = oldest.unwrap_or(tick).min(before.map_or(tick, |t| t + 1)).clamp(tick - OLD, tick);
        let need = now + SOON - from as f64 / 60.;
        if self.batch.is_none() {
            self.first = now;
        }
        self.batch = Some((tick, need));
        while self.needs.back().is_some_and(|n| n.1 <= need) {
            self.needs.pop_back();
        }
        self.needs.push_back((now, need));
        while self.needs.front().is_some_and(|n| n.0 < now - MEMORY) {
            self.needs.pop_front();
        }
        let Some(base) = self.base else {
            return;
        };
        if base - need > FAR {
            self.reset();
            self.first = now;
            self.batch = Some((tick, need));
            self.needs.push_back((now, need));
            return;
        }
        // A hang leaves a long wait. It ends even if the sounds since leave no pause.
        let excess = base - self.wanted(now) - ROOM;
        if tick - self.sounded >= SILENT || excess > 0.05 {
            let most = (tick - before.unwrap_or(tick)) as f64 / 60. * SHRINK;
            self.base = Some(base - excess.clamp(0., most));
        }
    }
    fn wanted(&self, now: f64) -> f64 {
        let peak = self.needs.front().map_or(0., |n| n.1);
        if now - self.first < KNOWN { peak + GUESS } else { peak }
    }
    /// The tick of the last batch.
    pub fn tick(&self) -> Option<i64> {
        self.batch.map(|(tick, _)| tick)
    }
    /// When something of `tick` is heard, `starts` if it is a new sound. All
    /// of a batch waits together when it came too late.
    pub fn time(&mut self, tick: i64, now: f64, starts: bool) -> Option<f64> {
        let (last, need) = self.batch?;
        let base = match self.base {
            Some(base) if base >= need => base,
            known => {
                self.grown += u64::from(known.is_some());
                // The needs already hold this batch's.
                self.wanted(now)
            }
        };
        self.base = Some(base);
        if starts {
            self.sounded = self.sounded.max(tick.min(last));
        }
        Some(base + tick as f64 / 60.)
    }
    /// How long the next tick waits from now on, in seconds.
    pub fn wait(&self, now: f64) -> Option<f64> {
        Some(self.base? + (self.batch?.0 + 1) as f64 / 60. - now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays `ticks` in batches. Returns when each tick's sound is heard.
    fn play(clock: &mut Ticks, batches: &[(i64, f64)], sounds: impl Fn(i64) -> bool) -> Vec<(i64, f64, f64)> {
        let mut heard = vec![];
        for &(tick, now) in batches {
            let from = clock.tick().map_or(tick, |t| t + 1);
            let loud: Vec<i64> = (from..=tick).filter(|t| sounds(*t)).collect();
            clock.batch(tick, loud.first().copied(), now);
            heard.extend(loud.iter().map(|&t| (t, now, clock.time(t, now, true).unwrap())));
        }
        heard
    }
    /// Frames of `every` ticks, each later by up to `late` seconds.
    fn frames(from: i64, count: i64, every: i64, late: f64) -> Vec<(i64, f64)> {
        (0..count)
            .map(|i| {
                let tick = from + i * every;
                (tick, tick as f64 / 60. + late * ((i * 7 % 11) as f64 / 10.))
            })
            .collect()
    }

    #[test]
    fn ticks_keep_their_distance_however_the_batches_come() {
        for (every, late) in [(1, 0.), (1, 0.008), (2, 0.01), (3, 0.02)] {
            let mut clock = Ticks::default();
            play(&mut clock, &frames(1, 90, every, late), |_| false);
            let heard = play(&mut clock, &frames(1 + 90 * every, 120, every, late), |_| true);
            for w in heard.windows(2) {
                assert!((w[1].2 - w[0].2 - 1. / 60.).abs() < 1e-9, "{w:?}");
            }
            assert!(heard.iter().all(|h| h.2 >= h.1 + SOON - 1e-9));
            // The latest batch is just in time, so nobody waits for nothing.
            let least = heard.iter().map(|h| h.2 - h.1).fold(f64::MAX, f64::min);
            assert!(least < SOON + ROOM + 1e-6, "{least} with batches {late} late");
        }
    }

    #[test]
    fn a_late_batch_moves_as_a_whole_and_the_wait_shrinks_again() {
        let mut clock = Ticks::default();
        play(&mut clock, &frames(1, 90, 1, 0.002), |_| false);
        let before = play(&mut clock, &frames(91, 30, 1, 0.002), |t| t % 10 == 0);
        // Four ticks come together after a hang of 50 ms.
        let hung = play(&mut clock, &[(124, 124. / 60. + 0.002)], |_| true);
        assert_eq!(hung.len(), 4);
        assert!(hung.windows(2).all(|w| (w[1].2 - w[0].2 - 1. / 60.).abs() < 1e-9) && hung[0].2 >= hung[0].1 + SOON - 1e-9);
        assert_eq!(clock.grown, 1);
        let after = play(&mut clock, &frames(125, 400, 1, 0.002), |t| t % 10 == 0);
        let wait = |h: &(i64, f64, f64)| h.2 - h.0 as f64 / 60.;
        assert!((wait(after.last().unwrap()) - wait(&before[2])).abs() < ROOM + 1e-6);
        // Never closer together by more than a sixteenth.
        assert!(after.windows(2).all(|w| w[1].2 - w[0].2 > (w[1].0 - w[0].0) as f64 / 60. * 0.937));
    }

    #[test]
    fn it_follows_another_speed_a_pause_and_a_jump() {
        for (name, rate) in [("slow", 0.25), ("fast", 4.)] {
            let mut clock = Ticks::default();
            let batches: Vec<_> = (0..200).map(|i| (i + 1, i as f64 / 60. / rate)).collect();
            for h in play(&mut clock, &batches, |_| true) {
                assert!(h.2 >= h.1 + SOON - 1e-9 && h.2 < h.1 + FAR + 0.05, "{name}: {h:?}");
            }
        }
        let mut clock = Ticks::default();
        play(&mut clock, &frames(1, 60, 1, 0.), |_| true);
        // The game stands still for three seconds, then goes on.
        clock.batch(60, None, 3.);
        let on = play(&mut clock, &[(61, 4.)], |_| true)[0];
        assert!(on.2 >= 4. + SOON - 1e-9 && on.2 < 4.02, "{on:?}");
        // Back to an earlier tick, and far ahead.
        for tick in [10, 5000] {
            clock.batch(tick, Some(tick), 5.);
            let at = clock.time(tick, 5., true).unwrap();
            assert!((5.002..5.02).contains(&at), "{tick} at {at}");
        }
    }
}
