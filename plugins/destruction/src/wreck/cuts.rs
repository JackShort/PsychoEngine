//! A falling model can change only one join while a snapshot holds all
//! previous cuts. Copy occupied words instead of a tree node per few cuts.
//! Keep the same ascending list on the wire. Sparse words also bound memory
//! when a save names a bad join before its table has been checked.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Borrow;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default)]
pub(super) struct Cuts(BTreeMap<u32, u64>);

impl Cuts {
    pub fn contains(&self, &i: &u32) -> bool {
        self.0.get(&(i / 64)).is_some_and(|word| word & (1 << (i % 64)) != 0)
    }

    pub fn insert(&mut self, i: u32) {
        *self.0.entry(i / 64).or_default() |= 1 << (i % 64);
    }

    pub fn extend(&mut self, joins: impl IntoIterator<Item = impl Borrow<u32>>) {
        for i in joins {
            self.insert(*i.borrow());
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().flat_map(|(&page, &word)| {
            let mut left = word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros();
                    left &= left - 1;
                    page * 64 + bit
                })
            })
        })
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&u32) -> bool) {
        self.0.retain(|&page, word| {
            let mut left = *word;
            while left != 0 {
                let bit = left.trailing_zeros();
                if !keep(&(page * 64 + bit)) {
                    *word &= !(1 << bit);
                }
                left &= left - 1;
            }
            *word != 0
        });
    }
}

impl Serialize for Cuts {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for Cuts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut out = Self::default();
        out.extend(Vec::<u32>::deserialize(d)?);
        Ok(out)
    }
}
