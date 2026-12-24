//! Cursor over `HistoryComponent` ring + `ContactTailComponent` contiguous overflow appendix.

use crate::events::{CONTACT, Event, event_id};
use crate::schema::{ContactTailComponent, HistoryComponent};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Store {
    Ring,
    Extra,
}

pub struct Cursor<'a> {
    target_id: &'a str,
    history: &'a HistoryComponent,
    tail: &'a ContactTailComponent,
    pub seq: u32,
    pub lost: u32,
    pub regular: u32,
    pub begin: u32,
    pub end: u32,
    /// Rows of the ring.
    pub rows: u32,
}

impl<'a> Cursor<'a> {
    pub fn new(
        target_id: &'a str,
        history: &'a HistoryComponent,
        tail: &'a ContactTailComponent,
    ) -> Self {
        Self {
            target_id,
            history,
            tail,
            seq: history.sequence,
            lost: history.lost,
            regular: history.regular,
            begin: history.extra_from,
            end: history.extra_to,
            rows: history.rows() as u32,
        }
    }

    /// Visit only regular ring records in descending logical order.
    pub fn latest_regular(&self, offset: u32) -> Option<(u32, usize)> {
        if offset >= self.regular.min(self.rows) {
            return None;
        }
        let raw = self.seq.checked_sub(offset)?;
        let seq = if raw <= self.end && self.seq.saturating_sub(self.end) < self.rows {
            raw.saturating_sub(self.end.saturating_sub(self.begin))
        } else {
            raw
        };
        (seq > self.lost).then(|| {
            (
                seq,
                (self.regular - offset - 1) as usize % self.rows as usize,
            )
        })
    }

    fn slot(&self, sequence: u32) -> Option<(Store, usize)> {
        if sequence <= self.lost || sequence > self.seq {
            return None;
        }
        if sequence > self.begin && sequence <= self.end {
            let at = (sequence - self.begin - 1) as usize;
            return (at < self.tail.part.len()).then_some((Store::Extra, at));
        }
        let skip = if sequence <= self.begin && self.seq.saturating_sub(self.end) < self.rows {
            self.end.saturating_sub(self.begin)
        } else {
            0
        };
        let distance = self.seq.checked_sub(sequence)?.checked_sub(skip)?;
        if distance >= self.regular.min(self.rows) {
            return None;
        }
        let at = (self.regular - distance - 1) as usize % self.rows as usize;
        Some((Store::Ring, at))
    }

    /// A contact in the overflow appendix cannot own a cosmetic debris emission.
    pub fn emitter(&self, seq: u32) -> Option<(u32, u32, usize, Event)> {
        let (Store::Ring, at) = self.slot(seq)? else {
            return None;
        };
        let (tick, event) = self.read_one(Store::Ring, at);
        Some((tick, event_id(self.target_id, seq), at, event))
    }

    pub fn single(&self, seq: u32) -> Option<(u32, Event)> {
        let (store, at) = self.slot(seq)?;
        Some(self.read_one(store, at))
    }

    pub fn batch(&self, base: u32, count: usize) -> ([u32; 32], [Event; 32]) {
        let mut ticks = [0u32; 32];
        let mut items = [Event::default(); 32];
        for i in 0..count.min(32) {
            let seq = base + i as u32 + 1;
            if let Some((store, at)) = self.slot(seq) {
                let (t, e) = self.read_one(store, at);
                ticks[i] = t;
                items[i] = e;
            }
        }
        (ticks, items)
    }

    fn read_one(&self, store: Store, at: usize) -> (u32, Event) {
        match store {
            Store::Ring => {
                let h = self.history;
                (
                    h.tick.get(at).copied().unwrap_or(0),
                    Event {
                        kind: h.kind.get(at).copied().unwrap_or(0),
                        part: h.part.get(at).copied().unwrap_or(0),
                        bond: h.bond.get(at).copied().unwrap_or(0),
                        point: h.point.get(at).copied().unwrap_or([0.0; 3]),
                        cause: h.cause.get(at).copied().unwrap_or(0),
                        material: h.material.get(at).copied().unwrap_or(0),
                        input: h.input.get(at).copied().unwrap_or(0.0),
                        applied: h.applied.get(at).copied().unwrap_or(0.0),
                    },
                )
            }
            Store::Extra => {
                let t = self.tail;
                (
                    t.tick,
                    Event {
                        kind: CONTACT,
                        part: t.part.get(at).copied().unwrap_or(0),
                        bond: 0,
                        point: [
                            t.x.get(at).copied().unwrap_or(0.0),
                            t.y.get(at).copied().unwrap_or(0.0),
                            t.z.get(at).copied().unwrap_or(0.0),
                        ],
                        cause: t.cause.get(at).copied().unwrap_or(0),
                        material: t.material.get(at).copied().unwrap_or(0),
                        input: t.input.get(at).copied().unwrap_or(0.0),
                        applied: 0.0,
                    },
                )
            }
        }
    }
}
