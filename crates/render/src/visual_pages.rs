//! Geometry that comes and goes with the cells of a streamed world. A model
//! that only cells place has a page of its own, and shares the pool with the
//! pages of clustered models. Its page loads when a cell wants the model and
//! may leave once none does. Only drawing waits for a page: until it is in,
//! the cell keeps the form it has from afar.
use super::*;
use crate::residency::{Demand, Move};

/// The part of a model that a page holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Own,
    Detail,
}
#[derive(Default)]
pub(super) struct Pages {
    owners: BTreeMap<u32, (usize, Part)>,
    loaded: BTreeSet<u32>,
    /// What the placed cells draw. It stays, whatever else has to leave.
    pub now: BTreeSet<u32>,
    /// Finer meshes that a view is close enough for.
    pub finer: BTreeSet<u32>,
    /// What pictures of distant models and the next cells want, in this
    /// order. It gives way while something of `now` is missing.
    pub aside: Vec<u32>,
    /// Frame of the pool in which a page was last wanted.
    last: BTreeMap<u32, u64>,
    /// Frames of a pool without clusters, whose cut counts them otherwise.
    pub(super) clock: u64,
    /// Times that a page came or left.
    pub changes: u64,
}
impl Pages {
    pub fn new(catalog: &Catalog) -> Result<Self, String> {
        let mut out = Self::default();
        for (slot, m) in catalog.models.iter().enumerate() {
            let Some(page) = m.page else { continue };
            if catalog.slots.contains(&(slot as u32)) {
                return Err("a model of the scene itself has a page of its own".into());
            }
            out.owners.insert(page, (slot, Part::Own));
            if let Some(d) = &m.detail {
                out.owners.insert(d.page, (slot, Part::Detail));
            }
        }
        Ok(out)
    }
    pub fn is_empty(&self) -> bool {
        self.owners.is_empty()
    }
    pub fn owns(&self, page: u32) -> bool {
        self.owners.contains_key(&page)
    }
    pub fn loaded(&self, page: u32) -> bool {
        self.loaded.contains(&page)
    }
    fn complete(&self) -> bool {
        self.now.is_subset(&self.loaded)
    }
    /// What the pool must keep, with what the clusters `need`.
    pub fn demand(&self, need: Option<Demand>) -> Demand {
        let mut d = need.unwrap_or(Demand { seen: self.clock, needed: vec![] });
        let Some((&end, _)) = self.owners.last_key_value() else { return d };
        if d.needed.len() <= end as usize {
            d.needed.resize(end as usize + 1, 0);
        }
        for (&page, &at) in &self.last {
            d.needed[page as usize] = at;
        }
        let aside: &[u32] = if self.complete() { &self.aside } else { &[] };
        for &page in self.now.iter().chain(&self.finer).chain(aside) {
            d.needed[page as usize] = d.seen;
        }
        d
    }
    /// Once per frame, after the cells and the views said what they want.
    pub fn count(&mut self, need: Option<&Demand>) {
        if self.owners.is_empty() {
            return;
        }
        self.clock += 1;
        let seen = need.map_or(self.clock, |d| d.seen);
        for &page in self.now.iter().chain(&self.finer).chain(&self.aside) {
            self.last.insert(page, seen);
        }
    }
    /// Missing pages of what the cells draw now, and of the rest once those
    /// are in.
    pub fn missing(&self) -> [Vec<u32>; 2] {
        let gone = |p: &u32| !self.loaded.contains(p);
        let aside: &[u32] = if self.complete() { &self.aside } else { &[] };
        [self.now.iter().copied().filter(gone).collect(), aside.iter().copied().filter(gone).collect()]
    }
    pub fn report(&self) -> Value {
        json!({"pages":self.owners.len(),"resident":self.loaded.len(),"wanted":self.now.len(),"missing":self.missing()[0].len(),
            "ahead":self.aside.len(),"changes":self.changes})
    }
}
impl Planner {
    /// Take in the page of a model that lies at `first` in the index buffer.
    pub(super) fn place_page(&mut self, catalog: &Catalog, page: u32, stream: &Stream, first: u32) {
        let (slot, part) = self.pages.owners[&page];
        let (m, gpu) = (&catalog.models[slot], &mut self.models[slot]);
        for (i, (piece, volume)) in m.pieces.iter().zip(&mut gpu.volume).enumerate() {
            let range = match &m.detail {
                Some(d) if part == Part::Detail => d.ranges[i],
                _ => [piece.first, piece.count],
            };
            if part == Part::Own {
                volume.measure_paint(piece, stream);
                volume.measure_fill(piece, stream);
            }
            if part == Part::Own && volume.glass.is_none() {
                volume.measure_glass(piece, stream);
            }
            match part {
                Part::Own if gpu.loaded.is_none() => {
                    // The cook puts the bodies in order. A page made before
                    // that has no room for it, and draws them as one.
                    if !volume.find_panes(piece, piece.material.shading.unwrap_or_default(), stream).is_empty() {
                        volume.bodies.clear();
                    }
                }
                Part::Own => {}
                // The recognition looked at the coarse mesh alone.
                Part::Detail => volume.panes = None,
            }
            volume.include_skin(piece, stream, m, range);
            volume.include_alpha(stream, range);
        }
        match part {
            Part::Own => gpu.base = Some(first),
            Part::Detail => gpu.loaded = Some(first),
        }
        self.pages.loaded.insert(page);
        self.pages.changes += 1;
        // The volumes above decide how its pieces look.
        self.forget_model(slot);
    }
    fn drop_page(&mut self, page: u32) {
        let (slot, part) = self.pages.owners[&page];
        match part {
            Part::Own => self.models[slot].base = None,
            Part::Detail => self.models[slot].loaded = None,
        }
        self.pages.loaded.remove(&page);
        self.pages.changes += 1;
    }
    /// The index buffer's range of one piece, or `None` until its page is in.
    pub(super) fn indices_of(&self, slot: usize, range: &Range<u32>) -> Option<Range<u32>> {
        self.models[slot].base.map(|b| b + range.start..b + range.end)
    }
}
impl Visuals {
    /// What the graphics card and the cells need of the pool.
    pub(super) fn need(&self) -> Demand {
        self.planner.pages.demand(self.cuts.as_ref().map(Cuts::need))
    }
    /// Check a page of a model against the catalog before it takes room.
    pub(super) fn check_page(&self, catalog: &Catalog, page: u32, stream: &Stream) -> Result<(), String> {
        let (slot, part) = self.planner.pages.owners[&page];
        if self.planner.pages.loaded(page) {
            return Err("duplicate model page".into());
        }
        match part {
            Part::Own => catalog.models[slot].validate_page(stream, self.native),
            Part::Detail => catalog.models[slot].validate_detail_for(stream, self.native),
        }
    }
    pub(super) fn let_go(&mut self, q: &Queue, pages: &[u32]) {
        for &page in pages {
            if self.planner.pages.owns(page) {
                self.planner.drop_page(page);
            } else if let Some(c) = &mut self.cuts {
                c.evict(q, page);
            }
            self.released.push(page);
        }
    }
    /// These pages have new addresses in the pool.
    pub(super) fn moved(&mut self, q: &Queue, moves: &[Move]) {
        for m in moves {
            let first = self.fixed[1] as u32 + m.index[1];
            match self.planner.pages.owners.get(&m.page) {
                Some(&(slot, Part::Own)) => self.planner.models[slot].base = Some(first),
                Some(&(slot, Part::Detail)) => self.planner.models[slot].loaded = Some(first),
                None => {
                    if let Some(c) = &mut self.cuts {
                        let runs = self.starts.get(&m.page).map_or(0, |s| s.len() as u32);
                        c.install(q, m.page, first + runs, m.indices - runs);
                    }
                }
            }
        }
    }
    /// Pages that have not loaded: of models that cells place now, and of
    /// those that a picture or the next cells will need.
    pub fn missing_models(&self) -> [Vec<u32>; 2] {
        self.planner.pages.missing()
    }
    /// Pages with models of the live cells that are not in, without a draw.
    pub(crate) fn lacking(&mut self, catalog: &Catalog, region: &world::levels::stream::Region, live: &world::levels::stream::Live) -> Result<Vec<u32>, String> {
        self.planner.lacking(catalog, region, live)
    }
    /// Whether a page holds a model that only cells place.
    pub(crate) fn of_cells(&self, page: u32) -> bool {
        self.planner.pages.owns(page)
    }
    /// The page that this model still waits for.
    pub(crate) fn awaited(&self, catalog: &Catalog, slot: usize) -> Option<u32> {
        catalog.models[slot].page.filter(|&page| !self.planner.pages.loaded(page))
    }
    pub(crate) fn indices_of(&self, slot: usize, range: &Range<u32>) -> Option<Range<u32>> {
        self.planner.indices_of(slot, range)
    }
}
