//! Check a whole sequence of topology changes without solving every tick from scratch.
//!
//! Each bond changes at most once on the way to a goal. The changes run in bond order, `rate` of
//! them a tick, and after each tick every loose group needs a body. Groups only grow here: pure cuts
//! run backwards, and a mixture is halved until one tick is left, with the bonds that stay whole
//! throughout a half joined before it is visited. Joins are undone on the way back.

use crate::graph::{Graph, NONE, Print};
use crate::sets::{Flags, PartSet};
use crate::{LIMIT, MALFORMED, MISSING, POOL};

pub fn preflight(g: &Graph, start: &Flags, goal: &Flags, pins: &PartSet) -> Result<(), u32> {
    g.check_pins(pins)?;
    if g.rate == 0 || g.edge.iter().any(Option::is_none) {
        return Err(MALFORMED);
    }
    let mut groups = Groups::new(g, pins);
    let mut changes = Vec::new();
    for k in 0..g.b {
        if start.has(k) != goal.has(k) {
            changes.push(k);
        } else if !goal.has(k) {
            groups.join(k);
        }
    }
    if changes.iter().all(|k| goal.has(*k)) {
        for batch in changes.chunks(g.rate as usize).rev() {
            groups.check()?;
            batch.iter().for_each(|k| groups.join(*k));
        }
        return Ok(());
    }
    groups.visit(goal, &changes)
}

/// The same for an assembly that divides groups without a body (`split`). A division breaks more
/// bonds, which changes what the next tick starts from, so only the walk itself tells.
pub fn divided(g: &Graph, mut now: Flags, mut goal: Flags, pins: &PartSet) -> Result<(), u32> {
    loop {
        now = g.next(&now, &goal);
        for k in g.solve(&now, pins)?.cuts {
            now.mark(k as usize, true);
            goal.mark(k as usize, true);
        }
        if !g.pending(&now, &goal) {
            return Ok(());
        }
    }
}

/// One group of parts, kept at the part that leads it.
#[derive(Clone, Copy)]
struct Group {
    leader: u32,
    print: Print,
    held: bool,
    /// Parts without a holder.
    bare: bool,
}

struct Groups<'a> {
    g: &'a Graph,
    of: Vec<Group>,
    joins: Vec<Join>,
    loose: u32,
    /// Loose groups without a body, and anchored groups with a part that has no holder.
    unmade: u32,
    unheld: u32,
}

/// What a join changed, to take it back.
struct Join {
    lead: u32,
    under: u32,
    before: Group,
}

impl<'a> Groups<'a> {
    fn new(g: &'a Graph, pins: &PartSet) -> Self {
        let one = |i: usize| {
            let mut print = Print::default();
            print.add_part(i);
            Group {
                leader: NONE,
                print,
                held: pins.has(i),
                bare: g.hold[i].is_none(),
            }
        };
        let mut groups = Self {
            g,
            of: (0..g.n).map(one).collect(),
            joins: Vec::with_capacity(g.n),
            loose: 0,
            unmade: 0,
            unheld: 0,
        };
        (0..g.n as u32).for_each(|i| groups.tally(i, 1));
        groups
    }

    fn lead(&self, part: u32) -> u32 {
        let mut at = part;
        while self.of[at as usize].leader != NONE {
            at = self.of[at as usize].leader;
        }
        at
    }

    /// Count a group in (`1`) or out (`-1`).
    fn tally(&mut self, lead: u32, by: i32) {
        let group = self.of[lead as usize];
        let add = |count: &mut u32, yes: bool| {
            *count = count.wrapping_add_signed(if yes { by } else { 0 })
        };
        let made = group.held || {
            let row = self
                .g
                .exact(group.print, |i| i < self.g.n && self.lead(i as u32) == lead);
            row.is_some()
        };
        add(&mut self.loose, !group.held);
        add(&mut self.unmade, !made);
        add(&mut self.unheld, group.held && group.bare);
    }

    fn join(&mut self, bond: usize) {
        let Some([a, b]) = self.g.edge[bond] else {
            return;
        };
        let (a, b) = (self.lead(a), self.lead(b));
        if a == b {
            return;
        }
        let size = |i: u32| self.of[i as usize].print.count;
        let (lead, under) = if size(a) >= size(b) { (a, b) } else { (b, a) };
        self.tally(lead, -1);
        self.tally(under, -1);
        let (before, less) = (self.of[lead as usize], self.of[under as usize]);
        self.joins.push(Join {
            lead,
            under,
            before,
        });
        self.of[under as usize].leader = lead;
        self.of[lead as usize] = Group {
            leader: NONE,
            print: before.print.joined(less.print),
            held: before.held || less.held,
            bare: before.bare || less.bare,
        };
        self.tally(lead, 1);
    }

    fn undo(&mut self, to: usize) {
        while self.joins.len() > to {
            let Join {
                lead,
                under,
                before,
            } = self.joins.pop().expect("a join to undo");
            self.tally(lead, -1);
            self.of[lead as usize] = before;
            self.of[under as usize].leader = NONE;
            self.tally(lead, 1);
            self.tally(under, 1);
        }
    }

    fn check(&self) -> Result<(), u32> {
        if self.unheld > 0 {
            Err(MISSING)
        } else if self.loose > self.g.limit {
            Err(LIMIT)
        } else if self.unmade > 0 {
            Err(POOL)
        } else {
            Ok(())
        }
    }

    fn visit(&mut self, goal: &Flags, changes: &[usize]) -> Result<(), u32> {
        let rate = self.g.rate as usize;
        let start = self.joins.len();
        if changes.len() <= rate {
            changes
                .iter()
                .filter(|k| !goal.has(**k))
                .for_each(|k| self.join(*k));
            let fits = self.check();
            self.undo(start);
            return fits;
        }
        let (early, late) = changes.split_at(changes.len().div_ceil(rate) / 2 * rate);
        // Bonds that break later are whole for all of the first half.
        late.iter()
            .filter(|k| goal.has(**k))
            .for_each(|k| self.join(*k));
        let first = self.visit(goal, early);
        self.undo(start);
        first?;
        early
            .iter()
            .filter(|k| !goal.has(**k))
            .for_each(|k| self.join(*k));
        let second = self.visit(goal, late);
        self.undo(start);
        second
    }
}
