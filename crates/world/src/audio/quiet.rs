//! Voices that nobody can hear. Such a voice keeps its place in time and gives
//! up its filters. The decision follows from the mix clock, the controls and
//! the places of the game alone, so a film and a running game decide alike,
//! whatever the size of their blocks.
//!
//! Each voice has an upper estimate of its level: the amplitude its graph or
//! clip can have, times the gains on its way to the ears. It rests once the
//! estimate has stayed under `SILENCE` for `HOLD`, and longer when its graph
//! rings longer. It is back in the sample in which the estimate reaches
//! `SILENCE`. The samples just before are rendered again, so that filters and
//! ear delays ring as if the voice had never paused. When a whole crowd comes
//! back, the loudest do so at once and the others within the next blocks, so
//! that no block has to render too much again.
use super::acoustics::BLOCK;

/// 84 dB below full scale. The estimate is of the greatest amplitude, and
/// a voice under it measures 90 dB and more below full scale.
const SILENCE: f32 = 6.3e-5;
/// `SILENCE` holds for as many voices as a mix allows by default. More of them
/// may be a little louder together, so each has to be quieter.
pub(super) fn floor(voices: usize) -> f32 {
    SILENCE * (64. / voices.max(64) as f32).sqrt()
}
/// Blocks a voice stays under `SILENCE` before it rests, so that one that
/// swings around it does not come and go.
const HOLD: u64 = 48;
/// Blocks between two looks at a voice that is awake.
const PACE: u64 = 8;
/// A graph that rings for longer than this many samples goes on running. To
/// render more of it at once would hold up the mix.
pub(super) const CATCH_UP: u32 = 2048;
/// Samples that the ears and the low-pass before them remember.
pub(super) const EARS: u32 = BLOCK;
/// Samples that may be rendered again in one block for voices that come back,
/// in a mix that allows this many voices. Half a block for each of them.
pub(super) fn share(voices: usize) -> u32 {
    voices.max(64) as u32 * (BLOCK / 2)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub(super) enum Rest {
    #[default]
    Awake,
    /// The graph runs and feeds the rooms. No path to the ears is computed.
    Unplaced,
    /// Only the clock runs.
    Asleep,
}
/// Greatest amplitudes a voice can have until the next look.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Loudness {
    /// At the ears, without any room.
    pub heard: f32,
    /// In the reverb of the rooms, whether or not the listener is near one.
    pub sent: f32,
}
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Hush {
    pub rest: Rest,
    /// The block of its age in which `heard` and in which either of the two
    /// was last loud enough.
    loud: [Option<u64>; 2],
}
impl Hush {
    /// Whether a voice has its own look at this age. The blocks count from its
    /// start, so that a film whose clock runs ahead decides alike.
    pub fn due(&self, age: u64) -> bool {
        // Masks, since each voice asks in each sample.
        let block = u64::from(BLOCK);
        age & (block - 1) == 0 && (self.rest != Rest::Awake || age & (PACE * block - 1) == 0)
    }
    /// Take a look at a voice of this age. `floor` is the least amplitude to
    /// hear. `ring` is how long the graph sounds after its input has ended.
    pub fn look(&mut self, age: u64, level: Loudness, floor: f32, ring: u32, may_sleep: bool) -> Rest {
        let block = age / u64::from(BLOCK);
        let heard = level.heard >= floor;
        for (last, loud) in self.loud.iter_mut().zip([heard, heard || level.sent >= floor]) {
            if loud {
                *last = Some(block)
            }
        }
        // A voice that has not been heard yet has nothing that could ring.
        let hold = HOLD.max(u64::from(ring / BLOCK) + PACE + 2);
        let still = self.loud.map(|last| last.is_none_or(|t| block - t >= hold));
        let rest = if still[1] && may_sleep && ring <= CATCH_UP {
            Rest::Asleep
        } else if still[0] {
            Rest::Unplaced
        } else {
            Rest::Awake
        };
        // It may come back at any look, and rests at its own only.
        if rest < self.rest || self.due(age) {
            self.rest = rest
        }
        self.rest
    }
}
