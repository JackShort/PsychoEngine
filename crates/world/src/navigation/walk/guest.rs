//! A bounded, read-only ABI adapter over the exact walk bake and live overlay.
//! Rows follow the bake's deterministic span, edge and declaration order.
use super::{
    bake::Layer,
    live::{Block, View},
    *,
};
use crate::plugins::simulation::wire as w;

pub(crate) enum Rows {
    Count(i32),
    Profiles(Vec<w::NavProfile>),
    Cells(Vec<w::NavCell>),
    Edges(Vec<w::NavEdge>),
    Links(Vec<w::NavLink>),
}

#[derive(Default)]
pub(crate) struct Cache<'a> {
    validated: bool,
    views: BTreeMap<(u32, u32), View<'a>>,
    pub work: Work,
}

#[derive(Default)]
pub(crate) struct Work {
    pub rows: u32,
    pub views: u32,
    pub checks: u32,
    pub candidate_bound: u32,
    pub visits: usize,
}

impl Work {
    // A pessimistic upper bound, independent of spatial-index traversal.
    // Do not let a single moving bridge hide 192 casts behind one row.
    fn charge(&mut self, v: &View<'_>, n: u32) -> Result<()> {
        self.checks += n;
        self.candidate_bound += n * v.moved().len() as u32;
        if self.checks > 4096 || self.candidate_bound > 2_097_152 {
            return Err("navigation live query budget exceeded".into());
        }
        Ok(())
    }
}

fn revision(s: &str) -> Result<[u32; 8]> {
    let hash = blake3::Hash::from_hex(s).map_err(|_| "invalid walk revision")?;
    let mut words = [0; 8];
    for (word, bytes) in words.iter_mut().zip(hash.as_bytes().chunks_exact(4)) {
        *word = u32::from_le_bytes(bytes.try_into().unwrap());
    }
    Ok(words)
}

fn unique<'a>(names: impl Iterator<Item = &'a str>, kind: &str) -> Result<()> {
    let mut seen = BTreeSet::new();
    for name in names {
        let token = w::key(name);
        if token == 0 || !seen.insert(token) {
            return Err(format!("navigation {kind} key collision at {name}"));
        }
    }
    Ok(())
}

fn edge_count(layer: &Layer) -> u32 {
    layer
        .spans
        .last()
        .map_or(0, |s| s.first_edge + s.edges.len() as u32)
}
fn envelope(p: &Profile) -> (f32, f32, f32) {
    let (
        Shape::Capsule {
            radius,
            half_height,
        },
        lift,
    ) = p.shape()
    else {
        unreachable!()
    };
    (radius, half_height, lift)
}
fn mark(block: Option<Block>, flags: &mut u32) -> u32 {
    if let Some(block) = block {
        *flags |= w::NAV_BLOCKED;
        return block.body.as_deref().map(w::key).unwrap_or(0);
    }
    0
}
fn link_work(link: &Link) -> u32 {
    match (link.kind, link.ride.is_some()) {
        (Kind::Platform, true) => 4,    // two transitions and two dock tests
        (Kind::Platform, false) => 193, // midpoint, at most 191 samples, sweep
        _ => 1,
    }
}

struct Page<'a, 'b> {
    mesh: &'a Mesh,
    layer: &'a Layer,
    view: Option<&'b View<'a>>,
}
impl Page<'_, '_> {
    fn flags(&self) -> u32 {
        if self.view.is_some() { w::NAV_LIVE } else { 0 }
    }
    fn profile(&self, name: &str, tick: u32) -> Result<w::NavProfile> {
        let p = &self.layer.profile;
        let grid = &self.layer.grid;
        let (radius, half, lift) = envelope(p);
        let mut flags = self.flags();
        if p.terrain {
            flags |= w::NAV_TERRAIN
        }
        if p.wade_depth.is_some() {
            flags |= w::NAV_WADE
        }
        if !p.medium.is_walk() {
            flags |= w::NAV_VOLUME
        }

        Ok(w::NavProfile {
            version: w::NAV_VERSION,
            profile: w::key(name),
            tick,
            flags,
            cell_count: self.layer.spans.len() as u32,
            edge_count: edge_count(self.layer),
            link_count: self.mesh.config.links.len() as u32,
            polygon_count: self.layer.polygons().len() as u32,
            width: grid.width as u32,
            height: grid.height as u32,
            bounds: grid.bounds,
            spacing: grid.spacing,
            radius: p.radius,
            body_height: p.height,
            step_height: p.step_height,
            max_slope_degrees: p.max_slope_degrees,
            padding: p.padding,
            support_radius: p.support_radius.unwrap_or(p.radius * 0.5),
            wade_depth: p.wade_depth.unwrap_or_default(),
            layer: p.layer,
            mask: p.mask,
            clearance_radius: radius,
            clearance_half_height: half,
            clearance_lift: lift,
            static_revision: revision(&self.mesh.revision)?,
            live_revision: self
                .view
                .map(|v| revision(&v.revision))
                .transpose()?
                .unwrap_or_default(),
        })
    }

    fn cells(&self, range: std::ops::Range<usize>, work: &mut Work) -> Result<Rows> {
        let (radius, half, lift) = envelope(&self.layer.profile);
        let mut rows = Vec::with_capacity(range.len());
        for i in range {
            let s = &self.layer.spans[i];
            let mut flags = self.flags();
            if s.support.as_ref() == GROUND_ID {
                flags |= w::NAV_TERRAIN;
            }
            let mut blocked_by = 0;
            if s.dead() {
                // Removed by a runtime rebake. The index stays allocated.
                flags |= w::NAV_UNAVAILABLE | w::NAV_BLOCKED;
            } else if let Some(v) = self.view {
                work.charge(v, 1)?;
                blocked_by = mark(v.blocked(s.at, s.at, None)?, &mut flags);
            }
            rows.push(w::NavCell {
                cell: i as u32,
                column: s.column as u32,
                polygon: self.layer.poly_of(i as u32),
                support: w::key(&s.support),
                first_edge: s.first_edge,
                edge_count: s.edges.len() as u32,
                flags,
                blocked_by,
                floor: s.at,
                normal: s.normal,
                clearance_radius: radius,
                clearance_height: lift + half + radius,
            });
        }
        Ok(Rows::Cells(rows))
    }

    fn edges(&self, range: std::ops::Range<usize>, work: &mut Work) -> Result<Rows> {
        let spans = &self.layer.spans;
        let mut rows = Vec::with_capacity(range.len());
        for i in range {
            // Deterministic upper bound even for pages spanning large
            // unconnected regions at the end of a multi-level bake.
            let from = spans.partition_point(|s| s.first_edge <= i as u32) - 1;
            let s = &spans[from];
            let e = &s.edges[i - s.first_edge as usize];
            let link = e.link.map(|k| self.layer.link(&self.mesh.config, k));
            // A guest moves its own bodies and has no course for a jump, a
            // drop or a climb. Those edges stay in the table, closed.
            let hop = link.is_some_and(|l| l.kind.hop());
            let mut flags = self.flags();
            if e.sides.is_some() {
                flags |= w::NAV_DIAGONAL;
            }
            if link.is_some() {
                flags |= w::NAV_LINK;
            }
            if hop {
                flags |= w::NAV_UNAVAILABLE | w::NAV_BLOCKED;
            }
            let mut blocked_by = 0;
            if let Some(v) = self.view.filter(|_| !hop) {
                work.charge(
                    v,
                    link.map(link_work)
                        .unwrap_or(if e.sides.is_some() { 3 } else { 1 }),
                )?;
                blocked_by = mark(v.edge(from as u32, e)?, &mut flags);
            }
            rows.push(w::NavEdge {
                from: from as u32,
                to: e.to,
                cost_mm: e.cost,
                link: link.map_or(0, |l| w::key(&l.id)),
                flags,
                blocked_by,
                sides: e.sides.unwrap_or([w::NAV_NONE; 2]),
            });
        }
        Ok(Rows::Edges(rows))
    }

    fn links(&self, range: std::ops::Range<usize>, work: &mut Work) -> Result<Rows> {
        let mut rows = Vec::with_capacity(range.len());
        for i in range {
            let link = &self.mesh.config.links[i];
            let pair = &self.layer.links[i];
            let mut flags = self.flags();
            if link.bidirectional {
                flags |= w::NAV_BIDIRECTIONAL;
            }
            if link.ride.is_some() {
                flags |= w::NAV_RIDE;
            }
            if pair.is_err() || link.kind.hop() {
                flags |= w::NAV_UNAVAILABLE | w::NAV_BLOCKED;
            }

            let mut blocked_by = 0;
            if let Some(v) = self.view.filter(|_| !link.kind.hop()) {
                work.charge(v, link_work(link))?;
                blocked_by = mark(v.link(i as u16)?, &mut flags);
                if let Some(r) = &link.ride {
                    if v.dock(link, r.board, r.tolerance)? {
                        flags |= w::NAV_DOCKED_FROM;
                    }
                    if v.dock(link, r.exit, r.tolerance)? {
                        flags |= w::NAV_DOCKED_TO;
                    }
                }
            }
            let (board, exit, tolerance) = link
                .ride
                .as_ref()
                .map(|r| (r.board, r.exit, r.tolerance))
                .unwrap_or_default();
            rows.push(w::NavLink {
                id: w::key(&link.id),
                kind: match link.kind {
                    Kind::Passage => w::NAV_PASSAGE,
                    Kind::Door => w::NAV_DOOR,
                    Kind::Platform => w::NAV_PLATFORM,
                    Kind::Jump => w::NAV_JUMP,
                    Kind::Drop => w::NAV_DROP,
                    Kind::Climb => w::NAV_CLIMB,
                    Kind::Ladder => w::NAV_LADDER,
                },
                body: link.body.as_deref().map_or(0, w::key),
                flags,
                blocked_by,
                cells: pair.as_ref().ok().copied().unwrap_or([w::NAV_NONE; 2]),
                from: link.from,
                to: link.to,
                width: link.width,
                extra_cost: link.extra_cost,
                board,
                exit,
                tolerance,
            });
        }
        Ok(Rows::Links(rows))
    }
}

impl<'a> Cache<'a> {
    fn page<'b>(
        views: &'b mut BTreeMap<(u32, u32), View<'a>>,
        work: &mut Work,
        mesh: &'a Mesh,
        terrain: &'a Terrain,
        physics: &'a Physics,
        name: &str,
        q: &w::NavQuery,
        ignore: Option<&str>,
    ) -> Result<Page<'a, 'b>> {
        let layer = mesh.layer(name)?;
        let view = if q.flags & w::NAV_BAKED == 0 {
            let id = (w::key(name), q.ignore);
            if let std::collections::btree_map::Entry::Vacant(slot) = views.entry(id) {
                if work.views >= 8 {
                    return Err("navigation cache allows 8 live views per invocation".into());
                }

                work.views += 1;
                work.visits += mesh.fixed.len() + 2 * physics.len();
                slot.insert(View::new(mesh, terrain, physics, name, ignore)?);
            }
            views.get(&id)
        } else {
            None
        };
        Ok(Page { mesh, layer, view })
    }
    pub(crate) fn read(
        &mut self,
        stage: &'a crate::Stage,
        // The mesh as repaired at runtime, where the caller has the game.
        walk: Option<&'a Mesh>,
        physics: &'a Physics,
        tick: u32,
        q: &w::NavQuery,
        ignore: Option<&str>,
        capacity: u32,
        start: u32,
    ) -> Result<Rows> {
        self.work.visits = 0;
        if q.version != w::NAV_VERSION || q.flags & !w::NAV_BAKED != 0 || capacity > w::NAV_PAGE {
            return Err("navigation expects version 1, known flags and capacity 0..128".into());
        }
        if q.profile == 0 && q.table != w::NAV_PROFILES {
            return Err("navigation requires a profile token".into());
        }
        if q.ignore != 0 && (q.profile == 0 || q.flags & w::NAV_BAKED != 0) {
            return Err("ignore requires one live navigation profile".into());
        }
        let Some(mesh) = stage
            .walk
            .as_ref()
            .map_err(Clone::clone)?
            .as_deref()
            .map(|base| walk.unwrap_or(base))
        else {
            return if q.profile == 0 {
                Ok(Rows::Count(0))
            } else {
                Err("no baked navigation profiles".into())
            };
        };
        if !self.validated {
            self.work.visits += mesh.fixed.len() + mesh.config.links.len();
            View::validate_static(mesh, physics)?;
            unique(mesh.layers.keys().map(String::as_str), "profile")?;
            unique(mesh.config.links.iter().map(|l| l.id.as_str()), "link")?;
            self.validated = true;
        }
        self.work.visits += mesh.layers.len();
        let names = mesh
            .layers
            .keys()
            .filter(|n| q.profile == 0 || w::key(n) == q.profile)
            .collect::<Vec<_>>();
        let name = names.first().ok_or("unknown navigation profile token")?;
        let layer = mesh.layer(name)?;

        let count = match q.table {
            w::NAV_PROFILES => names.len(),
            w::NAV_CELLS => layer.spans.len(),
            w::NAV_EDGES => edge_count(layer) as usize,
            w::NAV_LINKS => mesh.config.links.len(),
            _ => return Err("unknown navigation table".into()),
        };
        if capacity == 0 {
            if let Some(actor) = ignore {
                layer.profile.check_actor(physics, actor)?;
            }
            return Ok(Rows::Count(count as i32));
        }
        let begin = count.min(start as usize);
        let range = begin..count.min(begin + capacity as usize);
        self.work.visits += range.len();
        self.work.rows += range.len() as u32;
        if self.work.rows > 65536 {
            return Err("navigation row budget exceeded".into());
        }
        if range.is_empty() {
            return Ok(Rows::Count(0));
        }
        if q.table == w::NAV_PROFILES {
            let mut rows = Vec::with_capacity(range.len());
            for name in &names[range] {
                let page = Self::page(
                    &mut self.views,
                    &mut self.work,
                    mesh,
                    &stage.terrain,
                    physics,
                    name,
                    q,
                    ignore,
                )?;
                rows.push(page.profile(name, tick)?);
            }
            return Ok(Rows::Profiles(rows));
        }
        let page = Self::page(
            &mut self.views,
            &mut self.work,
            mesh,
            &stage.terrain,
            physics,
            name,
            q,
            ignore,
        )?;
        match q.table {
            w::NAV_CELLS => page.cells(range, &mut self.work),
            w::NAV_EDGES => page.edges(range, &mut self.work),
            w::NAV_LINKS => page.links(range, &mut self.work),
            _ => unreachable!(),
        }
    }
}
