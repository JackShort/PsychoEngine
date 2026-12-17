//! Every length, pointer and transfer is checked independently of guest code.
use super::*;
use bytemuck::Pod;
pub(super) struct Window<'a> {
    pub data: &'a mut [u8],
    pub used: u32,
}
impl Window<'_> {
    pub(super) fn budget(&self, bytes: usize) -> Result<()> {
        if bytes > 4 * 1024 * 1024 - self.used as usize {
            return Err("extension transfer exceeds 4 MiB per invocation".into());
        }
        Ok(())
    }
    pub(super) fn bounds(&self, ptr: u32, bytes: usize) -> Result<std::ops::Range<usize>> {
        let start = ptr as usize;
        let end = start.checked_add(bytes).ok_or("guest address overflow")?;
        if end > self.data.len() {
            return Err("guest address outside linear memory".into());
        }
        Ok(start..end)
    }
    fn range(&mut self, ptr: u32, bytes: usize) -> Result<&mut [u8]> {
        self.budget(bytes)?;
        let range = self.bounds(ptr, bytes)?;
        self.used += bytes as u32;
        Ok(&mut self.data[range])
    }
    pub fn get<T: Pod>(&mut self, ptr: u32) -> Result<T> {
        Ok(bytemuck::pod_read_unaligned(
            self.range(ptr, size_of::<T>())?,
        ))
    }
    pub fn take<T: Pod>(&mut self, ptr: u32, count: usize) -> Result<Vec<T>> {
        let size = size_of::<T>();
        let bytes = count.checked_mul(size).ok_or("guest count overflow")?;
        Ok(self
            .range(ptr, bytes)?
            .chunks_exact(size)
            .map(bytemuck::pod_read_unaligned)
            .collect())
    }
    pub fn put<T: Pod>(&mut self, ptr: u32, slice: &[T]) -> Result<i32> {
        let bytes = bytemuck::cast_slice(slice);
        self.range(ptr, bytes.len())?.copy_from_slice(bytes);
        Ok(slice.len() as i32)
    }
    pub fn one<T: Pod>(&mut self, ptr: u32, val: T) -> Result<i32> {
        self.put(ptr, std::slice::from_ref(&val))
    }
    pub fn words(&mut self, ptr: u32, count: u32, spec: &Field) -> Result<Vec<u32>> {
        if count as usize != spec.words() {
            return Err(format!("expected {} words", spec.words()));
        }
        self.take(ptr, spec.words())
    }
    pub fn field(
        &mut self,
        ptr: u32,
        count: u32,
        spec: &Field,
        value: &Value,
        entities: &schema::Symbols,
    ) -> Result<i32> {
        if count as usize != spec.words() {
            return Err(format!("expected {} words", spec.words()));
        }
        self.put(ptr, &spec.encode(value, Some(entities))?)
    }
}
