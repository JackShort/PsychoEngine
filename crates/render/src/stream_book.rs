//! Request and compressed residency state for disk and browser readers.
//! A delivery has one owner through read, optional decode, and installation.
//! The caller keeps the payload, keyed by the small ticket allocated once per
//! name in this generation. No payload crosses this interface.
use crate::level_policy::{pe_level_cell, pe_level_page};
use crate::stream_policy::pe_stream_tile;
use std::collections::{HashMap, VecDeque};
use wasm_bindgen::prelude::wasm_bindgen;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Free,
    Reading,
    Waiting,
    Decoding,
    Ready,
}

#[derive(Clone, Copy, Default)]
struct Ticket {
    stage: Stage,
    failures: u32,
    published: bool,
    requested: bool,
    cost: u32,
    older: u32,
    newer: u32,
}

/// A bounded LRU. Both ends and both links use zero as their sentinel.
/// A bundle costs one page, a compressed virtual texture costs its byte size.
#[wasm_bindgen]
pub struct StreamBook {
    entries: Vec<Ticket>,
    oldest: u32,
    newest: u32,
    used: u64,
    limit: u64,
    retired: VecDeque<u32>,
    loading: u32,
    decoding: u32,
    ready: u32,
    failures: u32,
    waiting: VecDeque<u32>,
    idle: u32,
}

impl StreamBook {
    fn valid(&self, id: u32) -> bool {
        id != 0 && (id as usize) < self.entries.len()
    }

    fn ticket(&self, id: u32) -> Ticket {
        self.entries.get(id as usize).copied().unwrap_or_default()
    }

    fn stage(&mut self, id: u32, next: Stage) {
        let entry = &mut self.entries[id as usize];
        match entry.stage {
            Stage::Reading => self.loading -= 1,
            Stage::Decoding => self.decoding -= 1,
            Stage::Ready => self.ready -= 1,
            _ => {}
        }
        entry.stage = next;
        match next {
            Stage::Reading => self.loading += 1,
            Stage::Decoding => self.decoding += 1,
            Stage::Ready => self.ready += 1,
            _ => {}
        }
    }

    fn unlink(&mut self, id: u32) {
        let t = self.ticket(id);
        if t.cost == 0 {
            return;
        }
        if t.older == 0 {
            self.oldest = t.newer;
        } else {
            self.entries[t.older as usize].newer = t.newer;
        }
        if t.newer == 0 {
            self.newest = t.older;
        } else {
            self.entries[t.newer as usize].older = t.older;
        }
        self.used -= u64::from(t.cost);
        self.entries[id as usize].cost = 0;
    }

    fn link(&mut self, id: u32, cost: u32) {
        let entry = &mut self.entries[id as usize];
        entry.cost = cost;
        entry.older = self.newest;
        entry.newer = 0;
        if self.newest == 0 {
            self.oldest = id;
        } else {
            self.entries[self.newest as usize].newer = id;
        }
        self.newest = id;
        self.used += u64::from(cost);
    }

    /// Touch an entry only when the reader really takes its bytes.
    pub fn touch(&mut self, id: u32) -> bool {
        let cost = self.ticket(id).cost;
        if cost == 0 {
            return false;
        }
        if id != self.newest {
            self.unlink(id);
            self.link(id, cost);
        }
        true
    }

    /// Admit a native job whose reader and decoder work in one operation.
    pub fn begin(&mut self, id: u32) -> bool {
        if !self.valid(id) || self.pending(id) {
            return false;
        }
        self.stage(id, Stage::Reading);
        true
    }

    pub fn pending(&self, id: u32) -> bool {
        self.ticket(id).stage != Stage::Free
    }

    pub fn resident(&self, id: u32) -> bool {
        self.ticket(id).cost != 0
    }
}

#[wasm_bindgen]
impl StreamBook {
    #[wasm_bindgen(constructor)]
    pub fn new(limit: u64) -> Self {
        Self {
            entries: vec![Ticket::default()],
            oldest: 0,
            newest: 0,
            used: 0,
            limit,
            retired: VecDeque::new(),
            loading: 0,
            decoding: 0,
            ready: 0,
            failures: 0,
            waiting: VecDeque::new(),
            idle: u32::MAX,
        }
    }

    pub fn register(&mut self) -> u32 {
        let id = self.entries.len() as u32;
        self.entries.push(Ticket::default());
        id
    }

    /// Replace or admit without disturbing the cache on an oversized read.
    pub fn store(&mut self, id: u32, cost: u32) -> bool {
        if !self.valid(id) || cost == 0 || u64::from(cost) > self.limit {
            return false;
        }
        self.unlink(id);
        while self.used > self.limit - u64::from(cost) {
            self.retired.push_back(self.oldest);
            self.unlink(self.oldest);
        }
        self.link(id, cost);
        true
    }

    /// A worker temporarily owns a resident page. The original reservation
    /// survives a decode error, but eviction or loss of the buffer wins.
    /// Returning the bytes is not another cache hit and never promotes them.
    pub fn reclaim(&mut self, id: u32, bytes: u32) -> bool {
        let t = self.ticket(id);
        if t.cost == 0 || !matches!(t.stage, Stage::Reading | Stage::Decoding) {
            return false;
        }
        if bytes != t.cost {
            self.unlink(id);
            return false;
        }
        true
    }

    pub fn evicted(&mut self) -> u32 {
        self.retired.pop_front().unwrap_or(0)
    }
    pub fn cached(&self) -> u64 {
        self.used
    }
    pub fn loading(&self) -> u32 {
        self.loading
    }
    pub fn decoding(&self) -> u32 {
        self.decoding
    }
    pub fn failed(&self) -> u32 {
        self.failures
    }
    pub fn attempts(&self, id: u32) -> u32 {
        self.ticket(id).failures
    }

    pub fn retry(&mut self) -> u32 {
        let n = self.failures;
        if n > 0 {
            for entry in &mut self.entries {
                entry.failures = 0;
            }
            self.failures = 0;
        }
        n
    }

    pub fn reject(&mut self, id: u32) {
        if !self.valid(id) {
            return;
        }
        self.finish(id);
        let entry = &mut self.entries[id as usize];
        if entry.failures == 0 {
            self.failures += 1;
        }
        entry.failures = entry.failures.saturating_add(1);
    }

    /// Queued for the renderer. Further requests are suppressed until take.
    pub fn queue(&mut self, id: u32) -> bool {
        if !self.valid(id) || !matches!(self.ticket(id).stage, Stage::Reading | Stage::Decoding) {
            return false;
        }
        self.stage(id, Stage::Ready);
        true
    }

    pub fn finish(&mut self, id: u32) {
        if !self.valid(id) {
            return;
        }
        if self.ticket(id).stage == Stage::Waiting {
            self.waiting.retain(|&other| other != id);
        }
        self.stage(id, Stage::Free);
    }

    /// Publish a manifest only after the renderer accepts it.
    pub fn publish(&mut self, id: u32) {
        if !self.valid(id) {
            return;
        }
        self.finish(id);
        self.entries[id as usize].published = true;
    }

    pub fn frame(&mut self, wanted: bool) {
        for &id in &self.waiting {
            self.entries[id as usize].requested = false;
        }
        self.idle = if wanted {
            0
        } else {
            self.idle.saturating_add(1)
        };
    }

    pub fn busy(&self, idle: u32) -> bool {
        self.loading > 0
            || self.decoding > 0
            || self.ready > 0
            || !self.waiting.is_empty()
            || self.idle < idle
    }

    /// Release the next unread arrival withdrawn by this frame's feedback.
    /// The owner drops only the first consumer's reference. An independent
    /// resident entry can still supply a later request.
    pub fn withdraw(&mut self) -> u32 {
        let Some(id) = self.waiting.iter().copied().find(|&id| !self.ticket(id).requested) else {
            return 0;
        };
        self.finish(id);
        id
    }

    /// 0 waits, 1 reads, 2 decodes a resident, 3 takes the first delivery
    /// of a page which is no longer (or never was) resident. The current
    /// feedback supplies the tile mask, format and ordering.
    pub fn tile(&mut self, id: u32, reads: u32, decoders: u32) -> u32 {
        if !self.valid(id) {
            return 0;
        }
        if self.ticket(id).stage == Stage::Waiting {
            self.entries[id as usize].requested = true;
            if self.decoding >= decoders {
                return 0;
            }
            self.finish(id);
            self.stage(id, Stage::Decoding);
            return if self.touch(id) { 2 } else { 3 };
        }
        let action = pe_stream_tile(
            self.pending(id),
            self.attempts(id) > 0,
            self.resident(id),
            self.loading + self.waiting.len() as u32,
            reads,
            self.decoding,
            decoders,
        );
        match action {
            1 => self.stage(id, Stage::Reading),
            2 => {
                self.touch(id);
                self.stage(id, Stage::Decoding);
            }
            _ => {}
        }
        action
    }

    /// 0 stale, 1 cached, 2 uncacheable. An uncacheable page still decodes
    /// once, with no eviction of useful entries or repeated network reads.
    pub fn fetched(&mut self, id: u32, bytes: u32) -> u32 {
        if self.ticket(id).stage != Stage::Reading {
            return 0;
        }
        // Every arrival keeps its read slot until a decoder accepts it or
        // feedback withdraws it. Admission to the LRU is independent.
        let cached = self.store(id, bytes);
        self.stage(id, Stage::Waiting);
        self.waiting.push_back(id);
        if cached { 1 } else { 2 }
    }

    pub fn once(&mut self, decoders: u32) -> u32 {
        if self.decoding >= decoders {
            return 0;
        }
        let Some(id) = self.waiting.pop_front() else {
            return 0;
        };
        self.stage(id, Stage::Decoding);
        id
    }

    pub fn page(&mut self, id: u32, limit: u32, present: bool) -> u32 {
        if !self.valid(id) {
            return 0;
        }
        let action = pe_level_page(
            self.pending(id),
            self.attempts(id),
            self.loading >= limit,
            present,
            false,
        );
        if action == 2 {
            self.stage(id, Stage::Reading);
        }
        action
    }

    /// The caller supplies file presence, never request history. Key zero
    /// represents a missing manifest or bundle in the signed inventory.
    pub fn cell(
        &mut self,
        id: u32,
        limit: u32,
        direct: bool,
        page: bool,
        paged: bool,
        manifest: u32,
        bundle: u32,
    ) -> u32 {
        if !self.valid(id) {
            return 0;
        }
        let action = pe_level_cell(
            self.pending(id),
            self.attempts(id),
            self.loading >= limit,
            direct,
            false,
            page,
            paged,
            self.valid(manifest),
            self.ticket(manifest).published,
            self.pending(manifest),
            self.attempts(manifest),
            self.valid(bundle),
            self.resident(bundle),
            self.pending(bundle),
            self.attempts(bundle),
        );
        match action {
            2 => self.stage(id, Stage::Reading),
            3 => self.stage(manifest, Stage::Reading),
            4 => self.stage(bundle, Stage::Reading),
            5 => {
                self.touch(bundle);
                self.stage(id, Stage::Decoding);
            }
            _ => {}
        }
        action
    }
}

/// Native IO addresses files by path. Keep these names out of the book so
/// browser readers can use their own intern table without UTF-8 round trips.
#[derive(Default)]
pub struct StreamNames(HashMap<String, u32>);

impl StreamNames {
    pub fn key(&mut self, book: &mut StreamBook, name: &str) -> u32 {
        if let Some(&id) = self.0.get(name) {
            return id;
        }
        let id = book.register();
        self.0.insert(name.to_owned(), id);
        id
    }
    pub fn find(&self, name: &str) -> u32 {
        self.0.get(name).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_book_keeps_residency_separate_from_delivery() {
        let mut b = StreamBook::new(10);
        let (a, c, d) = (b.register(), b.register(), b.register());
        assert_eq!(b.tile(a, 1, 1), 1);
        assert_eq!(b.tile(a, 1, 1), 0);
        assert_eq!(b.tile(c, 1, 1), 0);
        assert_eq!(b.fetched(a, 4), 1);
        assert_eq!(b.fetched(a, 2), 0);
        assert!(b.store(c, 6));
        assert_eq!(b.tile(a, 1, 1), 2);
        assert_eq!(b.tile(c, 1, 1), 0);
        assert!(b.store(d, 5));
        assert_eq!(b.evicted(), c);
        assert_eq!(b.evicted(), 0);
        assert_eq!(b.cached(), 9);
        assert!(b.queue(a));
        assert!(!b.queue(a));
        assert_eq!(b.tile(a, 1, 1), 0);
        b.finish(a);
        assert_eq!(b.tile(a, 1, 1), 2);
        b.reject(a);
        assert_eq!(b.tile(a, 1, 1), 0);
        assert_eq!(b.retry(), 1);
        assert_eq!(b.tile(a, 1, 1), 2);
        assert!(b.store(a, 3));
        assert_eq!(b.cached(), 8);
        assert!(!b.store(a, 11));
        assert_eq!(b.cached(), 8);
        assert_eq!(b.evicted(), 0);
    }

    #[test]
    fn stream_book_reclaims_only_unexpired_transfers() {
        let mut book = StreamBook::new(8);
        let a = book.register();
        let b = book.register();
        let c = book.register();
        assert!(book.store(a, 4));
        assert!(!book.reclaim(a, 4));
        assert_eq!(book.tile(a, 2, 1), 2);
        assert_eq!(book.tile(a, 2, 1), 0);
        assert!(book.store(b, 4));
        assert!(book.reclaim(a, 4));
        book.reject(a);
        assert_eq!(book.retry(), 1);
        assert!(book.store(c, 4));
        assert_eq!(book.evicted(), a);
        assert!(book.begin(b));
        assert!(book.store(a, 4));
        assert_eq!(book.evicted(), b);
        assert!(!book.reclaim(b, 4));
        book.finish(b);
        assert_eq!(book.cached(), 8);
        assert_eq!(book.tile(a, 2, 1), 2);
        assert!(!book.reclaim(a, 0));
        book.reject(a);
        assert_eq!(book.cached(), 4);
        assert_eq!(book.retry(), 1);
        assert_eq!(book.tile(a, 2, 1), 1);
        assert!(!book.reclaim(0, 1));
    }

    #[test]
    fn stream_book_bypasses_tiny_cache_and_counts_large_native_budgets() {
        let mut b = StreamBook::new(0);
        let a = b.register();
        let c = b.register();
        assert_eq!(b.tile(a, 1, 0), 1);
        assert_eq!(b.fetched(a, 8), 2);
        assert_eq!(b.once(0), 0);
        assert_eq!(b.tile(c, 1, 1), 0);
        assert!(b.busy(0));
        assert_eq!(b.once(1), a);
        assert_eq!(b.once(1), 0);
        assert!(b.queue(a));
        b.finish(a);
        assert!(!b.busy(0));
        assert_eq!(b.cached(), 0);
        let mut large = StreamBook::new(16 << 30);
        for _ in 0..6 {
            let id = large.register();
            assert!(large.store(id, 1 << 30));
        }
        assert_eq!(large.cached(), 6 << 30);
        assert_eq!(large.evicted(), 0);
    }

    #[test]
    fn stream_book_holds_bounded_arrivals_across_eviction_and_withdrawal() {
        let mut b = StreamBook::new(4);
        let [a, c, d] = [b.register(), b.register(), b.register()];
        assert_eq!(b.tile(a, 2, 0), 1);
        assert_eq!(b.tile(c, 2, 0), 1);
        assert_eq!(b.fetched(a, 4), 1);
        assert_eq!(b.fetched(c, 4), 1);
        assert_eq!(b.evicted(), a);
        b.frame(true);
        assert_eq!(b.tile(a, 2, 0), 0);
        assert_eq!(b.tile(c, 2, 0), 0);
        assert_eq!(b.tile(d, 2, 0), 0);
        assert_eq!(b.withdraw(), 0);
        b.frame(true);
        assert_eq!(b.tile(a, 2, 1), 3);
        assert_eq!(b.tile(a, 2, 1), 0);
        assert_eq!(b.tile(d, 2, 1), 1);
        assert_eq!(b.withdraw(), c);
        assert_eq!(b.withdraw(), 0);
        assert!(b.resident(c));
        assert_eq!(b.fetched(d, 9), 2);
        b.frame(false);
        assert_eq!(b.withdraw(), d);
        assert_eq!(b.withdraw(), 0);
        b.finish(a);
        assert!(!b.busy(0));
        assert_eq!(b.tile(c, 2, 1), 2);
        assert_eq!(b.cached(), 4);
    }

    #[test]
    fn stream_book_cells_wait_for_installed_manifests_and_bound_retries() {
        let mut b = StreamBook::new(1);
        let (id, m, p, other) = (b.register(), b.register(), b.register(), b.register());
        assert_eq!(b.cell(id, 1, false, true, true, m, p), 3);
        assert_eq!(b.cell(id, 1, false, true, true, m, p), 0);
        assert!(b.queue(m));
        assert_eq!(b.cell(id, 1, false, true, true, m, p), 0);
        b.publish(m);
        assert_eq!(b.cell(id, 1, false, true, true, m, p), 4);
        assert_eq!(b.page(other, 1, true), 1);
        assert!(b.store(p, 1));
        b.finish(p);
        assert_eq!(b.page(other, 1, true), 2);
        for _ in 0..3 {
            assert_eq!(b.cell(id, 1, false, true, true, m, p), 5);
            assert_eq!(b.cell(id, 1, false, true, true, m, p), 0);
            b.reject(id);
        }
        assert_eq!(b.cell(id, 1, false, true, true, m, p), 0);
        assert_eq!(b.failed(), 1);
        assert_eq!(b.attempts(id), 3);
        assert_eq!(b.loading(), 1);
        assert_eq!(b.decoding(), 0);
        assert_eq!(b.page(0, 1, true), 0);
    }
}
