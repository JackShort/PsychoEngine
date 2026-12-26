//! Timestamps between passes, made only while somebody measures.
//!
//! The timers of [`crate::timing`] stand inside single passes and leave gaps. A part here goes
//! around a group of passes, whoever records them, so what is left without a name is work that
//! nobody wrapped. Nothing is split and nothing submitted for it.
use crate::{gpu::empty, gpu_parts::Name};
use wgpu::{self as w, Buffer, BufferUsages as B, Device, QuerySet};

/// Timestamps in a frame. Parts past them have no name.
const LIMIT: u32 = 256;
/// Bytes of one frame's timestamps, as large as a resolve must be aligned.
pub(crate) const STRIDE: u64 = (LIMIT as u64 * 8).next_multiple_of(w::QUERY_RESOLVE_BUFFER_ALIGNMENT);

/// The timestamps around a group of passes, by their places in the set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Part {
    pub name: Name,
    pub from: u32,
    pub to: u32,
    /// Submitted on its own before the frame.
    pub ahead: bool,
}
/// Which timestamps the parts of a frame take.
#[derive(Default)]
struct Places {
    used: u32,
    open: bool,
    parts: Vec<Part>,
}
impl Places {
    fn next(&mut self) -> u32 {
        self.used += 1;
        self.used - 1
    }
    /// The timestamp to write where a part begins. It also ends the one before.
    fn begin(&mut self, name: Name, ahead: bool) -> Option<u32> {
        // One more has to be left for its end.
        if self.used + 2 > LIMIT {
            return self.end();
        }
        let at = self.next();
        if let Some(last) = self.parts.last_mut().filter(|_| self.open) {
            last.to = at;
        }
        self.parts.push(Part { name, from: at, to: at, ahead });
        self.open = true;
        Some(at)
    }
    fn end(&mut self) -> Option<u32> {
        if !std::mem::take(&mut self.open) {
            return None;
        }
        let at = self.next();
        self.parts.last_mut()?.to = at;
        Some(at)
    }
}
pub(crate) struct Marks {
    set: QuerySet,
    places: Places,
}
// Only a desktop player can turn them on.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl Marks {
    /// Nothing where the card can write timestamps only inside passes.
    pub fn new(d: &Device) -> Option<Self> {
        let able = d.features().contains(w::Features::TIMESTAMP_QUERY | w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        able.then(|| Self {
            set: d.create_query_set(&w::QuerySetDescriptor { label: Some("GPU frame parts"), ty: w::QueryType::Timestamp, count: LIMIT }),
            places: Places::default(),
        })
    }
    /// What `commands` record from here on counts as `name`.
    pub fn begin(&mut self, commands: &mut w::CommandEncoder, name: Name) {
        self.write(commands, |p| p.begin(name, false));
    }
    /// The same for commands that are submitted before those of the frame.
    pub fn ahead(&mut self, commands: &mut w::CommandEncoder, name: Name) {
        self.write(commands, |p| p.begin(name, true));
    }
    pub fn end(&mut self, commands: &mut w::CommandEncoder) {
        self.write(commands, Places::end);
    }
    fn write(&mut self, commands: &mut w::CommandEncoder, place: impl FnOnce(&mut Places) -> Option<u32>) {
        if let Some(at) = place(&mut self.places) {
            commands.write_timestamp(&self.set, at);
        }
    }
    /// Copy the frame's timestamps to `row` of `to`, and start over.
    pub fn resolve(&mut self, commands: &mut w::CommandEncoder, to: &Buffer, row: u32) -> Vec<Part> {
        self.end(commands);
        let places = std::mem::take(&mut self.places);
        if places.used > 0 {
            commands.resolve_query_set(&self.set, 0..places.used, to, u64::from(row) * STRIDE);
        }
        places.parts
    }
    /// Room for the timestamps of `frames` frames.
    pub fn rows(d: &Device, frames: u32) -> Buffer {
        empty(d, "GPU frame part times", B::QUERY_RESOLVE | B::COPY_SRC, (STRIDE * u64::from(frames)) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_that_touch_share_a_timestamp() {
        let mut p = Places::default();
        let [a, b, c] = ["a", "b", "c"].map(Name::Pass);
        assert_eq!(p.end(), None);
        assert_eq!([p.begin(a, true), p.end(), p.end(), p.begin(b, false), p.begin(c, false), p.end()], [Some(0), Some(1), None, Some(2), Some(3), Some(4)]);
        let part = |name, from, to, ahead| Part { name, from, to, ahead };
        assert_eq!(p.parts, [part(a, 0, 1, true), part(b, 2, 3, false), part(c, 3, 4, false)]);
    }

    #[test]
    fn a_frame_with_too_many_parts_keeps_the_first_whole() {
        let mut p = Places::default();
        for _ in 0..1000 {
            p.begin(Name::Pass("a"), false);
            p.end();
        }
        assert_eq!((p.used, p.parts.len()), (LIMIT, LIMIT as usize / 2));
        assert!(p.parts.iter().all(|p| p.to == p.from + 1 && p.to < LIMIT));
        let mut p = Places::default();
        for _ in 0..1000 {
            p.begin(Name::Pass("a"), false);
        }
        assert!(p.used == LIMIT && !p.open && p.parts.iter().all(|p| p.to == p.from + 1 && p.to < LIMIT));
    }
}
