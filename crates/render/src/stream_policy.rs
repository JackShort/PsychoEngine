//! Material and geometry request policy. The renderer supplies projected
//! coverage. Each host owns its reads, decoded assets and GPU submissions.
use std::collections::HashSet;
use wasm_bindgen::prelude::wasm_bindgen;

pub const OPENING_READS: usize = 4;
pub const OPENING_BYTES: usize = 256 << 20;
pub const BLOCK_READS: usize = 3;
pub const OPENING_UPLOAD_MS: u64 = 12;
pub const PLAY_UPLOAD_MS: u64 = 2;

#[derive(Clone, Copy)]
pub struct Candidate {
    pub slot: u32,
    pub flags: u32,
    pub early: bool,
    pub detail: bool,
    pub demand: f64,
    pub reading_base: bool,
}

impl Candidate {
    fn shared(self) -> bool {
        const MODEL: u32 = 32;
        self.flags & MODEL == 0
    }

    pub fn visible_base(self) -> bool {
        !self.detail && (self.early || self.shared() || self.demand > 0.)
    }

    fn priority(self, projected: f64) -> (i32, f64, i32) {
        const FUR_OR_ARMOUR: u32 = 8 | 16;
        const LEAVES: u32 = 2;
        let area = if self.shared() {
            projected.max(1. / 64.)
        } else {
            projected
        };
        let tier = match (self.detail, area > 0., projected > 0.) {
            (false, true, _) => 3,
            (true, _, true) => 2,
            (false, false, _) => 1,
            _ => 0,
        };
        let category = if self.early {
            3
        } else if !self.shared() {
            0
        } else if self.flags & FUR_OR_ARMOUR != 0 {
            2
        } else if self.flags & LEAVES != 0 {
            1
        } else {
            0
        };
        (tier, area, category)
    }
}

/// Re-evaluate at dispatch. A slot's own base always goes first. Let the
/// queue drain for visible detail instead of refilling it with unseen bases.
pub fn choose_material(
    requests: impl Iterator<Item = Candidate> + Clone,
    allow_detail: bool,
    reading_detail: bool,
) -> Option<usize> {
    let pending: HashSet<_> = requests
        .clone()
        .filter(|r| !r.detail)
        .map(|r| r.slot)
        .collect();
    let (mut choice, mut rank) = (None, (-1, -1., -1));
    let mut waiting = false;
    for (i, layer) in requests.enumerate() {
        let projected = if layer.early { 1. } else { layer.demand };
        if layer.detail {
            if pending.contains(&layer.slot) {
                continue;
            }
            if !allow_detail && projected > 0. {
                waiting = true;
            }
            if !allow_detail || layer.reading_base {
                continue;
            }
        }
        let priority = layer.priority(projected);
        if priority > rank {
            choice = Some(i);
            rank = priority;
        }
    }
    if waiting && !reading_detail && rank.0 < 2 {
        return None;
    }
    choice
}

#[wasm_bindgen]
pub fn pe_stream_decoders(reduced: bool, cores: u32) -> u32 {
    if reduced { 1 } else { (cores / 2).clamp(2, 8) }
}

#[wasm_bindgen]
pub fn pe_stream_background(reduced: bool, available: bool) -> bool {
    available && !reduced
}

/// Each [slot, relief, detail edge, resident edge] has space for up to two
/// [source index, desired edge, detail] requests after the input segment.
#[wasm_bindgen]
pub fn pe_stream_catalogue(reduced: bool, rows: &mut [f64]) -> i32 {
    if !rows.len().is_multiple_of(10) {
        return -1;
    }
    let (layers, requests) = rows.split_at_mut(rows.len() / 10 * 4);
    let edge = if reduced { 256. } else { 512. };
    let mut relief = HashSet::new();
    let mut count = 0;
    let mut admit = |i: usize, size, detail| {
        requests[count * 3..count * 3 + 3].copy_from_slice(&[i as f64, size, detail]);
        count += 1;
    };
    for (i, row) in layers.chunks_exact(4).enumerate() {
        if row[1] >= 0. {
            relief.insert(row[1] as u32);
        }
        if row[3] < edge {
            admit(i, edge, 0.);
        }
    }
    if !reduced {
        // Retain catalogue order within each pass, colour before relief.
        for is_relief in [false, true] {
            for (i, row) in layers.chunks_exact(4).enumerate() {
                if row[2] > 0. && row[3] < row[2] && relief.contains(&(row[0] as u32)) == is_relief
                {
                    admit(i, row[2], 1.);
                }
            }
        }
    }
    count as i32
}

#[wasm_bindgen]
pub fn pe_stream_material(
    allow_detail: bool,
    reading_detail: bool,
    visible_only: bool,
    rows: &[f64],
) -> i32 {
    if !rows.len().is_multiple_of(6) {
        return -1;
    }
    let mut layers = rows.chunks_exact(6).map(|r| Candidate {
        slot: r[0] as u32,
        flags: r[1] as u32,
        early: r[2] != 0.,
        detail: r[3] != 0.,
        demand: r[4],
        reading_base: r[5] != 0.,
    });
    let chosen = if visible_only {
        layers.position(Candidate::visible_base)
    } else {
        choose_material(layers, allow_detail, reading_detail)
    };
    chosen.map_or(-1, |i| i as i32)
}

/// First the queue, then the catalogue. Rows are [slot, detail, goal,
/// file, busy or failed]. Replace the final lane with the admission result.
#[wasm_bindgen]
pub fn pe_stream_goals(queued: usize, rows: &mut [f64]) -> bool {
    if !rows.len().is_multiple_of(5) || queued > rows.len() / 5 {
        return false;
    }
    let mut seen = HashSet::new();
    for (i, row) in rows.chunks_exact_mut(5).enumerate() {
        let existing = i < queued;
        let keep = (existing && row[1] == 0.)
            || (row[2] > 0.
                && (existing || (row[3] > 0. && row[4] == 0.))
                && seen.insert(row[0] as u32));
        row[4] = u8::from(keep).into();
    }
    true
}

/// During opening, finish early bases first. A lone large file still makes
/// progress. Reading and staged edges precede [early, detail, edge] rows.
#[wasm_bindgen]
pub fn pe_stream_opening(active: usize, held: usize, rows: &[f64]) -> i32 {
    if active >= OPENING_READS || held > rows.len() || !(rows.len() - held).is_multiple_of(3) {
        return -1;
    }
    let (edges, queue) = rows.split_at(held);
    let detail = edges.iter().all(|e| *e > 512.);
    let best = queue
        .chunks_exact(3)
        .position(|r| r[0] != 0. && r[1] == 0.)
        .or_else(|| queue.chunks_exact(3).position(|r| detail && r[0] != 0.));
    let Some(index) = best else {
        return -1;
    };
    let bytes = |e: f64| e * e * 32. / 3.;
    let used = edges.iter().copied().map(bytes).sum::<f64>();
    if held > 0 && used + bytes(queue[index * 3 + 2]) > OPENING_BYTES as f64 {
        return -1;
    }
    index as i32
}

/// Readiness follows resident mip levels. A missing base may still be
/// supplied by the complete detail pyramid of the same material.
#[wasm_bindgen]
pub fn pe_stream_ready(reduced: bool, limited: bool, rows: &mut [f64]) -> bool {
    if rows.is_empty() || !rows.len().is_multiple_of(6) {
        return false;
    }
    let (mut ready, mut total, mut failed) = (0., 0., 0.);
    for r in rows.chunks_exact(6).filter(|r| r[0] != 0.) {
        let edge = if reduced {
            256.
        } else if r[1] > 0. {
            r[1]
        } else {
            512.
        };
        total += 1.;
        if r[2] >= edge || (limited && r[2] >= 512. && r[3] == 0.) {
            ready += 1.;
        } else if r[if reduced { 4 } else { 5 }] != 0. {
            failed += 1.;
        }
    }
    rows[..3].copy_from_slice(&[ready, total, failed]);
    true
}

/// Uncompressed 2048 pairs with mips exceed 42 MiB. Block compression leaves
/// room for two concurrent upgrades and a third base map. Return -1 to wait,
/// zero to admit a base only or one to admit either.
#[wasm_bindgen]
pub fn pe_stream_read(
    blocks: bool,
    active: usize,
    pages: usize,
    staged: usize,
    ready: usize,
    detail: usize,
    started: usize,
) -> i32 {
    let capacity = if blocks { BLOCK_READS } else { 2 };
    if active >= capacity || staged >= capacity || (!blocks && started > 0) {
        return -1;
    }
    i32::from(if blocks {
        detail < 2
    } else {
        active == 0 && pages == 0 && ready == 0
    })
}

#[wasm_bindgen]
pub fn pe_stream_upload_ms(opening: bool, page_worker: bool) -> f64 {
    if opening {
        OPENING_UPLOAD_MS as f64
    } else if page_worker {
        1.
    } else {
        PLAY_UPLOAD_MS as f64
    }
}

#[wasm_bindgen]
pub fn pe_stream_decode(ordinal: u32, bytes: f64) -> bool {
    ordinal <= 24 && bytes <= (12 << 20) as f64
}

#[wasm_bindgen]
pub fn pe_stream_timeout(elapsed_ms: f64) -> bool {
    elapsed_ms > 800.
}

#[wasm_bindgen]
pub fn pe_stream_capacity(active: u32, staged: u32) -> u32 {
    64_u32.saturating_sub(active).saturating_sub(staged)
}

/// Renderer-ranked [id, held, failed, present]. Replace present with the
/// decision, admitting each file only once within the remaining capacity.
#[wasm_bindgen]
pub fn pe_stream_pages(capacity: usize, rows: &mut [u32]) -> bool {
    if !rows.len().is_multiple_of(4) {
        return false;
    }
    let mut seen = HashSet::with_capacity(capacity.min(rows.len() / 4));
    for row in rows.chunks_exact_mut(4) {
        row[3] = u32::from(
            seen.len() < capacity
                && row[1] == 0
                && row[2] == 0
                && row[3] != 0
                && seen.insert(row[0]),
        );
    }
    true
}

/// A cache hit only starts work when a decoder is free.
#[wasm_bindgen]
pub fn pe_stream_tile(
    pending: bool,
    failed: bool,
    cached: bool,
    loading: u32,
    fetches: u32,
    decoding: u32,
    decoders: u32,
) -> u32 {
    if pending || failed {
        return 0;
    }
    if cached {
        return if decoding < decoders { 2 } else { 0 };
    }
    u32::from(loading < fetches)
}

#[wasm_bindgen]
pub fn pe_stream_evict(mut used: f64, limit: f64, sizes: &[f64]) -> usize {
    for (i, bytes) in sizes.iter().enumerate() {
        if used <= limit {
            return i;
        }
        used -= bytes;
    }
    sizes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_precedes_relief_after_base_requests() {
        let mut rows = [0.; 20];
        rows[..8].copy_from_slice(&[41., -1., 1024., 256., 40., 41., 2048., 512.]);
        assert_eq!(pe_stream_catalogue(false, &mut rows), 3);
        assert_eq!(rows[8..17], [0., 512., 0., 1., 2048., 1., 0., 1024., 1.]);
        assert_eq!(pe_stream_catalogue(true, &mut rows), 0);
    }

    #[test]
    fn an_upgrade_waits_for_its_base_then_precedes_an_unseen_model() {
        let rows = [
            1., 32., 0., 0., 0., 0., 2., 32., 0., 1., 0.5, 0., 2., 32., 0., 0., 0.5, 0.,
        ];
        assert_eq!(pe_stream_material(true, false, false, &rows), 2);
        assert_eq!(pe_stream_material(false, false, true, &rows), 2);
        assert_eq!(pe_stream_material(true, false, false, &rows[..12]), 1);
        assert_eq!(pe_stream_material(false, false, false, &rows[..12]), -1);
        assert_eq!(pe_stream_material(false, true, false, &rows[..12]), 0);
    }

    #[test]
    fn geometry_admission_obeys_capacity_duplicates_time_and_byte_limits() {
        assert_eq!(pe_stream_capacity(55, 7), 2);
        assert_eq!(pe_stream_capacity(64, 7), 0);
        let mut rows = [4, 0, 0, 1, 4, 0, 0, 1, 5, 1, 0, 1, 6, 0, 0, 1, 7, 0, 0, 1];
        assert!(pe_stream_pages(2, &mut rows));
        assert_eq!(
            rows.chunks_exact(4).map(|r| r[3]).collect::<Vec<_>>(),
            [1, 0, 0, 1, 0]
        );
        assert_eq!(pe_stream_evict(400., 250., &[50., 125., 225.]), 2);
        assert!(pe_stream_decode(24, 12582912.));
        assert!(!pe_stream_decode(25, 12582912.));
        assert!(!pe_stream_decode(1, 12582913.));
        assert_eq!(pe_stream_upload_ms(true, false), 12.);
        assert_eq!(pe_stream_upload_ms(false, true), 1.);
        assert_eq!(pe_stream_upload_ms(false, false), 2.);
    }
}

/// Packed worker counts for the player host. Low bits are simulation,
/// retirement and page reads, then the draw-preparation pool size.
/// A missing concurrency report cannot promise a dedicated worker.
#[wasm_bindgen]
pub fn pe_worker_plan(cores: u32) -> u32 {
    if cores < 2 {
        return 0;
    }
    let background = if cores >= 4 { 6 } else { 0 };
    let preparation = (cores / 2 - 1).min(4);
    1 | background | (preparation << 3)
}

#[test]
fn worker_plan_keeps_headroom_for_presentation() {
    for (cores, plan) in [(0,0), (1,0), (2,1), (3,1), (4,15), (8,31), (10,39), (u32::MAX,39)] {
        assert_eq!(pe_worker_plan(cores),plan);
    }
}
