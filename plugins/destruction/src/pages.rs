//! The sequence space includes one contiguous contact appendix. Regular
//! records use a ring whose physical counter excludes that appendix. Queries
//! copy only consecutive occupied slices, splitting at both boundaries.
use super::*;
use events::{CONTACT, Event, T, TAIL};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Store {
    Ring,
    Extra,
}

pub struct Cursor {
    id: u32,
    pub seq: u32,
    pub lost: u32,
    pub regular: u32,
    pub begin: u32,
    pub end: u32,
}

impl Cursor {
    pub fn new(id: u32) -> Self {
        Self::at_head(id, read(id, HISTORY, key("sequence")))
    }
    pub fn at_head(id: u32, seq: u32) -> Self {
        Self {
            id,
            seq,
            lost: read(id, HISTORY, key("lost")),
            regular: read(id, HISTORY, key("regular")),
            begin: read(id, HISTORY, key("extraFrom")),
            end: read(id, HISTORY, key("extraTo")),
        }
    }

    /// Visit only regular records in descending order. Overflow contacts
    /// occupy a range of logical sequence numbers, but no physical ring cells.
    pub fn latest_regular(&self, offset: u32) -> Option<(u32, usize)> {
        if offset >= self.regular.min(H as u32) {
            return None;
        }
        let raw = self.seq - offset;
        let seq = if raw <= self.end && self.seq - self.end < H as u32 {
            raw - (self.end - self.begin)
        } else {
            raw
        };
        (seq > self.lost).then(|| (seq, (self.regular - offset - 1) as usize % H))
    }

    fn slot(&self, sequence: u32) -> Option<(Store, usize)> {
        if sequence <= self.lost || sequence > self.seq {
            return None;
        }
        if sequence > self.begin && sequence <= self.end {
            let at = (sequence - self.begin - 1) as usize;
            return (at < T).then_some((Store::Extra, at));
        }
        let skip = if sequence <= self.begin && self.seq - self.end < H as u32 {
            self.end - self.begin
        } else {
            0
        };
        let distance = self.seq - sequence - skip;
        if distance >= self.regular.min(H as u32) {
            return None;
        }
        let at = (self.regular - distance - 1) as usize % H;
        Some((Store::Ring, at))
    }
    /// A contact in the overflow appendix cannot own a cosmetic emission.
    pub fn emitter(&self, seq: u32) -> Option<(u32, u32, usize, Event)> {
        let (Store::Ring, at) = self.slot(seq)? else {
            return None;
        };
        let (tick, record) = self.block::<1>(Store::Ring, at, 1);
        Some((tick[0], events::event_id(self.id, seq), at, record[0]))
    }

    pub fn single(&self, seq: u32) -> Option<(u32, Event)> {
        let (store, at) = self.slot(seq)?;
        let (ticks, records) = self.block::<1>(store, at, 1);
        Some((ticks[0], records[0]))
    }

    pub fn batch(&self, base: u32, count: usize) -> ([u32; 32], [Event; 32]) {
        let mut ticks = [0; 32];
        let mut items = [Event::default(); 32];
        let mut i = 0;
        while i < count {
            let seq = base + i as u32 + 1;
            let (store, at) = self.slot(seq).expect("missing retained event");
            let mut n = 1;
            while i + n < count && self.slot(seq + n as u32) == Some((store, at + n)) {
                n += 1;
            }
            let (t, s) = self.block::<32>(store, at, n);
            ticks[i..i + n].copy_from_slice(&t[..n]);
            items[i..i + n].copy_from_slice(&s[..n]);
            i += n;
        }
        (ticks, items)
    }
    fn block<const CAP: usize>(
        &self,
        store: Store,
        at: usize,
        n: usize,
    ) -> ([u32; CAP], [Event; CAP]) {
        let id = self.id;
        let component = match store {
            Store::Ring => HISTORY,
            Store::Extra => TAIL,
        };
        macro_rules! column {
            ($field:literal, $zero:expr) => {{
                let mut x = [$zero; CAP];
                read_part(id, component, key($field), at, &mut x[..n]);
                x
            }};
        }
        let part = column!("part", 0u32);
        let cause = column!("cause", 0u32);
        let material = column!("material", 0u32);
        let input = column!("input", 0f32);
        let (tick, kind, bond, applied, point) = match store {
            Store::Ring => (
                column!("tick", 0u32),
                column!("kind", 0u32),
                column!("bond", 0u32),
                column!("applied", 0f32),
                column!("point", [0f32; 3]),
            ),
            Store::Extra => {
                let x = column!("x", 0f32);
                let y = column!("y", 0f32);
                let z = column!("z", 0f32);
                (
                    [read(id, component, key("tick")); CAP],
                    [CONTACT; CAP],
                    [0; CAP],
                    [0.; CAP],
                    core::array::from_fn(|i| [x[i], y[i], z[i]]),
                )
            }
        };
        let records = core::array::from_fn(|i| Event {
            kind: kind[i],
            part: part[i],
            bond: bond[i],
            point: point[i],
            cause: cause[i],
            material: material[i],
            input: input[i],
            applied: applied[i],
        });
        (tick, records)
    }
}
