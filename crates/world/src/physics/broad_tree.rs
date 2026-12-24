//! Box3D / Box2D v3 derived two-tree Dynamic AABB Tree (BVH) broadphase.
//!
//! Maintains two contiguous arena binary BVHs:
//! - `static_tree`: static bodies, built via deterministic top-down binned SAH
//!   and untouched on ticks where static geometry is unchanged.
//! - `mobile_tree`: dynamic and kinematic bodies with fat AABBs (`FAT_MARGIN`)
//!   and velocity displacement extension, updated incrementally only for awake
//!   or moved bodies.
//!
//! Kept outside serialized `Snapshot` via [`DerivedBroadPhase`] (`#[serde(skip)]`,
//! `Clone` resets to empty, `PartialEq` always returns `true`). Because candidate
//! pairs are filtered against exact tight AABBs and sorted into canonical
//! `(i.min(j), i.max(j))` order, output is 100% identical to an exhaustive scan
//! regardless of tree rotation history, insertion order, thread count, or
//! checkpoint restore.
#![allow(dead_code)]

use super::geometry::Bounds;
use super::V;
use crate::Result;

/// Sentinel index for missing parent/child/root/free-list links.
pub(super) const NULL_NODE: u32 = u32::MAX;

/// Half-extent padding added to mobile fat AABBs (metres) so resting or
/// gently-vibrating bodies incur zero BVH mutations.
pub(super) const FAT_MARGIN: f64 = 0.05;

/// Displacement multiplier applied along the motion direction when reinserting
/// a moving leaf's fat AABB.
const VELOCITY_EXTENSION: f64 = 2.0;

/// Multiple of `FAT_MARGIN` around the newly predicted fat AABB beyond which an
/// oversized leaf AABB is shrunk back down.
const SHRINK_MULTIPLIER: f64 = 4.0;

/// Minimum active mobile count before `collect_sorted_pairs` fans out across
/// worker threads via `crate::parallel::par_map_chunks`.
const PARALLEL_QUERY_THRESHOLD: usize = 256;

/// Number of bins evaluated per axis during top-down SAH bulk builds.
const SAH_BINS: usize = 12;

/// Maximum branch-and-bound node expansions during incremental `insert_leaf`.
const MAX_BNB_POPS: usize = 128;

/// Fixed stack capacity for zero-allocation AABB queries before spilling into
/// the caller-supplied overflow `Vec<u32>`.
const QUERY_STACK_CAP: usize = 64;

/// Fixed capacity of the zero-allocation branch-and-bound priority queue.
const BNB_HEAP_CAP: usize = 64;

/// Half 3D surface area `dx*dy + dy*dz + dz*dx`, proportional to true surface
/// area for SAH cost comparisons.
#[inline]
pub(super) fn perimeter(b: Bounds) -> f64 {
    let d = (b.max - b.min).max(V::ZERO);
    d.x * d.y + d.y * d.z + d.z * d.x
}

#[inline]
fn bounds_contains(outer: Bounds, inner: Bounds) -> bool {
    outer.contains(inner)
}

#[inline]
fn bounds_bit_eq(a: Bounds, b: Bounds) -> bool {
    a.min.x.to_bits() == b.min.x.to_bits()
        && a.min.y.to_bits() == b.min.y.to_bits()
        && a.min.z.to_bits() == b.min.z.to_bits()
        && a.max.x.to_bits() == b.max.x.to_bits()
        && a.max.y.to_bits() == b.max.y.to_bits()
        && a.max.z.to_bits() == b.max.z.to_bits()
}

#[inline]
fn empty_bounds() -> Bounds {
    Bounds {
        min: V::ZERO,
        max: V::ZERO,
    }
}

#[inline]
fn fat_aabb_with_displacement(tight: Bounds, margin: f64, displacement: V) -> Bounds {
    let mut fat = if margin > 0.0 {
        tight.grow(margin)
    } else {
        tight
    };
    let d = displacement * VELOCITY_EXTENSION;
    if d.x < 0.0 {
        fat.min.x += d.x;
    } else {
        fat.max.x += d.x;
    }
    if d.y < 0.0 {
        fat.min.y += d.y;
    } else {
        fat.max.y += d.y;
    }
    if d.z < 0.0 {
        fat.min.z += d.z;
    } else {
        fat.max.z += d.z;
    }
    fat
}

/// Contiguous node in [`DynamicTree`].
#[derive(Clone, Copy, Debug)]
struct TreeNode {
    /// Fat AABB for leaves, exact union AABB for internal nodes.
    aabb: Bounds,
    /// Parent node index, or next free-list node when `height == -1`.
    parent: u32,
    /// Left child (`NULL_NODE` for leaves and freed nodes).
    left: u32,
    /// Right child (`NULL_NODE` for leaves and freed nodes).
    right: u32,
    /// `0` for leaves, `> 0` for internal nodes, `-1` for freed nodes.
    height: i32,
    /// Canonical body index stored on leaves.
    user_data: u32,
}

impl TreeNode {
    #[inline]
    fn freed(next_free: u32) -> Self {
        Self {
            aabb: empty_bounds(),
            parent: next_free,
            left: NULL_NODE,
            right: NULL_NODE,
            height: -1,
            user_data: u32::MAX,
        }
    }
}

#[derive(Clone, Copy)]
struct BnbEntry {
    node: u32,
    inherited_cost: f64,
    lower_bound: f64,
    height: i32,
}

/// Fixed-capacity binary min-heap for zero-allocation SAH branch-and-bound.
struct BnbHeap {
    items: [BnbEntry; BNB_HEAP_CAP],
    len: usize,
}

impl BnbHeap {
    #[inline]
    fn new() -> Self {
        Self {
            items: [BnbEntry {
                node: NULL_NODE,
                inherited_cost: 0.0,
                lower_bound: 0.0,
                height: 0,
            }; BNB_HEAP_CAP],
            len: 0,
        }
    }

    #[inline]
    fn better(a: &BnbEntry, b: &BnbEntry) -> bool {
        a.lower_bound < b.lower_bound
            || (a.lower_bound == b.lower_bound
                && (a.height < b.height || (a.height == b.height && a.node < b.node)))
    }

    #[inline]
    fn push(&mut self, entry: BnbEntry) {
        if self.len < BNB_HEAP_CAP {
            let mut idx = self.len;
            self.items[idx] = entry;
            self.len += 1;
            while idx > 0 {
                let parent = (idx - 1) >> 1;
                if Self::better(&self.items[idx], &self.items[parent]) {
                    self.items.swap(idx, parent);
                    idx = parent;
                } else {
                    break;
                }
            }
        } else {
            // Heap full: replace the worst leaf slot if this entry is tighter.
            let mut worst = BNB_HEAP_CAP / 2;
            for i in (BNB_HEAP_CAP / 2 + 1)..BNB_HEAP_CAP {
                if Self::better(&self.items[worst], &self.items[i]) {
                    worst = i;
                }
            }
            if Self::better(&entry, &self.items[worst]) {
                self.items[worst] = entry;
                let mut idx = worst;
                while idx > 0 {
                    let parent = (idx - 1) >> 1;
                    if Self::better(&self.items[idx], &self.items[parent]) {
                        self.items.swap(idx, parent);
                        idx = parent;
                    } else {
                        break;
                    }
                }
            }
        }
    }

    #[inline]
    fn pop(&mut self) -> Option<BnbEntry> {
        if self.len == 0 {
            return None;
        }
        let top = self.items[0];
        self.len -= 1;
        if self.len > 0 {
            self.items[0] = self.items[self.len];
            let mut idx = 0usize;
            loop {
                let left = (idx << 1) + 1;
                if left >= self.len {
                    break;
                }
                let right = left + 1;
                let best_child = if right < self.len
                    && Self::better(&self.items[right], &self.items[left])
                {
                    right
                } else {
                    left
                };
                if Self::better(&self.items[best_child], &self.items[idx]) {
                    self.items.swap(idx, best_child);
                    idx = best_child;
                } else {
                    break;
                }
            }
        }
        Some(top)
    }
}

#[derive(Clone, Copy)]
struct BuildItem {
    user_data: u32,
    aabb: Bounds,
    centroid: V,
}

#[derive(Clone, Copy)]
struct SahBin {
    count: usize,
    bounds: Bounds,
}

/// Box3D / Box2D v3 Dynamic AABB Tree (binary BVH) backed by a contiguous
/// arena with an O(1) free-list, SAH branch-and-bound insertion, hybrid
/// AVL+SAH tree rotations, fat AABBs, and deterministic top-down SAH bulk build.
#[derive(Clone, Debug)]
pub(super) struct DynamicTree {
    nodes: Vec<TreeNode>,
    root: u32,
    free_list: u32,
    leaf_count: usize,
}

impl Default for DynamicTree {
    fn default() -> Self {
        Self::new()
    }
}

impl DynamicTree {
    pub(super) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            root: NULL_NODE,
            free_list: NULL_NODE,
            leaf_count: 0,
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.root == NULL_NODE
    }

    #[inline]
    pub(super) fn leaf_count(&self) -> usize {
        self.leaf_count
    }

    #[inline]
    pub(super) fn node_count(&self) -> usize {
        if self.leaf_count == 0 {
            0
        } else {
            2 * self.leaf_count - 1
        }
    }

    #[inline]
    pub(super) fn height(&self) -> i32 {
        if self.root == NULL_NODE {
            -1
        } else {
            self.nodes[self.root as usize].height
        }
    }

    #[inline]
    pub(super) fn max_depth(&self) -> usize {
        if self.root == NULL_NODE {
            0
        } else {
            self.nodes[self.root as usize].height as usize
        }
    }

    #[inline]
    pub(super) fn fat_aabb(&self, proxy_id: u32) -> Bounds {
        self.nodes[proxy_id as usize].aabb
    }

    #[inline]
    pub(super) fn user_data(&self, proxy_id: u32) -> u32 {
        self.nodes[proxy_id as usize].user_data
    }

    pub(super) fn clear(&mut self) {
        self.nodes.clear();
        self.root = NULL_NODE;
        self.free_list = NULL_NODE;
        self.leaf_count = 0;
    }

    /// Total surface area of all internal nodes (the exact SAH objective).
    pub(super) fn total_surface_area(&self) -> f64 {
        let mut sum = 0.0;
        for node in &self.nodes {
            if node.height > 0 {
                sum += perimeter(node.aabb);
            }
        }
        sum
    }

    /// Box2D's area ratio metric: sum of non-root active node areas divided by
    /// root area. Lower values indicate tighter BVH quality.
    pub(super) fn area_ratio(&self) -> f64 {
        if self.root == NULL_NODE {
            return 0.0;
        }
        let root_area = perimeter(self.nodes[self.root as usize].aabb);
        if root_area <= 0.0 {
            return 0.0;
        }
        let mut total = 0.0;
        for (i, node) in self.nodes.iter().enumerate() {
            if node.height >= 0 && i as u32 != self.root {
                total += perimeter(node.aabb);
            }
        }
        total / root_area
    }

    #[inline]
    fn allocate_node(&mut self) -> u32 {
        if self.free_list != NULL_NODE {
            let id = self.free_list;
            let n = &mut self.nodes[id as usize];
            self.free_list = n.parent;
            n.parent = NULL_NODE;
            n.left = NULL_NODE;
            n.right = NULL_NODE;
            n.height = 0;
            n.user_data = u32::MAX;
            id
        } else {
            let id = self.nodes.len() as u32;
            self.nodes.push(TreeNode {
                aabb: empty_bounds(),
                parent: NULL_NODE,
                left: NULL_NODE,
                right: NULL_NODE,
                height: 0,
                user_data: u32::MAX,
            });
            id
        }
    }

    #[inline]
    fn free_node(&mut self, node_id: u32) {
        debug_assert!((node_id as usize) < self.nodes.len());
        self.nodes[node_id as usize] = TreeNode::freed(self.free_list);
        self.free_list = node_id;
    }

    /// Insert a new leaf proxy using a fat AABB (`tight.grow(FAT_MARGIN)`).
    pub(super) fn create_proxy(&mut self, tight: Bounds, user_data: u32) -> u32 {
        self.create_proxy_with_margin(tight, FAT_MARGIN, V::ZERO, user_data)
    }

    /// Insert a new leaf proxy with an explicit fat margin and initial motion
    /// displacement.
    pub(super) fn create_proxy_with_margin(
        &mut self,
        tight: Bounds,
        margin: f64,
        displacement: V,
        user_data: u32,
    ) -> u32 {
        let proxy_id = self.allocate_node();
        let node = &mut self.nodes[proxy_id as usize];
        node.aabb = fat_aabb_with_displacement(tight, margin, displacement);
        node.user_data = user_data;
        node.height = 0;
        self.leaf_count += 1;
        self.insert_leaf(proxy_id);
        proxy_id
    }

    /// Remove and free an existing leaf proxy in O(log N).
    pub(super) fn destroy_proxy(&mut self, proxy_id: u32) {
        debug_assert!((proxy_id as usize) < self.nodes.len());
        debug_assert_eq!(self.nodes[proxy_id as usize].height, 0);
        self.remove_leaf(proxy_id);
        self.free_node(proxy_id);
        self.leaf_count -= 1;
    }

    /// Update a leaf proxy's tight bounds with velocity displacement prediction.
    ///
    /// Returns `false` with **zero tree mutation** when the existing fat AABB
    /// still contains `tight` and is within `4 * FAT_MARGIN` of the newly
    /// predicted fat AABB. Otherwise removes and reinserts the leaf with a new
    /// fat AABB (`tight.grow(FAT_MARGIN)` extended by `2.0 * displacement`) and
    /// returns `true`.
    pub(super) fn move_proxy(&mut self, proxy_id: u32, tight: Bounds, displacement: V) -> bool {
        debug_assert!((proxy_id as usize) < self.nodes.len());
        debug_assert_eq!(self.nodes[proxy_id as usize].height, 0);

        let fat = fat_aabb_with_displacement(tight, FAT_MARGIN, displacement);
        let tree_aabb = self.nodes[proxy_id as usize].aabb;
        if bounds_contains(tree_aabb, tight) {
            let huge = fat.grow(SHRINK_MULTIPLIER * FAT_MARGIN);
            if bounds_contains(huge, tree_aabb) {
                return false;
            }
        }

        self.remove_leaf(proxy_id);
        self.nodes[proxy_id as usize].aabb = fat;
        self.insert_leaf(proxy_id);
        true
    }

    /// Translate every active node AABB by `delta` in O(N) without rebuilding
    /// or altering tree topology.
    pub(super) fn shift_origin(&mut self, delta: V) {
        if delta == V::ZERO {
            return;
        }
        for node in &mut self.nodes {
            if node.height >= 0 {
                node.aabb = node.aabb.translated(delta);
            }
        }
    }

    /// Zero-allocation stack-based AABB overlap query. Uses a 64-entry fixed
    /// stack and spills into `stack` only if tree depth exceeds 64.
    pub(super) fn query_aabb(
        &self,
        aabb: Bounds,
        stack: &mut Vec<u32>,
        mut visit: impl FnMut(u32) -> Result<()>,
    ) -> Result<()> {
        if self.root == NULL_NODE {
            return Ok(());
        }
        let root = &self.nodes[self.root as usize];
        if !root.aabb.intersects(aabb) {
            return Ok(());
        }
        if root.height == 0 {
            return visit(root.user_data);
        }

        stack.clear();
        let mut fixed = [0u32; QUERY_STACK_CAP];
        let mut sp = 1usize;
        fixed[0] = self.root;

        loop {
            let node_id = if let Some(id) = stack.pop() {
                id
            } else if sp > 0 {
                sp -= 1;
                fixed[sp]
            } else {
                break;
            };
            let node = &self.nodes[node_id as usize];
            let left_id = node.left;
            let right_id = node.right;

            let left = &self.nodes[left_id as usize];
            let left_hit = left.aabb.intersects(aabb);
            let left_internal = left_hit && left.height > 0;
            if left_hit && left.height == 0 {
                visit(left.user_data)?;
            }

            let right = &self.nodes[right_id as usize];
            let right_hit = right.aabb.intersects(aabb);
            let right_internal = right_hit && right.height > 0;
            if right_hit && right.height == 0 {
                visit(right.user_data)?;
            }

            // Push right before left so left is popped first (deterministic DFS).
            if right_internal {
                if sp < QUERY_STACK_CAP && stack.is_empty() {
                    fixed[sp] = right_id;
                    sp += 1;
                } else {
                    stack.push(right_id);
                }
            }
            if left_internal {
                if sp < QUERY_STACK_CAP && stack.is_empty() {
                    fixed[sp] = left_id;
                    sp += 1;
                } else {
                    stack.push(left_id);
                }
            }
        }
        stack.clear();
        Ok(())
    }

    /// Deterministic top-down binned-SAH bulk build with `FAT_MARGIN` padding.
    pub(super) fn rebuild(&mut self, items: &[(u32, Bounds)]) {
        self.rebuild_with_margin(items, FAT_MARGIN, |_, _| {});
    }

    /// Deterministic top-down binned-SAH bulk build with an explicit fat margin,
    /// invoking `on_leaf(user_data, proxy_id)` as each leaf is placed.
    pub(super) fn rebuild_with_margin(
        &mut self,
        items: &[(u32, Bounds)],
        margin: f64,
        mut on_leaf: impl FnMut(u32, u32),
    ) {
        self.clear();
        if items.is_empty() {
            return;
        }
        let needed_nodes = 2 * items.len() - 1;
        if self.nodes.capacity() < needed_nodes {
            self.nodes.reserve(needed_nodes - self.nodes.capacity());
        }

        let mut build_items: Vec<BuildItem> = items
            .iter()
            .map(|&(user_data, tight)| {
                let aabb = if margin > 0.0 {
                    tight.grow(margin)
                } else {
                    tight
                };
                let centroid = aabb.min + (aabb.max - aabb.min) * 0.5;
                BuildItem {
                    user_data,
                    aabb,
                    centroid,
                }
            })
            .collect();
        // Establish canonical initial ordering so partitions are independent of
        // caller slice order.
        build_items.sort_unstable_by_key(|it| it.user_data);

        self.leaf_count = build_items.len();
        self.root = self.build_recursive(&mut build_items, NULL_NODE, 0, &mut on_leaf);
    }

    fn build_recursive(
        &mut self,
        items: &mut [BuildItem],
        parent: u32,
        depth: usize,
        on_leaf: &mut impl FnMut(u32, u32),
    ) -> u32 {
        debug_assert!(!items.is_empty());
        if items.len() == 1 {
            let id = self.nodes.len() as u32;
            let it = items[0];
            self.nodes.push(TreeNode {
                aabb: it.aabb,
                parent,
                left: NULL_NODE,
                right: NULL_NODE,
                height: 0,
                user_data: it.user_data,
            });
            on_leaf(it.user_data, id);
            return id;
        }

        let node_id = self.nodes.len() as u32;
        self.nodes.push(TreeNode {
            aabb: empty_bounds(),
            parent,
            left: NULL_NODE,
            right: NULL_NODE,
            height: 0,
            user_data: u32::MAX,
        });

        let split = if items.len() == 2 {
            1
        } else {
            Self::partition_sah(items, depth)
        };

        let (left_items, right_items) = items.split_at_mut(split);
        let left_id = self.build_recursive(left_items, node_id, depth + 1, on_leaf);
        let right_id = self.build_recursive(right_items, node_id, depth + 1, on_leaf);

        let aabb = self.nodes[left_id as usize]
            .aabb
            .union(self.nodes[right_id as usize].aabb);
        let height = 1 + self.nodes[left_id as usize]
            .height
            .max(self.nodes[right_id as usize].height);
        let n = &mut self.nodes[node_id as usize];
        n.left = left_id;
        n.right = right_id;
        n.aabb = aabb;
        n.height = height;
        node_id
    }

    fn partition_sah(items: &mut [BuildItem], depth: usize) -> usize {
        let mut cmin = items[0].centroid;
        let mut cmax = items[0].centroid;
        for it in &items[1..] {
            cmin = cmin.min(it.centroid);
            cmax = cmax.max(it.centroid);
        }
        let span = cmax - cmin;
        let max_span = span.max_element();

        // Degenerate coincident centroids or small subsets: deterministic median split.
        if items.len() <= 16 || max_span <= 1e-12 {
            return Self::partition_median(items, span);
        }

        let mut best_cost = f64::INFINITY;
        let mut best_axis = 0usize;
        let mut best_split = 0usize;

        for axis in 0..3 {
            let extent = span[axis];
            if extent <= 1e-12 {
                continue;
            }
            let scale = (SAH_BINS as f64) / extent;
            let origin = cmin[axis];
            let mut bins = [SahBin {
                count: 0,
                bounds: empty_bounds(),
            }; SAH_BINS];

            for it in items.iter() {
                let raw = ((it.centroid[axis] - origin) * scale) as usize;
                let idx = raw.min(SAH_BINS - 1);
                if bins[idx].count == 0 {
                    bins[idx].bounds = it.aabb;
                } else {
                    bins[idx].bounds = bins[idx].bounds.union(it.aabb);
                }
                bins[idx].count += 1;
            }

            let mut left_area = [0.0f64; SAH_BINS - 1];
            let mut left_count = [0usize; SAH_BINS - 1];
            let mut acc_bounds = empty_bounds();
            let mut acc_count = 0usize;
            for i in 0..(SAH_BINS - 1) {
                if bins[i].count > 0 {
                    acc_bounds = if acc_count == 0 {
                        bins[i].bounds
                    } else {
                        acc_bounds.union(bins[i].bounds)
                    };
                    acc_count += bins[i].count;
                }
                left_count[i] = acc_count;
                left_area[i] = if acc_count > 0 {
                    perimeter(acc_bounds)
                } else {
                    0.0
                };
            }

            let mut right_bounds = empty_bounds();
            let mut right_count = 0usize;
            for i in (1..SAH_BINS).rev() {
                if bins[i].count > 0 {
                    right_bounds = if right_count == 0 {
                        bins[i].bounds
                    } else {
                        right_bounds.union(bins[i].bounds)
                    };
                    right_count += bins[i].count;
                }
                let lc = left_count[i - 1];
                if lc > 0 && right_count > 0 {
                    let cost =
                        (lc as f64) * left_area[i - 1] + (right_count as f64) * perimeter(right_bounds);
                    if cost < best_cost {
                        best_cost = cost;
                        best_axis = axis;
                        best_split = i;
                    }
                }
            }
        }

        if best_split == 0 || !best_cost.is_finite() {
            return Self::partition_median(items, span);
        }

        // Guard against pathological geometric progressions deep in the tree.
        let scale = (SAH_BINS as f64) / span[best_axis];
        let origin = cmin[best_axis];
        let mut left = 0usize;
        let mut right = items.len();
        while left < right {
            let bin = (((items[left].centroid[best_axis] - origin) * scale) as usize)
                .min(SAH_BINS - 1);
            if bin < best_split {
                left += 1;
            } else {
                right -= 1;
                items.swap(left, right);
            }
        }

        if left == 0
            || left == items.len()
            || (depth >= 20 && (left * 8 < items.len() || (items.len() - left) * 8 < items.len()))
        {
            return Self::partition_median(items, span);
        }
        left
    }

    fn partition_median(items: &mut [BuildItem], span: V) -> usize {
        let axis = if span.y > span.x && span.y > span.z {
            1
        } else if span.z > span.x {
            2
        } else {
            0
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| {
            a.centroid[axis]
                .total_cmp(&b.centroid[axis])
                .then_with(|| a.user_data.cmp(&b.user_data))
        });
        mid
    }

    /// Erin Catto GDC 2019 / Box2D v3 branch-and-bound SAH sibling search.
    ///
    /// Minimizes `perimeter(union(sibling, leaf)) + inherited_delta_SA`, using
    /// a fixed-capacity zero-allocation min-heap with height tie-breaking so
    /// even fully coincident distributions stay balanced in O(log N).
    fn find_best_sibling(&self, leaf_aabb: Bounds) -> u32 {
        let leaf_area = perimeter(leaf_aabb);
        let root_node = &self.nodes[self.root as usize];
        let root_direct = perimeter(root_node.aabb.union(leaf_aabb));
        let mut best_sibling = self.root;
        let mut best_cost = root_direct;
        let mut best_height = root_node.height;

        if root_node.height == 0 {
            return self.root;
        }

        let root_inherited = root_direct - perimeter(root_node.aabb);
        let root_lb = leaf_area + root_inherited;
        if root_lb > best_cost {
            return self.root;
        }

        let mut heap = BnbHeap::new();
        heap.push(BnbEntry {
            node: self.root,
            inherited_cost: root_inherited,
            lower_bound: root_lb,
            height: root_node.height,
        });

        let mut pops = 0usize;
        while let Some(entry) = heap.pop() {
            if entry.lower_bound > best_cost {
                break;
            }
            if entry.lower_bound == best_cost && best_height == 0 {
                break;
            }
            pops += 1;

            let parent = &self.nodes[entry.node as usize];
            let c1 = parent.left;
            let c2 = parent.right;
            let n1 = &self.nodes[c1 as usize];
            let n2 = &self.nodes[c2 as usize];

            let d1 = perimeter(n1.aabb.union(leaf_aabb));
            let cost1 = d1 + entry.inherited_cost;
            if cost1 < best_cost || (cost1 == best_cost && n1.height < best_height) {
                best_cost = cost1;
                best_sibling = c1;
                best_height = n1.height;
            }

            let d2 = perimeter(n2.aabb.union(leaf_aabb));
            let cost2 = d2 + entry.inherited_cost;
            if cost2 < best_cost || (cost2 == best_cost && n2.height < best_height) {
                best_cost = cost2;
                best_sibling = c2;
                best_height = n2.height;
            }

            if pops >= MAX_BNB_POPS {
                break;
            }

            let inh1 = entry.inherited_cost + (d1 - perimeter(n1.aabb));
            let lb1 = leaf_area + inh1;
            let inh2 = entry.inherited_cost + (d2 - perimeter(n2.aabb));
            let lb2 = leaf_area + inh2;

            let strict1 = n1.height > 0 && lb1 < best_cost;
            let strict2 = n2.height > 0 && lb2 < best_cost;
            if strict1 {
                heap.push(BnbEntry {
                    node: c1,
                    inherited_cost: inh1,
                    lower_bound: lb1,
                    height: n1.height,
                });
            }
            if strict2 {
                heap.push(BnbEntry {
                    node: c2,
                    inherited_cost: inh2,
                    lower_bound: lb2,
                    height: n2.height,
                });
            }
            if !strict1 && !strict2 && best_height > 0 {
                // Tie with `best_cost` (e.g. coincident boxes): follow a single
                // shorter internal child so depth stays strictly O(log N).
                let tie1 = n1.height > 0 && lb1 == best_cost;
                let tie2 = n2.height > 0 && lb2 == best_cost;
                match (tie1, tie2) {
                    (true, true) if n1.height <= n2.height => heap.push(BnbEntry {
                        node: c1,
                        inherited_cost: inh1,
                        lower_bound: lb1,
                        height: n1.height,
                    }),
                    (true, true) | (false, true) => heap.push(BnbEntry {
                        node: c2,
                        inherited_cost: inh2,
                        lower_bound: lb2,
                        height: n2.height,
                    }),
                    (true, false) => heap.push(BnbEntry {
                        node: c1,
                        inherited_cost: inh1,
                        lower_bound: lb1,
                        height: n1.height,
                    }),
                    (false, false) => {}
                }
            }
        }

        best_sibling
    }

    fn insert_leaf(&mut self, leaf: u32) {
        if self.root == NULL_NODE {
            self.root = leaf;
            let n = &mut self.nodes[leaf as usize];
            n.parent = NULL_NODE;
            n.left = NULL_NODE;
            n.right = NULL_NODE;
            n.height = 0;
            return;
        }

        let leaf_aabb = self.nodes[leaf as usize].aabb;
        let sibling = self.find_best_sibling(leaf_aabb);

        let old_parent = self.nodes[sibling as usize].parent;
        let new_parent = self.allocate_node();
        let sibling_aabb = self.nodes[sibling as usize].aabb;
        let sibling_height = self.nodes[sibling as usize].height;
        {
            let p = &mut self.nodes[new_parent as usize];
            p.parent = old_parent;
            p.aabb = leaf_aabb.union(sibling_aabb);
            p.height = sibling_height + 1;
            p.left = sibling;
            p.right = leaf;
            p.user_data = u32::MAX;
        }
        self.nodes[sibling as usize].parent = new_parent;
        self.nodes[leaf as usize].parent = new_parent;

        if old_parent != NULL_NODE {
            if self.nodes[old_parent as usize].left == sibling {
                self.nodes[old_parent as usize].left = new_parent;
            } else {
                self.nodes[old_parent as usize].right = new_parent;
            }
        } else {
            self.root = new_parent;
        }

        self.refit_and_rotate_up(new_parent);
    }

    fn remove_leaf(&mut self, leaf: u32) {
        if leaf == self.root {
            self.root = NULL_NODE;
            self.nodes[leaf as usize].parent = NULL_NODE;
            return;
        }

        let parent = self.nodes[leaf as usize].parent;
        let grand_parent = self.nodes[parent as usize].parent;
        let sibling = if self.nodes[parent as usize].left == leaf {
            self.nodes[parent as usize].right
        } else {
            self.nodes[parent as usize].left
        };

        if grand_parent != NULL_NODE {
            if self.nodes[grand_parent as usize].left == parent {
                self.nodes[grand_parent as usize].left = sibling;
            } else {
                self.nodes[grand_parent as usize].right = sibling;
            }
            self.nodes[sibling as usize].parent = grand_parent;
            self.free_node(parent);
            self.refit_and_rotate_up(grand_parent);
        } else {
            self.root = sibling;
            self.nodes[sibling as usize].parent = NULL_NODE;
            self.free_node(parent);
        }
        self.nodes[leaf as usize].parent = NULL_NODE;
    }

    fn refit_and_rotate_up(&mut self, mut idx: u32) {
        while idx != NULL_NODE {
            self.rotate_node(idx);
            let left = self.nodes[idx as usize].left;
            let right = self.nodes[idx as usize].right;
            let aabb = self.nodes[left as usize]
                .aabb
                .union(self.nodes[right as usize].aabb);
            let height = 1 + self.nodes[left as usize]
                .height
                .max(self.nodes[right as usize].height);
            let n = &mut self.nodes[idx as usize];
            n.aabb = aabb;
            n.height = height;
            idx = n.parent;
        }
    }

    #[inline]
    fn recompute_internal(&mut self, id: u32) {
        let left = self.nodes[id as usize].left;
        let right = self.nodes[id as usize].right;
        let aabb = self.nodes[left as usize]
            .aabb
            .union(self.nodes[right as usize].aabb);
        let height = 1 + self.nodes[left as usize]
            .height
            .max(self.nodes[right as usize].height);
        let n = &mut self.nodes[id as usize];
        n.aabb = aabb;
        n.height = height;
    }

    /// Hybrid AVL height balancing + Box2D v3 6-case SAH rotation keeping node
    /// `a` in place (so `a.parent` and `self.root` never change).
    fn rotate_node(&mut self, a: u32) {
        let b = self.nodes[a as usize].left;
        let c = self.nodes[a as usize].right;
        if b == NULL_NODE || c == NULL_NODE {
            return;
        }
        let hb = self.nodes[b as usize].height;
        let hc = self.nodes[c as usize].height;
        let b_aabb = self.nodes[b as usize].aabb;
        let c_aabb = self.nodes[c as usize].aabb;

        // 1. Strict height balance guard (prevents degenerate chains under
        // adversarial sorted or coincident insertions).
        if hc - hb >= 2 {
            let f = self.nodes[c as usize].left;
            let g = self.nodes[c as usize].right;
            let hf = self.nodes[f as usize].height;
            let hg = self.nodes[g as usize].height;
            let promote_f = if hf > hg {
                true
            } else if hg > hf {
                false
            } else {
                perimeter(b_aabb.union(self.nodes[g as usize].aabb))
                    <= perimeter(b_aabb.union(self.nodes[f as usize].aabb))
            };
            if promote_f {
                self.apply_rotation(a, b, c, 1);
            } else {
                self.apply_rotation(a, b, c, 2);
            }
            return;
        }
        if hb - hc >= 2 {
            let d = self.nodes[b as usize].left;
            let e = self.nodes[b as usize].right;
            let hd = self.nodes[d as usize].height;
            let he = self.nodes[e as usize].height;
            let promote_d = if hd > he {
                true
            } else if he > hd {
                false
            } else {
                perimeter(c_aabb.union(self.nodes[e as usize].aabb))
                    <= perimeter(c_aabb.union(self.nodes[d as usize].aabb))
            };
            if promote_d {
                self.apply_rotation(a, b, c, 3);
            } else {
                self.apply_rotation(a, b, c, 4);
            }
            return;
        }

        // 2. Box2D v3 SAH rotations across all 4 child-grandchild swaps and
        // 2 grandchild-grandchild cross-swaps (preserving height balance).
        let mut best_rot = 0u8;
        let mut best_delta = -1e-9;

        let area_b = perimeter(b_aabb);
        let area_c = perimeter(c_aabb);

        if hc > 0 {
            let f = self.nodes[c as usize].left;
            let g = self.nodes[c as usize].right;
            let hf = self.nodes[f as usize].height;
            let hg = self.nodes[g as usize].height;
            let f_aabb = self.nodes[f as usize].aabb;
            let g_aabb = self.nodes[g as usize].aabb;

            let new_hc1 = 1 + hb.max(hg);
            if (hf - new_hc1).abs() <= 1 {
                let delta = perimeter(b_aabb.union(g_aabb)) - area_c;
                if delta < best_delta {
                    best_delta = delta;
                    best_rot = 1;
                }
            }
            let new_hc2 = 1 + hf.max(hb);
            if (hg - new_hc2).abs() <= 1 {
                let delta = perimeter(f_aabb.union(b_aabb)) - area_c;
                if delta < best_delta {
                    best_delta = delta;
                    best_rot = 2;
                }
            }
        }

        if hb > 0 {
            let d = self.nodes[b as usize].left;
            let e = self.nodes[b as usize].right;
            let hd = self.nodes[d as usize].height;
            let he = self.nodes[e as usize].height;
            let d_aabb = self.nodes[d as usize].aabb;
            let e_aabb = self.nodes[e as usize].aabb;

            let new_hb3 = 1 + hc.max(he);
            if (new_hb3 - hd).abs() <= 1 {
                let delta = perimeter(c_aabb.union(e_aabb)) - area_b;
                if delta < best_delta {
                    best_delta = delta;
                    best_rot = 3;
                }
            }
            let new_hb4 = 1 + hd.max(hc);
            if (new_hb4 - he).abs() <= 1 {
                let delta = perimeter(d_aabb.union(c_aabb)) - area_b;
                if delta < best_delta {
                    best_delta = delta;
                    best_rot = 4;
                }
            }

            if hc > 0 {
                let f = self.nodes[c as usize].left;
                let g = self.nodes[c as usize].right;
                let hf = self.nodes[f as usize].height;
                let hg = self.nodes[g as usize].height;
                let f_aabb = self.nodes[f as usize].aabb;
                let g_aabb = self.nodes[g as usize].aabb;
                let base = area_b + area_c;

                let new_hb5 = 1 + hf.max(he);
                let new_hc5 = 1 + hd.max(hg);
                if (new_hb5 - new_hc5).abs() <= 1 {
                    let delta =
                        (perimeter(f_aabb.union(e_aabb)) + perimeter(d_aabb.union(g_aabb))) - base;
                    if delta < best_delta {
                        best_delta = delta;
                        best_rot = 5;
                    }
                }

                let new_hb6 = 1 + hg.max(he);
                let new_hc6 = 1 + hf.max(hd);
                if (new_hb6 - new_hc6).abs() <= 1 {
                    let delta =
                        (perimeter(g_aabb.union(e_aabb)) + perimeter(f_aabb.union(d_aabb))) - base;
                    if delta < best_delta {
                        best_rot = 6;
                    }
                }
            }
        }

        if best_rot != 0 {
            self.apply_rotation(a, b, c, best_rot);
        }
    }

    fn apply_rotation(&mut self, a: u32, b: u32, c: u32, rot: u8) {
        match rot {
            1 => {
                // Swap b (a.left) with f (c.left).
                let f = self.nodes[c as usize].left;
                self.nodes[a as usize].left = f;
                self.nodes[f as usize].parent = a;
                self.nodes[c as usize].left = b;
                self.nodes[b as usize].parent = c;
                self.recompute_internal(c);
            }
            2 => {
                // Swap b (a.left) with g (c.right).
                let g = self.nodes[c as usize].right;
                self.nodes[a as usize].left = g;
                self.nodes[g as usize].parent = a;
                self.nodes[c as usize].right = b;
                self.nodes[b as usize].parent = c;
                self.recompute_internal(c);
            }
            3 => {
                // Swap c (a.right) with d (b.left).
                let d = self.nodes[b as usize].left;
                self.nodes[a as usize].right = d;
                self.nodes[d as usize].parent = a;
                self.nodes[b as usize].left = c;
                self.nodes[c as usize].parent = b;
                self.recompute_internal(b);
            }
            4 => {
                // Swap c (a.right) with e (b.right).
                let e = self.nodes[b as usize].right;
                self.nodes[a as usize].right = e;
                self.nodes[e as usize].parent = a;
                self.nodes[b as usize].right = c;
                self.nodes[c as usize].parent = b;
                self.recompute_internal(b);
            }
            5 => {
                // Cross-swap d (b.left) with f (c.left).
                let d = self.nodes[b as usize].left;
                let f = self.nodes[c as usize].left;
                self.nodes[b as usize].left = f;
                self.nodes[f as usize].parent = b;
                self.nodes[c as usize].left = d;
                self.nodes[d as usize].parent = c;
                self.recompute_internal(b);
                self.recompute_internal(c);
            }
            6 => {
                // Cross-swap d (b.left) with g (c.right).
                let d = self.nodes[b as usize].left;
                let g = self.nodes[c as usize].right;
                self.nodes[b as usize].left = g;
                self.nodes[g as usize].parent = b;
                self.nodes[c as usize].right = d;
                self.nodes[d as usize].parent = c;
                self.recompute_internal(b);
                self.recompute_internal(c);
            }
            _ => unreachable!(),
        }
    }

    /// Verify all BVH structural, parent-link, height, AABB-containment, and
    /// free-list invariants (used in unit and stress tests).
    #[cfg(test)]
    fn validate(&self) {
        let mut visited = vec![false; self.nodes.len()];
        let mut visited_leaves = 0usize;
        let mut visited_nodes = 0usize;

        if self.root == NULL_NODE {
            assert_eq!(self.leaf_count, 0, "empty tree has nonzero leaf_count");
        } else {
            assert!(
                (self.root as usize) < self.nodes.len(),
                "root out of bounds"
            );
            assert_eq!(
                self.nodes[self.root as usize].parent, NULL_NODE,
                "root has parent"
            );
            let mut stack = vec![self.root];
            while let Some(id) = stack.pop() {
                let idx = id as usize;
                assert!(!visited[idx], "cycle detected at node {id}");
                visited[idx] = true;
                visited_nodes += 1;
                let n = self.nodes[idx];
                assert!(n.height >= 0, "active node {id} marked freed");
                if n.height == 0 {
                    assert_eq!(n.left, NULL_NODE, "leaf {id} has left child");
                    assert_eq!(n.right, NULL_NODE, "leaf {id} has right child");
                    visited_leaves += 1;
                } else {
                    assert_ne!(n.left, NULL_NODE, "internal {id} missing left");
                    assert_ne!(n.right, NULL_NODE, "internal {id} missing right");
                    let l = self.nodes[n.left as usize];
                    let r = self.nodes[n.right as usize];
                    assert_eq!(l.parent, id, "left child parent mismatch at {id}");
                    assert_eq!(r.parent, id, "right child parent mismatch at {id}");
                    assert_eq!(
                        n.height,
                        1 + l.height.max(r.height),
                        "height mismatch at {id}"
                    );
                    assert!(
                        bounds_contains(n.aabb, l.aabb),
                        "parent {id} AABB does not contain left child"
                    );
                    assert!(
                        bounds_contains(n.aabb, r.aabb),
                        "parent {id} AABB does not contain right child"
                    );
                    stack.push(n.left);
                    stack.push(n.right);
                }
            }
            assert_eq!(visited_leaves, self.leaf_count, "leaf count mismatch");
        }

        let mut free_count = 0usize;
        let mut f = self.free_list;
        while f != NULL_NODE {
            let idx = f as usize;
            assert!(idx < self.nodes.len(), "free node out of bounds");
            assert!(!visited[idx], "node {f} is both active and free");
            visited[idx] = true;
            assert_eq!(self.nodes[idx].height, -1, "free node {f} height != -1");
            free_count += 1;
            f = self.nodes[idx].parent;
        }
        assert_eq!(
            visited_nodes + free_count,
            self.nodes.len(),
            "leaked nodes in arena"
        );
    }
}

/// Per-body proxy metadata indexed by canonical sorted body index.
#[derive(Clone, Copy, Debug)]
struct ProxySlot {
    proxy_id: u32,
    is_static: bool,
    generation: u64,
    tight: Bounds,
}

impl ProxySlot {
    const EMPTY: Self = Self {
        proxy_id: NULL_NODE,
        is_static: false,
        generation: 0,
        tight: Bounds {
            min: V::ZERO,
            max: V::ZERO,
        },
    };
}

/// Box3D-style two-tree broadphase cache (separate static and mobile BVHs).
///
/// Tracks per-body proxy slots keyed by canonical sorted body index so static
/// geometry is built once and untouched across ticks, while mobile proxies are
/// incrementally updated only for awake or moved bodies.
#[derive(Clone, Debug, Default)]
pub(super) struct BroadPhaseCache {
    static_tree: DynamicTree,
    mobile_tree: DynamicTree,
    slots: Vec<ProxySlot>,
    static_indices: Vec<usize>,
    mobile_indices: Vec<usize>,
    static_generation: u64,
    mobile_generation: u64,
    body_count: usize,
    topology_fingerprint: u64,
    static_version: Option<u64>,
    static_rebuilds: u64,
    last_mobile_moves: usize,
    tick_swept_spec: Option<u64>,
}

impl BroadPhaseCache {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn static_tree(&self) -> &DynamicTree {
        &self.static_tree
    }

    pub(super) fn mobile_tree(&self) -> &DynamicTree {
        &self.mobile_tree
    }

    #[inline]
    pub(super) fn static_rebuilds(&self) -> u64 {
        self.static_rebuilds
    }

    #[inline]
    pub(super) fn last_mobile_moves(&self) -> usize {
        self.last_mobile_moves
    }

    #[inline]
    pub(super) fn body_count(&self) -> usize {
        self.body_count
    }

    /// Invalidate all proxies and reset both trees while retaining buffer
    /// capacities for cheap lazy rebuilds.
    pub(super) fn clear(&mut self) {
        self.static_tree.clear();
        self.mobile_tree.clear();
        self.slots.clear();
        self.static_indices.clear();
        self.mobile_indices.clear();
        self.static_generation = 0;
        self.mobile_generation = 0;
        self.body_count = 0;
        self.topology_fingerprint = 0;
        self.static_version = None;
        self.last_mobile_moves = 0;
        self.tick_swept_spec = None;
    }

    #[inline]
    pub(super) fn tick_swept_spec(&self) -> Option<u64> {
        self.tick_swept_spec
    }

    #[inline]
    pub(super) fn set_tick_swept_spec(&mut self, spec: Option<u64>) {
        self.tick_swept_spec = spec;
    }

    /// Mark cached static version dirty so the next versioned sync refreshes
    /// `static_tree`.
    #[inline]
    pub(super) fn mark_static_dirty(&mut self) {
        self.static_version = None;
    }

    /// Check whether a monotonic static version token is already synchronized
    /// in O(1), letting callers skip constructing the static bounds slice.
    #[inline]
    pub(super) fn is_static_version_current(&self, version: u64) -> bool {
        self.static_version == Some(version)
    }

    /// Invalidate the cache automatically if body count or structural topology
    /// fingerprint changed (e.g., after `insert`, `remove`, or `remove_many`).
    pub(super) fn sync_topology(&mut self, body_count: usize, fingerprint: u64) -> bool {
        if self.body_count != body_count || self.topology_fingerprint != fingerprint {
            self.clear();
            self.body_count = body_count;
            self.topology_fingerprint = fingerprint;
            return true;
        }
        false
    }

    /// Translate both trees and all cached tight AABBs by `delta` in O(N)
    /// without rebuilding either BVH.
    pub(super) fn shift_origin(&mut self, delta: V) {
        if delta == V::ZERO {
            return;
        }
        self.static_tree.shift_origin(delta);
        self.mobile_tree.shift_origin(delta);
        for slot in &mut self.slots {
            if slot.proxy_id != NULL_NODE {
                slot.tight = slot.tight.translated(delta);
            }
        }
    }

    #[inline]
    fn ensure_slot(&mut self, idx: usize) {
        if idx >= self.slots.len() {
            self.slots.resize(idx + 1, ProxySlot::EMPTY);
        }
    }

    /// Remove a single body from whichever tree currently owns its proxy.
    pub(super) fn remove_body(&mut self, idx: usize) {
        if idx >= self.slots.len() {
            return;
        }
        let slot = self.slots[idx];
        if slot.proxy_id == NULL_NODE {
            return;
        }
        if slot.is_static {
            self.static_tree.destroy_proxy(slot.proxy_id);
            if let Some(pos) = self.static_indices.iter().position(|&i| i == idx) {
                self.static_indices.swap_remove(pos);
            }
            self.static_version = None;
        } else {
            self.mobile_tree.destroy_proxy(slot.proxy_id);
            if let Some(pos) = self.mobile_indices.iter().position(|&i| i == idx) {
                self.mobile_indices.swap_remove(pos);
            }
        }
        self.slots[idx] = ProxySlot::EMPTY;
    }

    /// Versioned O(1) fast-path wrapper around [`Self::sync_static`]. When
    /// `version` matches the last synced version, `build_items` is never called.
    pub(super) fn sync_static_versioned(
        &mut self,
        version: u64,
        build_items: impl FnOnce() -> Vec<(usize, Bounds)>,
    ) {
        if self.static_version == Some(version) {
            return;
        }
        let items = build_items();
        self.sync_static(&items);
        self.static_version = Some(version);
    }

    /// Synchronize `static_tree` with the current set of enabled static bodies.
    ///
    /// Performs zero tree mutations when the static set is unchanged; performs
    /// incremental updates for small diffs; and runs deterministic top-down
    /// binned SAH rebuild on initial load or bulk static changes.
    pub(super) fn sync_static(&mut self, static_items: &[(usize, Bounds)]) {
        if static_items.is_empty() {
            if !self.static_tree.is_empty() {
                for &idx in &self.static_indices {
                    if idx < self.slots.len() && self.slots[idx].is_static {
                        self.slots[idx] = ProxySlot::EMPTY;
                    }
                }
                self.static_indices.clear();
                self.static_tree.clear();
            }
            return;
        }

        // Fast no-op check when counts match and every static body matches its
        // cached tight AABB bit-for-bit.
        if static_items.len() == self.static_tree.leaf_count() {
            let mut unchanged = true;
            for &(idx, tight) in static_items {
                if idx >= self.slots.len() {
                    unchanged = false;
                    break;
                }
                let s = self.slots[idx];
                if s.proxy_id == NULL_NODE || !s.is_static || !bounds_bit_eq(s.tight, tight) {
                    unchanged = false;
                    break;
                }
            }
            if unchanged {
                return;
            }
        }

        let max_idx = static_items.iter().map(|&(i, _)| i).max().unwrap_or(0);
        self.ensure_slot(max_idx);

        // Estimate how many static entries differ so small edits stay incremental
        // while initial loads or bulk changes use the optimal top-down SAH build.
        let mut diffs = 0usize;
        let mut matched_existing = 0usize;
        let rebuild_threshold = (static_items.len() / 4).max(16);
        let needs_rebuild = if self.static_tree.is_empty() {
            true
        } else {
            for &(idx, tight) in static_items {
                let s = self.slots[idx];
                if s.proxy_id != NULL_NODE && s.is_static {
                    matched_existing += 1;
                    if !bounds_bit_eq(s.tight, tight) {
                        diffs += 1;
                    }
                } else {
                    diffs += 1;
                }
                if diffs > rebuild_threshold {
                    break;
                }
            }
            let removed = self.static_indices.len().saturating_sub(matched_existing);
            diffs + removed > rebuild_threshold
        };

        if needs_rebuild {
            // Clear any old static slot entries.
            for &idx in &self.static_indices {
                if idx < self.slots.len() && self.slots[idx].is_static {
                    self.slots[idx] = ProxySlot::EMPTY;
                }
            }
            self.static_indices.clear();
            self.static_generation = self.static_generation.wrapping_add(1).max(1);
            let epoch = self.static_generation;

            let mut build_list = Vec::with_capacity(static_items.len());
            for &(idx, tight) in static_items {
                // If this body previously lived in `mobile_tree`, remove it there first.
                let s = self.slots[idx];
                if s.proxy_id != NULL_NODE && !s.is_static {
                    self.mobile_tree.destroy_proxy(s.proxy_id);
                    if let Some(pos) = self.mobile_indices.iter().position(|&i| i == idx) {
                        self.mobile_indices.swap_remove(pos);
                    }
                    self.slots[idx] = ProxySlot::EMPTY;
                }
                self.slots[idx].tight = tight;
                build_list.push((idx as u32, tight));
            }

            let slots = &mut self.slots;
            let static_indices = &mut self.static_indices;
            self.static_tree
                .rebuild_with_margin(&build_list, 0.0, |user_data, proxy_id| {
                    let idx = user_data as usize;
                    slots[idx].proxy_id = proxy_id;
                    slots[idx].is_static = true;
                    slots[idx].generation = epoch;
                    static_indices.push(idx);
                });
            self.static_rebuilds += 1;
            return;
        }

        // Incremental static update for small diffs.
        self.static_generation = self.static_generation.wrapping_add(1).max(1);
        let epoch = self.static_generation;
        let prev_count = self.static_indices.len();
        let mut seen_existing = 0usize;

        for &(idx, tight) in static_items {
            let s = self.slots[idx];
            if s.proxy_id != NULL_NODE && !s.is_static {
                self.mobile_tree.destroy_proxy(s.proxy_id);
                if let Some(pos) = self.mobile_indices.iter().position(|&i| i == idx) {
                    self.mobile_indices.swap_remove(pos);
                }
                self.slots[idx] = ProxySlot::EMPTY;
            }
            let s = self.slots[idx];
            if s.proxy_id == NULL_NODE {
                let proxy_id = self
                    .static_tree
                    .create_proxy_with_margin(tight, 0.0, V::ZERO, idx as u32);
                self.slots[idx] = ProxySlot {
                    proxy_id,
                    is_static: true,
                    generation: epoch,
                    tight,
                };
                self.static_indices.push(idx);
            } else {
                if s.generation != epoch {
                    seen_existing += 1;
                }
                if !bounds_bit_eq(s.tight, tight) {
                    self.static_tree.destroy_proxy(s.proxy_id);
                    let proxy_id = self
                        .static_tree
                        .create_proxy_with_margin(tight, 0.0, V::ZERO, idx as u32);
                    self.slots[idx] = ProxySlot {
                        proxy_id,
                        is_static: true,
                        generation: epoch,
                        tight,
                    };
                } else {
                    self.slots[idx].generation = epoch;
                }
            }
        }

        if seen_existing < prev_count {
            let static_tree = &mut self.static_tree;
            let slots = &mut self.slots;
            self.static_indices.retain(|&idx| {
                let s = slots[idx];
                if s.is_static && s.generation == epoch {
                    true
                } else {
                    if s.is_static && s.proxy_id != NULL_NODE {
                        static_tree.destroy_proxy(s.proxy_id);
                        slots[idx] = ProxySlot::EMPTY;
                    }
                    false
                }
            });
        }
    }

    /// Synchronize `mobile_tree` with the current tick's mobile bodies
    /// `(body_idx, tight_aabb, displacement, awake_or_moved)`.
    ///
    /// Updates **only** proxies where `awake_or_moved == true` or the proxy is
    /// missing, pruning any mobile bodies that disappeared since the last sync.
    /// Returns the list of active (`awake_or_moved`) body indices.
    pub(super) fn sync_mobile(
        &mut self,
        mobile_items: &[(usize, Bounds, V, bool)],
    ) -> Vec<usize> {
        self.last_mobile_moves = 0;
        if mobile_items.is_empty() {
            if !self.mobile_tree.is_empty() {
                for &idx in &self.mobile_indices {
                    if idx < self.slots.len() && !self.slots[idx].is_static {
                        self.slots[idx] = ProxySlot::EMPTY;
                    }
                }
                self.mobile_indices.clear();
                self.mobile_tree.clear();
            }
            return Vec::new();
        }

        let max_idx = mobile_items.iter().map(|&(i, _, _, _)| i).max().unwrap_or(0);
        self.ensure_slot(max_idx);

        self.mobile_generation = self.mobile_generation.wrapping_add(1).max(1);
        let epoch = self.mobile_generation;

        // Cold start with many bodies: deterministic top-down SAH bulk build
        // gives better initial tree quality than sequential insertions.
        if self.mobile_tree.is_empty() && mobile_items.len() >= 32 {
            let mut active = Vec::new();
            let mut build_list = Vec::with_capacity(mobile_items.len());
            for &(idx, tight, disp, awake_or_moved) in mobile_items {
                let s = self.slots[idx];
                if s.proxy_id != NULL_NODE && s.is_static {
                    self.static_tree.destroy_proxy(s.proxy_id);
                    if let Some(pos) = self.static_indices.iter().position(|&i| i == idx) {
                        self.static_indices.swap_remove(pos);
                    }
                    self.static_version = None;
                    self.slots[idx] = ProxySlot::EMPTY;
                }
                self.slots[idx].tight = tight;
                let fat = fat_aabb_with_displacement(tight, FAT_MARGIN, disp);
                build_list.push((idx as u32, fat));
                if awake_or_moved {
                    active.push(idx);
                }
            }
            let slots = &mut self.slots;
            let mobile_indices = &mut self.mobile_indices;
            self.mobile_tree
                .rebuild_with_margin(&build_list, 0.0, |user_data, proxy_id| {
                    let idx = user_data as usize;
                    slots[idx].proxy_id = proxy_id;
                    slots[idx].is_static = false;
                    slots[idx].generation = epoch;
                    mobile_indices.push(idx);
                });
            self.last_mobile_moves = mobile_items.len();
            return active;
        }

        let prev_count = self.mobile_indices.len();
        let mut seen_existing = 0usize;
        let mut active = Vec::new();

        for &(idx, tight, disp, awake_or_moved) in mobile_items {
            let s = self.slots[idx];
            if s.proxy_id != NULL_NODE && s.is_static {
                self.static_tree.destroy_proxy(s.proxy_id);
                if let Some(pos) = self.static_indices.iter().position(|&i| i == idx) {
                    self.static_indices.swap_remove(pos);
                }
                self.static_version = None;
                self.slots[idx] = ProxySlot::EMPTY;
            }
            let s = self.slots[idx];
            if s.proxy_id == NULL_NODE {
                let proxy_id = self
                    .mobile_tree
                    .create_proxy_with_margin(tight, FAT_MARGIN, disp, idx as u32);
                self.slots[idx] = ProxySlot {
                    proxy_id,
                    is_static: false,
                    generation: epoch,
                    tight,
                };
                self.mobile_indices.push(idx);
                self.last_mobile_moves += 1;
            } else {
                if s.generation != epoch {
                    seen_existing += 1;
                }
                self.slots[idx].generation = epoch;
                if awake_or_moved {
                    self.slots[idx].tight = tight;
                    if self.mobile_tree.move_proxy(s.proxy_id, tight, disp) {
                        self.last_mobile_moves += 1;
                    }
                }
            }
            if awake_or_moved {
                active.push(idx);
            }
        }

        if seen_existing < prev_count {
            let mobile_tree = &mut self.mobile_tree;
            let slots = &mut self.slots;
            self.mobile_indices.retain(|&idx| {
                let s = slots[idx];
                if !s.is_static && s.generation == epoch {
                    true
                } else {
                    if !s.is_static && s.proxy_id != NULL_NODE {
                        mobile_tree.destroy_proxy(s.proxy_id);
                        slots[idx] = ProxySlot::EMPTY;
                    }
                    false
                }
            });
        }

        active
    }

    /// Incrementally update (or insert) a single awake/moved mobile body in
    /// O(log N) (or O(1) when still inside its fat AABB) without touching
    /// sleeping bodies.
    pub(super) fn update_mobile(&mut self, idx: usize, tight: Bounds, displacement: V) -> bool {
        self.ensure_slot(idx);
        let s = self.slots[idx];
        if s.proxy_id != NULL_NODE && s.is_static {
            self.remove_body(idx);
        }
        let s = self.slots[idx];
        if s.proxy_id == NULL_NODE {
            let proxy_id = self.mobile_tree.create_proxy_with_margin(
                tight,
                FAT_MARGIN,
                displacement,
                idx as u32,
            );
            self.slots[idx] = ProxySlot {
                proxy_id,
                is_static: false,
                generation: self.mobile_generation,
                tight,
            };
            self.mobile_indices.push(idx);
            true
        } else {
            self.slots[idx].tight = tight;
            self.mobile_tree.move_proxy(s.proxy_id, tight, displacement)
        }
    }

    #[inline]
    fn build_active_bitset(&self, active_mobiles: &[(usize, Bounds)]) -> Vec<u64> {
        let words = self.slots.len().div_ceil(64);
        let mut bits = vec![0u64; words];
        for &(idx, _) in active_mobiles {
            if idx < self.slots.len() {
                bits[idx >> 6] |= 1u64 << (idx & 63);
            }
        }
        bits
    }

    #[inline]
    fn is_active(active_bits: &[u64], idx: usize) -> bool {
        let word = idx >> 6;
        word < active_bits.len() && ((active_bits[word] >> (idx & 63)) & 1) != 0
    }

    /// Query one active mobile body against both `static_tree` and `mobile_tree`,
    /// deduplicating active-vs-active pairs while always emitting active-vs-sleeping
    /// and active-vs-static pairs, and filtering by exact tight AABB overlap.
    #[inline]
    fn query_one_mobile(
        &self,
        a: usize,
        a_bounds: Bounds,
        active_bits: &[u64],
        stack: &mut Vec<u32>,
        mut emit: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<()> {
        if !self.static_tree.is_empty() {
            self.static_tree.query_aabb(a_bounds, stack, |s_u32| {
                let s = s_u32 as usize;
                if a_bounds.intersects(self.slots[s].tight) {
                    emit(a, s)?;
                }
                Ok(())
            })?;
        }
        if !self.mobile_tree.is_empty() {
            self.mobile_tree.query_aabb(a_bounds, stack, |b_u32| {
                let b = b_u32 as usize;
                if b == a {
                    return Ok(());
                }
                // If both A and B are in `active_mobiles`, only emit when A < B.
                // If B is sleeping (not in `active_mobiles`), always emit.
                if Self::is_active(active_bits, b) && a >= b {
                    return Ok(());
                }
                if a_bounds.intersects(self.slots[b].tight) {
                    emit(a, b)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Query every active mobile body against `static_tree` (yielding
    /// `(mobile, static)`) and `mobile_tree` (yielding `(mobile_a, mobile_b)`),
    /// deduplicating active-vs-active overlaps while preserving all
    /// active-vs-sleeping and active-vs-static overlaps.
    pub(super) fn query_pairs(
        &self,
        active_mobiles: &[(usize, Bounds)],
        mut report: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<()> {
        if active_mobiles.is_empty() {
            return Ok(());
        }
        let active_bits = self.build_active_bitset(active_mobiles);
        let mut stack = Vec::new();
        for &(a, a_bounds) in active_mobiles {
            self.query_one_mobile(a, a_bounds, &active_bits, &mut stack, &mut report)?;
        }
        Ok(())
    }

    /// Query all active mobile bodies, apply `filter(lo, hi)` on canonical pairs,
    /// enforce `max_candidates`, and produce a deterministically sorted,
    /// deduplicated pair list in `out`.
    ///
    /// Automatically fans out via `crate::parallel::par_map_chunks` when
    /// `active_mobiles.len() >= 256` and `configured_threads() > 1`, yielding
    /// bit-identical results across `1, 2, 4, 8, ...` threads.
    pub(super) fn collect_sorted_pairs(
        &self,
        active_mobiles: &[(usize, Bounds)],
        filter: impl Fn(usize, usize) -> bool + Sync,
        max_candidates: usize,
        out: &mut Vec<(usize, usize)>,
    ) -> Result<()> {
        if active_mobiles.is_empty() {
            if out.len() > 1 {
                out.sort_unstable();
            }
            return Ok(());
        }

        let active_bits = self.build_active_bitset(active_mobiles);

        if active_mobiles.len() >= PARALLEL_QUERY_THRESHOLD
            && crate::parallel::configured_threads() > 1
        {
            let existing = out.len();
            if existing > max_candidates {
                return Err("Physics broad-phase pair budget exceeded".into());
            }
            let remaining = max_candidates - existing;
            let per_chunk_cap = remaining.saturating_add(1);
            let bits_ref = &active_bits;
            let filter_ref = &filter;

            let chunk_pairs: Vec<(usize, usize)> = crate::parallel::par_map_chunks(
                active_mobiles,
                PARALLEL_QUERY_THRESHOLD,
                32,
                |_start, chunk| {
                    let mut local = Vec::new();
                    let mut stack = Vec::new();
                    for &(a, a_bounds) in chunk {
                        if local.len() >= per_chunk_cap {
                            break;
                        }
                        let _ = self.query_one_mobile(a, a_bounds, bits_ref, &mut stack, |i, j| {
                            let (lo, hi) = if i < j { (i, j) } else { (j, i) };
                            if filter_ref(lo, hi) {
                                local.push((lo, hi));
                                if local.len() >= per_chunk_cap {
                                    return Err(String::new());
                                }
                            }
                            Ok(())
                        });
                    }
                    local
                },
            );

            if existing.saturating_add(chunk_pairs.len()) > max_candidates {
                return Err("Physics broad-phase pair budget exceeded".into());
            }
            out.extend(chunk_pairs);
        } else {
            let mut stack = Vec::new();
            for &(a, a_bounds) in active_mobiles {
                self.query_one_mobile(a, a_bounds, &active_bits, &mut stack, |i, j| {
                    let (lo, hi) = if i < j { (i, j) } else { (j, i) };
                    if filter(lo, hi) {
                        out.push((lo, hi));
                        if out.len() > max_candidates {
                            return Err("Physics broad-phase pair budget exceeded".into());
                        }
                    }
                    Ok(())
                })?;
            }
        }

        out.sort_unstable();
        out.dedup();
        Ok(())
    }

    /// Query all static bodies whose tight AABB intersects `aabb`.
    pub(super) fn query_static(
        &self,
        aabb: Bounds,
        stack: &mut Vec<u32>,
        mut visit: impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        self.static_tree.query_aabb(aabb, stack, |s_u32| {
            let s = s_u32 as usize;
            if aabb.intersects(self.slots[s].tight) {
                visit(s)?;
            }
            Ok(())
        })
    }

    /// Query all mobile bodies whose tight AABB intersects `aabb`.
    pub(super) fn query_mobile(
        &self,
        aabb: Bounds,
        stack: &mut Vec<u32>,
        mut visit: impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        self.mobile_tree.query_aabb(aabb, stack, |m_u32| {
            let m = m_u32 as usize;
            if aabb.intersects(self.slots[m].tight) {
                visit(m)?;
            }
            Ok(())
        })
    }

    #[cfg(test)]
    fn validate(&self) {
        self.static_tree.validate();
        self.mobile_tree.validate();
        assert_eq!(self.static_indices.len(), self.static_tree.leaf_count());
        assert_eq!(self.mobile_indices.len(), self.mobile_tree.leaf_count());
        for &idx in &self.static_indices {
            let s = self.slots[idx];
            assert!(s.is_static && s.proxy_id != NULL_NODE);
            assert_eq!(self.static_tree.user_data(s.proxy_id), idx as u32);
            assert!(bounds_contains(self.static_tree.fat_aabb(s.proxy_id), s.tight));
        }
        for &idx in &self.mobile_indices {
            let s = self.slots[idx];
            assert!(!s.is_static && s.proxy_id != NULL_NODE);
            assert_eq!(self.mobile_tree.user_data(s.proxy_id), idx as u32);
            assert!(bounds_contains(self.mobile_tree.fat_aabb(s.proxy_id), s.tight));
        }
    }
}

/// Non-serialized derived broadphase wrapper ready to embed on `Physics` with
/// `#[serde(skip)]`.
///
/// - `Send + Sync` with zero lock overhead (`Option<Box<BroadPhaseCache>>`).
/// - `PartialEq` always returns `true` so cached acceleration state never
///   affects `Physics == Physics`.
/// - `Clone` returns an empty default in O(1) so checkpoints and `step_locked`
///   clones never duplicate BVH arenas; only a branch that steps rebuilds lazily.
#[derive(Debug, Default)]
pub(super) struct DerivedBroadPhase {
    cache: Option<Box<BroadPhaseCache>>,
}

impl Clone for DerivedBroadPhase {
    #[inline]
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for DerivedBroadPhase {
    #[inline]
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for DerivedBroadPhase {}

impl DerivedBroadPhase {
    #[inline]
    pub(super) fn is_initialized(&self) -> bool {
        self.cache.is_some()
    }

    #[inline]
    pub(super) fn get(&self) -> Option<&BroadPhaseCache> {
        self.cache.as_deref()
    }

    #[inline]
    pub(super) fn get_or_init(&mut self) -> &mut BroadPhaseCache {
        self.cache
            .get_or_insert_with(|| Box::new(BroadPhaseCache::new()))
    }

    /// Clear cached proxies in place while preserving allocated Vec capacities.
    #[inline]
    pub(super) fn invalidate(&mut self) {
        if let Some(cache) = &mut self.cache {
            cache.clear();
        }
    }

    /// Drop the inner cache completely.
    #[inline]
    pub(super) fn reset(&mut self) {
        self.cache = None;
    }

    /// Mark the static tree dirty without invalidating mobile proxies.
    #[inline]
    pub(super) fn mark_static_dirty(&mut self) {
        if let Some(cache) = &mut self.cache {
            cache.mark_static_dirty();
        }
    }

    /// Clear cached mobile broadphase mode without discarding tree buffers.
    #[inline]
    pub(super) fn clear_mobile_mode(&mut self) {
        if let Some(cache) = &mut self.cache {
            cache.set_tick_swept_spec(None);
        }
    }

    /// Translate the cached trees in O(N) if initialized.
    #[inline]
    pub(super) fn shift_origin(&mut self, delta: V) {
        if let Some(cache) = &mut self.cache {
            cache.shift_origin(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec3;
    use std::time::Instant;

    struct Random(u64);
    impl Random {
        fn unit(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn signed(&mut self) -> f64 {
            self.unit() * 2.0 - 1.0
        }
    }

    fn exhaustive_all(
        mobile: &[(usize, Bounds)],
        fixed: &[(usize, Bounds)],
    ) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        for (k, &(ia, ba)) in mobile.iter().enumerate() {
            for &(ib, bb) in &mobile[k + 1..] {
                if ba.intersects(bb) {
                    pairs.push((ia.min(ib), ia.max(ib)));
                }
            }
            for &(is, bs) in fixed {
                if ba.intersects(bs) {
                    pairs.push((ia.min(is), ia.max(is)));
                }
            }
        }
        pairs.sort_unstable();
        pairs
    }

    fn exhaustive_touching_awake(
        mobile: &[(usize, Bounds)],
        awake_mask: &[bool],
        fixed: &[(usize, Bounds)],
    ) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        for (k, &(ia, ba)) in mobile.iter().enumerate() {
            for (j, &(ib, bb)) in mobile.iter().enumerate().skip(k + 1) {
                if (awake_mask[k] || awake_mask[j]) && ba.intersects(bb) {
                    pairs.push((ia.min(ib), ia.max(ib)));
                }
            }
            if awake_mask[k] {
                for &(is, bs) in fixed {
                    if ba.intersects(bs) {
                        pairs.push((ia.min(is), ia.max(is)));
                    }
                }
            }
        }
        pairs.sort_unstable();
        pairs
    }

    #[test]
    fn broad_tree_matches_exhaustive_across_60_random_layouts() {
        let mut r = Random(3);
        for case in 0..60 {
            let count = 30 + case * 13;
            let spread = dvec3(
                [40., 6., 0., 1e-9][case % 4],
                [3., 40., 0.5, 0.][case % 4],
                [40., 40., 12., 2.][(case / 4) % 4],
            );
            let mut next = |index: usize, huge: f64| {
                let centre = dvec3(r.unit() - 0.5, r.unit() - 0.5, r.unit() - 0.5) * spread;
                let size = if r.unit() < huge {
                    dvec3(r.unit(), r.unit(), r.unit()) * 30.
                } else {
                    dvec3(r.unit(), r.unit(), r.unit()) * 0.8 + 0.01
                };
                (
                    index,
                    Bounds {
                        min: centre - size,
                        max: centre + size,
                    },
                )
            };
            let mut mobile = (0..count).map(|i| next(i, 0.03)).collect::<Vec<_>>();
            let mut fixed = (0..count / 3)
                .map(|i| next(count + i, 0.2))
                .collect::<Vec<_>>();
            for (k, b) in fixed.iter_mut().enumerate() {
                if k % 5 == 0 {
                    b.1 = Bounds {
                        min: b.1.min + 500.,
                        max: b.1.max + 500.,
                    };
                }
            }

            // 1. Fresh rebuild check.
            let mut cache = BroadPhaseCache::new();
            cache.sync_static(&fixed);
            let mobile_init: Vec<_> = mobile
                .iter()
                .map(|&(i, b)| (i, b, V::ZERO, true))
                .collect();
            let active_ids = cache.sync_mobile(&mobile_init);
            assert_eq!(active_ids.len(), mobile.len());
            cache.validate();

            let mut via_query = Vec::new();
            cache
                .query_pairs(&mobile, |a, b| {
                    via_query.push((a.min(b), a.max(b)));
                    Ok(())
                })
                .unwrap();
            let raw_len = via_query.len();
            via_query.sort_unstable();
            via_query.dedup();
            assert_eq!(
                via_query.len(),
                raw_len,
                "case {case}: query_pairs reported a duplicate pair"
            );

            let mut via_collect = Vec::new();
            cache
                .collect_sorted_pairs(&mobile, |_, _| true, usize::MAX, &mut via_collect)
                .unwrap();
            let brute = exhaustive_all(&mobile, &fixed);
            assert!(!brute.is_empty(), "case {case}: expected non-empty pairs");
            assert_eq!(via_query, brute, "case {case}: query_pairs mismatch");
            assert_eq!(via_collect, brute, "case {case}: collect_sorted_pairs mismatch");

            // 2. Incremental move_proxy over 20 frames of varied motion
            // (resting, micro-jitter inside FAT_MARGIN, fast moves, sudden stops).
            let mut vel = vec![V::ZERO; count];
            for frame in 0..20 {
                let mut sync_items = Vec::with_capacity(count);
                for (k, (idx, b)) in mobile.iter_mut().enumerate() {
                    let mode = (k + frame) % 5;
                    let disp = match mode {
                        0 => V::ZERO, // resting
                        1 => dvec3(r.signed(), r.signed(), r.signed()) * 0.008, // micro-jitter
                        2 => dvec3(r.signed(), r.signed(), r.signed()) * 0.25, // moderate move
                        3 => dvec3(r.signed(), r.signed(), r.signed()) * 3.0, // fast jump
                        _ => {
                            // Sudden stop after previous velocity (exercises fat-AABB shrink).
                            let _ = vel[k];
                            V::ZERO
                        }
                    };
                    vel[k] = disp;
                    *b = b.translated(disp);
                    let awake = mode != 0;
                    sync_items.push((*idx, *b, disp, awake));
                }
                cache.sync_mobile(&sync_items);
                // Re-query ALL mobile bodies (full equivalence vs brute force).
                let mut pairs = Vec::new();
                cache
                    .collect_sorted_pairs(&mobile, |_, _| true, usize::MAX, &mut pairs)
                    .unwrap();
                let expected = exhaustive_all(&mobile, &fixed);
                assert_eq!(
                    pairs, expected,
                    "case {case} frame {frame}: incremental move_proxy mismatch"
                );
                if frame == 9 || frame == 19 {
                    cache.validate();
                }
            }
        }
    }

    #[test]
    fn awake_subset_query_matches_exhaustive_touching_awake() {
        let mut r = Random(0xC0FFEE);
        let total_mobile = 4050usize;
        let awake_count = 50usize;
        let static_count = 1000usize;

        let mut mobile = Vec::with_capacity(total_mobile);
        for i in 0..total_mobile {
            let c = dvec3(r.signed() * 25.0, r.signed() * 25.0, r.signed() * 25.0);
            let h = dvec3(0.4 + r.unit() * 0.4, 0.4 + r.unit() * 0.4, 0.4 + r.unit() * 0.4);
            mobile.push((i, Bounds { min: c - h, max: c + h }));
        }
        let mut fixed = Vec::with_capacity(static_count);
        for i in 0..static_count {
            let c = dvec3(r.signed() * 25.0, r.signed() * 25.0, r.signed() * 25.0);
            let h = dvec3(0.8 + r.unit() * 1.2, 0.8 + r.unit() * 1.2, 0.8 + r.unit() * 1.2);
            fixed.push((total_mobile + i, Bounds { min: c - h, max: c + h }));
        }

        // Spread the 50 awake bodies across low, middle, and high indices so
        // both `awake < sleeping` and `awake > sleeping` pairs occur.
        let mut awake_mask = vec![false; total_mobile];
        for k in 0..awake_count {
            let idx = (k * 81) % total_mobile;
            awake_mask[idx] = true;
        }

        let mut cache = BroadPhaseCache::new();
        cache.sync_static(&fixed);
        let init_items: Vec<_> = mobile
            .iter()
            .enumerate()
            .map(|(k, &(i, b))| (i, b, V::ZERO, awake_mask[k]))
            .collect();
        let active_indices = cache.sync_mobile(&init_items);
        assert_eq!(active_indices.len(), awake_count);
        cache.validate();

        // Run 5 ticks moving ONLY the 50 awake bodies.
        for tick in 0..5 {
            let mut sync_items = Vec::with_capacity(total_mobile);
            let mut active_query = Vec::with_capacity(awake_count);
            for (k, (idx, b)) in mobile.iter_mut().enumerate() {
                if awake_mask[k] {
                    let disp = dvec3(r.signed(), r.signed(), r.signed()) * 0.5;
                    *b = b.translated(disp);
                    sync_items.push((*idx, *b, disp, true));
                    active_query.push((*idx, *b));
                } else {
                    sync_items.push((*idx, *b, V::ZERO, false));
                }
            }
            let returned_active = cache.sync_mobile(&sync_items);
            assert_eq!(returned_active.len(), awake_count);
            assert!(
                cache.last_mobile_moves() <= awake_count,
                "sleeping bodies must never mutate mobile_tree"
            );

            let mut via_query = Vec::new();
            cache
                .query_pairs(&active_query, |a, b| {
                    via_query.push((a.min(b), a.max(b)));
                    Ok(())
                })
                .unwrap();
            let raw_count = via_query.len();
            via_query.sort_unstable();
            via_query.dedup();
            assert_eq!(
                via_query.len(),
                raw_count,
                "tick {tick}: duplicate pair in awake subset query"
            );

            let mut via_collect = Vec::new();
            cache
                .collect_sorted_pairs(&active_query, |_, _| true, usize::MAX, &mut via_collect)
                .unwrap();

            let expected = exhaustive_touching_awake(&mobile, &awake_mask, &fixed);
            assert!(!expected.is_empty());
            assert_eq!(via_query, expected, "tick {tick}: query_pairs mismatch");
            assert_eq!(via_collect, expected, "tick {tick}: collect_sorted_pairs mismatch");

            // Confirm we hit all three pair categories (awake-awake or awake-sleeping,
            // both awake<sleep and awake>sleep, and awake-static) and zero sleep-sleep!
            let mut awake_sleep_lt = 0usize;
            let mut awake_sleep_gt = 0usize;
            let mut awake_static = 0usize;
            for &(lo, hi) in &via_collect {
                let lo_awake = lo < total_mobile && awake_mask[lo];
                let hi_awake = hi < total_mobile && awake_mask[hi];
                assert!(
                    lo_awake || hi_awake,
                    "emitted sleeping-only pair ({lo}, {hi})"
                );
                if hi >= total_mobile {
                    awake_static += 1;
                } else if lo_awake && !hi_awake {
                    awake_sleep_lt += 1;
                } else if !lo_awake && hi_awake {
                    awake_sleep_gt += 1;
                }
            }
            assert!(awake_sleep_lt > 0, "expected awake < sleeping pairs");
            assert!(awake_sleep_gt > 0, "expected awake > sleeping pairs");
            assert!(awake_static > 0, "expected awake-vs-static pairs");
        }
        cache.validate();
    }

    #[test]
    fn static_tree_stability_and_shift_origin_invariance() {
        let mut r = Random(0x57A71C);
        let n_mobile = 240usize;
        let n_static = 400usize;

        let mobile: Vec<(usize, Bounds)> = (0..n_mobile)
            .map(|i| {
                let c = dvec3(r.signed() * 15.0, r.signed() * 15.0, r.signed() * 15.0);
                let h = dvec3(0.5 + r.unit(), 0.5 + r.unit(), 0.5 + r.unit());
                (i, Bounds { min: c - h, max: c + h })
            })
            .collect();
        let fixed: Vec<(usize, Bounds)> = (0..n_static)
            .map(|i| {
                let c = dvec3(r.signed() * 15.0, r.signed() * 15.0, r.signed() * 15.0);
                let h = dvec3(0.6 + r.unit(), 0.6 + r.unit(), 0.6 + r.unit());
                (n_mobile + i, Bounds { min: c - h, max: c + h })
            })
            .collect();

        let mut cache = BroadPhaseCache::new();
        cache.sync_static(&fixed);
        assert_eq!(cache.static_rebuilds(), 1);
        // Repeated syncs with identical static geometry do ZERO rebuilds.
        for _ in 0..10 {
            cache.sync_static(&fixed);
        }
        assert_eq!(cache.static_rebuilds(), 1);

        // Versioned sync is O(1) and never invokes closure when current.
        cache.sync_static_versioned(42, || fixed.clone());
        assert!(cache.is_static_version_current(42));
        cache.sync_static_versioned(42, || {
            panic!("versioned static sync should be an O(1) no-op")
        });

        let mobile_sync: Vec<_> = mobile.iter().map(|&(i, b)| (i, b, V::ZERO, true)).collect();
        cache.sync_mobile(&mobile_sync);
        cache.validate();

        // Shift origin without rebuilding and compare against freshly rebuilt shifted cache.
        let delta = dvec3(1000.0, -50.0, 250.0);
        cache.shift_origin(delta);
        cache.validate();

        let shifted_mobile: Vec<_> = mobile
            .iter()
            .map(|&(i, b)| (i, b.translated(delta)))
            .collect();
        let shifted_fixed: Vec<_> = fixed
            .iter()
            .map(|&(i, b)| (i, b.translated(delta)))
            .collect();

        let mut pairs_shifted = Vec::new();
        cache
            .collect_sorted_pairs(&shifted_mobile, |_, _| true, usize::MAX, &mut pairs_shifted)
            .unwrap();

        let mut fresh = BroadPhaseCache::new();
        fresh.sync_static(&shifted_fixed);
        let fresh_sync: Vec<_> = shifted_mobile
            .iter()
            .map(|&(i, b)| (i, b, V::ZERO, true))
            .collect();
        fresh.sync_mobile(&fresh_sync);
        let mut pairs_fresh = Vec::new();
        fresh
            .collect_sorted_pairs(&shifted_mobile, |_, _| true, usize::MAX, &mut pairs_fresh)
            .unwrap();

        let brute = exhaustive_all(&shifted_mobile, &shifted_fixed);
        assert!(!brute.is_empty());
        assert_eq!(pairs_shifted, pairs_fresh);
        assert_eq!(pairs_shifted, brute);

        // Incremental static edit (add 2 + remove 2 + move 1) stays exact without full rebuild.
        let mut edited_fixed = shifted_fixed.clone();
        edited_fixed.remove(10);
        edited_fixed.remove(20);
        edited_fixed[5].1 = edited_fixed[5].1.translated(dvec3(1.5, -0.5, 0.25));
        edited_fixed.push((
            n_mobile + n_static + 1,
            Bounds {
                min: delta - V::splat(2.0),
                max: delta + V::splat(2.0),
            },
        ));
        edited_fixed.push((
            n_mobile + n_static + 2,
            Bounds {
                min: delta + dvec3(3.0, -1.0, 1.0),
                max: delta + dvec3(5.0, 1.0, 3.0),
            },
        ));
        let rebuilds_before = cache.static_rebuilds();
        cache.sync_static(&edited_fixed);
        assert_eq!(
            cache.static_rebuilds(),
            rebuilds_before,
            "small static diff should update incrementally without full rebuild"
        );
        cache.validate();
        let mut pairs_edited = Vec::new();
        cache
            .collect_sorted_pairs(&shifted_mobile, |_, _| true, usize::MAX, &mut pairs_edited)
            .unwrap();
        assert_eq!(pairs_edited, exhaustive_all(&shifted_mobile, &edited_fixed));
    }

    #[test]
    fn parallel_collect_sorted_pairs_is_bit_exact() {
        let mut r = Random(0xFA57_CA57);
        let n_active = 640usize;
        let n_sleeping = 640usize;
        let n_static = 400usize;
        let n_mobile = n_active + n_sleeping;

        let mobile: Vec<(usize, Bounds)> = (0..n_mobile)
            .map(|i| {
                let c = dvec3(r.signed() * 20.0, r.signed() * 20.0, r.signed() * 20.0);
                let h = dvec3(0.4 + r.unit() * 0.6, 0.4 + r.unit() * 0.6, 0.4 + r.unit() * 0.6);
                (i, Bounds { min: c - h, max: c + h })
            })
            .collect();
        let fixed: Vec<(usize, Bounds)> = (0..n_static)
            .map(|i| {
                let c = dvec3(r.signed() * 20.0, r.signed() * 20.0, r.signed() * 20.0);
                let h = dvec3(0.6 + r.unit() * 0.9, 0.6 + r.unit() * 0.9, 0.6 + r.unit() * 0.9);
                (n_mobile + i, Bounds { min: c - h, max: c + h })
            })
            .collect();

        let mut awake_mask = vec![false; n_mobile];
        let mut active_query = Vec::with_capacity(n_active);
        for (k, &(idx, b)) in mobile.iter().enumerate() {
            if k % 2 == 0 {
                awake_mask[k] = true;
                active_query.push((idx, b));
            }
        }
        assert!(active_query.len() >= PARALLEL_QUERY_THRESHOLD);

        let mut cache = BroadPhaseCache::new();
        cache.sync_static(&fixed);
        let init: Vec<_> = mobile
            .iter()
            .enumerate()
            .map(|(k, &(i, b))| (i, b, V::ZERO, awake_mask[k]))
            .collect();
        cache.sync_mobile(&init);

        // Non-trivial filter (simulating layer/mask/excluded-joint filtering).
        let filter = |lo: usize, hi: usize| (lo ^ hi) % 7 != 0;

        let expected: Vec<(usize, usize)> = exhaustive_touching_awake(&mobile, &awake_mask, &fixed)
            .into_iter()
            .filter(|&(lo, hi)| filter(lo, hi))
            .collect();
        assert!(expected.len() > 100);

        let baseline = crate::parallel::with_threads(1, || {
            let mut out = Vec::new();
            cache
                .collect_sorted_pairs(&active_query, filter, usize::MAX, &mut out)
                .unwrap();
            out
        });
        assert_eq!(baseline, expected);

        for threads in [2, 4, 8] {
            let actual = crate::parallel::with_threads(threads, || {
                let mut out = Vec::new();
                cache
                    .collect_sorted_pairs(&active_query, filter, usize::MAX, &mut out)
                    .unwrap();
                out
            });
            assert_eq!(
                actual, baseline,
                "parallel collect_sorted_pairs diverged at {threads} threads"
            );
        }

        // Verify pair budget cap behaves identically across thread counts.
        let tight_cap = baseline.len() - 1;
        for threads in [1, 2, 4, 8] {
            let res = crate::parallel::with_threads(threads, || {
                let mut out = Vec::new();
                cache.collect_sorted_pairs(&active_query, filter, tight_cap, &mut out)
            });
            assert!(
                res.is_err(),
                "expected budget error at {threads} threads with cap {tight_cap}"
            );
        }
    }

    #[test]
    fn tree_quality_and_depth_8192_boxes() {
        const N: usize = 8192;
        let mut r = Random(0x8192_B075);

        let random_items: Vec<(u32, Bounds)> = (0..N)
            .map(|i| {
                let c = dvec3(r.signed() * 50.0, r.signed() * 50.0, r.signed() * 50.0);
                let h = dvec3(0.25 + r.unit() * 0.5, 0.25 + r.unit() * 0.5, 0.25 + r.unit() * 0.5);
                (i as u32, Bounds { min: c - h, max: c + h })
            })
            .collect();

        // 1. Bulk deterministic SAH rebuild on 8,192 random boxes.
        let mut bulk = DynamicTree::new();
        let t0 = Instant::now();
        bulk.rebuild(&random_items);
        let bulk_ms = t0.elapsed().as_secs_f64() * 1000.0;
        bulk.validate();
        let bulk_depth = bulk.max_depth();
        let bulk_area = bulk.total_surface_area();
        let bulk_ratio = bulk.area_ratio();
        assert_eq!(bulk.leaf_count(), N);
        assert!(bulk_depth <= 26, "bulk depth too high: {bulk_depth}");
        assert!(bulk_area.is_finite() && bulk_area > 0.0);

        // 2. Incremental SAH+rotation insertion on 8,192 random boxes.
        let mut inc = DynamicTree::new();
        let t1 = Instant::now();
        for &(id, b) in &random_items {
            inc.create_proxy(b, id);
        }
        let inc_ms = t1.elapsed().as_secs_f64() * 1000.0;
        inc.validate();
        let inc_depth = inc.max_depth();
        let inc_area = inc.total_surface_area();
        let inc_ratio = inc.area_ratio();
        assert_eq!(inc.leaf_count(), N);
        assert!(inc_depth <= 28, "incremental depth too high: {inc_depth}");
        assert!(inc_area.is_finite() && inc_area > 0.0);

        // 3. Adversarial sorted insertion (linear sweep x = 0..8192).
        let mut sorted = DynamicTree::new();
        let t2 = Instant::now();
        for i in 0..N {
            let x = i as f64 * 1.5;
            let b = Bounds {
                min: dvec3(x, 0.0, 0.0),
                max: dvec3(x + 1.0, 1.0, 1.0),
            };
            sorted.create_proxy(b, i as u32);
        }
        let sorted_ms = t2.elapsed().as_secs_f64() * 1000.0;
        sorted.validate();
        let sorted_depth = sorted.max_depth();
        assert!(
            sorted_depth <= 26,
            "sorted adversarial insertion depth too high: {sorted_depth}"
        );

        // 4. Coincident boxes (all 8,192 at the exact same position).
        let mut coincident = DynamicTree::new();
        let unit_box = Bounds {
            min: dvec3(-0.5, -0.5, -0.5),
            max: dvec3(0.5, 0.5, 0.5),
        };
        let t3 = Instant::now();
        for i in 0..N {
            coincident.create_proxy(unit_box, i as u32);
        }
        let coinc_ms = t3.elapsed().as_secs_f64() * 1000.0;
        coincident.validate();
        let coinc_depth = coincident.max_depth();
        assert!(
            coinc_depth <= 20,
            "coincident insertion depth too high: {coinc_depth}"
        );

        // 5. Query throughput over all 8,192 boxes on both trees.
        let mut stack = Vec::new();
        let t4 = Instant::now();
        let mut bulk_hits = 0usize;
        for &(_, b) in &random_items {
            bulk.query_aabb(b, &mut stack, |_| {
                bulk_hits += 1;
                Ok(())
            })
            .unwrap();
        }
        let bulk_query_ms = t4.elapsed().as_secs_f64() * 1000.0;

        let t5 = Instant::now();
        let mut inc_hits = 0usize;
        for &(_, b) in &random_items {
            inc.query_aabb(b, &mut stack, |_| {
                inc_hits += 1;
                Ok(())
            })
            .unwrap();
        }
        let inc_query_ms = t5.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(bulk_hits, inc_hits);

        println!(
            "[broad_tree 8192] bulk_rebuild: {bulk_ms:.2} ms (depth={bulk_depth}, ratio={bulk_ratio:.2}, SA={bulk_area:.1}, query_all={bulk_query_ms:.2} ms, hits={bulk_hits})"
        );
        println!(
            "[broad_tree 8192] incremental:  {inc_ms:.2} ms (depth={inc_depth}, ratio={inc_ratio:.2}, SA={inc_area:.1}, query_all={inc_query_ms:.2} ms)"
        );
        println!(
            "[broad_tree 8192] adversarial:  sorted={sorted_ms:.2} ms (depth={sorted_depth}), coincident={coinc_ms:.2} ms (depth={coinc_depth})"
        );
    }

    #[test]
    fn fat_aabb_resting_zero_mutations_and_shrink_on_stop() {
        let mut tree = DynamicTree::new();
        let b0 = Bounds {
            min: dvec3(0.0, 0.0, 0.0),
            max: dvec3(1.0, 1.0, 1.0),
        };
        let p0 = tree.create_proxy(b0, 0);
        let _p1 = tree.create_proxy(b0.translated(dvec3(5.0, 0.0, 0.0)), 1);

        // Resting / micro-vibration inside FAT_MARGIN: zero tree mutations.
        assert!(!tree.move_proxy(p0, b0, V::ZERO));
        assert!(!tree.move_proxy(p0, b0.translated(dvec3(0.01, -0.01, 0.02)), V::ZERO));
        assert!(!tree.move_proxy(p0, b0.translated(dvec3(-0.02, 0.01, -0.01)), V::ZERO));

        // Fast jump extends fat AABB by 2.0 * displacement along motion direction.
        let disp = dvec3(3.0, 0.0, 0.0);
        let b1 = b0.translated(disp);
        assert!(tree.move_proxy(p0, b1, disp));
        let fat_fast = tree.fat_aabb(p0);
        assert!(
            fat_fast.max.x >= b1.max.x + FAT_MARGIN + VELOCITY_EXTENSION * disp.x - 1e-12,
            "expected velocity extension in +X"
        );

        // Sudden stop at b1 shrinks the oversized +6m fat tail back down.
        assert!(tree.move_proxy(p0, b1, V::ZERO));
        let fat_shrunk = tree.fat_aabb(p0);
        assert!(
            (fat_shrunk.max.x - (b1.max.x + FAT_MARGIN)).abs() < 1e-12,
            "expected fat AABB to shrink back to tight + FAT_MARGIN"
        );
        // Subsequent resting frame is again a zero-mutation no-op.
        assert!(!tree.move_proxy(p0, b1, V::ZERO));
        tree.validate();
    }

    #[test]
    fn derived_broad_phase_clone_eq_and_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DynamicTree>();
        assert_send_sync::<BroadPhaseCache>();
        assert_send_sync::<DerivedBroadPhase>();

        let mut a = DerivedBroadPhase::default();
        let b = DerivedBroadPhase::default();
        assert!(!a.is_initialized());
        assert_eq!(a, b);

        a.get_or_init().sync_static(&[(
            0,
            Bounds {
                min: V::ZERO,
                max: V::ONE,
            },
        )]);
        assert!(a.is_initialized());
        assert_eq!(a, b, "DerivedBroadPhase PartialEq must always return true");

        let c = a.clone();
        assert!(
            !c.is_initialized(),
            "DerivedBroadPhase Clone must return an empty default"
        );
        assert_eq!(a, c);
    }

    #[test]
    fn body_removal_and_kind_switch_keep_trees_valid() {
        let mut cache = BroadPhaseCache::new();
        let b = |x: f64| Bounds {
            min: dvec3(x, 0.0, 0.0),
            max: dvec3(x + 1.0, 1.0, 1.0),
        };
        cache.sync_static(&[(0, b(0.0)), (1, b(2.0))]);
        cache.sync_mobile(&[
            (2, b(0.5), V::ZERO, true),
            (3, b(2.5), V::ZERO, true),
        ]);
        cache.validate();

        // Switch body 1 from static to mobile and remove body 3.
        cache.sync_static(&[(0, b(0.0))]);
        cache.sync_mobile(&[
            (1, b(2.0), V::ZERO, true),
            (2, b(0.5), V::ZERO, true),
        ]);
        cache.validate();
        assert_eq!(cache.static_tree().leaf_count(), 1);
        assert_eq!(cache.mobile_tree().leaf_count(), 2);

        // Topology change invalidates cleanly.
        assert!(cache.sync_topology(10, 0x1234));
        assert!(!cache.sync_topology(10, 0x1234));
        assert!(cache.static_tree().is_empty());
        assert!(cache.mobile_tree().is_empty());
    }

    #[test]
    fn query_aabb_handles_stack_overflow_above_64_levels() {
        // Construct a valid synthetic unbalanced binary tree with depth 80
        // (> QUERY_STACK_CAP = 64) where every internal node's right child is
        // ALSO an internal subtree, forcing the traversal stack to spill into
        // the `Vec<u32>` overflow buffer and drain cleanly back to empty.
        let mut tree = DynamicTree::new();
        let unit = Bounds {
            min: V::ZERO,
            max: V::ONE,
        };
        let depth = 80usize;
        // Build bottom-up: at each level `k`, attach a 2-leaf internal subtree
        // on the right so BOTH children of every spine node are internal nodes.
        let leaf0 = tree.allocate_node();
        tree.nodes[leaf0 as usize].aabb = unit;
        tree.nodes[leaf0 as usize].user_data = 0;
        let mut current = leaf0;
        let mut next_user = 1u32;

        for _ in 0..depth {
            let r1 = tree.allocate_node();
            tree.nodes[r1 as usize].aabb = unit;
            tree.nodes[r1 as usize].user_data = next_user;
            next_user += 1;

            let r2 = tree.allocate_node();
            tree.nodes[r2 as usize].aabb = unit;
            tree.nodes[r2 as usize].user_data = next_user;
            next_user += 1;

            let r_sub = tree.allocate_node();
            tree.nodes[r_sub as usize].aabb = unit;
            tree.nodes[r_sub as usize].left = r1;
            tree.nodes[r_sub as usize].right = r2;
            tree.nodes[r_sub as usize].height = 1;
            tree.nodes[r1 as usize].parent = r_sub;
            tree.nodes[r2 as usize].parent = r_sub;

            let parent = tree.allocate_node();
            let h = 1 + tree.nodes[current as usize]
                .height
                .max(tree.nodes[r_sub as usize].height);
            tree.nodes[parent as usize].aabb = unit;
            tree.nodes[parent as usize].left = current;
            tree.nodes[parent as usize].right = r_sub;
            tree.nodes[parent as usize].height = h;
            tree.nodes[current as usize].parent = parent;
            tree.nodes[r_sub as usize].parent = parent;
            current = parent;
        }
        tree.root = current;
        tree.leaf_count = next_user as usize;
        tree.validate();
        assert!(tree.max_depth() > QUERY_STACK_CAP);

        let mut stack = Vec::new();
        let mut found = Vec::new();
        tree.query_aabb(unit, &mut stack, |id| {
            found.push(id);
            Ok(())
        })
        .unwrap();
        assert!(stack.is_empty(), "overflow stack must be cleared on return");
        assert!(
            stack.capacity() > 0,
            "expected test tree to actually spill into Vec overflow stack"
        );
        found.sort_unstable();
        let expected: Vec<u32> = (0..next_user).collect();
        assert_eq!(found, expected);
    }
}
