//! Copying a value over another one of its kind, so that the memory stays where it is.
use super::Lent;
use serde_json::Value;
use std::collections::BTreeMap;

/// Like `Clone::clone_from`, which a derived `Clone` can't do field by field. Afterwards the value
/// equals the other one. Implement it with [`refill!`](crate::refill), which names every field.
pub trait Refill: Clone + PartialEq {
    fn refill(&mut self, from: &Self) {
        self.clone_from(from);
    }
}
/// `refill!(Type { every, field })` copies field by field, and a field that is missing here does not
/// compile. `refill!(Type, Other)` is for types that hold no memory of their own worth keeping.
#[macro_export]
macro_rules! refill {
    ($name:ident { $($field:ident),* $(,)? }) => {
        impl $crate::shared::Refill for $name {
            fn refill(&mut self, from: &Self) {
                let $name { $($field),* } = from;
                $($crate::shared::Refill::refill(&mut self.$field, $field);)*
            }
        }
    };
    ($($name:ty),* $(,)?) => { $(impl $crate::shared::Refill for $name {})* };
}
refill!(bool, u8, u16, u32, u64, usize, i32, f32, f64, String);
impl<T: Copy + PartialEq, const N: usize> Refill for [T; N] {}
impl<A: Copy + PartialEq, B: Copy + PartialEq> Refill for (A, B) {}
impl<T: Clone + PartialEq> Refill for Lent<T> {}
impl<K: Clone + Ord, V: Refill> Refill for BTreeMap<K, V> {
    fn refill(&mut self, from: &Self) {
        if !over(self, from) {
            self.clone_from(from);
        }
    }
}
/// Copy a map over another one, if that has nearly the same keys.
pub(super) fn over<K: Clone + Ord, V: Refill>(map: &mut BTreeMap<K, V>, from: &BTreeMap<K, V>) -> bool {
    map.len() == from.len() && all(map.iter_mut().zip(from)) || same_keys(map, from) && all(map.iter_mut().zip(from))
}
/// Take out what `from` doesn't have and put in what it has besides, unless that is much. A map of
/// thousands to which a few come in a tick would otherwise be made anew.
fn same_keys<K: Clone + Ord, V: Clone>(map: &mut BTreeMap<K, V>, from: &BTreeMap<K, V>) -> bool {
    let most = from.len() / 4;
    if map.len().abs_diff(from.len()) > most {
        return false;
    }
    let (mut gone, mut new) = (vec![], vec![]);
    let mut have = map.keys().peekable();
    for (key, value) in from {
        while let Some(old) = have.next_if(|k| *k < key) {
            gone.push(old.clone());
        }
        if have.next_if(|k| *k == key).is_none() {
            new.push((key, value));
        }
        if gone.len() + new.len() > most {
            return false;
        }
    }
    gone.extend(have.cloned());
    if gone.len() + new.len() > most {
        return false;
    }
    for key in gone {
        map.remove(&key);
    }
    for (key, value) in new {
        map.insert(key.clone(), value.clone());
    }
    true
}
fn all<'a, K: PartialEq + 'a, V: Refill + 'a>(
    mut pairs: impl Iterator<Item = ((&'a K, &'a mut V), (&'a K, &'a V))>,
) -> bool {
    pairs.all(|((key, value), (k, v))| {
        let same = key == k;
        if same {
            value.refill(v);
        }
        same
    })
}
impl Refill for Value {
    fn refill(&mut self, from: &Self) {
        match (&mut *self, from) {
            (Value::String(to), Value::String(from)) => return to.refill(from),
            (Value::Array(to), Value::Array(from)) => return to.refill(from),
            // The order of the keys is part of the value for everybody who reads them in turn.
            (Value::Object(to), Value::Object(from)) if to.len() == from.len() => {
                if all(to.iter_mut().zip(from)) {
                    return;
                }
            }
            _ => {}
        }
        self.clone_from(from);
    }
}
impl<T: Refill> Refill for Option<T> {
    fn refill(&mut self, from: &Self) {
        match (self, from) {
            (Some(to), Some(from)) => to.refill(from),
            (to, from) => to.clone_from(from),
        }
    }
}
impl<T: Refill> Refill for Vec<T> {
    fn refill(&mut self, from: &Self) {
        self.truncate(from.len());
        let (known, new) = from.split_at(self.len());
        for (to, from) in self.iter_mut().zip(known) {
            to.refill(from);
        }
        self.extend_from_slice(new);
    }
}
