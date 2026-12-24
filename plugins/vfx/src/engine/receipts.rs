//! A bounded request history. Active instance request IDs remain reserved
//! until release even if a long run has evicted their receipt.
use super::*;

pub(super) const PLAY: u32 = 1;
pub(super) const BURST: u32 = 2;
pub const PARTIAL: u32 = 8;

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Receipt {
    pub id: u32,
    pub handle: u32,
    pub kind: u32,
    pub status: u32,
    pub emitter: u32,
    pub requested: u32,
    pub admitted: u32,
    pub dropped: u32,
    pub applied_tick: u32,
    pub(super) offset: u32,
}

impl State {
    /// Never overwrite the status of a pending burst, including on pause.
    /// Grows dynamically beyond the baseline ring capacity when all slots hold queued bursts.
    pub(super) fn remember(&mut self, r: Receipt) -> bool {
        if self.receipts.len() < REQUESTS {
            self.receipts.push(r);
            self.next_receipt = (self.receipts.len() % REQUESTS) as u32;
            return true;
        }
        let cap = self.receipts.len();
        for _ in 0..cap {
            let at = (self.next_receipt as usize) % cap;
            self.next_receipt = ((at + 1) % cap) as u32;
            if self.receipts[at].status != QUEUED {
                self.receipts[at] = r;
                return true;
            }
        }
        if cap >= MAX_REQUESTS {
            return false;
        }
        self.receipts.push(r);
        self.next_receipt = 0;
        true
    }
    pub fn receipt(&self, id: u32) -> Receipt {
        if id != 0 {
            if let Some(r) = self.receipts.iter().find(|r| r.id == id) {
                let mut result = *r;
                if self.inspect(result.handle).is_none() {
                    result.status = EXPIRED
                }
                return result;
            }
            if let Some(i) = self
                .instances
                .iter()
                .find(|i| i.active() && i.request == id)
            {
                return Receipt {
                    id,
                    handle: i.handle,
                    status: ACCEPTED,
                    kind: PLAY,
                    ..Receipt::default()
                };
            }
        }
        Receipt {
            id,
            status: MISSING,
            ..Receipt::default()
        }
    }
    pub(super) fn recorded(&self, id: u32, kind: u32, handle: u32) -> Option<Reply> {
        if id == 0 {
            return Some(reply(0, REJECTED));
        }
        let r = self.receipt(id);
        if r.status == MISSING {
            return None;
        }
        let status = if r.kind != kind || (handle != 0 && r.handle != handle) {
            REJECTED
        } else if r.status == EXPIRED {
            EXPIRED
        } else {
            DUPLICATE
        };
        Some(reply(r.handle, status))
    }
    pub(super) fn cancel_requests(&mut self, handle: u32) {
        for r in &mut self.receipts {
            if r.handle == handle && r.status == QUEUED {
                r.dropped = r.requested;
                r.status = REJECTED;
                r.applied_tick = self.tick;
            }
        }
    }
    #[inline(never)]
    pub(super) fn resolve_bursts(&mut self, handle: u32, e: &Emitter, total: u32, admitted: u32) {
        let first = if e.flags & REPLACE != 0 {
            total - admitted
        } else {
            0
        };
        for r in &mut self.receipts {
            if r.status != QUEUED || r.handle != handle || r.emitter != e.key {
                continue;
            }
            r.applied_tick = self.tick;
            let end = (first + admitted).min(r.offset + r.requested);
            r.admitted = end.saturating_sub(first.max(r.offset));
            r.dropped = r.requested - r.admitted;
            r.status = if r.dropped == 0 {
                ACCEPTED
            } else if r.admitted == 0 {
                FULL
            } else {
                PARTIAL
            };
        }
    }
}
