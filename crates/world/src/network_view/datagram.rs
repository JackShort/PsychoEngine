//! Framing is independent of the QUIC transport. Both browser and
//! dedicated host bound memory and discard replays in the same way.
use std::collections::VecDeque;

pub const MAGIC: u8 = 0xD1;
pub const HEADER: usize = 7;
/// A frame is split into at most this many datagrams.
pub const MAX_FRAGMENTS: usize = 64;
/// Payload bytes per datagram. QUIC guarantees a little over 1,200 bytes on
/// any path, and a WebTransport datagram spends a few of them on its header.
pub const FRAGMENT_BYTES: usize = 1100;
/// The largest frame this path carries. Larger ones use the reliable channel.
pub const MAX_FRAME: usize = 65_536;
/// Frames a receiver holds while their other datagrams are in flight.
pub const MAX_PARTIAL: usize = 64;

/// Split one frame into datagrams: a magic byte, a frame number, this
/// datagram's index, the count, then a slice of the frame.
pub fn split(id: u32, frame: &[u8], chunk: usize) -> Option<Vec<Vec<u8>>> {
    let chunk = chunk.min(FRAGMENT_BYTES);
    let max_bytes = (chunk.saturating_mul(MAX_FRAGMENTS)).min(MAX_FRAME);
    if chunk == 0 || frame.is_empty() || frame.len() > max_bytes {
        return None;
    }
    let count = frame.len().div_ceil(chunk);
    Some(
        frame
            .chunks(chunk)
            .enumerate()
            .map(|(index, part)| {
                let mut out = Vec::with_capacity(HEADER + part.len());
                out.push(MAGIC);
                out.extend_from_slice(&id.to_be_bytes());
                out.push(index as u8);
                out.push(count as u8);
                out.extend_from_slice(part);
                out
            })
            .collect(),
    )
}

struct Partial {
    id: u32,
    parts: Vec<Option<Vec<u8>>>,
    missing: usize,
}

/// Puts frames back together. Datagrams may arrive in any order, more than
/// once or not at all. Memory is bounded: at most `MAX_PARTIAL` unfinished
/// frames of `MAX_FRAME` bytes, and the oldest is dropped for a new one.
#[derive(Default)]
pub struct Reassembly {
    partial: VecDeque<Partial>,
    /// Frames already delivered, so a late copy is not delivered again.
    done: VecDeque<u32>,
}
impl Reassembly {
    pub fn partial_len(&self) -> usize { self.partial.len() }
    pub fn done_len(&self) -> usize { self.done.len() }

    pub fn accept(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        if datagram.len() <= HEADER
            || datagram.len() > HEADER + FRAGMENT_BYTES
            || datagram[0] != MAGIC
        {
            return None;
        }
        let id = u32::from_be_bytes(datagram[1..5].try_into().ok()?);
        let (index, count) = (datagram[5] as usize, datagram[6] as usize);
        if count == 0 || count > MAX_FRAGMENTS || index >= count || self.done.contains(&id) {
            return None;
        }
        let body = &datagram[HEADER..];
        if count == 1 {
            self.finish(id);
            return Some(body.to_vec());
        }
        let slot = match self.partial.iter().position(|p| p.id == id) {
            Some(slot) => slot,
            None => {
                if self.partial.len() == MAX_PARTIAL {
                    self.partial.pop_front();
                }
                self.partial.push_back(Partial {
                    id,
                    parts: vec![None; count],
                    missing: count,
                });
                self.partial.len() - 1
            }
        };
        let entry = &mut self.partial[slot];
        if entry.parts.len() != count || entry.parts[index].is_some() {
            return None;
        }
        entry.parts[index] = Some(body.to_vec());
        entry.missing -= 1;
        if entry.missing > 0 {
            return None;
        }
        let entry = self.partial.remove(slot)?;
        self.finish(id);
        Some(entry.parts.into_iter().flatten().flatten().collect())
    }
    fn finish(&mut self, id: u32) {
        if self.done.len() == 64 {
            self.done.pop_front();
        }
        self.done.push_back(id);
    }
}
