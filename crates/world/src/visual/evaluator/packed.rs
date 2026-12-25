//! Clips as even samples of a few bits each. A clip is cut into segments of
//! [`SEGMENT`] steps, and a segment holds its last sample too, so any time
//! reads one segment. In it every moving track has a start, a width and a bit
//! count, and all tracks of one sample lie side by side.
//!
//! Hit regions and ragdolls read these poses, so a time must give the same
//! bits everywhere. The reader only uses exact shifts and `f32` arithmetic in
//! a written order: no platform functions and no fused multiply-add.
//!
//! One clip is a block of words:
//! steps, still tracks at rest | still tracks << 16, rotations | vectors << 16,
//! weight groups, then the tracks in that order, the start of every segment,
//! the segments, and one empty word for reads across the end.
use super::*;

/// Steps in one segment.
pub const SEGMENT: usize = 16;
/// The most bits that one component of a sample takes.
pub const MAX_BITS: u8 = 20;
const MAX_STEPS: usize = 1 << 23;
const HEAD: usize = 4;
/// Words of a still, vector and weight track before the segments.
const STILL: usize = 5;
const VECTOR: usize = 7;
const WEIGHTS: usize = 9;
/// Half words that describe a track in a segment.
const NARROW: usize = 5;
const WIDE: usize = 7;

/// Where clips are read from: keys as they were imported, and packed blocks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys<'a> {
    pub exact: &'a [Key],
    pub packed: &'a [u32],
}
impl<'a> From<&'a [Key]> for Keys<'a> {
    fn from(exact: &'a [Key]) -> Self {
        Self { exact, packed: &[] }
    }
}
impl<'a> From<&'a Vec<Key>> for Keys<'a> {
    fn from(exact: &'a Vec<Key>) -> Self {
        exact.as_slice().into()
    }
}
impl<'a, const N: usize> From<&'a [Key; N]> for Keys<'a> {
    fn from(exact: &'a [Key; N]) -> Self {
        exact.as_slice().into()
    }
}
impl<'a> From<&'a Tracks> for Keys<'a> {
    fn from(t: &'a Tracks) -> Self {
        Self { exact: &t.exact, packed: &t.packed }
    }
}
/// The owned form of [`Keys`].
#[derive(Clone, Debug, Default)]
pub struct Tracks {
    pub exact: Vec<Key>,
    pub packed: Vec<u32>,
}

fn id(node: usize, path: Path) -> u32 {
    let code = match path {
        Path::Translation => 0,
        Path::Rotation => 1,
        Path::Scale => 2,
        Path::Weights(first) => 3 + first as u32 / 4,
    };
    node as u32 | code << 16
}
#[inline(always)]
fn target(id: u32) -> (usize, Path) {
    let path = match id >> 16 {
        0 => Path::Translation,
        1 => Path::Rotation,
        2 => Path::Scale,
        n => Path::Weights(((n - 3) * 4) as u16),
    };
    ((id & 0xffff) as usize, path)
}

/// Widths from 1 down to about 2^-16 in steps of at most 6 percent.
#[inline(always)]
fn width(code: u32) -> f32 {
    let scale = f32::from_bits((127 - 5 - (code >> 4)) << 23);
    (17 + (code & 15)) as f32 * scale
}
/// The smallest width that covers `need`.
fn width_code(need: f32) -> u32 {
    let e = (0..15).find(|&e| need > f32::from_bits((126 - e) << 23)).unwrap_or(15);
    let steps = (need * f32::from_bits((127 + 5 + e) << 23)).ceil() as u32;
    (e << 4) | (steps.clamp(17, 32) - 17)
}
/// One step of a component with that many bits, as a share of the width.
const SHARE: [f32; MAX_BITS as usize + 1] = {
    let mut out = [0.; MAX_BITS as usize + 1];
    let mut b = 1;
    while b < out.len() {
        out[b] = 1. / ((1u32 << b) - 1) as f32;
        b += 1;
    }
    out
};
#[inline(always)]
fn half(words: &[u32], i: usize) -> u32 {
    words[i >> 1] >> ((i & 1) * 16) & 0xffff
}
#[inline(always)]
fn bits(words: &[u32], at: usize, count: u32) -> u32 {
    // A track that holds still for a segment has no bits. At the end of the
    // last segment there may be no second word to read either.
    if count == 0 {
        return 0;
    }
    let i = at >> 5;
    let pair = words[i] as u64 | (words[i + 1] as u64) << 32;
    (pair >> (at & 31)) as u32 & ((1 << count) - 1)
}

/// Blend two rotations whose component `drop` was left out. It is never
/// negative. The straight blend runs unevenly, and the cubic term evens it out
/// to within 0.0001 radians for rotations of up to 60 degrees between samples.
#[inline(always)]
fn rotation(x: [f32; 3], y: [f32; 3], drop: u32, f: f32) -> [f32; 4] {
    let left = |v: [f32; 3]| (1. - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])).max(0.).sqrt();
    let (xw, yw) = (left(x), left(y));
    let dot = x[0] * y[0] + x[1] * y[1] + x[2] * y[2] + xw * yw;
    let sign = if dot < 0. { -1. } else { 1. };
    let u = 1. - dot * sign;
    let f = f + u * (0.666_666_7 + 0.2 * u) * f * (f - 0.5) * (f - 1.);
    let (a, b) = (1. - f, f * sign);
    let v = [x[0] * a + y[0] * b, x[1] * a + y[1] * b, x[2] * a + y[2] * b, xw * a + yw * b];
    let n = 1. / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] + v[3] * v[3]).sqrt();
    let v = [v[0] * n, v[1] * n, v[2] * n, v[3] * n];
    match drop {
        0 => [v[3], v[0], v[1], v[2]],
        1 => [v[0], v[3], v[1], v[2]],
        2 => [v[0], v[1], v[3], v[2]],
        _ => v,
    }
}

/// Where the components of a rotation begin and how far they reach. As plain
/// arguments they would be filled in anew for every track.
const ROTATION: (&[f32; 3], &[f32; 3]) = (&[-1.; 3], &[2.; 3]);
/// Start, step size and bit count of one track in a segment.
#[inline(always)]
fn ranges<const N: usize>(heads: &[u32], at: usize, lo: &[f32; N], span: &[f32; N]) -> ([f32; N], [f32; N], u32) {
    let last = half(heads, at + N + N / 2);
    let (count, over) = if N == 3 { (last >> 8 & 31, last & 255) } else { (last & 31, 0) };
    let mut start = [0.; N];
    let mut step = [0.; N];
    for i in 0..N {
        start[i] = lo[i] + span[i] * (half(heads, at + i) as f32 * (1. / 65535.));
        let code = if N == 3 && i == 2 { over } else { half(heads, at + N + i / 2) >> ((i & 1) * 8) & 255 };
        step[i] = span[i] * width(code) * SHARE[count as usize];
    }
    (start, step, count)
}
#[inline(always)]
fn components<const N: usize>(data: &[u32], at: &mut usize, start: [f32; N], step: [f32; N], count: u32) -> [f32; N] {
    let mut out = start;
    for i in 0..N {
        out[i] = start[i] + step[i] * bits(data, *at, count) as f32;
        *at += count as usize;
    }
    out
}
#[inline(always)]
fn floats<const N: usize>(words: &[u32]) -> [f32; N] {
    std::array::from_fn(|i| f32::from_bits(words[i]))
}

/// The parts of a block, found from its first words.
struct Block<'a> {
    steps: usize,
    rest: &'a [u32],
    still: &'a [u32],
    rotations: &'a [u32],
    vectors: &'a [u32],
    weights: &'a [u32],
    starts: &'a [u32],
    words: &'a [u32],
}
impl<'a> Block<'a> {
    #[inline(always)]
    fn open(words: &'a [u32]) -> Option<Self> {
        let head = words.get(..HEAD)?;
        let steps = head[0] as usize;
        let low = |v: u32| (v & 0xffff) as usize;
        let high = |v: u32| (v >> 16) as usize;
        let mut rest = &words[HEAD..];
        let mut take = |n: usize| {
            let (a, b) = rest.split_at_checked(n)?;
            rest = b;
            Some(a)
        };
        Some(Self {
            steps,
            rest: take(low(head[1]))?,
            still: take(high(head[1]) * STILL)?,
            rotations: take(low(head[2]))?,
            vectors: take(high(head[2]) * VECTOR)?,
            weights: take(low(head[3]) * WEIGHTS)?,
            starts: take(steps.div_ceil(SEGMENT))?,
            words,
        })
    }
    fn half_words(&self) -> usize {
        (self.rotations.len() + self.vectors.len() / VECTOR) * NARROW + self.weights.len() / WEIGHTS * WIDE
    }
    fn targets(&self) -> impl Iterator<Item = (usize, Path)> + 'a {
        let ids = |words: &'a [u32], n: usize| words.chunks_exact(n).map(|w| target(w[0]));
        ids(self.rest, 1)
            .chain(ids(self.still, STILL))
            .chain(ids(self.rotations, 1))
            .chain(ids(self.vectors, VECTOR))
            .chain(ids(self.weights, WEIGHTS))
    }
}

/// Read every track at `time`. `rest` gets the tracks that never leave the
/// rest pose, `put` the others.
#[inline(always)]
pub(super) fn read(
    words: &[u32],
    length: f32,
    time: f32,
    mut rest: impl FnMut(usize, Path),
    mut put: impl FnMut(usize, Path, Vec4),
) {
    let block = Block::open(words).expect("validated clip");
    for &w in block.rest {
        let (node, path) = target(w);
        rest(node, path);
    }
    for w in block.still.chunks_exact(STILL) {
        let (node, path) = target(w[0]);
        put(node, path, Vec4::from_array(floats(&w[1..])));
    }
    if block.starts.is_empty() {
        return;
    }
    let at = (time * (block.steps as f32 / length)).clamp(0., block.steps as f32);
    let step = (at as usize).min(block.steps - 1);
    let f = at - step as f32;
    let segment = &block.words[block.starts[step / SEGMENT] as usize..];
    let sample = segment[0] as usize;
    let halves = block.half_words();
    let (heads, data) = segment[1..].split_at(halves.div_ceil(2));
    let mut a = step % SEGMENT * sample;
    let mut b = a + sample;
    let mut head = 0;
    for &w in block.rotations {
        let (start, size, count) = ranges(heads, head, ROTATION.0, ROTATION.1);
        let drop = half(heads, head + NARROW - 1) >> 13;
        let x = components(data, &mut a, start, size, count);
        let y = components(data, &mut b, start, size, count);
        put((w & 0xffff) as usize, Path::Rotation, Vec4::from_array(rotation(x, y, drop, f)));
        head += NARROW;
    }
    for w in block.vectors.chunks_exact(VECTOR) {
        let (start, size, count) = ranges::<3>(heads, head, &floats(&w[1..]), &floats(&w[4..]));
        let x = components(data, &mut a, start, size, count);
        let y = components(data, &mut b, start, size, count);
        let mix = |i: usize| x[i] + (y[i] - x[i]) * f;
        let (node, path) = target(w[0]);
        put(node, path, Vec4::new(mix(0), mix(1), mix(2), 0.));
        head += NARROW;
    }
    for w in block.weights.chunks_exact(WEIGHTS) {
        let (start, size, count) = ranges::<4>(heads, head, &floats(&w[1..]), &floats(&w[5..]));
        let x = components(data, &mut a, start, size, count);
        let y = components(data, &mut b, start, size, count);
        let (node, path) = target(w[0]);
        put(node, path, Vec4::from_array(std::array::from_fn(|i| x[i] + (y[i] - x[i]) * f)));
        head += WIDE;
    }
}

/// Check a block from a file. Afterwards [`read`] cannot leave it.
pub(super) fn validate(words: &[u32], length: f32) -> Result<Vec<(usize, Path)>, String> {
    let bad = || "invalid packed animation clip".to_string();
    let block = Block::open(words).ok_or_else(bad)?;
    let moving = block.half_words() > 0;
    if words[3] >> 16 != 0 || moving != (block.steps > 0) || block.steps > MAX_STEPS || moving && length <= 0. {
        return Err(bad());
    }
    let values = |words: &[u32], limit: f32| words.iter().all(|&w| f32::from_bits(w).abs() <= limit);
    let any = f32::MAX / 4.;
    for w in block.still.chunks_exact(STILL) {
        let limit = if matches!(target(w[0]).1, Path::Weights(_)) { MORPH_LIMIT } else { any };
        if !values(&w[1..], limit)
            || target(w[0]).1 == Path::Rotation && !Quat::from_array(floats(&w[1..])).is_normalized()
        {
            return Err(bad());
        }
    }
    if block.rotations.iter().any(|&w| w >> 16 != 1)
        || block.vectors.chunks_exact(VECTOR).any(|w| !matches!(w[0] >> 16, 0 | 2) || !values(&w[1..], any))
        || block.weights.chunks_exact(WEIGHTS).any(|w| w[0] >> 16 < 3 || !values(&w[1..], 2. * MORPH_LIMIT))
    {
        return Err(bad());
    }
    let halves = block.half_words();
    let parts = [block.rest, block.still, block.rotations, block.vectors, block.weights, block.starts];
    let mut next = HEAD + parts.iter().map(|v| v.len()).sum::<usize>();
    for (i, &start) in block.starts.iter().enumerate() {
        let samples = (block.steps - i * SEGMENT).min(SEGMENT) + 1;
        let segment = words.get(next..).filter(|_| start as usize == next).ok_or_else(bad)?;
        let heads = segment.get(1..1 + halves.div_ceil(2)).ok_or_else(bad)?;
        let narrow = block.rotations.len() + block.vectors.len() / VECTOR;
        let mut sum = 0;
        for t in 0..narrow {
            let count = half(heads, t * NARROW + NARROW - 1) >> 8 & 31;
            sum += count as usize * 3;
            if count > MAX_BITS as u32 {
                return Err(bad());
            }
        }
        for t in 0..block.weights.len() / WEIGHTS {
            let count = half(heads, narrow * NARROW + t * WIDE + WIDE - 1);
            sum += count as usize * 4;
            if count > MAX_BITS as u32 {
                return Err(bad());
            }
        }
        if segment[0] as usize != sum {
            return Err(bad());
        }
        next += 1 + heads.len() + (sum * samples).div_ceil(32);
    }
    if words.len() != next + 1 {
        return Err(bad());
    }
    Ok(block.targets().collect())
}

/// One moving track, sampled at every step.
#[derive(Clone, Debug)]
pub struct Moving {
    pub node: usize,
    pub path: Path,
    pub samples: Vec<[f32; 4]>,
    lo: [f32; 4],
    span: [f32; 4],
}
impl Moving {
    pub fn new(node: usize, path: Path, samples: Vec<[f32; 4]>) -> Self {
        let (mut lo, mut span) = ([-1.; 4], [2.; 4]);
        if path != Path::Rotation {
            for i in 0..4 {
                let (low, high) = bounds(samples.iter().map(|v| v[i]));
                lo[i] = low;
                span[i] = high - low;
            }
        }
        Self { node, path, samples, lo, span }
    }
    fn width(&self) -> usize {
        if matches!(self.path, Path::Weights(_)) { 4 } else { 3 }
    }
    fn order(&self) -> usize {
        match self.path {
            Path::Rotation => 0,
            Path::Translation | Path::Scale => 1,
            Path::Weights(_) => 2,
        }
    }
    /// The samples `range` with `count` bits in a component.
    pub fn quantize(&self, range: std::ops::Range<usize>, count: u8) -> Quantized {
        let source = &self.samples[range];
        let n = self.width();
        let mut drop = 0;
        let mut values = Vec::with_capacity(source.len());
        if self.path == Path::Rotation {
            // Leave out the component that stays furthest from zero.
            let least = |i: usize| source.iter().map(|q| q[i].abs()).fold(f32::MAX, f32::min);
            drop = (1..4).fold(0, |a, b| if least(b) > least(a) { b } else { a });
            for q in source {
                let sign = if q[drop] < 0. { -1. } else { 1. };
                let mut left = (0..4).filter(|&i| i != drop).map(|i| q[i] * sign);
                values.push([left.next().unwrap(), left.next().unwrap(), left.next().unwrap(), 0.]);
            }
        } else {
            values.extend_from_slice(source);
        }
        let top = ((1u32 << count) - 1) as f32;
        let mut out = Quantized { count, drop: drop as u32, start: [0; 4], width: [0; 4], codes: vec![[0; 4]; values.len()], values: vec![[0.; 4]; values.len()] };
        for i in 0..n {
            let (low, high) = bounds(values.iter().map(|v| v[i]));
            let span = self.span[i];
            if span > 0. {
                let share = |v: f32| (v - self.lo[i]) / span * 65535.;
                let at = if count == 0 { share((low + high) * 0.5).round() } else { share(low).floor() };
                out.start[i] = at.clamp(0., 65535.) as u32;
            }
            let start = self.lo[i] + span * (out.start[i] as f32 * (1. / 65535.));
            if span > 0. {
                out.width[i] = width_code((high - start) / span);
            }
            let step = span * width(out.width[i]) * SHARE[count as usize];
            for (k, v) in values.iter().enumerate() {
                if step > 0. {
                    out.codes[k][i] = ((v[i] - start) / step).round().clamp(0., top) as u32;
                }
                out.values[k][i] = start + step * out.codes[k][i] as f32;
            }
        }
        if self.path == Path::Rotation {
            for v in &mut out.values {
                let q = [v[0], v[1], v[2]];
                *v = rotation(q, q, drop as u32, 0.);
            }
        }
        out
    }
}
fn bounds(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)))
}
/// A track in one segment, and what [`read`] will return at its samples.
pub struct Quantized {
    pub values: Vec<[f32; 4]>,
    count: u8,
    drop: u32,
    start: [u32; 4],
    width: [u32; 4],
    codes: Vec<[u32; 4]>,
}

/// A clip on its way into a block.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub steps: usize,
    /// Still tracks that equal the rest pose. They are kept, because a layer
    /// treats a missing track differently from one at rest.
    pub rest: Vec<(usize, Path)>,
    pub still: Vec<(usize, Path, [f32; 4])>,
    /// Rotations first, then vectors, then weights. See [`Draft::sort`].
    pub moving: Vec<Moving>,
}
impl Draft {
    pub fn sort(&mut self) {
        self.moving.sort_by_key(|m| (m.order(), m.node, m.path));
    }
    pub fn segments(&self) -> usize {
        if self.moving.is_empty() { 0 } else { self.steps.div_ceil(SEGMENT) }
    }
    /// The samples of segment `i`, with the one it shares with the next.
    pub fn range(&self, i: usize) -> std::ops::Range<usize> {
        i * SEGMENT..((i + 1) * SEGMENT).min(self.steps) + 1
    }
    /// Write the block. `counts` holds the bits of every moving track for
    /// each segment in turn.
    pub fn write(&self, counts: &[u8]) -> Vec<u32> {
        let moving = |k| self.moving.iter().filter(|m| m.order() == k).count() as u32;
        let steps = if self.moving.is_empty() { 0 } else { self.steps as u32 };
        let mut out = vec![
            steps,
            self.rest.len() as u32 | (self.still.len() as u32) << 16,
            moving(0) | moving(1) << 16,
            moving(2),
        ];
        out.extend(self.rest.iter().map(|&(n, p)| id(n, p)));
        for (n, p, v) in &self.still {
            out.push(id(*n, *p));
            out.extend(v.map(f32::to_bits));
        }
        for m in &self.moving {
            out.push(id(m.node, m.path));
            if m.path != Path::Rotation {
                out.extend(m.lo[..m.width()].iter().chain(&m.span[..m.width()]).map(|v| v.to_bits()));
            }
        }
        let starts = out.len();
        out.resize(starts + self.segments(), 0);
        for i in 0..self.segments() {
            out[starts + i] = out.len() as u32;
            let range = self.range(i);
            let tracks: Vec<_> = self
                .moving
                .iter()
                .zip(&counts[i * self.moving.len()..])
                .map(|(m, &count)| (m.width(), m.quantize(range.clone(), count)))
                .collect();
            out.push(tracks.iter().map(|(n, q)| *n as u32 * q.count as u32).sum());
            let mut halves = vec![];
            for (n, q) in &tracks {
                halves.extend(&q.start[..*n]);
                halves.push(q.width[0] | q.width[1] << 8);
                if *n == 3 {
                    halves.push(q.width[2] | (q.count as u32) << 8 | q.drop << 13);
                } else {
                    halves.push(q.width[2] | q.width[3] << 8);
                    halves.push(q.count as u32);
                }
            }
            out.extend(halves.chunks(2).map(|h| h[0] | h.get(1).map_or(0, |v| v << 16)));
            let (mut word, mut used) = (0u64, 0u32);
            for k in 0..range.len() {
                for (n, q) in &tracks {
                    for &code in &q.codes[k][..*n] {
                        word |= (code as u64) << used;
                        used += q.count as u32;
                        if used >= 32 {
                            out.push(word as u32);
                            word >>= 32;
                            used -= 32;
                        }
                    }
                }
            }
            if used > 0 {
                out.push(word as u32);
            }
        }
        out.push(0);
        out
    }
}

impl Rig {
    /// The block of a clip, or nothing if all its tracks are exact keys.
    pub(super) fn block<'a>(&self, clip: usize, keys: Keys<'a>) -> Option<&'a [u32]> {
        let &[first, count] = self.packed.get(clip)?;
        (count > 0).then(|| &keys.packed[first as usize..][..count as usize])
    }
    /// Tracks of a clip, packed or not.
    pub fn track_count(&self, clip: usize, keys: Keys<'_>) -> usize {
        let packed = self.block(clip, keys).and_then(Block::open).map_or(0, |b| b.targets().count());
        self.clips[clip].channels.len() + packed
    }
}

#[cfg(test)]
#[path = "packed_tests.rs"]
pub(crate) mod tests;
