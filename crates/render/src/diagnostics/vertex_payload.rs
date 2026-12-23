//! Read only submitted morphs and deformation records needed by the requested
//! instances. Descriptors come from the renderer, never from shader output.
use super::*;
use std::ops::RangeInclusive;

/// Absolute GPU word indices translated into a packed, sparse readback.
pub(crate) struct VertexPayload {
    sections: Vec<(Range<u32>, usize)>,
    bytes: Vec<u8>,
}

impl VertexPayload {
    pub fn merge(spans: &mut Vec<Range<u32>>) {
        spans.sort_unstable_by_key(|s| s.start);
        let mut count = 0;
        for i in 0..spans.len() {
            let item = spans[i].clone();
            if count != 0 && spans[count - 1].end >= item.start {
                spans[count - 1].end = spans[count - 1].end.max(item.end);
            } else {
                spans[count] = item;
                count += 1;
            }
        }
        spans.truncate(count);
    }

    pub fn new(spans: Vec<Range<u32>>, bytes: Vec<u8>) -> Result<Self, String> {
        let mut sections = Vec::with_capacity(spans.len());
        let mut offset = 0usize;
        for s in spans {
            let n = s.len().checked_mul(4).ok_or("vertex byte range overflow")?;
            sections.push((s, offset));
            offset = offset.checked_add(n).ok_or("vertex readback overflow")?;
        }
        if offset != bytes.len() {
            return Err("incomplete diagnostic vertex payload".into());
        }
        Ok(Self { sections, bytes })
    }

    pub(super) fn read<T: Pod>(&self, word: u32) -> Result<T, String> {
        let index = self.sections.partition_point(|(s, _)| s.end <= word);
        let (s, offset) = self
            .sections
            .get(index)
            .ok_or("missing diagnostic section")?;
        let size = std::mem::size_of::<T>();
        if !s.contains(&word) || ((s.end - word) as usize) * 4 < size {
            return Err("invalid diagnostic vertex sample".into());
        }
        let start = offset + (word - s.start) as usize * 4;
        Ok(bytemuck::pod_read_unaligned(
            &self.bytes[start..start + size],
        ))
    }
}

/// All offsets are words, matching the storage array in deformation.wgsl.
pub(super) fn address(start: u32, base: u32, stride: u32, vertex: u32) -> Result<u32, String> {
    vertex
        .checked_sub(base)
        .and_then(|i| i.checked_mul(stride))
        .and_then(|n| start.checked_add(n))
        .ok_or_else(|| "invalid diagnostic vertex address".into())
}

/// Set on the first word of a shape that stores only the vertices it moves.
const PACKED: u32 = 1 << 31;

/// Words of one shape that the vertices need. A packed shape tells its size
/// only in its table, so read as much as a dense one would take. A shape near
/// the end of the buffer stops there.
pub(super) fn shape_span(
    tag: u32,
    head: &[u32; 4],
    vertices: RangeInclusive<u32>,
    words: u32,
) -> Result<Range<u32>, String> {
    if tag & PACKED == 0 {
        let start = address(tag, head[0], 3, *vertices.start())?;
        let end = address(tag, head[0], 3, *vertices.end())?
            .checked_add(3)
            .ok_or("observation morph range overflow")?;
        return Ok(start..end);
    }
    let start = tag & !PACKED;
    let end = start.saturating_add(head[2].saturating_mul(3)).min(words);
    if start >= end {
        return Err("invalid observation morph range".into());
    }
    Ok(start..end)
}

/// Where a shape keeps the displacement of a vertex, or nothing if it leaves
/// the vertex alone. Match `morph_address` in main.wgsl.
pub(super) fn displaced(
    data: &VertexPayload,
    tag: u32,
    base: u32,
    vertex: u32,
) -> Result<Option<u32>, String> {
    if tag & PACKED == 0 {
        return address(tag, base, 3, vertex).map(Some);
    }
    let first = tag & !PACKED;
    let index = vertex.checked_sub(base).ok_or("invalid diagnostic vertex address")?;
    let [offset, low, high]: [u32; 3] = data.read(address(first, 0, 3, index / 64)?)?;
    let mask = u64::from(low) | u64::from(high) << 32;
    let bit = 1u64 << (index % 64);
    if mask & bit == 0 {
        return Ok(None);
    }
    let rank = (mask & (bit - 1)).count_ones();
    address(first, 0, 3, offset.saturating_add(rank)).map(Some)
}

#[derive(Clone, Copy)]
pub(super) struct Stream {
    base: u32,
    current: u32,
    mode: u32,
    alpha: f32,
    radius: f32,
}

pub(super) fn descriptors(
    rows: &[[u32; 4]],
    packed: u32,
    streamed: bool,
) -> Result<(&[[u32; 4]], Option<Stream>), String> {
    let (morph, stream) = if streamed && packed & 0x8000_0000 != 0 {
        let first = ((packed >> 8) & 0x007f_ffff)
            .checked_sub(1)
            .ok_or("missing deformation descriptor")? as usize;
        let &[base, current, _, morph] = rows.get(first).ok_or("invalid deformation descriptor")?;
        let &[mode, phase, _, range] = rows
            .get(first + 1)
            .ok_or("missing deformation parameters")?;
        let alpha = f32::from_bits(phase);
        let radius = f32::from_bits(range);
        if mode > 3 || !alpha.is_finite() || !radius.is_finite() || radius < 0. {
            return Err("invalid deformation parameters".into());
        }
        (
            morph,
            Some(Stream {
                base,
                current,
                mode,
                alpha,
                radius,
            }),
        )
    } else {
        (packed, None)
    };
    let shapes = match morph >> 8 {
        0 => &[][..],
        id => {
            let start = (id - 1) as usize;
            let count = rows
                .get(start)
                .ok_or("invalid observation morph descriptor")?[1] as usize;
            let end = start
                .checked_add(count)
                .ok_or("invalid observation morph count")?;
            rows.get(start..=end)
                .ok_or("truncated observation morph rows")?
        }
    };
    Ok((shapes, stream))
}

impl Stream {
    fn stride(self) -> u32 {
        if self.mode & 2 != 0 { 16 } else { 8 }
    }

    pub(super) fn span(self, first: u32, last: u32) -> Result<Range<u32>, String> {
        let start = address(self.current, self.base, self.stride(), first)?;
        let end = address(self.current, self.base, self.stride(), last)?
            .checked_add(self.stride())
            .ok_or("deformation readback overflow")?;
        Ok(start..end)
    }

    fn sample(self, base: Vec3, p: [f32; 4]) -> Vec3 {
        // Match oe_stream_pos_one, including invalid samples and the
        // displacement bound used for conservative frustum culling.
        if p[3] <= 0. || !p.iter().all(|x| x.abs() <= 200_000.) {
            return base;
        }
        let target = vec3(p[0], p[1], p[2]);
        let delta = if self.mode & 1 != 0 {
            target
        } else {
            target - base
        };
        base + delta * ((self.radius / delta.length().max(1e-12)).min(1.) * p[3].min(1.))
    }

    pub(super) fn position(
        self,
        data: &VertexPayload,
        vertex: u32,
        base: Vec3,
    ) -> Result<Vec3, String> {
        let at = address(self.current, self.base, self.stride(), vertex)?;
        let point = self.sample(base, data.read(at)?);
        if self.mode & 2 == 0 {
            return Ok(point);
        }
        // Both fixed ticks are in the *current* presentation's record.
        // The other bank is the previous presentation used by motion vectors.
        let prior = at.checked_add(8).ok_or("invalid previous tick position")?;
        let old = self.sample(base, data.read(prior)?);
        Ok(old.lerp(point, self.alpha))
    }
}
