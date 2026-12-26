//! Roots by the ID of their entity, for all that is attached to an actor.
use super::Root;
use std::{collections::HashMap, sync::OnceLock};

/// Where each root stands in the list. Made when somebody first asks after the
/// list changed, so a game without attached marks never makes it.
#[derive(Default)]
pub(super) struct Names(OnceLock<HashMap<String, u32>>);

impl Names {
    /// Of roots with the same ID the first one counts.
    pub fn find<'a>(&self, roots: &'a [Root], id: &str) -> Option<&'a Root> {
        let names = self.0.get_or_init(|| roots.iter().enumerate().rev().map(|(at, r)| (r.id.clone(), at as u32)).collect());
        roots.get(*names.get(id)? as usize)
    }
    /// The list is about to change.
    pub fn forget(&mut self) {
        self.0.take();
    }
}
