//! Box3D-style deterministic constraint graph coloring (`24` conflict-free
//! parallel colors + `1` serial overflow color).
//!
//! Partitions an island's contacts and/or joints into [`COLOR_COUNT`] parallel
//! buckets plus `1` serial fallback bucket ([`OVERFLOW_COLOR`]) using Erin
//! Catto's canonical greedy edge coloring:
//! - Constraints are assigned greedily in exact canonical input order
//!   (`0..pairs.len()`).
//! - Static and kinematic bodies (`!is_dynamic(i)`) have zero inverse mass and
//!   **never** cause a color conflict, so thousands of dynamic bodies resting
//!   on a single static floor all pack into color `0`.
//! - Within every parallel color `0..COLOR_COUNT`, no two constraints share any
//!   dynamic body, so solving color `c` in any parallel chunking across
//!   `1..16` native threads executes the exact same floating-point operations
//!   on every body as executing serially on `1` thread or
//!   `wasm32-unknown-unknown` (100% bit-exact determinism).
//! - Within every bucket (including [`OVERFLOW_COLOR`]), constraint indices
//!   appear in strictly increasing canonical input order.
//! - All working buffers are retained across calls for zero per-tick heap
//!   allocations after warmup.
#![allow(dead_code)]

use std::ops::Range;

use super::solver_types::LocalPair;

/// Number of conflict-free parallel color buckets.
///
/// Box2D v3 / Box3D uses 12–24 colors. 24 covers high-degree 3D sphere packings
/// cleanly: the 3D kissing number is 12, so greedy edge coloring on any
/// equal-radius 3D sphere packing needs at most `2 * 12 - 1 = 23 <= 24` colors
/// with zero overflow.
pub(super) const COLOR_COUNT: usize = 24;

/// Serial fallback bucket index used when all [`COLOR_COUNT`] parallel colors
/// conflict (e.g., a dynamic hub body touching more than 24 other dynamic
/// bodies simultaneously).
pub(super) const OVERFLOW_COLOR: usize = COLOR_COUNT;

/// Total number of buckets ([`COLOR_COUNT`] parallel colors + `1` overflow).
pub(super) const TOTAL_BUCKETS: usize = COLOR_COUNT + 1;

/// Bitmask covering the [`COLOR_COUNT`] parallel color bits (`0..COLOR_COUNT`).
const COLOR_MASK: u32 = (1u32 << COLOR_COUNT) - 1;

/// High bit stored in `body_colors[i]` to cache `is_dynamic(i)` alongside its
/// 24-bit color occupancy mask. Non-dynamic bodies always hold `0`.
const DYNAMIC_BIT: u32 = 1u32 << 31;

const _: () = {
    assert!(COLOR_COUNT > 0 && COLOR_COUNT <= 30);
    assert!(OVERFLOW_COLOR == COLOR_COUNT);
    assert!(TOTAL_BUCKETS == COLOR_COUNT + 1);
    assert!(TOTAL_BUCKETS <= u8::MAX as usize);
    assert!((COLOR_MASK & DYNAMIC_BIT) == 0);
};

/// Reusable deterministic greedy graph colorer for a single constraint list
/// (e.g., an island's contacts or an island's joints).
///
/// Stores the bit-matrix transpose of [`COLOR_COUNT`] per-color dynamic-body
/// occupancy bitsets (`body_colors[i]` holds bit `c` iff dynamic body `i` is
/// already occupied in color `c`, plus `DYNAMIC_BIT` in bit 31). This is
/// mathematically identical to scanning `COLOR_COUNT` per-color bitsets while
/// resolving the lowest conflict-free color in `O(1)` via `trailing_zeros()`
/// over a single L1-cache-friendly buffer.
#[derive(Clone, Debug)]
pub(super) struct ColorPartition {
    /// Per-body color occupancy mask (`bits 0..COLOR_COUNT`) + `DYNAMIC_BIT`
    /// in bit 31. Static/kinematic bodies always stay `0`. Reused across ticks.
    body_colors: Vec<u32>,
    /// Per-constraint assigned bucket (`0..=OVERFLOW_COLOR`) from pass 1.
    /// Reused across ticks.
    assigned: Vec<u8>,
    /// Contiguous constraint indices grouped by bucket `0..TOTAL_BUCKETS`,
    /// strictly increasing within each bucket. Reused across ticks.
    order: Vec<u32>,
    /// Slice bounds into `order` for buckets `0..TOTAL_BUCKETS`.
    ranges: [Range<usize>; TOTAL_BUCKETS],
    /// Number of non-empty parallel colors (`0..=COLOR_COUNT`). Because greedy
    /// coloring fills colors densely from `0`, active parallel colors are
    /// strictly `0..active_colors`.
    active_colors: usize,
    /// `true` iff `ranges[OVERFLOW_COLOR]` is non-empty.
    has_overflow: bool,
}

impl Default for ColorPartition {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorPartition {
    /// Construct an empty color partition with no preallocated buffers.
    pub(super) fn new() -> Self {
        Self {
            body_colors: Vec::new(),
            assigned: Vec::new(),
            order: Vec::new(),
            ranges: std::array::from_fn(|_| 0..0),
            active_colors: 0,
            has_overflow: false,
        }
    }

    /// Clear all color buckets while retaining allocated buffer capacities for
    /// zero-allocation reuse on subsequent ticks.
    pub(super) fn clear(&mut self) {
        self.assigned.clear();
        self.order.clear();
        self.ranges = std::array::from_fn(|_| 0..0);
        self.active_colors = 0;
        self.has_overflow = false;
    }

    /// Deterministically color `pairs` in canonical index order
    /// `0..pairs.len()`.
    ///
    /// Only bodies where `is_dynamic(i)` returns `true` can cause color
    /// conflicts; static and kinematic bodies (`!is_dynamic(i)`) never
    /// conflict.
    pub(super) fn build(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        pairs: &[LocalPair],
    ) {
        self.build_from_iter(body_count, &is_dynamic, pairs.iter().copied());
        #[cfg(debug_assertions)]
        if let Err(err) = self.verify(body_count, &is_dynamic, pairs) {
            panic!("ColorPartition invariant violation: {err}");
        }
    }

    /// Deterministically color an arbitrary iterator of [`LocalPair`]s in exact
    /// iteration order `0..N` without allocating a temporary `Vec<LocalPair>`.
    pub(super) fn build_from_iter<I>(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        pairs: I,
    ) where
        I: IntoIterator<Item = LocalPair>,
    {
        let mut iter = pairs.into_iter();
        let Some(first) = iter.next() else {
            self.clear();
            return;
        };

        if self.body_colors.len() < body_count {
            self.body_colors.resize(body_count, 0);
        }
        let body_colors = &mut self.body_colors[..body_count];
        for (idx, slot) in body_colors.iter_mut().enumerate() {
            *slot = if is_dynamic(idx as u32) {
                DYNAMIC_BIT
            } else {
                0
            };
        }

        self.assigned.clear();
        let (lower, _) = iter.size_hint();
        self.assigned.reserve(lower.saturating_add(1));

        // Pass 1: greedy color assignment in canonical order + per-bucket counts.
        let mut counts = [0usize; TOTAL_BUCKETS];
        for (a, b) in std::iter::once(first).chain(iter) {
            let ai = a as usize;
            let bi = b as usize;
            debug_assert!(
                ai < body_count && bi < body_count,
                "constraint pair ({a}, {b}) out of bounds for body_count={body_count}"
            );
            let ma = body_colors[ai];
            let mb = body_colors[bi];
            let free = !(ma | mb) & COLOR_MASK;
            let color = if free != 0 {
                let c = free.trailing_zeros() as usize;
                let bit = 1u32 << c;
                if ma != 0 {
                    body_colors[ai] = ma | bit;
                }
                if mb != 0 {
                    body_colors[bi] = mb | bit;
                }
                c
            } else {
                OVERFLOW_COLOR
            };
            counts[color] += 1;
            self.assigned.push(color as u8);
        }

        let n = self.assigned.len();
        assert!(
            u32::try_from(n).is_ok(),
            "constraint count {n} exceeds u32::MAX"
        );

        // Prefix sum: compute contiguous bucket ranges and scatter cursors.
        let mut offsets = [0usize; TOTAL_BUCKETS];
        let mut cursor = 0usize;
        let mut active_colors = 0usize;
        for c in 0..COLOR_COUNT {
            let len = counts[c];
            offsets[c] = cursor;
            self.ranges[c] = cursor..(cursor + len);
            cursor += len;
            if len > 0 {
                active_colors = c + 1;
            }
        }
        let overflow_len = counts[OVERFLOW_COLOR];
        offsets[OVERFLOW_COLOR] = cursor;
        self.ranges[OVERFLOW_COLOR] = cursor..(cursor + overflow_len);
        cursor += overflow_len;
        debug_assert_eq!(cursor, n);

        self.active_colors = active_colors;
        self.has_overflow = overflow_len > 0;

        // Pass 2: scatter canonical indices into contiguous per-color slices.
        self.order.resize(n, 0);
        for (idx, &color) in self.assigned.iter().enumerate() {
            let slot = &mut offsets[color as usize];
            self.order[*slot] = idx as u32;
            *slot += 1;
        }

        #[cfg(debug_assertions)]
        for c in 0..TOTAL_BUCKETS {
            debug_assert_eq!(offsets[c], self.ranges[c].end);
        }
    }

    /// Constraint indices assigned to bucket `color` (`0..TOTAL_BUCKETS`),
    /// sorted in strictly increasing canonical input order.
    #[inline]
    pub(super) fn color_slice(&self, color: usize) -> &[u32] {
        &self.order[self.ranges[color].clone()]
    }

    /// Constraint indices assigned to the serial fallback [`OVERFLOW_COLOR`]
    /// bucket, sorted in strictly increasing canonical input order.
    #[inline]
    pub(super) fn overflow(&self) -> &[u32] {
        &self.order[self.ranges[OVERFLOW_COLOR].clone()]
    }

    /// Number of non-empty parallel colors (`0..=COLOR_COUNT`).
    ///
    /// Iterating `0..self.active_colors()` visits every non-empty parallel
    /// color densely with no empty gaps.
    #[inline]
    pub(super) fn active_colors(&self) -> usize {
        self.active_colors
    }

    /// Returns `true` if any constraint overflowed into [`OVERFLOW_COLOR`].
    #[inline]
    pub(super) fn has_overflow(&self) -> bool {
        self.has_overflow
    }

    /// Total number of constraints across all parallel colors and overflow.
    #[inline]
    pub(super) fn total_constraints(&self) -> usize {
        self.order.len()
    }

    /// Returns `true` if the partition contains zero constraints.
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Number of constraints in each bucket `0..TOTAL_BUCKETS`.
    pub(super) fn bucket_counts(&self) -> [usize; TOTAL_BUCKETS] {
        std::array::from_fn(|c| self.ranges[c].len())
    }

    /// Iterate over all non-empty conflict-free parallel color slices
    /// (`0..self.active_colors()`).
    #[inline]
    pub(super) fn parallel_slices(&self) -> impl ExactSizeIterator<Item = &[u32]> {
        self.ranges[..self.active_colors]
            .iter()
            .map(|r| &self.order[r.clone()])
    }

    /// Self-verify all graph-coloring invariants against `pairs`:
    /// 1. Contiguous bucket ranges covering `0..pairs.len()` with dense
    ///    `active_colors` and accurate `has_overflow`.
    /// 2. Strictly increasing canonical indices within every bucket.
    /// 3. Union of all buckets + overflow is an exact permutation of
    ///    `0..pairs.len()`.
    /// 4. Strictly zero shared dynamic bodies inside every parallel color
    ///    `0..COLOR_COUNT`.
    pub(super) fn verify(
        &self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        pairs: &[LocalPair],
    ) -> std::result::Result<(), String> {
        let n = pairs.len();
        if self.order.len() != n {
            return Err(format!(
                "order length {} != pairs length {n}",
                self.order.len()
            ));
        }

        // Check contiguous bucket ranges & dense active_colors.
        let mut cursor = 0usize;
        let mut expected_active = 0usize;
        for c in 0..TOTAL_BUCKETS {
            let r = &self.ranges[c];
            if r.start != cursor || r.end < r.start || r.end > n {
                return Err(format!(
                    "invalid range {r:?} for bucket {c} (expected start {cursor}, n={n})"
                ));
            }
            if c < COLOR_COUNT && !r.is_empty() {
                if c != expected_active {
                    return Err(format!(
                        "non-dense parallel color {c} after gap at {expected_active}"
                    ));
                }
                expected_active = c + 1;
            }
            cursor = r.end;
        }
        if cursor != n {
            return Err(format!("bucket ranges end at {cursor}, expected {n}"));
        }
        if self.active_colors != expected_active {
            return Err(format!(
                "active_colors={} != expected {expected_active}",
                self.active_colors
            ));
        }
        let expected_overflow = !self.ranges[OVERFLOW_COLOR].is_empty();
        if self.has_overflow != expected_overflow {
            return Err(format!(
                "has_overflow={} != expected {expected_overflow}",
                self.has_overflow
            ));
        }

        // Check exact permutation of 0..n and strictly increasing order per bucket.
        let mut seen = vec![false; n];
        for c in 0..TOTAL_BUCKETS {
            let mut prev: Option<u32> = None;
            for &idx in self.color_slice(c) {
                let i = idx as usize;
                if i >= n {
                    return Err(format!(
                        "constraint index {idx} in bucket {c} out of range (n={n})"
                    ));
                }
                if let Some(p) = prev
                    && idx <= p
                {
                    return Err(format!(
                        "bucket {c} not strictly increasing: {p} followed by {idx}"
                    ));
                }
                prev = Some(idx);
                if seen[i] {
                    return Err(format!("constraint index {idx} duplicated across buckets"));
                }
                seen[i] = true;
            }
        }
        if let Some(missing) = seen.iter().position(|&s| !s) {
            return Err(format!("constraint index {missing} missing from partition"));
        }

        // Check strictly zero shared dynamic bodies in every parallel color.
        let mut body_seen_in_color = vec![u8::MAX; body_count];
        for c in 0..self.active_colors {
            let tag = c as u8;
            for &idx in self.color_slice(c) {
                let (a, b) = pairs[idx as usize];
                let ai = a as usize;
                let bi = b as usize;
                if ai >= body_count || bi >= body_count {
                    return Err(format!(
                        "pair ({a}, {b}) at constraint {idx} out of bounds for body_count={body_count}"
                    ));
                }
                if is_dynamic(a) {
                    if body_seen_in_color[ai] == tag {
                        return Err(format!(
                            "dynamic body {a} conflicts in parallel color {c} at constraint {idx}"
                        ));
                    }
                    body_seen_in_color[ai] = tag;
                }
                if b != a && is_dynamic(b) {
                    if body_seen_in_color[bi] == tag {
                        return Err(format!(
                            "dynamic body {b} conflicts in parallel color {c} at constraint {idx}"
                        ));
                    }
                    body_seen_in_color[bi] = tag;
                }
            }
        }

        Ok(())
    }
}

/// Reusable deterministic constraint graph coloring for an island containing
/// contacts and/or joints.
///
/// Contacts and joints are colored in **independent** [`ColorPartition`]s (with
/// separate dynamic-body occupancy masks) because each substep solves joints
/// and contacts in separate passes. Independent coloring packs both into fewer
/// parallel colors, minimizing thread-barrier synchronization per substep.
#[derive(Clone, Debug)]
pub(super) struct ColorGraph {
    contacts: ColorPartition,
    joints: ColorPartition,
}

impl Default for ColorGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorGraph {
    /// Construct an empty constraint color graph with reusable buffers.
    pub(super) fn new() -> Self {
        Self {
            contacts: ColorPartition::new(),
            joints: ColorPartition::new(),
        }
    }

    /// Clear both contact and joint partitions while retaining heap capacities.
    pub(super) fn clear(&mut self) {
        self.contacts.clear();
        self.joints.clear();
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        fn part(p: &ColorPartition) -> usize {
            p.body_colors.capacity() * size_of::<u32>()
                + p.assigned.capacity() * size_of::<u8>()
                + p.order.capacity() * size_of::<u32>()
        }
        part(&self.contacts) + part(&self.joints)
    }

    /// Deterministically color both `contact_pairs` and `joint_pairs` using
    /// separate occupancy masks.
    pub(super) fn build(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: &[LocalPair],
        joint_pairs: &[LocalPair],
    ) {
        self.contacts.build(body_count, &is_dynamic, contact_pairs);
        self.joints.build(body_count, &is_dynamic, joint_pairs);
    }

    /// Deterministically color contact and joint pair iterators without
    /// allocating temporary `Vec<LocalPair>` slices.
    pub(super) fn build_from_iter<IC, IJ>(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: IC,
        joint_pairs: IJ,
    ) where
        IC: IntoIterator<Item = LocalPair>,
        IJ: IntoIterator<Item = LocalPair>,
    {
        self.contacts
            .build_from_iter(body_count, &is_dynamic, contact_pairs);
        self.joints
            .build_from_iter(body_count, &is_dynamic, joint_pairs);
    }

    /// Deterministically color `contact_pairs` and clear the joint partition
    /// (for contact-only islands).
    pub(super) fn build_contacts_only(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: &[LocalPair],
    ) {
        self.contacts.build(body_count, is_dynamic, contact_pairs);
        self.joints.clear();
    }

    /// Deterministically color only the contact partition, leaving the joint
    /// partition unchanged.
    pub(super) fn build_contacts(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: &[LocalPair],
    ) {
        self.contacts.build(body_count, is_dynamic, contact_pairs);
    }

    /// Deterministically color only the contact partition from an iterator.
    pub(super) fn build_contacts_from_iter<I>(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: I,
    ) where
        I: IntoIterator<Item = LocalPair>,
    {
        self.contacts
            .build_from_iter(body_count, is_dynamic, contact_pairs);
    }

    /// Deterministically color only the joint partition, leaving the contact
    /// partition unchanged.
    pub(super) fn build_joints(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        joint_pairs: &[LocalPair],
    ) {
        self.joints.build(body_count, is_dynamic, joint_pairs);
    }

    /// Deterministically color only the joint partition from an iterator.
    pub(super) fn build_joints_from_iter<I>(
        &mut self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        joint_pairs: I,
    ) where
        I: IntoIterator<Item = LocalPair>,
    {
        self.joints
            .build_from_iter(body_count, is_dynamic, joint_pairs);
    }

    /// Access the underlying contact [`ColorPartition`].
    #[inline]
    pub(super) fn contacts(&self) -> &ColorPartition {
        &self.contacts
    }

    /// Access the underlying joint [`ColorPartition`].
    #[inline]
    pub(super) fn joints(&self) -> &ColorPartition {
        &self.joints
    }

    /// Contact indices assigned to bucket `color` (`0..TOTAL_BUCKETS`).
    #[inline]
    pub(super) fn contact_bucket(&self, color: usize) -> &[u32] {
        self.contacts.color_slice(color)
    }

    /// Joint indices assigned to bucket `color` (`0..TOTAL_BUCKETS`).
    #[inline]
    pub(super) fn joint_bucket(&self, color: usize) -> &[u32] {
        self.joints.color_slice(color)
    }

    /// Maximum active parallel color count across both contacts and joints
    /// (`0..=COLOR_COUNT`).
    #[inline]
    pub(super) fn parallel_colors(&self) -> usize {
        self.contacts.active_colors().max(self.joints.active_colors())
    }

    /// Active parallel color count for contacts (`0..=COLOR_COUNT`).
    #[inline]
    pub(super) fn contact_parallel_colors(&self) -> usize {
        self.contacts.active_colors()
    }

    /// Active parallel color count for joints (`0..=COLOR_COUNT`).
    #[inline]
    pub(super) fn joint_parallel_colors(&self) -> usize {
        self.joints.active_colors()
    }

    /// Contact indices that overflowed into the serial fallback bucket.
    #[inline]
    pub(super) fn overflow_contacts(&self) -> &[u32] {
        self.contacts.overflow()
    }

    /// Joint indices that overflowed into the serial fallback bucket.
    #[inline]
    pub(super) fn overflow_joints(&self) -> &[u32] {
        self.joints.overflow()
    }

    /// Returns `true` if either contacts or joints overflowed.
    #[inline]
    pub(super) fn has_overflow(&self) -> bool {
        self.contacts.has_overflow() || self.joints.has_overflow()
    }

    /// Returns `true` if any contact overflowed into [`OVERFLOW_COLOR`].
    #[inline]
    pub(super) fn has_contact_overflow(&self) -> bool {
        self.contacts.has_overflow()
    }

    /// Returns `true` if any joint overflowed into [`OVERFLOW_COLOR`].
    #[inline]
    pub(super) fn has_joint_overflow(&self) -> bool {
        self.joints.has_overflow()
    }

    /// Verify both contact and joint partitions against their input pair slices.
    pub(super) fn verify(
        &self,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        contact_pairs: &[LocalPair],
        joint_pairs: &[LocalPair],
    ) -> std::result::Result<(), String> {
        self.contacts
            .verify(body_count, &is_dynamic, contact_pairs)
            .map_err(|e| format!("contacts: {e}"))?;
        self.joints
            .verify(body_count, &is_dynamic, joint_pairs)
            .map_err(|e| format!("joints: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent textbook per-color `Vec<u64>` bitset reference oracle
    /// (`COLOR_COUNT * word_count`) used to prove bit-exact equivalence of
    /// `ColorPartition`'s `O(1)` transposed mask implementation.
    fn reference_bitset_coloring(
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        pairs: &[LocalPair],
    ) -> [Vec<u32>; TOTAL_BUCKETS] {
        let word_count = body_count.div_ceil(64);
        let mut bits = vec![0u64; COLOR_COUNT * word_count];
        let mut buckets: [Vec<u32>; TOTAL_BUCKETS] = std::array::from_fn(|_| Vec::new());

        for (idx, &(a, b)) in pairs.iter().enumerate() {
            let dyn_a = is_dynamic(a);
            let dyn_b = is_dynamic(b);
            let wa = (a as usize) >> 6;
            let ma = 1u64 << (a & 63);
            let wb = (b as usize) >> 6;
            let mb = 1u64 << (b & 63);

            let mut chosen = OVERFLOW_COLOR;
            for c in 0..COLOR_COUNT {
                let row = c * word_count;
                let conflict_a = dyn_a && (bits[row + wa] & ma) != 0;
                let conflict_b = dyn_b && (bits[row + wb] & mb) != 0;
                if !conflict_a && !conflict_b {
                    if dyn_a {
                        bits[row + wa] |= ma;
                    }
                    if dyn_b {
                        bits[row + wb] |= mb;
                    }
                    chosen = c;
                    break;
                }
            }
            buckets[chosen].push(idx as u32);
        }
        buckets
    }

    /// Assert a `ColorPartition` passes `verify()` AND matches the independent
    /// per-color bitset oracle bucket-for-bucket.
    fn assert_matches_reference(
        partition: &ColorPartition,
        body_count: usize,
        is_dynamic: impl Fn(u32) -> bool,
        pairs: &[LocalPair],
    ) {
        partition
            .verify(body_count, &is_dynamic, pairs)
            .expect("partition invariants must hold");
        let expected = reference_bitset_coloring(body_count, &is_dynamic, pairs);
        for c in 0..TOTAL_BUCKETS {
            assert_eq!(
                partition.color_slice(c),
                expected[c].as_slice(),
                "bucket {c} diverged from reference bitset coloring"
            );
        }
    }

    /// Deterministic SplitMix64 PRNG for repeatable shuffled-order stress tests.
    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn deterministic_shuffle<T>(slice: &mut [T], seed: u64) {
        let mut state = seed;
        for i in (1..slice.len()).rev() {
            let j = (splitmix64(&mut state) as usize) % (i + 1);
            slice.swap(i, j);
        }
    }

    /// Build a 16x16x16 = 4,096-sphere 3D cubic pit (6-connected interior
    /// lattice + static floor & 4 static pit walls -> 12,800 contacts in 1
    /// connected island).
    fn build_sphere_pit_cubic_4096() -> (usize, Vec<bool>, Vec<LocalPair>) {
        const N: usize = 16;
        const SPHERES: usize = N * N * N; // 4096
        let floor = SPHERES as u32;
        let wall_x0 = floor + 1;
        let wall_x1 = floor + 2;
        let wall_z0 = floor + 3;
        let wall_z1 = floor + 4;
        let body_count = SPHERES + 5;

        let mut dynamic = vec![true; body_count];
        for b in SPHERES..body_count {
            dynamic[b] = false;
        }

        let id = |x: usize, y: usize, z: usize| -> u32 { ((y * N + z) * N + x) as u32 };
        let mut pairs = Vec::with_capacity(13_000);

        for y in 0..N {
            for z in 0..N {
                for x in 0..N {
                    let u = id(x, y, z);
                    if y == 0 {
                        pairs.push((u, floor));
                    }
                    if x == 0 {
                        pairs.push((u, wall_x0));
                    }
                    if x + 1 == N {
                        pairs.push((u, wall_x1));
                    }
                    if z == 0 {
                        pairs.push((u, wall_z0));
                    }
                    if z + 1 == N {
                        pairs.push((u, wall_z1));
                    }
                    if x + 1 < N {
                        pairs.push((u, id(x + 1, y, z)));
                    }
                    if y + 1 < N {
                        pairs.push((u, id(x, y + 1, z)));
                    }
                    if z + 1 < N {
                        pairs.push((u, id(x, y, z + 1)));
                    }
                }
            }
        }
        (body_count, dynamic, pairs)
    }

    /// Build a 16x16x16 = 4,096-sphere 3D close-packed (HCP/FCC kissing-number
    /// 12) pit: every interior sphere touches 12 neighbors (6 in-layer + 3
    /// above + 3 below) plus static floor & walls.
    fn build_sphere_pit_hcp12_4096() -> (usize, Vec<bool>, Vec<LocalPair>) {
        const N: usize = 16;
        const SPHERES: usize = N * N * N; // 4096
        let floor = SPHERES as u32;
        let body_count = SPHERES + 1;

        let mut dynamic = vec![true; body_count];
        dynamic[SPHERES] = false;

        let id = |x: usize, y: usize, z: usize| -> u32 { ((y * N + z) * N + x) as u32 };
        let mut pairs = Vec::with_capacity(24_000);

        for y in 0..N {
            for z in 0..N {
                for x in 0..N {
                    let u = id(x, y, z);
                    if y == 0 {
                        pairs.push((u, floor));
                    }
                    // 3 forward in-layer hexagonal edges (each interior sphere has degree 6 in-layer)
                    if x + 1 < N {
                        pairs.push((u, id(x + 1, y, z)));
                    }
                    if z + 1 < N {
                        pairs.push((u, id(x, y, z + 1)));
                    }
                    if x > 0 && z + 1 < N {
                        pairs.push((u, id(x - 1, y, z + 1)));
                    }
                    // 3 upward close-packed edges to layer y+1 (degree +3 up, +3 down = 12 total)
                    if y + 1 < N {
                        pairs.push((u, id(x, y + 1, z)));
                        if y % 2 == 0 {
                            if x + 1 < N {
                                pairs.push((u, id(x + 1, y + 1, z)));
                            }
                            if z + 1 < N {
                                pairs.push((u, id(x, y + 1, z + 1)));
                            }
                        } else {
                            if x > 0 {
                                pairs.push((u, id(x - 1, y + 1, z)));
                            }
                            if z > 0 {
                                pairs.push((u, id(x, y + 1, z - 1)));
                            }
                        }
                    }
                }
            }
        }
        (body_count, dynamic, pairs)
    }

    #[test]
    fn types_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ColorPartition>();
        assert_send_sync::<ColorGraph>();
    }

    #[test]
    fn empty_and_clear_behave_cleanly() {
        let mut graph = ColorGraph::new();
        assert_eq!(graph.parallel_colors(), 0);
        assert!(!graph.has_overflow());
        assert!(graph.contacts().is_empty());
        assert!(graph.joints().is_empty());

        let pairs = vec![(0, 1), (1, 2)];
        graph.build(3, |_| true, &pairs, &pairs);
        assert_eq!(graph.parallel_colors(), 2);
        assert_eq!(graph.contacts().total_constraints(), 2);
        assert_eq!(graph.joints().total_constraints(), 2);

        // Rebuilding with empty slices must reset all counts & ranges without leaking old data.
        graph.build(3, |_| true, &[], &[]);
        assert_eq!(graph.parallel_colors(), 0);
        assert!(!graph.has_overflow());
        assert_eq!(graph.contacts().total_constraints(), 0);
        assert_eq!(graph.joints().total_constraints(), 0);
        for c in 0..TOTAL_BUCKETS {
            assert!(graph.contact_bucket(c).is_empty());
            assert!(graph.joint_bucket(c).is_empty());
        }
        assert!(graph.verify(3, |_| true, &[], &[]).is_ok());
    }

    #[test]
    fn all_on_static_floor_packs_into_single_color() {
        const BODIES: usize = 1000;
        let floor = BODIES as u32;
        let body_count = BODIES + 1;
        let is_dynamic = |i: u32| (i as usize) < BODIES;

        // Mix (dynamic, static) and (static, dynamic) pair orientations.
        let pairs: Vec<LocalPair> = (0..BODIES as u32)
            .map(|i| if i % 2 == 0 { (i, floor) } else { (floor, i) })
            .collect();

        let mut graph = ColorGraph::new();
        graph.build_contacts_only(body_count, is_dynamic, &pairs);

        assert_eq!(graph.contact_parallel_colors(), 1);
        assert_eq!(graph.parallel_colors(), 1);
        assert!(!graph.has_overflow());
        assert!(graph.overflow_contacts().is_empty());

        let expected: Vec<u32> = (0..BODIES as u32).collect();
        assert_eq!(graph.contact_bucket(0), expected.as_slice());
        for c in 1..TOTAL_BUCKETS {
            assert!(graph.contact_bucket(c).is_empty());
        }
        assert_matches_reference(graph.contacts(), body_count, is_dynamic, &pairs);
    }

    #[test]
    fn hub_star_graph_fills_24_colors_then_canonical_overflow() {
        const SPOKES: u32 = 40;
        let body_count = (SPOKES + 1) as usize;
        // Dynamic hub = 0, dynamic spokes = 1..=40
        let mut pairs: Vec<LocalPair> = (1..=SPOKES).map(|spoke| (0, spoke)).collect();

        let mut partition = ColorPartition::new();
        partition.build(body_count, |_| true, &pairs);

        assert_eq!(partition.active_colors(), COLOR_COUNT);
        assert!(partition.has_overflow());
        for c in 0..COLOR_COUNT {
            assert_eq!(partition.color_slice(c), &[c as u32]);
        }
        let expected_overflow: Vec<u32> = (COLOR_COUNT as u32..SPOKES).collect();
        assert_eq!(partition.overflow(), expected_overflow.as_slice());
        assert_matches_reference(&partition, body_count, |_| true, &pairs);

        // Secondary edge between two overflowed spokes (25, 26) must NOT be blocked
        // by their overflowed hub edges and should pack directly into color 0!
        pairs.push((25, 26));
        partition.build(body_count, |_| true, &pairs);
        assert_eq!(partition.color_slice(0), &[0, SPOKES]);
        assert_eq!(partition.overflow(), expected_overflow.as_slice());
        assert_matches_reference(&partition, body_count, |_| true, &pairs);
    }

    #[test]
    fn chain_16_links_packs_into_two_colors_and_ragdoll_tree_packs_tightly() {
        // 16-link chain anchored to a static root (body 0 static, bodies 1..=16 dynamic).
        let chain_bodies = 17usize;
        let chain_is_dyn = |i: u32| i != 0;
        let chain_pairs: Vec<LocalPair> = (0..16u32).map(|i| (i, i + 1)).collect();

        let mut partition = ColorPartition::new();
        partition.build(chain_bodies, chain_is_dyn, &chain_pairs);
        assert_eq!(partition.active_colors(), 2);
        assert!(!partition.has_overflow());
        assert_eq!(partition.color_slice(0), &[0, 2, 4, 6, 8, 10, 12, 14]);
        assert_eq!(partition.color_slice(1), &[1, 3, 5, 7, 9, 11, 13, 15]);
        assert_matches_reference(&partition, chain_bodies, chain_is_dyn, &chain_pairs);

        // 15-body humanoid ragdoll tree + ground contacts in a single ColorGraph:
        // 0: static floor
        // 1: pelvis, 2: abdomen, 3: chest, 4: head
        // 5..7: L upper arm, L forearm, L hand
        // 8..10: R upper arm, R forearm, R hand
        // 11..12: L thigh, L shin, 13..14: R thigh, R shin, 15: L foot
        let ragdoll_bodies = 16usize;
        let ragdoll_is_dyn = |i: u32| i != 0;
        let joint_pairs: Vec<LocalPair> = vec![
            (1, 2),   // pelvis - abdomen
            (2, 3),   // abdomen - chest
            (3, 4),   // chest - head
            (3, 5),   // chest - L upper arm
            (5, 6),   // L upper arm - L forearm
            (6, 7),   // L forearm - L hand
            (3, 8),   // chest - R upper arm
            (8, 9),   // R upper arm - R forearm
            (9, 10),  // R forearm - R hand
            (1, 11),  // pelvis - L thigh
            (11, 12), // L thigh - L shin
            (12, 15), // L shin - L foot
            (1, 13),  // pelvis - R thigh
            (13, 14), // R thigh - R shin
        ];
        // All 15 dynamic ragdoll parts resting on the static floor (body 0)
        let contact_pairs: Vec<LocalPair> = (1..16u32).map(|b| (b, 0)).collect();

        let mut graph = ColorGraph::new();
        graph.build(ragdoll_bodies, ragdoll_is_dyn, &contact_pairs, &joint_pairs);

        // Chest has degree 4 (abdomen, head, L arm, R arm) -> tree chromatic index is 4.
        assert_eq!(graph.joint_parallel_colors(), 4);
        // Independent contact bitset packs all 15 floor contacts into color 0!
        assert_eq!(graph.contact_parallel_colors(), 1);
        assert_eq!(graph.parallel_colors(), 4);
        assert!(!graph.has_overflow());
        assert!(
            graph
                .verify(ragdoll_bodies, ragdoll_is_dyn, &contact_pairs, &joint_pairs)
                .is_ok()
        );
        assert_matches_reference(graph.joints(), ragdoll_bodies, ragdoll_is_dyn, &joint_pairs);
        assert_matches_reference(
            graph.contacts(),
            ragdoll_bodies,
            ragdoll_is_dyn,
            &contact_pairs,
        );
    }

    #[test]
    fn sphere_pit_4096_stress_distribution_and_zero_allocation_reuse() {
        // 1) 4,096-sphere 3D cubic pit (~12,800 contacts, both canonical and shuffled order)
        let (cubic_bodies, cubic_dyn, cubic_pairs) = build_sphere_pit_cubic_4096();
        let cubic_is_dyn = |i: u32| cubic_dyn[i as usize];

        let mut partition = ColorPartition::new();
        partition.build(cubic_bodies, cubic_is_dyn, &cubic_pairs);
        assert_matches_reference(&partition, cubic_bodies, cubic_is_dyn, &cubic_pairs);
        let cubic_counts = partition.bucket_counts();
        let cubic_overflow_pct =
            100.0 * (partition.overflow().len() as f64) / (cubic_pairs.len() as f64);
        println!(
            "[4096-sphere cubic pit | {} edges | scanline] active_colors={}, overflow={} ({:.3}%), buckets={:?}",
            cubic_pairs.len(),
            partition.active_colors(),
            partition.overflow().len(),
            cubic_overflow_pct,
            &cubic_counts[..partition.active_colors()]
        );
        assert!(cubic_overflow_pct < 1.0);
        assert_eq!(partition.overflow().len(), 0);

        // Shuffled edge order (harder for greedy coloring than scanline order)
        let mut cubic_shuffled = cubic_pairs.clone();
        deterministic_shuffle(&mut cubic_shuffled, 0xB03D_4096_CAFE_0001);
        partition.build(cubic_bodies, cubic_is_dyn, &cubic_shuffled);
        assert_matches_reference(&partition, cubic_bodies, cubic_is_dyn, &cubic_shuffled);
        let shuf_counts = partition.bucket_counts();
        let shuf_overflow_pct =
            100.0 * (partition.overflow().len() as f64) / (cubic_shuffled.len() as f64);
        println!(
            "[4096-sphere cubic pit | {} edges | shuffled] active_colors={}, overflow={} ({:.3}%), buckets={:?}",
            cubic_shuffled.len(),
            partition.active_colors(),
            partition.overflow().len(),
            shuf_overflow_pct,
            &shuf_counts[..partition.active_colors()]
        );
        assert!(shuf_overflow_pct < 1.0);
        assert_eq!(partition.overflow().len(), 0);

        // 2) 4,096-sphere dense 12-neighbor HCP/FCC close-packed pit (shuffled worst-case!)
        let (hcp_bodies, hcp_dyn, mut hcp_pairs) = build_sphere_pit_hcp12_4096();
        let hcp_is_dyn = |i: u32| hcp_dyn[i as usize];
        deterministic_shuffle(&mut hcp_pairs, 0xB03D_4096_CAFE_0012);

        partition.build(hcp_bodies, hcp_is_dyn, &hcp_pairs);
        assert_matches_reference(&partition, hcp_bodies, hcp_is_dyn, &hcp_pairs);
        let hcp_counts = partition.bucket_counts();
        let hcp_overflow_pct =
            100.0 * (partition.overflow().len() as f64) / (hcp_pairs.len() as f64);
        println!(
            "[4096-sphere 12-neighbor HCP pit | {} edges | shuffled] active_colors={}, overflow={} ({:.3}%), buckets={:?}",
            hcp_pairs.len(),
            partition.active_colors(),
            partition.overflow().len(),
            hcp_overflow_pct,
            &hcp_counts[..partition.active_colors()]
        );
        assert!(hcp_overflow_pct < 1.0);
        assert_eq!(partition.overflow().len(), 0);

        // 3) Reusable buffer second-call determinism + zero-allocation check +
        //    shrink-then-grow zero-pollution check.
        let snapshot_order = partition.order.clone();
        let snapshot_ranges = partition.ranges.clone();
        let snapshot_active = partition.active_colors;
        let snapshot_overflow = partition.has_overflow;

        // Record buffer pointers and capacities after warmup.
        let body_ptr = partition.body_colors.as_ptr();
        let body_cap = partition.body_colors.capacity();
        let assigned_ptr = partition.assigned.as_ptr();
        let assigned_cap = partition.assigned.capacity();
        let order_ptr = partition.order.as_ptr();
        let order_cap = partition.order.capacity();

        // Shrink to a tiny 16-body graph, then rebuild the full 4,096-sphere HCP pit.
        let tiny_pairs = vec![(0, 1), (1, 2), (2, 3), (3, 0)];
        partition.build(16, |_| true, &tiny_pairs);
        assert_eq!(partition.active_colors(), 2);
        assert_matches_reference(&partition, 16, |_| true, &tiny_pairs);

        partition.build(hcp_bodies, hcp_is_dyn, &hcp_pairs);
        assert_eq!(partition.order, snapshot_order);
        assert_eq!(partition.ranges, snapshot_ranges);
        assert_eq!(partition.active_colors, snapshot_active);
        assert_eq!(partition.has_overflow, snapshot_overflow);

        // Zero heap reallocations occurred across both subsequent builds!
        assert_eq!(partition.body_colors.as_ptr(), body_ptr);
        assert_eq!(partition.body_colors.capacity(), body_cap);
        assert_eq!(partition.assigned.as_ptr(), assigned_ptr);
        assert_eq!(partition.assigned.capacity(), assigned_cap);
        assert_eq!(partition.order.as_ptr(), order_ptr);
        assert_eq!(partition.order.capacity(), order_cap);
    }

    #[test]
    fn mixed_static_kinematic_dynamic_and_self_pairs_are_deterministic() {
        // 0: static floor, 1: kinematic elevator, 2..6: dynamic boxes
        let body_count = 6usize;
        let is_dynamic = |i: u32| i >= 2;
        let pairs: Vec<LocalPair> = vec![
            (0, 1), // static - kinematic (neither dynamic -> color 0, marks nobody)
            (2, 0), // dyn - static (marks 2 in color 0)
            (1, 3), // kinematic - dyn (marks 3 in color 0)
            (2, 3), // dyn - dyn (both used in color 0 -> color 1)
            (3, 4), // dyn - dyn (3 used in 0,1 -> color 2)
            (4, 0), // dyn - static (4 used in 2 -> color 0!)
            (5, 1), // dyn - kinematic (color 0)
            (5, 5), // degenerate self-pair on dynamic 5 (5 used in 0 -> color 1)
            (2, 1), // dyn - kinematic (2 used in 0,1 -> color 2)
        ];

        let mut fresh = ColorPartition::new();
        fresh.build(body_count, is_dynamic, &pairs);
        assert_matches_reference(&fresh, body_count, is_dynamic, &pairs);

        // Same pairs via build_from_iter on a dirty/reused partition must match bit-for-bit.
        let mut reused = ColorPartition::new();
        reused.build(body_count, |_| true, &[(0, 1), (0, 2), (0, 3), (1, 2)]);
        reused.build_from_iter(body_count, is_dynamic, pairs.iter().copied());

        assert_eq!(reused.active_colors(), fresh.active_colors());
        assert_eq!(reused.has_overflow(), fresh.has_overflow());
        for c in 0..TOTAL_BUCKETS {
            assert_eq!(reused.color_slice(c), fresh.color_slice(c));
        }

        // Verify `parallel_slices()` iterator yields the exact active colors.
        let collected: Vec<&[u32]> = fresh.parallel_slices().collect();
        assert_eq!(collected.len(), fresh.active_colors());
        for (c, slice) in collected.iter().enumerate() {
            assert_eq!(*slice, fresh.color_slice(c));
        }
    }

    #[test]
    fn verify_detects_conflicts_unsorted_and_missing_entries() {
        let pairs: Vec<LocalPair> = vec![(0, 1), (1, 2)];
        let mut p = ColorPartition::new();
        p.build(3, |_| true, &pairs);
        assert!(p.verify(3, |_| true, &pairs).is_ok());

        // Inject a dynamic body conflict in color 0 (both constraints touch body 1).
        let mut conflicted = p.clone();
        conflicted.ranges[0] = 0..2;
        conflicted.ranges[1] = 2..2;
        conflicted.active_colors = 1;
        conflicted.order = vec![0, 1];
        assert!(conflicted.verify(3, |_| true, &pairs).is_err());

        // Inject non-increasing order within a bucket.
        let mut unsorted = ColorPartition::new();
        unsorted.build(4, |_| true, &[(0, 1), (2, 3)]);
        unsorted.order = vec![1, 0];
        assert!(unsorted.verify(4, |_| true, &[(0, 1), (2, 3)]).is_err());
    }

    #[test]
    fn parallel_color_execution_is_bit_exact_across_thread_counts_and_chunk_orders() {
        let (body_count, dynamic, mut pairs) = build_sphere_pit_cubic_4096();
        deterministic_shuffle(&mut pairs, 0xDE7E_0001_u64.wrapping_mul(31));
        let is_dynamic = |i: u32| dynamic[i as usize];

        let mut partition = ColorPartition::new();
        partition.build(body_count, is_dynamic, &pairs);
        partition
            .verify(body_count, is_dynamic, &pairs)
            .expect("valid coloring");

        // Deterministic per-edge non-commutative floating-point update mimicking
        // a TGS_Soft Gauss-Seidel impulse exchange on (a, b).
        let apply_edge = |edge_idx: u32, va: f64, vb: f64| -> (f64, f64) {
            let k = f64::from(edge_idx) * 1.0e-4 + 0.137;
            let j = (va - vb) * 0.37123456789 + k.sin() * 0.019;
            (va - j * 0.513, vb + j * 0.487)
        };

        // Baseline: single-threaded forward execution across 4 substeps.
        let mut serial_v: Vec<f64> = (0..body_count)
            .map(|i| if dynamic[i] { (i as f64) * 0.01 - 20.0 } else { 0.0 })
            .collect();
        for _substep in 0..4 {
            for bucket in partition.parallel_slices() {
                for &idx in bucket {
                    let (a, b) = pairs[idx as usize];
                    let (na, nb) = apply_edge(idx, serial_v[a as usize], serial_v[b as usize]);
                    if dynamic[a as usize] {
                        serial_v[a as usize] = na;
                    }
                    if dynamic[b as usize] {
                        serial_v[b as usize] = nb;
                    }
                }
            }
            for &idx in partition.overflow() {
                let (a, b) = pairs[idx as usize];
                let (na, nb) = apply_edge(idx, serial_v[a as usize], serial_v[b as usize]);
                if dynamic[a as usize] {
                    serial_v[a as usize] = na;
                }
                if dynamic[b as usize] {
                    serial_v[b as usize] = nb;
                }
            }
        }

        // Multi-threaded execution across 2, 4, and 8 threads (reversing edges inside
        // each chunk to stress execution order independence inside every color!).
        for thread_count in [2usize, 4, 8] {
            let mut par_v: Vec<f64> = (0..body_count)
                .map(|i| if dynamic[i] { (i as f64) * 0.01 - 20.0 } else { 0.0 })
                .collect();

            for _substep in 0..4 {
                for bucket in partition.parallel_slices() {
                    let chunk_size = bucket.len().div_ceil(thread_count).max(1);
                    let updates: Vec<Vec<(usize, f64)>> = std::thread::scope(|s| {
                        let v_ref = &par_v;
                        let pairs_ref = &pairs;
                        let dyn_ref = &dynamic;
                        let handles: Vec<_> = bucket
                            .chunks(chunk_size)
                            .map(|chunk| {
                                s.spawn(move || {
                                    let mut local = Vec::with_capacity(chunk.len() * 2);
                                    for &idx in chunk.iter().rev() {
                                        let (a, b) = pairs_ref[idx as usize];
                                        let (na, nb) = apply_edge(
                                            idx,
                                            v_ref[a as usize],
                                            v_ref[b as usize],
                                        );
                                        if dyn_ref[a as usize] {
                                            local.push((a as usize, na));
                                        }
                                        if dyn_ref[b as usize] {
                                            local.push((b as usize, nb));
                                        }
                                    }
                                    local
                                })
                            })
                            .collect();
                        handles.into_iter().map(|h| h.join().unwrap()).collect()
                    });
                    for batch in updates.into_iter().rev() {
                        for (body, val) in batch {
                            par_v[body] = val;
                        }
                    }
                }
                for &idx in partition.overflow() {
                    let (a, b) = pairs[idx as usize];
                    let (na, nb) = apply_edge(idx, par_v[a as usize], par_v[b as usize]);
                    if dynamic[a as usize] {
                        par_v[a as usize] = na;
                    }
                    if dynamic[b as usize] {
                        par_v[b as usize] = nb;
                    }
                }
            }

            for i in 0..body_count {
                assert_eq!(
                    par_v[i].to_bits(),
                    serial_v[i].to_bits(),
                    "body {i} diverged on {thread_count} threads: par={} serial={}",
                    par_v[i],
                    serial_v[i]
                );
            }
        }
    }
}
