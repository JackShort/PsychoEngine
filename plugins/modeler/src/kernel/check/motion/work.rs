//! How much a check may spend on motion, and on what first.
//!
//! The pairs of joints between two parts of a long chain grow with the fourth
//! power of its length, so not every pose can be tried. Work is counted in
//! looks at one pair of plain parts in one pose. Time is never read, and results
//! count in the order of the tasks, so a machine's speed and its number of
//! threads change nothing.
use rayon::prelude::*;

/// What one check may spend. All of the example recipes stay far below it.
pub const BUDGET: u64 = 3_000_000;

pub struct Purse {
    left: u64,
    /// How far tasks that run side by side may overdraw it, at their worst.
    slack: u64,
}
impl Purse {
    pub fn new(budget: u64) -> Self {
        Self { left: budget, slack: budget / 8 }
    }
    pub fn left(&self) -> u64 {
        self.left
    }
    pub fn pay(&mut self, work: u64) {
        self.left = self.left.saturating_sub(work);
    }
    /// Do tasks in order until no more than `floor` is left, and return what
    /// was done. `most` is the most a task can cost. `run` says what it did.
    pub fn spend<T: Sync, R: Send>(
        &mut self,
        floor: u64,
        tasks: &[T],
        most: impl Fn(&T) -> u64,
        run: impl Fn(&T) -> (R, u64) + Sync,
    ) -> Vec<R> {
        let mut out: Vec<R> = vec![];
        while out.len() < tasks.len() && self.left > floor {
            let open = &tasks[out.len()..];
            let mut room = self.left - floor + self.slack;
            let fit = open.iter().take_while(|t| {
                let left = room.checked_sub(most(t));
                room = left.unwrap_or(0);
                left.is_some()
            });
            let n = fit.count().max(1);
            for (result, work) in open[..n].par_iter().map(&run).collect::<Vec<_>>() {
                self.pay(work);
                out.push(result);
            }
        }
        out
    }
}

/// What the budget did not reach, in pairs of parts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Untested {
    /// Pairs that joints can bring together.
    pub pairs: usize,
    /// Those not tried through the range of every single joint, with every two
    /// joints, and with all joints moving.
    pub one: usize,
    pub two: usize,
    pub all: usize,
    /// Clips, with the pairs not followed through each.
    pub clips: Vec<(usize, usize)>,
    /// The likeliest pair that was left out.
    pub example: Option<[usize; 2]>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_purse_pays_for_tasks_in_order_and_stops() {
        let tasks: Vec<u64> = (0..1000).collect();
        let mut purse = Purse::new(1000);
        // Far cheaper than feared, so all of the money is used in the end.
        let done = purse.spend(400, &tasks, |_| 100, |&t| (t, 2));
        assert_eq!(done, tasks[..done.len()]);
        assert!((300..=300 + 125 / 2).contains(&done.len()), "{}", done.len());
        assert!(purse.left() <= 400 && purse.spend(400, &tasks, |_| 1, |&t| (t, 1)).is_empty());
        assert_eq!(Purse::new(1000).spend(0, &tasks[..50], |_| 1, |&t| (t, 1)).len(), 50);
    }
}
