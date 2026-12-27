//! Simulation and snapshots walk the damaged models in entity order. The
//! renderer instead asks for one entity at a time, including many intact
//! ones. Share the index across ticks until membership changes.
use super::{Arc, BTreeMap, Lent, OnceLock, Wreck};
use crate::graph::IdMap;
use serde::{Serialize, Serializer};

#[derive(Clone, Debug, Default)]
pub(super) struct Live {
    rows: Vec<(Arc<str>, Lent<Wreck>)>,
    slots: Arc<OnceLock<IdMap<Arc<str>, usize>>>,
}

impl Live {
    fn position(&self, id: &str) -> Result<usize, usize> {
        self.rows.binary_search_by(|(name, _)| name.as_ref().cmp(id))
    }

    pub fn shown(&self, id: &str) -> Option<&Wreck> {
        if self.rows.is_empty() {
            return None;
        }
        let slots = self.slots.get_or_init(|| {
            self.rows.iter().enumerate().map(|(i, (name, _))| (name.clone(), i)).collect()
        });
        let w = &self.rows[*slots.get(id)?].1;
        w.broken.then_some(w)
    }

    pub fn get(&self, id: &str) -> Option<&Lent<Wreck>> {
        Some(&self.rows[self.position(id).ok()?].1)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Lent<Wreck>> {
        let i = self.position(id).ok()?;
        Some(&mut self.rows[i].1)
    }

    pub fn ensure(&mut self, id: &str, make: impl FnOnce() -> Lent<Wreck>) -> &mut Lent<Wreck> {
        let i = match self.position(id) {
            Ok(i) => i,
            Err(i) => {
                self.rows.insert(i, (id.into(), make()));
                self.slots = Arc::default();
                i
            }
        };
        &mut self.rows[i].1
    }

    pub fn remove(&mut self, id: &str) -> Option<Lent<Wreck>> {
        let i = self.position(id).ok()?;
        self.slots = Arc::default();
        Some(self.rows.remove(i).1)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Lent<Wreck>)> {
        self.rows.iter().map(|(id, w)| (id.as_ref(), w))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut Lent<Wreck>)> {
        self.rows.iter_mut().map(|(id, w)| (&**id, w))
    }
}

impl From<BTreeMap<String, Lent<Wreck>>> for Live {
    fn from(map: BTreeMap<String, Lent<Wreck>>) -> Self {
        Self { rows: map.into_iter().map(|(id, w)| (id.into(), w)).collect(), slots: Arc::default() }
    }
}

impl Serialize for Live {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Live {
    type Output = Lent<Wreck>;
    fn index(&self, id: &str) -> &Self::Output {
        self.get(id).expect("missing wreck")
    }
}
