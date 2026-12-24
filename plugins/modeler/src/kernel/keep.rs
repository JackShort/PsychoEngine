//! Slow results that whoever calls the kernel may keep for it, and how they
//! are written down. The kernel itself knows of no files.
use bytemuck::Pod;

/// A store of results by what they were made from. It may forget any of them.
pub trait Keep: Send + Sync {
    /// What was made from `from`, if it is still there.
    fn get(&self, kind: &str, from: &[u8]) -> Option<Vec<u8>>;
    fn put(&self, kind: &str, from: &[u8], made: Vec<u8>);
}

/// Lists of numbers one after another, each with its length.
#[derive(Default)]
pub struct Pack(pub Vec<u8>);
impl Pack {
    pub fn list<T: Pod>(&mut self, list: &[T]) -> &mut Self {
        self.0.extend((list.len() as u64).to_le_bytes());
        self.0.extend(bytemuck::cast_slice::<T, u8>(list));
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
    pub fn text(&mut self) -> Option<String> {
        String::from_utf8(self.list()?).ok()
    }
}
