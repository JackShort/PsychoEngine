//! Reverse Dijkstra flow-field planner over sparse directed corridor graphs
//! and native `world::Stage::walk` navigation surface import.
//!
//! Uses dynamic `Vec` storage (eliminating the legacy fixed 384 KiB static cap)
//! while preserving 1-based vertex/edge/field handles and 100% Psychoscript parity.

use crate::math::{V, ZERO, dot, flat, fnv1a_key, length, sub, unit};
use crate::schema::{
    DEFAULT_MAX_EDGES, DEFAULT_MAX_FIELDS, DEFAULT_MAX_NODES, NAV_BLOCKED, NAV_DIAGONAL, NAV_LINK,
    NAV_LIVE, NAV_TERRAIN, NAV_UNAVAILABLE, NAV_VOLUME, NAV_WADE, STATUS_ARRIVED,
    STATUS_INVALIDATED, STATUS_MOVING, STATUS_OVERSIZE, STATUS_PLANNING, STATUS_UNREACHABLE,
};
use crate::sim::{Ack, Group, Member};
use serde_json::{Value, json};
use world::{Physics, Stage};

pub const INF: f32 = 1.0e20;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavProfileInfo {
    pub profile: u32,
    pub tick: u32,
    pub flags: u32,
    pub cell_count: u32,
    pub edge_count: u32,
    pub link_count: u32,
    pub radius: f32,
    pub body_height: f32,
    pub clearance_radius: f32,
    pub static_revision: [u32; 8],
    pub live_revision: [u32; 8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavNode {
    pub pos: V,
    pub floor: u32,
    pub head: u32,
    pub valid: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavEdge {
    pub from: u32,
    pub to: u32,
    pub cost: f32,
    pub width: f32,
    pub flags: u32,
    pub open: u32,
    pub next: u32,
    pub link: u32,
    pub blocker: u32,
    pub attributes: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlowField {
    pub goal: u32,
    pub profile: u32,
    pub region: u32,
    pub policy: u32,
    pub allow: u32,
    pub radius: f32,
    pub budget: u32,
    pub interval: u32,
    pub smoothing: f32,
    pub penalty: f32,
    pub threshold: f32,
    pub start: u32,
    pub status: u32,
    pub revision: u32,
    pub hits: u32,
    pub invalidations: u32,
    pub expansions: u32,
    pub work: u32,
    pub visits: u32,
    pub dist: Vec<f32>,
    pub link: Vec<u32>,
    pub done: Vec<u8>,
    pub density: Vec<f32>,
    pub prior: Vec<u32>,
}

impl FlowField {
    pub fn empty() -> Self {
        Self::new(0)
    }

    pub fn new(node_count: usize) -> Self {
        let len = node_count + 1;
        Self {
            goal: 0,
            profile: 0,
            region: 0,
            policy: 0,
            allow: 0,
            radius: 0.0,
            budget: 8,
            interval: 0,
            smoothing: 0.4,
            penalty: 0.0,
            threshold: 0.12,
            start: 0,
            status: 0,
            revision: 0,
            hits: 0,
            invalidations: 0,
            expansions: 0,
            work: 0,
            visits: 0,
            dist: vec![INF; len],
            link: vec![0; len],
            done: vec![0; len],
            density: vec![0.0; len],
            prior: vec![0; len],
        }
    }

    pub fn ensure_nodes(&mut self, node_count: usize) {
        let len = node_count + 1;
        if self.dist.len() < len {
            self.dist.resize(len, INF);
            self.link.resize(len, 0);
            self.done.resize(len, 0);
            self.density.resize(len, 0.0);
            self.prior.resize(len, 0);
        }
    }

    pub fn reset(&mut self, tick: u32, revision: u32, stale: bool, node_count: usize) {
        self.ensure_nodes(node_count);
        self.dist.fill(INF);
        if (self.goal as usize) < self.dist.len() {
            self.dist[self.goal as usize] = 0.0;
        }
        self.link.fill(0);
        self.done.fill(0);
        self.work = 0;
        self.visits = 0;
        self.revision = revision;
        self.status = if stale {
            STATUS_INVALIDATED
        } else {
            STATUS_PLANNING
        };
        self.start = tick;
        if stale {
            self.invalidations += 1;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Planner {
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_fields: usize,
    pub expansions_per_tick: u32,
    pub n: u32,
    pub e: u32,
    pub revision: u32,
    pub cursor: u32,
    pub nav: NavProfileInfo,
    pub available: u32,
    pub blocked: u32,
    pub accepted: u32,
    pub nodes: Vec<NavNode>,
    pub edges: Vec<NavEdge>,
    pub fields: Vec<FlowField>,
    pub alias: Vec<u32>,
}

impl Default for Planner {
    fn default() -> Self {
        Self::with_capacities(
            DEFAULT_MAX_NODES,
            DEFAULT_MAX_EDGES,
            DEFAULT_MAX_FIELDS,
            24,
        )
    }
}

impl Planner {
    pub fn with_capacities(
        max_nodes: usize,
        max_edges: usize,
        max_fields: usize,
        expansions_per_tick: u32,
    ) -> Self {
        let max_nodes = max_nodes.max(1);
        let max_edges = max_edges.max(1);
        let max_fields = max_fields.max(1);
        Self {
            max_nodes,
            max_edges,
            max_fields,
            expansions_per_tick: expansions_per_tick.max(1),
            n: 0,
            e: 0,
            revision: 0,
            cursor: 0,
            nav: NavProfileInfo::default(),
            available: 0,
            blocked: 0,
            accepted: 0,
            nodes: vec![NavNode::default(); 1],
            edges: vec![NavEdge::default(); 1],
            fields: vec![FlowField::empty(); 1],
            alias: vec![0; 1],
        }
    }

    pub fn compatible(&self, id: usize, profile: u32) -> bool {
        if id == 0 || id >= self.alias.len() {
            return false;
        }
        let k = self.alias[id] as usize;
        k > 0 && k < self.fields.len() && self.fields[k].profile == profile
    }

    pub fn invalidate(&mut self, tick: u32, link: u32, reopen: bool) {
        self.revision += 1;
        let node_count = self.n as usize;
        for field in &mut self.fields[1..] {
            if field.goal == 0 {
                continue;
            }
            if link == 0
                || reopen
                || field.status != STATUS_MOVING
                || field.link.contains(&link)
            {
                field.reset(tick, self.revision, true, node_count);
            } else {
                field.revision = self.revision;
            }
        }
    }

    /// Add or overwrite a batch of 1-based corridor nodes.
    pub fn set_nodes(
        &mut self,
        first: usize,
        count: usize,
        points: &[V],
        floors: &[u32],
        tick: u32,
    ) -> Ack {
        if self.nav.profile != 0 {
            return Err((18, self.nav.profile));
        }
        if first == 0 || count == 0 || first.saturating_add(count) > self.max_nodes.saturating_add(1)
        {
            return Err((6, self.max_nodes as u32));
        }
        if points.len() < count {
            return Err((4, count as u32));
        }
        let needed = first + count;
        if self.nodes.len() < needed {
            self.nodes.resize(needed, NavNode::default());
        }
        for j in 0..count {
            let floor = floors.get(j).copied().unwrap_or(0);
            self.nodes[first + j] = NavNode {
                pos: points[j],
                floor,
                valid: 1,
                ..self.nodes[first + j]
            };
        }
        self.n = self.n.max((first + count - 1) as u32);
        self.invalidate(tick, 0, false);
        Ok(self.revision)
    }

    /// Add or overwrite a batch of 1-based directed corridor edges.
    pub fn set_links(
        &mut self,
        first: usize,
        count: usize,
        rows: &[[f32; 4]],
        masks: &[u32],
        tick: u32,
    ) -> Ack {
        if self.nav.profile != 0 {
            return Err((18, self.nav.profile));
        }
        if first == 0 || count == 0 || first.saturating_add(count) > self.max_edges.saturating_add(1)
        {
            return Err((6, self.max_edges as u32));
        }
        if rows.len() < count {
            return Err((4, count as u32));
        }
        for j in 0..count {
            let [a, b, cost, width] = rows[j];
            let valid = |v: f32| {
                v > 0.0
                    && v <= self.max_nodes as f32
                    && (v as usize) as f32 == v
                    && (v as usize) < self.nodes.len()
                    && self.nodes[v as usize].valid != 0
            };
            if !valid(a)
                || !valid(b)
                || a == b
                || !cost.is_finite()
                || !width.is_finite()
                || cost <= 0.0
                || width <= 0.0
                || cost > 100_000.0
            {
                return Err((7, (first + j) as u32));
            }
        }
        let needed = first + count;
        if self.edges.len() < needed {
            self.edges.resize(needed, NavEdge::default());
        }
        for j in 0..count {
            let [a, b, cost, width] = rows[j];
            let flags = masks.get(j).copied().unwrap_or(0);
            self.edges[first + j] = NavEdge {
                from: a as u32,
                to: b as u32,
                cost,
                width,
                flags,
                open: 1,
                next: 0,
                ..Default::default()
            };
        }
        self.e = self.e.max((first + count - 1) as u32);
        let node_hi = (self.n as usize).min(self.nodes.len().saturating_sub(1));
        for node in &mut self.nodes[..=node_hi] {
            node.head = 0;
        }
        for i in (1..=self.e as usize).rev() {
            let edge = &mut self.edges[i];
            if edge.to == 0 {
                continue;
            }
            let to = edge.to as usize;
            let head = &mut self.nodes[to].head;
            edge.next = *head;
            *head = i as u32;
        }
        self.invalidate(tick, 0, false);
        Ok(self.revision)
    }

    /// Open or close a single authored edge (refused on imported engine walk surfaces).
    pub fn set_link_open(&mut self, id: usize, open: bool, tick: u32) -> Ack {
        if self.nav.profile != 0 {
            return Err((18, self.nav.profile));
        }
        if id == 0 || id >= self.edges.len() || self.edges[id].from == 0 {
            return Err((7, id as u32));
        }
        let open_u = u32::from(open);
        if open_u != self.edges[id].open {
            self.edges[id].open = open_u;
            self.invalidate(tick, id as u32, open);
        }
        Ok(self.revision)
    }

    /// Configure or alias a reverse-Dijkstra flow field.
    #[allow(clippy::too_many_arguments)]
    pub fn configure_flow_field(
        &mut self,
        id: usize,
        goal: usize,
        profile: u32,
        radius: f32,
        region: u32,
        policy: u32,
        allow: u32,
        budget: u32,
        interval: u32,
        smoothing: f32,
        penalty: f32,
        threshold: f32,
        tick: u32,
    ) -> Ack {
        if id == 0 || id > self.max_fields {
            return Err((6, self.max_fields as u32));
        }
        if goal == 0 || goal >= self.nodes.len() || self.nodes[goal].valid == 0 {
            return Err((7, goal as u32));
        }
        if self.nav.profile != 0
            && (self.nav.profile != profile || radius > self.nav.radius + 0.0001)
        {
            return Err((5, self.nav.profile));
        }
        if id >= self.alias.len() {
            self.alias.resize(id + 1, 0);
        }
        for k in 1..self.fields.len() {
            let field = &mut self.fields[k];
            if field.goal == goal as u32
                && field.profile == profile
                && field.region == region
                && field.policy == policy
                && field.radius == radius
                && field.allow == allow
                && field.interval == interval
                && field.smoothing == smoothing
                && field.penalty == penalty
                && field.threshold == threshold
            {
                field.hits += 1;
                self.alias[id] = k as u32;
                return Ok(k as u32);
            }
        }
        // Reuse a cache row only when there are no remaining public aliases to it,
        // or allocate a new row lazily up to `max_fields`.
        let k = if let Some(free) = (1..self.fields.len()).find(|&k| {
            !(1..self.alias.len()).any(|i| i != id && self.alias[i] == k as u32)
        }) {
            free
        } else if self.fields.len() <= self.max_fields {
            self.fields.push(FlowField::new(self.n as usize));
            self.fields.len() - 1
        } else {
            return Err((6, self.max_fields as u32));
        };
        self.alias[id] = k as u32;
        let node_count = self.n as usize;
        let p = &mut self.fields[k];
        p.ensure_nodes(node_count);
        p.goal = goal as u32;
        p.profile = profile;
        p.region = region;
        p.policy = policy;
        p.allow = allow;
        p.radius = radius;
        p.budget = budget.max(1);
        p.interval = interval;
        p.smoothing = smoothing;
        p.penalty = penalty;
        p.threshold = threshold;
        p.hits = 0;
        p.invalidations = 0;
        p.expansions = 0;
        p.prior.fill(0);
        p.density.fill(0.0);
        p.reset(tick, self.revision, false, node_count);
        Ok(k as u32)
    }

    /// Import the engine's baked/live walk navigation surface directly from `stage.walk`.
    pub fn import_surface(
        &mut self,
        stage: &Stage,
        physics: &Physics,
        tick: u32,
        index: usize,
        ignore: Option<&str>,
        baked: bool,
    ) -> Ack {
        if baked {
            if let Some(ign) = ignore {
                return Err((4, fnv1a_key(ign)));
            }
        }
        let Some(mesh) = stage.walk.as_ref().ok().and_then(|o| o.as_deref()) else {
            return Err((17, index as u32));
        };
        let Some((profile_name, profile_cfg)) = mesh.config().profiles.iter().nth(index) else {
            return Err((17, index as u32));
        };
        let token = fnv1a_key(profile_name);
        if self.n != 0 && self.nav.profile != token {
            return Err((18, self.nav.profile));
        }

        let inspected = mesh
            .inspect(&stage.terrain, physics, profile_name, ignore, false)
            .map_err(|_| (17, token))?;

        let static_rev = parse_revision_words(
            inspected["meshRevision"].as_str().unwrap_or_default(),
        );
        let live_rev = if baked {
            [0u32; 8]
        } else {
            parse_revision_words(
                inspected["navigationRevision"].as_str().unwrap_or_default(),
            )
        };

        let link_list = inspected["links"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // First page to discover total cell count and check capacity before replacing.
        let first_page = mesh
            .page(
                &stage.terrain,
                physics,
                profile_name,
                ignore,
                "cells",
                (0, 256),
            )
            .map_err(|_| (17, token))?;
        let total_cells = first_page["total"].as_u64().unwrap_or(0) as usize;
        if total_cells > self.max_nodes {
            return Err((6, total_cells as u32));
        }

        let mut flags = if baked { 0 } else { NAV_LIVE };
        if profile_cfg.terrain {
            flags |= NAV_TERRAIN;
        }
        if profile_cfg.wade_depth.is_some() {
            flags |= NAV_WADE;
        }
        if !profile_cfg.medium.is_walk() {
            flags |= NAV_VOLUME;
        }

        let clearance_radius = profile_cfg.radius + profile_cfg.padding;

        // Collect all cell pages and count edges before mutating self.
        let mut all_rows: Vec<Value> = Vec::with_capacity(total_cells);
        if let Some(rows) = first_page["rows"].as_array() {
            all_rows.extend(rows.iter().cloned());
        }
        let mut offset = all_rows.len();
        while offset < total_cells {
            let page = mesh
                .page(
                    &stage.terrain,
                    physics,
                    profile_name,
                    ignore,
                    "cells",
                    (offset, 256.min(total_cells - offset)),
                )
                .map_err(|_| (17, token))?;
            let Some(rows) = page["rows"].as_array() else {
                break;
            };
            if rows.is_empty() {
                break;
            }
            all_rows.extend(rows.iter().cloned());
            offset = all_rows.len();
        }

        let total_edges: usize = all_rows
            .iter()
            .map(|r| r["edges"].as_array().map_or(0, Vec::len))
            .sum();
        if total_edges > self.max_edges {
            return Err((6, total_edges as u32));
        }

        let new_nav = NavProfileInfo {
            profile: token,
            tick,
            flags,
            cell_count: total_cells as u32,
            edge_count: total_edges as u32,
            link_count: link_list.len() as u32,
            radius: profile_cfg.radius,
            body_height: profile_cfg.height,
            clearance_radius,
            static_revision: static_rev,
            live_revision: live_rev,
        };

        // Cached static/live revision pair avoids copying unchanged rows.
        if self.nav.profile == token
            && self.nav.static_revision == static_rev
            && self.nav.live_revision == live_rev
        {
            self.nav = new_nav;
            return Ok(token);
        }

        // Pre-parse link metadata (width, key, open, blocker, hop).
        struct LinkMeta {
            id_key: u32,
            width: f32,
            hop: bool,
            blocked_live: bool,
            blocker_key: u32,
        }
        let mut link_metas = Vec::with_capacity(link_list.len());
        for l in link_list {
            let id_key = l["id"].as_str().map(fnv1a_key).unwrap_or(0);
            let width = l["width"].as_f64().unwrap_or((clearance_radius * 2.0) as f64) as f32;
            let kind_str = l["kind"].as_str().unwrap_or("");
            let hop = matches!(kind_str, "jump" | "drop" | "climb" | "ladder");
            let blocked_live = !baked && l["open"].as_bool() == Some(false);
            let blocker_key = l["blocked"]["body"]
                .as_str()
                .map(fnv1a_key)
                .unwrap_or(0);
            link_metas.push(LinkMeta {
                id_key,
                width,
                hop,
                blocked_live,
                blocker_key,
            });
        }

        self.n = total_cells as u32;
        self.e = total_edges as u32;
        self.nav = new_nav;
        self.nodes.clear();
        self.nodes.resize(total_cells + 1, NavNode::default());
        self.edges.clear();
        self.edges.resize(total_edges + 1, NavEdge::default());
        self.available = 0;
        self.blocked = 0;
        self.accepted = 0;

        // First pass: populate nodes.
        for (i, row) in all_rows.iter().enumerate() {
            let removed = row["removed"].as_bool().unwrap_or(false);
            let blocked_live = !baked && !row["blocked"].is_null();
            let free = !removed && !blocked_live;
            self.available += u32::from(free);
            let floor = [
                row["foot"][0].as_f64().unwrap_or(0.0) as f32,
                row["foot"][1].as_f64().unwrap_or(0.0) as f32,
                row["foot"][2].as_f64().unwrap_or(0.0) as f32,
            ];
            let support = row["support"].as_str().map(fnv1a_key).unwrap_or(0);
            self.nodes[i + 1] = NavNode {
                pos: floor,
                floor: support,
                valid: u32::from(free),
                head: 0,
            };
        }

        // Second pass: populate directed edges and reverse adjacency list.
        let mut edge_idx = 0usize;
        for (i, row) in all_rows.iter().enumerate() {
            let from = (i + 1) as u32;
            let Some(edges) = row["edges"].as_array() else {
                continue;
            };
            for edge in edges {
                edge_idx += 1;
                let to = edge["to"].as_u64().unwrap_or(0) as u32 + 1;
                let cost_mm = edge["cost"].as_u64().unwrap_or(1).max(1) as f32;
                let mut width = clearance_radius * 2.0;
                let mut e_flags = if baked { 0 } else { NAV_LIVE };
                if !edge["sides"].is_null() {
                    e_flags |= NAV_DIAGONAL;
                }
                let mut link_key = 0u32;
                let mut blocker_key = 0u32;
                let mut edge_blocked = false;
                if let Some(lk) = edge["link"].as_u64() {
                    e_flags |= NAV_LINK;
                    if let Some(meta) = link_metas.get(lk as usize) {
                        width = meta.width;
                        link_key = meta.id_key;
                        if meta.hop {
                            e_flags |= NAV_UNAVAILABLE | NAV_BLOCKED;
                            edge_blocked = true;
                        } else if meta.blocked_live {
                            e_flags |= NAV_BLOCKED;
                            blocker_key = meta.blocker_key;
                            edge_blocked = true;
                        }
                    } else {
                        // Generated traversal hop (index >= config.links.len()).
                        e_flags |= NAV_UNAVAILABLE | NAV_BLOCKED;
                        edge_blocked = true;
                    }
                }
                let free = !edge_blocked
                    && self.nodes[from as usize].valid != 0
                    && (to as usize) <= total_cells
                    && self.nodes[to as usize].valid != 0;
                if !free {
                    e_flags |= NAV_BLOCKED;
                }
                self.accepted += u32::from(free);
                self.blocked += u32::from(!free);

                let to_usize = (to as usize).min(self.nodes.len().saturating_sub(1));
                self.edges[edge_idx] = NavEdge {
                    from,
                    to,
                    cost: cost_mm * 0.001,
                    width,
                    flags: 0,
                    open: u32::from(free),
                    next: self.nodes[to_usize].head,
                    link: link_key,
                    blocker: blocker_key,
                    attributes: e_flags,
                };
                self.nodes[to_usize].head = edge_idx as u32;
            }
        }
        self.e = edge_idx as u32;
        self.nav.edge_count = self.e;
        self.invalidate(tick, 0, true);
        Ok(token)
    }

    fn expand(&mut self, k: usize) {
        let node_count = self.n as usize;
        let p = &mut self.fields[k];
        p.ensure_nodes(node_count);
        let mut best = INF;
        let mut v = 0usize;
        for j in 1..=node_count {
            if p.done[j] == 0 && p.dist[j] < best {
                best = p.dist[j];
                v = j;
            }
        }
        if v == 0 {
            p.status = STATUS_MOVING;
            return;
        }
        p.done[v] = 1;
        p.visits += 1;
        p.expansions += 1;
        p.work += 1;
        let mut link = self.nodes[v].head;
        while link != 0 {
            let edge = &self.edges[link as usize];
            let j = edge.from as usize;
            if edge.open != 0
                && edge.width >= 2.0 * p.radius
                && (edge.flags & !p.allow) == 0
                && p.done[j] == 0
            {
                let extra = (p.penalty * p.density[v]).min(p.penalty);
                let change = if p.prior[j] != 0 && p.prior[j] != link {
                    p.threshold
                } else {
                    0.0
                };
                let candidate = best + edge.cost + extra + change;
                if candidate < p.dist[j] || (candidate == p.dist[j] && link < p.link[j]) {
                    p.dist[j] = candidate;
                    p.link[j] = link;
                }
            }
            link = edge.next;
        }
    }

    pub fn advance(&mut self, tick: u32, members: &[Member], ids: &[u32]) {
        let mut pending = 0usize;
        let node_count = self.n as usize;
        for k in 1..self.fields.len() {
            let p = &mut self.fields[k];
            p.work = 0;
            if p.goal == 0 {
                continue;
            }
            if ((p.goal as usize) >= self.nodes.len() || self.nodes[p.goal as usize].valid == 0)
                && tick > p.start
            {
                p.status = STATUS_UNREACHABLE;
                continue;
            }
            if p.status == STATUS_INVALIDATED && tick > p.start {
                p.status = STATUS_PLANNING;
            }
            if p.status == STATUS_MOVING
                && p.interval != 0
                && tick.saturating_sub(p.start) >= p.interval
            {
                p.ensure_nodes(node_count);
                let mut qty = vec![0u32; node_count + 1];
                for &i in ids {
                    let m = &members[i as usize];
                    if m.enabled != 0
                        && (m.field as usize) < self.alias.len()
                        && self.alias[m.field as usize] == k as u32
                        && (m.cell as usize) < qty.len()
                    {
                        qty[m.cell as usize] += 1;
                    }
                }
                for (j, &count) in qty.iter().enumerate() {
                    p.density[j] += p.smoothing * (count as f32 / 4.0 - p.density[j]);
                }
                p.prior.copy_from_slice(&p.link);
                p.reset(tick, self.revision, false, node_count);
            }
            if p.status == STATUS_PLANNING {
                pending += 1;
            }
        }
        let mut remaining = self.expansions_per_tick;
        let active_f = self.fields.len().saturating_sub(1) as u32;
        while remaining > 0 && pending > 0 && active_f > 0 {
            self.cursor = self.cursor % active_f + 1;
            let k = self.cursor as usize;
            let p = &self.fields[k];
            if p.status != STATUS_PLANNING || p.work >= p.budget {
                continue;
            }
            self.expand(k);
            remaining -= 1;
            let p = &self.fields[k];
            if p.status != STATUS_PLANNING || p.work >= p.budget {
                pending -= 1;
            }
        }
    }

    pub fn route(&self, m: &mut Member, g: &Group, dest: V) -> (V, u32) {
        let field_slot = self.alias.get(g.field as usize).copied().unwrap_or(0) as usize;
        m.field = g.field;
        if field_slot == 0 || field_slot >= self.fields.len() {
            m.next = 0;
            return (m.pos, STATUS_INVALIDATED);
        }
        let p = &self.fields[field_slot];
        if p.status == STATUS_INVALIDATED || p.goal == 0 {
            m.next = 0;
            return (m.pos, STATUS_INVALIDATED);
        }
        if p.radius < m.radius - 0.0001 || p.profile != g.profile {
            m.next = 0;
            return (m.pos, STATUS_OVERSIZE);
        }
        if (p.goal as usize) >= self.nodes.len()
            || self.nodes[p.goal as usize].valid == 0
            || (m.cell != 0
                && ((m.cell as usize) >= self.nodes.len() || self.nodes[m.cell as usize].valid == 0))
        {
            m.next = 0;
            return (m.pos, STATUS_UNREACHABLE);
        }
        if m.cell == 0 {
            let mut best = INF;
            for j in 1..=self.n as usize {
                if self.nodes[j].valid == 0 {
                    continue;
                }
                let d = sub(self.nodes[j].pos, m.pos);
                let score = dot(d, d);
                if score < best {
                    m.cell = j as u32;
                    best = score;
                }
            }
        }
        if m.next != 0 {
            let d = sub(self.nodes[m.next as usize].pos, m.pos);
            if length(if g.volume != 0 { d } else { flat(d) }) <= g.limits[3].max(0.12) {
                m.cell = m.next;
                m.next = 0;
            }
        }
        let j = m.cell as usize;
        if j == 0 || j >= p.done.len() || p.done[j] == 0 {
            m.next = 0;
            return (
                m.pos,
                if p.status == STATUS_MOVING {
                    STATUS_UNREACHABLE
                } else {
                    STATUS_PLANNING
                },
            );
        }
        if m.cell == p.goal {
            m.next = 0;
            return (dest, STATUS_MOVING);
        }
        let edge = self.edges[p.link[j] as usize];
        if edge.open == 0 || edge.from != m.cell {
            m.next = 0;
            return (m.pos, STATUS_INVALIDATED);
        }
        m.next = edge.to;
        let pos = self.nodes[edge.to as usize].pos;
        let delta = sub(pos, m.pos);
        m.remaining =
            length(if g.volume != 0 { delta } else { flat(delta) }) + p.dist[edge.to as usize];
        (pos, STATUS_MOVING)
    }

    pub fn query_surface_info(&self) -> Value {
        let p = &self.nav;
        json!({
            "tick": p.tick,
            "profile": p.profile,
            "cells": p.cell_count,
            "edges": p.edge_count,
            "links": p.link_count,
            "accepted": self.accepted,
            "available": self.available,
            "blocked": self.blocked,
            "revision": self.revision,
            "radius": p.radius,
            "height": p.body_height,
            "staticRevision": p.static_revision,
            "liveRevision": p.live_revision,
        })
    }

    pub fn query_edge(&self, id: usize) -> Value {
        let edge = self.edges.get(id).copied().unwrap_or_default();
        json!({
            "source": edge.from,
            "target": edge.to,
            "open": edge.open != 0,
            "cost": edge.cost,
            "width": edge.width,
            "link": edge.link,
            "blocker": edge.blocker,
            "flags": edge.attributes,
        })
    }

    pub fn query_flow_cell(&self, field_handle: usize, id: usize) -> Value {
        let k = self.alias.get(field_handle).copied().unwrap_or(0) as usize;
        let p = self.fields.get(k).unwrap_or(&self.fields[0]);
        let done = id < p.done.len() && p.done[id] != 0;
        let status = if done {
            if id as u32 == p.goal {
                STATUS_ARRIVED
            } else {
                STATUS_MOVING
            }
        } else if p.status == STATUS_MOVING {
            STATUS_UNREACHABLE
        } else {
            p.status
        };
        let link_id = if done { p.link[id] } else { 0 };
        let next = if done && (link_id as usize) < self.edges.len() {
            self.edges[link_id as usize].to
        } else {
            0
        };
        let node = self.nodes.get(id).copied().unwrap_or_default();
        let dir = if next != 0 && (next as usize) < self.nodes.len() {
            unit(sub(self.nodes[next as usize].pos, node.pos))
        } else {
            ZERO
        };
        json!({
            "status": status,
            "revision": p.revision,
            "distance": if done { p.dist[id] } else { -1.0 },
            "next": next,
            "link": link_id,
            "direction": dir,
            "floor": node.floor,
            "settled": done,
            "density": p.density.get(id).copied().unwrap_or(0.0),
            "point": node.pos,
        })
    }

    pub fn query_planner(&self, field_handle: usize, groups: &[Group], tick: u32) -> Value {
        let k = self.alias.get(field_handle).copied().unwrap_or(0) as usize;
        let p = self.fields.get(k).unwrap_or(&self.fields[0]);
        let waiting = self
            .fields
            .iter()
            .skip(1)
            .filter(|q| q.status == STATUS_PLANNING || q.status == STATUS_INVALIDATED)
            .count() as u32;
        let shared = groups
            .iter()
            .skip(1)
            .filter(|g| {
                g.active != 0
                    && (g.field as usize) < self.alias.len()
                    && self.alias[g.field as usize] == k as u32
            })
            .count() as u32;
        json!({
            "status": p.status,
            "revision": p.revision,
            "field": k as u32,
            "age": if p.status == STATUS_MOVING { 0 } else { tick.saturating_sub(p.start) },
            "hits": p.hits,
            "expansions": p.expansions,
            "invalidations": p.invalidations,
            "work": p.work,
            "goal": p.goal,
            "waiting": waiting,
            "shared": shared,
        })
    }
}

fn parse_revision_words(hex_str: &str) -> [u32; 8] {
    let Ok(hash) = blake3::Hash::from_hex(hex_str) else {
        return [0; 8];
    };
    let mut words = [0u32; 8];
    for (word, chunk) in words.iter_mut().zip(hash.as_bytes().chunks_exact(4)) {
        *word = u32::from_le_bytes(chunk.try_into().unwrap());
    }
    words
}
