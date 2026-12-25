//! Slow results that whoever calls the kernel may keep for it, and how they
//! are written down. The kernel itself knows of no files.
use bytemuck::Pod;

/// A store of results by what they were made from. It may forget any of them.
pub trait Keep: Send + Sync {
    /// What was made from `from`, if it is still there.
    fn get(&self, kind: &str, from: &[u8]) -> Option<Vec<u8>>;
    fn put(&self, kind: &str, from: &[u8], made: Vec<u8>);
}

/// Marks a stretch of one value.
const REPEAT: u32 = 1 << 31;

/// Lists of numbers one after another, each with its length.
#[derive(Default)]
pub struct Pack(pub Vec<u8>);
impl Pack {
    pub fn list<T: Pod>(&mut self, list: &[T]) -> &mut Self {
        self.0.extend((list.len() as u64).to_le_bytes());
        self.0.extend(bytemuck::cast_slice::<T, u8>(list));
        self
    }
    /// A list in which long stretches are the same, as most of a mask is.
    /// Each stretch is a count and its values, or, with the highest bit, a
    /// count and the one value that repeats.
    pub fn runs<T: Pod + Eq>(&mut self, list: &[T]) -> &mut Self {
        const LEAST: usize = 8;
        self.count(list.len());
        let (mut from, mut i) = (0, 0);
        while i < list.len() {
            let same = list[i..].iter().take(REPEAT as usize - 1).take_while(|x| **x == list[i]).count();
            if same < LEAST {
                i += same;
                if i < list.len() && i - from < REPEAT as usize - LEAST {
                    continue;
                }
                self.some(&list[from..i], 0);
            } else {
                self.some(&list[from..i], 0).some(&list[i..=i], same as u32 | REPEAT);
                i += same;
            }
            from = i;
        }
        self
    }
    fn some<T: Pod>(&mut self, values: &[T], head: u32) -> &mut Self {
        if !values.is_empty() {
            self.0.extend(if head == 0 { values.len() as u32 } else { head }.to_le_bytes());
            self.0.extend(bytemuck::cast_slice::<T, u8>(values));
        }
        self
    }
    pub fn text(&mut self, text: &str) -> &mut Self {
        self.list(text.as_bytes())
    }
    pub fn count(&mut self, n: usize) -> &mut Self {
        self.0.extend((n as u64).to_le_bytes());
        self
    }
}
/// The way back. None where something else was written.
pub struct Unpack<'a>(pub &'a [u8]);
impl Unpack<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    pub fn count(&mut self) -> Option<usize> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?) as usize)
    }
    pub fn list<T: Pod>(&mut self) -> Option<Vec<T>> {
        let n = self.count()?;
        Some(bytemuck::pod_collect_to_vec(self.take(n.checked_mul(size_of::<T>())?)?))
    }
    /// What `runs` wrote, if it is a list of `n`.
    pub fn runs<T: Pod>(&mut self, n: usize) -> Option<Vec<T>> {
        if self.count()? != n {
            return None;
        }
        let mut out: Vec<T> = Vec::with_capacity(n);
        while out.len() < n {
            let head = u32::from_le_bytes(self.take(4)?.try_into().ok()?);
            let (count, one) = ((head & !REPEAT) as usize, head & REPEAT != 0);
            if count == 0 || count > n - out.len() {
                return None;
            }
            let values = self.take(if one { size_of::<T>() } else { count * size_of::<T>() })?;
            if one {
                out.resize(out.len() + count, bytemuck::pod_read_unaligned(values));
            } else {
                out.extend(values.chunks_exact(size_of::<T>()).map(bytemuck::pod_read_unaligned::<T>));
            }
        }
        Some(out)
    }
    pub fn text(&mut self) -> Option<String> {
        String::from_utf8(self.list()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_of_one_value_come_back_and_take_no_room() {
        let mut mask = vec![0u16; 100_000];
        (40_000..40_500).for_each(|i| mask[i] = (i * 7919 % 65_536) as u16);
        mask[70_000..90_000].fill(65_535);
        for list in [mask, vec![], vec![3], vec![1, 1, 1, 2, 2], (0..999).collect(), [5; 8].into_iter().chain(0..3).collect()] {
            let mut p = Pack::default();
            p.runs(&list).count(77);
            let mut u = Unpack(&p.0);
            assert_eq!((u.runs::<u16>(list.len()), u.count()), (Some(list.clone()), Some(77)));
            assert!(p.0.len() < 2_000 + list.len().min(1_000) * 2, "{} bytes for {}", p.0.len(), list.len());
            // One of another length, or one that ends early, is no list.
            assert!(Unpack(&p.0).runs::<u16>(list.len() + 1).is_none());
            assert!(list.is_empty() || Unpack(&p.0[..p.0.len() - 9]).runs::<u16>(list.len()).is_none());
        }
    }
}
