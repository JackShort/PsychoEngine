//! Work of a cook on all processors, and results that it keeps for the next one.
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Where a cook keeps results between runs. A key names everything that a
/// result was made from, the code included, so nothing has to be cleared when
/// a project changes. What is no longer there is made again.
pub trait Shelf: Sync {
    fn find(&self, key: &str) -> Option<Vec<u8>>;
    fn keep(&self, key: &str, bytes: &[u8]);
}
/// Keeps nothing.
pub struct Bare;
impl Shelf for Bare {
    fn find(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn keep(&self, _: &str, _: &[u8]) {}
}

/// A shelf in memory that counts what was made and what was found.
#[cfg(test)]
#[derive(Default)]
pub struct Drawer(pub Mutex<(std::collections::BTreeMap<String, Vec<u8>>, usize, usize)>);
#[cfg(test)]
impl Drawer {
    /// What was made and found since the last call.
    pub fn count(&self) -> (usize, usize) {
        let mut own = self.0.lock().unwrap();
        (std::mem::take(&mut own.1), std::mem::take(&mut own.2))
    }
}
#[cfg(test)]
impl Shelf for Drawer {
    fn find(&self, key: &str) -> Option<Vec<u8>> {
        let mut own = self.0.lock().unwrap();
        let found = own.0.get(key).cloned();
        own.2 += usize::from(found.is_some());
        found
    }
    fn keep(&self, key: &str, bytes: &[u8]) {
        let mut own = self.0.lock().unwrap();
        own.0.insert(key.into(), bytes.into());
        own.1 += 1;
    }
}

pub(crate) fn threads(items: usize) -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(items)
}
fn join<T>(thread: std::thread::ScopedJoinHandle<'_, T>) -> T {
    thread.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// `make` for every item, in their order. The largest take the longest, so
/// they go first and no thread starts on one when the rest are done.
pub fn spread<I: Sync, T: Send>(items: &[I], size: impl Fn(&I) -> usize, make: impl Fn(&I) -> T + Sync) -> Vec<T> {
    // A browser has no threads for this.
    if threads(items.len()) < 2 {
        return items.iter().map(make).collect();
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&k| std::cmp::Reverse(size(&items[k])));
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<T>> = std::iter::repeat_with(|| None).take(items.len()).collect();
    std::thread::scope(|scope| {
        let work = || {
            let mut made = vec![];
            while let Some(&k) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                made.push((k, make(&items[k])));
            }
            made
        };
        let running: Vec<_> = (0..threads(items.len())).map(|_| scope.spawn(work)).collect();
        for (k, made) in running.into_iter().flat_map(join) {
            out[k] = Some(made);
        }
    });
    out.into_iter().map(|v| v.expect("every item is taken once")).collect()
}

/// `make` for every item that the iterator gives, in any order.
pub fn each<T: Send>(items: impl ExactSizeIterator<Item = T> + Send, make: impl Fn(T) + Sync) {
    let count = threads(items.len());
    let items = Mutex::new(items);
    std::thread::scope(|scope| {
        let work = || {
            loop {
                let Some(item) = items.lock().expect("a list of work").next() else { break };
                make(item);
            }
        };
        let running: Vec<_> = (0..count).map(|_| scope.spawn(work)).collect();
        running.into_iter().for_each(join);
    });
}

/// Give the memory of large results back while the cook goes on. For the pages of a city that
/// takes Windows a second each time. Without another thread it happens here.
pub fn let_go<T: Send + 'static>(done: T) {
    let _ = std::thread::Builder::new().spawn(move || drop(done));
}

/// Bytes of a kept result. Numbers take seven bits a byte.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);
impl Writer {
    pub fn number(&mut self, mut v: u64) {
        while v > 127 {
            self.0.push(v as u8 | 128);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    pub fn floats(&mut self, v: &[f32]) {
        self.0.extend(v.iter().flat_map(|f| f.to_le_bytes()));
    }
    /// Indices, which mostly lie close to the one before.
    pub fn run(&mut self, ids: &[u32]) {
        self.number(ids.len() as u64);
        let mut last = 0;
        for &id in ids {
            let step = i64::from(id) - last;
            self.number((step << 1 ^ step >> 63) as u64);
            last = i64::from(id);
        }
    }
}
/// Reads what [`Writer`] wrote, and nothing where it could not have.
pub struct Reader<'a>(pub &'a [u8]);
impl Reader<'_> {
    pub fn number(&mut self) -> Option<u64> {
        let mut out = 0;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            out |= u64::from(b & 127) << shift;
            if b < 128 {
                return Some(out);
            }
        }
        None
    }
    /// A length of things that take a byte each at least.
    pub fn count(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok().filter(|&n| n <= self.0.len())
    }
    pub fn floats<const N: usize>(&mut self) -> Option<[f32; N]> {
        let (head, rest) = self.0.split_at_checked(N * 4)?;
        self.0 = rest;
        Some(std::array::from_fn(|k| f32::from_le_bytes(head[k * 4..k * 4 + 4].try_into().unwrap())))
    }
    /// Indices that all lie below `end`.
    pub fn run(&mut self, end: usize) -> Option<Vec<u32>> {
        let mut last = 0i64;
        (0..self.count()?)
            .map(|_| {
                let v = self.number()?;
                last = last.checked_add((v >> 1) as i64 ^ -((v & 1) as i64))?;
                u32::try_from(last).ok().filter(|&id| (id as usize) < end)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_keeps_its_order_and_happens_once() {
        let items: Vec<usize> = (0..500).collect();
        assert_eq!(spread(&items, |k| k % 7, |k| k * 2), items.iter().map(|k| k * 2).collect::<Vec<_>>());
        assert!(spread(&[0usize; 0], |_| 1, |k| *k).is_empty());
        let mut out = vec![0; 300];
        each(out.iter_mut().enumerate(), |(k, v)| *v += k + 1);
        assert!(out.iter().enumerate().all(|(k, v)| *v == k + 1));
    }

    #[test]
    fn numbers_come_back_and_damage_is_noticed() {
        let mut w = Writer::default();
        let ids = [7, 8, 9, 0, u32::MAX - 1, 3];
        for v in [0, 127, 128, u64::from(u32::MAX), u64::MAX] {
            w.number(v);
        }
        w.floats(&[1.5, -0.1]);
        w.run(&ids);
        let read = |bytes: &[u8], end: usize| {
            let mut r = Reader(bytes);
            let head: Vec<_> = (0..5).map(|_| r.number()).collect::<Option<_>>()?;
            Some((head, r.floats::<2>()?, r.run(end)?, r.0.len()))
        };
        let all = u32::MAX as usize;
        assert_eq!(read(&w.0, all), Some((vec![0, 127, 128, u64::from(u32::MAX), u64::MAX], [1.5, -0.1], ids.to_vec(), 0)));
        assert!(read(&w.0, 9).is_none(), "an index past the end");
        assert!((0..w.0.len()).all(|n| read(&w.0[..n], all).is_none()));
    }
}
