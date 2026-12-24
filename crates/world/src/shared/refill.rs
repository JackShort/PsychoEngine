//! Copying a value over another one of its kind, so that the memory stays where it is.
use super::Lent;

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
impl<K: Clone + Ord, V: Clone + PartialEq> Refill for std::collections::BTreeMap<K, V> {}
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
