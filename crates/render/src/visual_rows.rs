//! Copies in the live cells borrow their cluster rows from the tables, the
//! nearest first, and so do the pieces of a model once it breaks. One that finds none draws its coarsest mesh until there is
//! room, so a crowd gets coarser and nothing goes missing.
use super::*;
use crate::refinement::rows::Load;

impl Planner {
    /// Find the models that broke or were put together again since the last
    /// frame. The pieces need rows, or give theirs back.
    pub(super) fn watch_breaks(&mut self, broken: impl Fn(&str) -> bool) {
        for root in self.roots.iter_mut().filter(|r| r.breaks) {
            let now = root.controller.as_deref().is_some_and(&broken);
            self.cells.unsettled |= std::mem::replace(&mut root.broken, now) != now;
        }
    }
    /// Give rows to the copies in live cells that lack them, and to pieces.
    pub(super) fn lend(&mut self, at_once: bool) {
        let Self { cells, jobs, roots, focus, .. } = self;
        if !cells.unsettled {
            return;
        }
        let rows = &mut cells.rows;
        // Part, piece, group and whether it holds rows.
        let mut copies: Vec<(f32, [usize; 3], usize, bool)> = vec![];
        let mut wanted = rows.shared();
        for (r, root) in roots.iter_mut().enumerate() {
            let shared = r < cells.shared;
            if shared && !root.breaks || root.home.as_ref().is_some_and(|h| h.far) {
                continue;
            }
            let away = root.fallback.w_axis.truncate().distance_squared(*focus);
            for (p, part) in root.parts.iter_mut().enumerate().filter(|(_, p)| !p.viewmodel) {
                if part.form == Some(Form::Broken) {
                    if !root.broken {
                        part.cluster_jobs.drain(..).flatten().for_each(|row| rows.release(row));
                        continue;
                    }
                } else if shared {
                    continue;
                }
                for piece in 0..part.previous.len() {
                    let Some(group) = rows.group(part.slot, piece) else { continue };
                    if part.cluster_jobs.len() <= piece {
                        part.cluster_jobs.resize(piece + 1, None);
                    }
                    wanted = wanted.add(rows.load(group));
                    copies.push((away, [r, p, piece], group, part.cluster_jobs[piece].is_some()));
                }
            }
        }
        rows.expect(wanted, at_once);
        let crowded = !rows.possible(wanted);
        if crowded || copies.iter().any(|c| !c.3) {
            copies.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        }
        let place = |roots: &mut Vec<Root>, [r, p, piece]: [usize; 3], row| std::mem::replace(&mut roots[r].parts[p].cluster_jobs[piece], row);
        if crowded {
            // Far copies make way for near ones.
            let mut sum: Load = rows.shared();
            copies.retain_mut(|(_, at, group, held)| {
                let next = sum.add(rows.load(*group));
                let fits = rows.possible(next);
                if fits {
                    sum = next;
                } else if std::mem::take(held)
                    && let Some(row) = place(roots, *at, None)
                {
                    rows.release(row);
                }
                fits
            });
            rows.expect(sum, at_once);
        }
        let mut waiting = false;
        for &(_, at, group, _) in copies.iter().filter(|c| !c.3) {
            let row = rows.claim(group);
            waiting |= row.is_none();
            place(roots, at, row);
        }
        while jobs.rows.len() < rows.len() {
            jobs.add(0, 0);
        }
        cells.unsettled = waiting;
    }
}

impl Visuals {
    /// Tell which models stand broken in this state, before `follow_cells`.
    pub fn watch_breaks(&mut self, broken: impl Fn(&str) -> bool) {
        self.planner.watch_breaks(broken);
    }
    /// One frame's step after the live cells. True when buffers were replaced
    /// and their bindings must be made again. `at_once` leaves nothing for
    /// later frames, for a picture that stands alone and when the world opens.
    pub fn follow_cells(&mut self, q: &Queue, catalog: &Catalog, at_once: bool) -> bool {
        let Some(cuts) = self.cuts.as_mut().filter(|_| !self.planner.cells.rows.reserved.is_empty()) else { return false };
        let planner = &mut self.planner;
        let at_once = planner.cells.rows.open(cuts.room(), cuts.limits) || at_once;
        let held = cuts.bytes;
        let mut replaced = false;
        // Each turn makes the room larger, up to its limit.
        for _ in 0..8 {
            planner.lend(at_once);
            if !cuts.follow(&self.device, q, &catalog.hierarchy, &mut planner.cells.rows, at_once) {
                break;
            }
            replaced = true;
        }
        self.bytes = self.bytes + cuts.bytes - held;
        replaced
    }
}
