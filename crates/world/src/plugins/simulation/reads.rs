//! A bounded gather from the same component snapshot and staged writes used
//! by get/get_range. Guest destinations are untouched until every row passes.
use super::{Result, guest::Call, memory::Window, wire};
use std::ops::Range;

const _: () = assert!(size_of::<wire::ReadRequest>() == 24);
const _: () = assert!(wire::READ_BATCH == u32::BITS);

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Call<'_> {
    pub(super) fn get_batch(
        &mut self,
        [src, count, c, d, e]: [u32; 5],
        mem: &mut Window<'_>,
    ) -> Result<i32> {
        if count > wire::READ_BATCH || c | d | e != 0 {
            return Err("get_batch expects up to 32 requests and zero reserved arguments".into());
        }
        if count == 0 {
            return Ok(0);
        }
        self.visit(count as usize)?;
        let rows = mem.take::<wire::ReadRequest>(src, count as usize)?;
        let descriptors = mem.bounds(src, size_of_val(rows.as_slice()))?;
        let mut present = 0u32;
        let mut destinations = [const { 0..0 }; wire::READ_BATCH as usize];
        self.effects.read_buffer.clear();
        for (index, req) in rows.iter().enumerate() {
            let entity = self.entity(req.entity)?;
            let (component, layout) = self.program.component(req.component)?;
            let (name, field) = layout.field(req.field)?;
            let span = (req.selection != 0)
                .then(|| field.range(req.selection))
                .transpose()?;
            let words = span
                .as_ref()
                .map_or_else(|| field.words(), |r| r.len() * field.kind.width());
            if words != req.words as usize {
                return Err(format!("get_batch row {index} expected {words} words"));
            }
            // Validate output declarations on missing components too. An empty
            // typed selection is a presence check and touches no destination.
            if words != 0 {
                let dst = mem.bounds(req.out, words * 4)?;
                if overlap(&descriptors, &dst)
                    || destinations[..index].iter().any(|old| overlap(old, &dst))
                {
                    return Err(format!(
                        "get_batch row {index} overlaps descriptors or another output"
                    ));
                }
                destinations[index] = dst;
            }
            let Some(initial) = self
                .instance
                .components
                .get(entity)
                .and_then(|v| v.get(component))
            else {
                continue;
            };
            present |= 1u32 << index;
            if words != 0 {
                let key = (req.entity, req.component, req.field);
                let value = self
                    .effects
                    .writes
                    .get(&key)
                    .map_or_else(|| &initial[name], |v| &v.3);
                field.append_words(
                    value,
                    Some(self.symbols),
                    span,
                    &mut self.effects.read_buffer,
                )?;
            }
        }
        let buffer = &self.effects.read_buffer;
        mem.budget(size_of_val(buffer.as_slice()))?;
        let mut start = 0;
        for (i, req) in rows.iter().enumerate() {
            if present & (1u32 << i) != 0 && req.words > 0 {
                let end = start + req.words as usize;
                mem.put(req.out, &buffer[start..end])?;
                start = end;
            }
        }
        Ok(present as i32)
    }
}
