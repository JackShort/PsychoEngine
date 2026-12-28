//! Recorded simulation ticks authorize game transitions. The browser owns
//! requests and GPU handles, while this planner owns admission, cancellation,
//! retries and page selection. All elapsed times are monotonic milliseconds.
use wasm_bindgen::prelude::wasm_bindgen;

/// 0 unchanged, 1 discard, 2 consider speculative loading, 3 promote,
/// 4 prepare current level, 5 prepare and request a different level.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_observe(
    ended: bool,
    pending: bool,
    same: bool,
    candidate: bool,
    loading: bool,
    failed: bool,
    self_level: bool,
) -> u32 {
    if ended {
        return 1;
    }
    if !pending {
        return 2;
    }
    if same {
        return 0;
    }
    if candidate && loading && !failed {
        return 3;
    }
    if self_level { 4 } else { 5 }
}

/// Signed byte count for a speculative package. Positive admits the hint,
/// negative reports its measured cost but declines it, zero means unknown.
/// Called once per new hint. Repeated hints are settled without any metadata.
pub fn prefetch_quote<'a>(
    needed: impl Iterator<Item = (&'a str, Option<u64>)>,
    listed: &serde_json::Value,
    cap: Option<u64>,
    estimate: Option<u64>,
    ceiling: u64,
) -> i64 {
    use std::collections::BTreeSet;
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for (name, length) in needed {
        let Some(n) = length else { return 0 };
        if n == 0 || n > (1u64 << 53) - 1 - total || name.is_empty() || !names.insert(name) {
            return 0;
        }
        total += n;
    }
    let verified = estimate == Some(total)
        && cap.is_some_and(|limit| (1024..=ceiling).contains(&limit) && total <= limit)
        && listed.as_array().is_some_and(|items| {
            items.len() == names.len()
                && items.iter().all(|value| value.as_str().is_some_and(|name| names.remove(name)))
        });
    if verified { total as i64 } else { -(total as i64) }
}

#[wasm_bindgen]
pub fn pe_level_quote(metadata: &str) -> f64 {
    let Ok(input) = serde_json::from_str::<serde_json::Value>(metadata) else { return 0.0 };
    let Some(files) = input[0].as_array() else { return 0.0 };
    prefetch_quote(
        files.iter().map(|row| (row[0].as_str().unwrap_or(""), row[1].as_u64())),
        &input[1],
        input[2].as_u64(),
        input[3].as_u64(),
        512 * 1024 * 1024,
    ) as f64
}



/// 0 evict, 1 keep, 2 remember a declined request, 3 admit and prepare.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_prefetch(
    known: bool,
    distinct: bool,
    same: bool,
    limit: f64,
    complete: bool,
    bytes: f64,
    estimate: f64,
) -> u32 {
    if !known || !distinct {
        return 0;
    }
    if same {
        return 1;
    }
    if complete
        && limit >= 1024.0
        && limit <= 536870912.0
        && limit == (limit as u32) as f64
        && bytes > 0.0
        && bytes == estimate
        && bytes <= limit
    {
        return 3;
    }
    2
}

#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_retry(attempt: u32) -> u32 {
    if attempt > 8 { 8000 } else { attempt * 1000 }
}

/// A pulse always gets an isolated recorded tick.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_batch(job: bool, warm: bool, flags: u32, remaining: u32, pulse: bool) -> u32 {
    if job || warm || flags != 0 {
        return 0;
    }
    if pulse && remaining > 0 { 1 } else { remaining }
}

/// Actions are bit flags. 1 boundary, 2 retry, 4 hold, 8 stage the prepared
/// level. Cancellation wins over a retry at the due tick. A request without
/// a pipeline ticket can always proceed once its bytes are resident.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_tick(
    at: f64,
    tick: f64,
    cancel: f64,
    retry: bool,
    retry_ms: f64,
    distinct: bool,
    ready: bool,
    compiling: bool,
    waited: f64,
) -> u32 {
    let due = at == tick + 1.0;
    if due && cancel >= 0.0005 {
        return 1;
    }
    let begin: u32 = if retry && retry_ms >= 0.0 { 2 } else { 0 };
    if !due {
        return begin;
    }
    if !distinct {
        return begin + 1;
    }
    if !ready || (compiling && waited < 60000.0) {
        return begin + 5;
    }
    begin + 9
}

/// 0 stay, 1 discard cancelled job, 2 commit, 3 reject boundary.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_result(changed: bool, job: bool, due: bool, matches: bool, pending: bool) -> u32 {
    if changed {
        if !due || !matches {
            return 3;
        }
        return 2;
    }
    if job && (due || !pending) { 1 } else { 0 }
}

/// 0 skip, 1 stop the direct queue, 2 start a read.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_page(busy: bool, failures: u32, full: bool, present: bool, pending: bool) -> u32 {
    if full {
        return 1;
    }
    if busy || failures >= 3 || !present || pending {
        0
    } else {
        2
    }
}

/// Additional actions for cells are 3 read manifest, 4 read bundle, 5 use
/// the resident bundle. A full queue can still consume cached paged cells.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_cell(
    busy: bool,
    failures: u32,
    full: bool,
    direct: bool,
    reading: bool,
    page: bool,
    paged: bool,
    manifest: bool,
    metadata: bool,
    fetching: bool,
    meta_errors: u32,
    bundle: bool,
    resident: bool,
    loading: bool,
    bundle_errors: u32,
) -> u32 {
    if busy || failures >= 3 {
        return 0;
    }
    if !page || (!paged && (direct || !bundle)) {
        return pe_level_page(false, failures, full, direct, reading);
    }
    if metadata && resident {
        return 5;
    }
    if full {
        return 0;
    }
    if !metadata {
        if !manifest || fetching || meta_errors >= 3 {
            return 0;
        }
        return 3;
    }
    if !bundle || loading || bundle_errors >= 3 {
        0
    } else {
        4
    }
}

#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn pe_level_defaults(which: u32) -> u32 {
    if which == 0 {
        return 10000;
    }
    if which == 1 {
        return 16;
    }
    if which == 2 {
        return 8;
    }
    32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_policy_promotes_only_a_matching_live_hint_with_verified_bytes() {
        assert_eq!(
            pe_level_observe(false, true, false, true, true, false, false),
            3u32
        );
        assert_eq!(
            pe_level_observe(false, true, false, true, true, true, false),
            5u32
        );
        assert_eq!(
            pe_level_observe(true, true, true, true, true, false, false),
            1u32
        );
        assert_eq!(
            pe_level_prefetch(true, true, false, 1024.0, true, 1024.0, 1024.0),
            3u32
        );
        assert_eq!(
            pe_level_prefetch(true, true, false, 1024.0, true, 1025.0, 1025.0),
            2u32
        );
        assert_eq!(
            pe_level_prefetch(true, true, false, 1024.5, true, 256.0, 256.0),
            2u32
        );
        assert_eq!(
            pe_level_prefetch(true, true, false, 1024.0, false, 256.0, 256.0),
            2u32
        );
    }

    #[test]
    fn level_policy_cancel_wins_over_retry_and_pipeline_holds_expire() {
        assert_eq!(pe_level_retry(10u32), 8000u32);
        assert_eq!(pe_level_batch(false, false, 0u32, 6u32, true), 1u32);
        assert_eq!(pe_level_batch(false, true, 0u32, 6u32, false), 0u32);
        assert_eq!(
            pe_level_tick(5.0, 4.0, 0.0005, true, 0.0, true, false, false, 0.0),
            1u32
        );
        assert_eq!(
            pe_level_tick(5.0, 4.0, 0.0004, true, 0.0, true, false, false, 0.0),
            7u32
        );
        assert_eq!(
            pe_level_tick(5.0, 4.0, 0.0, false, 0.0, true, true, true, 59999.0),
            5u32
        );
        assert_eq!(
            pe_level_tick(5.0, 4.0, 0.0, false, 0.0, true, true, true, 60000.0),
            9u32
        );
        assert_eq!(pe_level_result(true, true, true, false, false), 3u32);
        assert_eq!(pe_level_result(true, true, true, true, false), 2u32);
    }

    #[test]
    fn level_policy_enforces_retry_limits_but_consumes_resident_pages_when_full() {
        assert_eq!(pe_level_page(false, 2u32, false, true, false), 2u32);
        assert_eq!(pe_level_page(false, 3u32, false, true, false), 0u32);
        assert_eq!(
            pe_level_cell(
                false, 0u32, false, false, false, true, true, true, false, false, 0u32, true,
                false, false, 0u32
            ),
            3u32
        );
        assert_eq!(
            pe_level_cell(
                false, 0u32, false, false, false, true, true, true, true, false, 0u32, true, false,
                false, 0u32
            ),
            4u32
        );
        assert_eq!(
            pe_level_cell(
                false, 0u32, true, false, false, true, true, true, true, false, 0u32, true, true,
                false, 0u32
            ),
            5u32
        );
    }
}
