//! One resolved order feeds GPU commands, diagnostics and scene/depth reads.
//! Package-local allocations and installation identity never move.
use super::{Depth, Package, Program, Runtime};

impl Runtime {
    pub(super) fn ordered_passes(&self) -> impl Iterator<Item = (&Package, &Program)> {
        self.schedule.slots.iter().map(|&(owner, local)| {
            let package = &self.packages[owner];
            (package, &package.passes[local])
        })
    }

    pub(super) fn plan_copies(&mut self) {
        let mut dirty = [true; 2];
        for &(owner, local) in &self.schedule.slots {
            let pass = &mut self.packages[owner].passes[local];
            pass.copies = [false; 2];
            if !pass.executed {
                continue;
            }
            for (i, key) in ["@scene", "@depth"].iter().enumerate() {
                if dirty[i] && pass.spec.requests(key) {
                    pass.copies[i] = true;
                    dirty[i] = false;
                }
            }
            if !pass.spec.compute() {
                dirty[0] = true;
            }
            if pass.spec.depth == Depth::Write {
                dirty[1] = true;
            }
        }
    }
}
