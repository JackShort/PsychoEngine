//! Copying a value over another one of its kind, so that the memory stays where it is.
use super::Lent;
use serde_json::Value;
use std::{cmp::Ordering, collections::BTreeMap};

/// Like `Clone::clone_from`, which a derived `Clone` can't do field by field. Afterwards the value
/// equals the other one. Implement it with [`refill!`](crate::refill), which names every field.
pub trait Refill: Clone + PartialEq + Send + Sync {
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
impl<T: Copy + PartialEq + Send + Sync, const N: usize> Refill for [T; N] {}
impl<A: Copy + PartialEq + Send + Sync, B: Copy + PartialEq + Send + Sync> Refill for (A, B) {}
impl<T: Clone + PartialEq + Send + Sync> Refill for Lent<T> {
    fn refill(&mut self, from: &Self) {
        if !self.shares(from) {
            self.clone_from(from);
        }
    }
}
impl<K: Clone + Ord + Send + Sync, V: Refill> Refill for BTreeMap<K, V> {
    fn refill(&mut self, from: &Self) {
        if !over(self, from, |_| {}) {
            self.clone_from(from);
        }
    }
}
/// Maps with so many rows are copied by several threads.
const WIDE: usize = 256;
/// Copy a map over another one, if that has nearly the same keys. Edit each
/// fresh copy while it is still in cache.
pub(super) fn over<K: Clone + Ord + Sync, V: Refill>(
    map: &mut BTreeMap<K, V>, from: &BTreeMap<K, V>, edit: impl Fn(&mut V) + Sync,
) -> bool {
    let copy = |to: &mut V, from: &V| {
        to.refill(from);
        debug_assert!(*to == *from, "a refill left something out");
        edit(to);
    };
    let few = 8 + from.len() / 4;
    let wide = crate::parallel::worker_count(from.len(), WIDE) > 1;
    // Most ticks have the same actors. On a single thread pair them directly,
    // resuming the merge at the first changed ID without copying a row twice.
    let (mut before, mut after) = (map.iter_mut(), from.iter());
    let mut first = None;
    if !wide && before.len() == after.len() {
        for (old, new) in before.by_ref().zip(after.by_ref()) {
            if old.0 != new.0 {
                first = Some((old, new));
                break;
            }
            copy(old.1, new.1);
        }
        if first.is_none() { return true }
    }
    let (left, right) = first.unzip();
    let mut pairs = Vec::with_capacity(if wide { from.len() } else { 0 });
    let (mut gone, mut new) = (vec![], vec![]);
    let mut have = left.into_iter().chain(before).peekable();
    for (k, v) in right.into_iter().chain(after) {
        loop {
            match have.peek().map(|(key, _)| (*key).cmp(k)) {
                Some(Ordering::Less) => gone.extend(have.next().map(|(key, _)| key.clone())),
                Some(Ordering::Equal) => {
                    let to = have.next().unwrap().1;
                    if wide { pairs.push((to, v)) } else { copy(to, v) }
                    break;
                }
                _ => {
                    let mut value = v.clone();
                    edit(&mut value);
                    new.push((k.clone(), value));
                    break;
                }
            }
        }
        if gone.len() + new.len() > few {
            return false;
        }
    }
    gone.extend(have.map(|(key, _)| key.clone()));
    crate::parallel::par_for_each_mut(&mut pairs, WIDE, |_, (to, from)| copy(to, from));
    for key in gone {
        map.remove(&key);
    }
    map.extend(new);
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
            (None, None) => {}
            (Some(to), Some(from)) => to.refill(from),
            (to, from) => to.clone_from(from),
        }
    }
}
impl<T: Refill> Refill for Vec<T> {
    fn refill(&mut self, from: &Self) {
        // With no allocations to keep in individual rows, let Vec copy the
        // entire slice in one pass for Copy types (notably emitter trails).
        if !std::mem::needs_drop::<T>() {
            self.clear();
            self.extend_from_slice(from);
            return;
        }
        self.truncate(from.len());
        let (known, new) = from.split_at(self.len());
        for (to, from) in self.iter_mut().zip(known) {
            to.refill(from);
        }
        self.extend_from_slice(new);
    }
}
