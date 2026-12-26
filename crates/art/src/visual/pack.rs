//! Vertices as the graphics card reads them. A group of up to 1,024 vertices
//! shares one header with the least value and the width in bits of every
//! channel, and each vertex holds only how far it is above that. A channel that
//! is the same in the whole group takes no room. Normals, colors and skin keep
//! their bytes. `shaders/packed.wgsl` in the renderer reads this format too.
//!
//! Positions lie on a grid whose step is a power of two, so a vertex that two
//! groups share decodes to the same number in both and no gap can open.
use super::ModelVertex;
use bytemuck::Zeroable;
use glam::Vec3;

/// Words in a block. Groups start at one.
pub const BLOCK: usize = 64;
/// Most vertices in a group, and the span of numbers one takes in an index.
pub const GROUP: usize = 1 << LOCAL_BITS;
pub const LOCAL_BITS: u32 = 10;
/// Triangles that share a group in a page of the hierarchy.
pub const RUN: usize = 256;
/// Blocks an index can tell apart.
pub const MOST_BLOCKS: usize = 1 << (32 - LOCAL_BITS);
const HEAD: usize = 16;
/// Steps of the grid over the largest coordinate of a model.
const POSITION_BITS: i32 = 18;
/// The most steps within a group, which can hold a large model and a small one.
const MOST_BITS: i32 = 22;
/// Steps of a texture coordinate, unless the values are too large for it.
const UV_BITS: i32 = 16;
/// Directions a tangent can have around its normal.
const TURNS: i32 = 511;
const CHANNELS: usize = 21;
/// The most bits that a vertex can take.
const BITS: usize = 3 * 24 + 2 * 24 + 4 * 8 + 4 * 8 + 10 + 4 * 16 + 3 * 8;
/// Position, texture, color, normal with its spare byte, tangent, joints and
/// weights. Skin is last, so that nothing else depends on it.
type Row = [i32; CHANNELS];
const POSITION: std::ops::Range<usize> = 0..3;
const UV: std::ops::Range<usize> = 3..5;
const COLOR: usize = 5;
const NORMAL: usize = 9;
const TANGENT: usize = 13;
const JOINT: usize = 14;
const WEIGHT: usize = 18;

/// The power of two above a number.
fn above(v: f32) -> i32 {
    ((v.to_bits() >> 23 & 255) as i32 - 126).max(-100)
}
fn step(exponent: i32) -> f32 {
    f32::from_bits(((exponent + 127) as u32) << 23)
}
fn largest<'a>(values: impl IntoIterator<Item = &'a f32>) -> f32 {
    values.into_iter().fold(0f32, |a, v| a.max(v.abs()))
}

/// Move vertices onto the grid that their groups use. Levels of a hierarchy
/// need it before they are made, since they share the vertices on their borders.
pub fn snap<'a>(streams: impl IntoIterator<Item = &'a mut [ModelVertex]>) {
    let mut streams: Vec<_> = streams.into_iter().collect();
    let most = streams.iter().map(|s| largest(s.iter().flat_map(|v| &v.pos))).fold(0., f32::max);
    let unit = step(above(most) - POSITION_BITS);
    for p in streams.iter_mut().flat_map(|s| s.iter_mut()).flat_map(|v| &mut v.pos) {
        *p = (*p / unit).round() * unit;
    }
}

/// Two directions across a normal, from which the tangent's turn counts.
fn across(normal: [i8; 4]) -> [Vec3; 2] {
    let n = Vec3::from_array([normal[0], normal[1], normal[2]].map(f32::from)).normalize_or(Vec3::Y);
    let s = if normal[2] < 0 { -1. } else { 1. };
    let a = -1. / (s + n.z);
    let b = n.x * n.y * a;
    [Vec3::new(1. + s * n.x * n.x * a, s * b, -s * n.x), Vec3::new(b, s + n.y * n.y * a, -n.y)]
}

fn row(v: &ModelVertex, position: f32, uv: f32) -> Row {
    let p = v.pos.map(|x| (x / position).round() as i32);
    let t = v.uv.map(|x| (x / uv).round() as i32);
    let way = Vec3::from_array([v.tangent[0], v.tangent[1], v.tangent[2]].map(f32::from));
    let turn = if way == Vec3::ZERO || v.tangent[3] == 0 {
        0
    } else {
        let [a, b] = across(v.normal);
        let angle = way.dot(b).atan2(way.dot(a)) / std::f32::consts::TAU;
        1 + (angle.rem_euclid(1.) * TURNS as f32).round() as i32 % TURNS * 2 + (v.tangent[3] < 0) as i32
    };
    let (c, n) = (v.color.map(i32::from), v.normal.map(|x| x as i32 + 128));
    let (j, w) = (v.joints.map(i32::from), v.weights.map(i32::from));
    [p[0], p[1], p[2], t[0], t[1], c[0], c[1], c[2], c[3], n[0], n[1], n[2], n[3], turn, j[0], j[1], j[2], j[3], w[0], w[1], w[2]]
}
fn fields<const N: usize>(v: [u32; N], size: usize) -> u32 {
    v.iter().enumerate().fold(0, |a, (k, v)| a | v << (k * size))
}

/// Append one group. `first` is the number of its first vertex in the stream.
fn group(vertices: &[ModelVertex], first: u32, rows: &mut Vec<Row>, out: &mut Vec<u32>) {
    debug_assert!((1..=GROUP).contains(&vertices.len()) && out.len() % BLOCK == 0);
    let mut position = above(largest(vertices.iter().flat_map(|v| &v.pos))) - MOST_BITS;
    let mut uv = (above(largest(vertices.iter().flat_map(|v| &v.uv))) - MOST_BITS).max(-UV_BITS);
    rows.clear();
    rows.extend(vertices.iter().map(|v| row(v, step(position), step(uv))));
    // What lies on a coarser grid takes no bits for the finer one.
    for (range, exponent) in [(POSITION, &mut position), (UV, &mut uv)] {
        let spare = rows.iter().flat_map(|r| &r[range.clone()]).fold(0, |a, v| a | v).trailing_zeros();
        if spare < 32 {
            rows.iter_mut().flat_map(|r| &mut r[range.clone()]).for_each(|v| *v >>= spare);
            *exponent += spare as i32;
        }
    }
    let low: Row = std::array::from_fn(|k| rows.iter().map(|r| r[k]).min().unwrap());
    let wide: [u32; CHANNELS] = std::array::from_fn(|k| 32 - (rows.iter().map(|r| r[k]).max().unwrap().wrapping_sub(low[k]) as u32).leading_zeros());
    let bits: u32 = wide.iter().sum();
    let start = out.len();
    let words = HEAD + (vertices.len() * bits as usize).div_ceil(32);
    out.resize(start + words.next_multiple_of(BLOCK), 0);
    let blocks = (out.len() - start) / BLOCK;
    let place = |k: usize| (low[k] as u32 & 0xff_ffff) | wide[k] << 24;
    let least = |k: usize, n: usize| std::array::from_fn::<_, 4, _>(|i| if i < n { low[k + i] as u32 } else { 0 });
    let width = |k: usize, n: usize| std::array::from_fn::<_, 4, _>(|i| if i < n { wide[k + i] } else { 0 });
    out[start..start + HEAD].copy_from_slice(&[
        first,
        place(0),
        place(1),
        place(2),
        (position + 128) as u32 | ((uv + 128) as u32) << 8 | bits << 16,
        place(3),
        place(4),
        fields(least(COLOR, 4), 8),
        fields(least(NORMAL, 4), 8),
        fields(width(COLOR, 4), 4) | fields(width(NORMAL, 4), 4) << 16,
        low[TANGENT] as u32 | wide[TANGENT] << 16,
        low[JOINT] as u32 | (low[JOINT + 1] as u32) << 16,
        low[JOINT + 2] as u32 | (low[JOINT + 3] as u32) << 16,
        fields(width(JOINT, 4), 5) | fields(width(WEIGHT, 3), 4) << 20,
        fields(least(WEIGHT, 3), 8),
        vertices.len() as u32 | (blocks as u32) << 16,
    ]);
    let mut at = (start + HEAD) * 32;
    for r in rows.iter() {
        // A channel without bits can come after the last word.
        for k in (0..CHANNELS).filter(|&k| wide[k] > 0) {
            let v = u64::from((r[k] - low[k]) as u32) << (at % 32);
            out[at / 32] |= v as u32;
            if v >> 32 != 0 {
                out[at / 32 + 1] |= (v >> 32) as u32;
            }
            at += wide[k] as usize;
        }
    }
}

/// One group's header, ready to read vertices.
pub struct Head<'a> {
    data: &'a [u32],
    /// The number of its first vertex, how many it has and the blocks it takes.
    pub first: u32,
    pub count: usize,
    pub blocks: usize,
    position: f32,
    uv: f32,
    low: Row,
    wide: [u32; CHANNELS],
    bits: usize,
}
impl<'a> Head<'a> {
    pub fn read(words: &'a [u32]) -> Option<Self> {
        let h = words.get(..HEAD)?;
        let place = |w: u32| (((w << 8) as i32) >> 8, w >> 24 & 31);
        let part = |w: u32, k: u32, size: u32| w >> (size * k) & ((1 << size) - 1);
        let mut low = [0; CHANNELS];
        let mut wide = [0; CHANNELS];
        for (k, w) in [h[1], h[2], h[3], h[5], h[6]].into_iter().enumerate() {
            (low[k], wide[k]) = place(w);
        }
        for k in 0..4 {
            let i = k as usize;
            low[COLOR + i] = part(h[7], k, 8) as i32;
            low[NORMAL + i] = part(h[8], k, 8) as i32;
            wide[COLOR + i] = part(h[9], k, 4);
            wide[NORMAL + i] = part(h[9], k + 4, 4);
            low[JOINT + i] = part(h[11 + i / 2], k % 2, 16) as i32;
            wide[JOINT + i] = part(h[13], k, 5);
            if k < 3 {
                low[WEIGHT + i] = part(h[14], k, 8) as i32;
                wide[WEIGHT + i] = h[13] >> (20 + 4 * k) & 15;
            }
        }
        (low[TANGENT], wide[TANGENT]) = ((h[10] & 0xffff) as i32, h[10] >> 16 & 15);
        let (count, blocks, bits) = ((h[15] & 0xffff) as usize, (h[15] >> 16) as usize, (h[4] >> 16) as usize);
        let exponent = [h[4] & 255, h[4] >> 8 & 255].map(|e| e as i32 - 128);
        let right = (1..=GROUP).contains(&count)
            && bits == wide.iter().sum::<u32>() as usize
            && blocks == (HEAD + (count * bits).div_ceil(32)).div_ceil(BLOCK)
            && words.len() >= blocks * BLOCK
            && exponent.iter().all(|e| (-126..=127).contains(e));
        right.then(|| Self { data: &words[..blocks * BLOCK], first: h[0], count, blocks, position: step(exponent[0]), uv: step(exponent[1]), low, wide, bits })
    }
    /// Append its vertices. Channel by channel, since most take no bits.
    pub fn unpack(&self, out: &mut Vec<ModelVertex>) {
        let mut rows = [self.low; GROUP];
        let rows = &mut rows[..self.count];
        let mut start = HEAD * 32;
        for (c, wide) in self.wide.iter().enumerate().filter(|(_, wide)| **wide > 0) {
            let mask = ((1u64 << wide) - 1) as u32;
            let mut at = start;
            for r in rows.iter_mut() {
                let pair = u64::from(self.data[at / 32]) | u64::from(self.data.get(at / 32 + 1).copied().unwrap_or(0)) << 32;
                r[c] = self.low[c].wrapping_add(((pair >> (at % 32)) as u32 & mask) as i32);
                at += self.bits;
            }
            start += *wide as usize;
        }
        out.extend(rows.iter().map(|r| self.vertex(r)));
    }
    fn vertex(&self, r: &Row) -> ModelVertex {
        static WAYS: std::sync::LazyLock<Vec<(f32, f32)>> =
            std::sync::LazyLock::new(|| (0..=TURNS).map(|t| (t as f32 / TURNS as f32 * std::f32::consts::TAU).sin_cos()).collect());
        let four = |k: usize| [r[k], r[k + 1], r[k + 2], r[k + 3]];
        let normal = four(NORMAL).map(|v| (v - 128) as i8);
        let tangent = if r[TANGENT] == 0 {
            [0; 4]
        } else {
            let [a, b] = across(normal);
            let (sin, cos) = WAYS[((r[TANGENT] - 1) >> 1) as usize & 511];
            let t = (a * cos + b * sin) * 127.;
            [t.x.round() as i8, t.y.round() as i8, t.z.round() as i8, if (r[TANGENT] - 1) & 1 != 0 { -127 } else { 127 }]
        };
        let w = &r[WEIGHT..];
        ModelVertex {
            pos: [r[0], r[1], r[2]].map(|v| v as f32 * self.position),
            normal,
            color: four(COLOR).map(|v| v as u8),
            joints: four(JOINT).map(|v| v as u16),
            uv: [r[3], r[4]].map(|v| v as f32 * self.uv),
            weights: [w[0], w[1], w[2], 255 - w[0] - w[1] - w[2]].map(|w| w as u8),
            tangent,
        }
    }
}

/// The groups of a stream, one after the other.
pub fn heads(words: &[u32]) -> impl Iterator<Item = Head<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let h = Head::read(words.get(at..)?)?;
        at += h.blocks * BLOCK;
        Some(h)
    })
}
/// The vertices of all groups. Many are shared among the processors, where there are any.
pub fn unpacked(words: &[u32]) -> Vec<ModelVertex> {
    const AT_ONCE: usize = 8;
    let count = heads(words).map(|h| h.count).sum();
    if crate::work::threads(count / (AT_ONCE * GROUP)) < 2 {
        // In one piece. Growing it group by group costs many threads at once dearly.
        let mut out = Vec::with_capacity(count);
        heads(words).for_each(|h| h.unpack(&mut out));
        return out;
    }
    let mut out = vec![ModelVertex::zeroed(); count];
    let (mut words, mut places, mut items) = (words, &mut out[..], vec![]);
    while !words.is_empty() {
        let (length, count) = heads(words).take(AT_ONCE).fold((0, 0), |sum, h| (sum.0 + h.blocks * BLOCK, sum.1 + h.count));
        if count == 0 {
            break;
        }
        let (some, after) = words.split_at(length);
        let (place, left) = std::mem::take(&mut places).split_at_mut(count);
        (words, places) = (after, left);
        items.push((some, place));
    }
    crate::work::each(items.into_iter(), |(words, place)| {
        let mut own = Vec::with_capacity(place.len());
        heads(words).for_each(|h| h.unpack(&mut own));
        place.copy_from_slice(&own);
    });
    out
}
/// The block at which each group starts.
pub fn starts(words: &[u32]) -> Vec<u32> {
    heads(words)
        .scan(0, |at, h| {
            let start = *at;
            *at += h.blocks as u32;
            Some(start)
        })
        .collect()
}
/// Blocks that a number of vertices never exceeds, for a stream that was
/// written before vertices were packed.
pub fn most_blocks(vertices: usize) -> usize {
    // Every channel at its widest.
    let words = |n: usize| (HEAD + (n * BITS).div_ceil(32)).div_ceil(BLOCK);
    vertices / GROUP * words(GROUP) + if vertices % GROUP > 0 { words(vertices % GROUP) } else { 0 }
}

/// Pack vertices in their order, `GROUP` at a time.
pub fn vertices(vertices: &[ModelVertex]) -> Vec<u32> {
    let (mut out, mut rows) = (vec![], vec![]);
    for (k, part) in vertices.chunks(GROUP).enumerate() {
        group(part, (k * GROUP) as u32, &mut rows, &mut out);
    }
    out
}
/// What packing a page needs on the way. A thread keeps it from page to page: with a new one for
/// each, 24 threads on Windows waited for memory until they were half as fast as one alone.
#[derive(Default)]
struct Bench {
    rows: Vec<Row>,
    /// Place of each vertex in its group, or MAX.
    place: Vec<u32>,
    used: Vec<u32>,
    words: Vec<u32>,
    all: Vec<ModelVertex>,
}
/// Pack a page of the hierarchy. Every `RUN` triangles get a group of their
/// own, so that a triangle needs one word. Returns the groups, those words,
/// and the vertices and indices in their new order.
pub fn page(source: &[ModelVertex], indices: &[u32]) -> (Vec<u32>, Vec<u32>, Vec<ModelVertex>, Vec<u32>) {
    thread_local!(static BENCH: std::cell::RefCell<Bench> = Default::default());
    BENCH.with_borrow_mut(|bench| page_on(bench, source, indices))
}
fn page_on(bench: &mut Bench, source: &[ModelVertex], indices: &[u32]) -> (Vec<u32>, Vec<u32>, Vec<ModelVertex>, Vec<u32>) {
    let Bench { rows, place, used, words, all } = bench;
    let (mut triangles, mut order) = (Vec::with_capacity(indices.len() / 3), Vec::with_capacity(indices.len()));
    (words.clear(), all.clear(), place.clear());
    place.resize(source.len(), u32::MAX);
    for run in indices.chunks(RUN * 3) {
        used.clear();
        for t in run.chunks_exact(3) {
            let mut word = 0;
            for (k, &i) in t.iter().enumerate() {
                let local = &mut place[i as usize];
                if *local == u32::MAX {
                    *local = used.len() as u32;
                    used.push(i);
                }
                word |= *local << (k as u32 * LOCAL_BITS);
                order.push(all.len() as u32 + *local);
            }
            triangles.push(word);
        }
        let first = all.len();
        all.extend(used.iter().map(|&i| source[i as usize]));
        group(&all[first..], first as u32, rows, words);
        for &i in used.iter() {
            place[i as usize] = u32::MAX;
        }
    }
    (words.clone(), triangles, all.clone(), order)
}
/// Words that a page's triangles take on the graphics card: one for each,
/// after one for the group of every `RUN` of them.
pub fn page_words(triangles: usize) -> usize {
    triangles + triangles.div_ceil(RUN)
}
/// The most blocks that a page with these indices can take.
pub fn most_page_blocks(indices: usize) -> usize {
    (indices * BITS).div_ceil(BLOCK * 32) + 2 * indices.div_ceil(RUN * 3)
}
/// The first words of a page's triangles on the graphics card, whose groups
/// start at `base`: the block of every run, last first.
pub fn run_heads(starts: &[u32], base: u32) -> Vec<u32> {
    starts.iter().rev().map(|at| base + at).collect()
}
/// Plain indices as the graphics card takes them: the first block of the
/// vertex group, then the vertex in it. The groups start at `base`.
pub fn card_indices(starts: &[u32], indices: &[u32], base: u32) -> Vec<u32> {
    indices.iter().map(|&i| (base + starts[i as usize >> LOCAL_BITS]) << LOCAL_BITS | i & (GROUP as u32 - 1)).collect()
}
/// Vertices and plain indices as the graphics card takes them, on their own.
pub fn card(source: &[ModelVertex], indices: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let words = vertices(source);
    let indices = card_indices(&starts(&words), indices, 0);
    (words, indices)
}
/// The indices of a packed page.
pub fn page_indices(words: &[u32], triangles: &[u32]) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(triangles.len() * 3);
    let mut groups = heads(words);
    for run in triangles.chunks(RUN) {
        let h = groups.next()?;
        for &t in run {
            for k in 0..3 {
                let local = t >> (k * LOCAL_BITS) & (GROUP as u32 - 1);
                if local as usize >= h.count {
                    return None;
                }
                out.push(h.first + local);
            }
        }
    }
    groups.next().is_none().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Key, Stream};
    use glam::Vec2;

    fn cloud(n: usize) -> Vec<ModelVertex> {
        let mut state = 7u32;
        let mut dice = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 / (1 << 24) as f32
        };
        (0..n)
            .map(|i| {
                let n = Vec3::from_array(std::array::from_fn(|_| dice() * 2. - 1.)).normalize_or(Vec3::Y);
                let t = n.any_orthonormal_vector();
                let mut v = ModelVertex::new(Vec3::new(dice() * 40. - 7., dice() * 9., dice() * -31.), n, Vec2::new(dice() * 3., dice() - 0.5));
                v.color = std::array::from_fn(|_| (dice() * 255.) as u8);
                v.normal[3] = (dice() * 250. - 125.) as i8;
                v.tangent = [t.x, t.y, t.z, if i % 3 == 0 { -1. } else { 1. }].map(|x| (x * 127f32).round() as i8);
                v.joints = [i as u16, 300, 2, 65_535];
                v.weights = [100, 80, 50, 25];
                v
            })
            .collect()
    }
    fn same(a: &ModelVertex, b: &ModelVertex) {
        let close = |x: [f32; 3], y: [f32; 3], limit: f32| assert!((Vec3::from(x) - Vec3::from(y)).length() < limit, "{x:?} {y:?}");
        close(a.pos, b.pos, 40. / (1 << 18) as f32 * 2.);
        let unit = |v: [i8; 4]| Vec3::from_array([v[0], v[1], v[2]].map(f32::from)).normalize_or_zero().to_array();
        close(unit(a.tangent), unit(b.tangent), 0.03);
        assert!((Vec2::from(a.uv) - Vec2::from(b.uv)).length() < 2e-5);
        assert_eq!((a.normal, a.color, a.joints, a.weights, a.tangent[3].signum()), (b.normal, b.color, b.joints, b.weights, b.tangent[3].signum()));
    }

    fn whole(words: &[u32]) -> Vec<ModelVertex> {
        let mut out = vec![];
        heads(words).for_each(|h| h.unpack(&mut out));
        out
    }

    #[test]
    fn a_page_that_claims_more_vertices_than_it_holds_is_refused() {
        let mut page = Stream { vertices: cloud(300), indices: (0..300).collect(), ..Default::default() };
        page.pack_page();
        let mut bytes = vec![];
        page.write(&mut bytes);
        assert_eq!(Stream::read(&bytes).unwrap().vertices.len(), page.vertices.len());
        let change = |word: usize, to: u32| {
            let mut bytes = bytes.clone();
            bytes[4 * word..][..4].copy_from_slice(&to.to_le_bytes());
            Stream::read(&bytes).err().unwrap()
        };
        // Room for so many would end the program. The groups that are there are counted first.
        assert_eq!(change(1, super::super::ADDRESS_LIMIT as u32), "incomplete vertex groups");
        assert_eq!(change(1, page.vertices.len() as u32 + 1), "incomplete vertex groups");
        // The blocks have to be there as well.
        assert_eq!(change(4, MOST_BLOCKS as u32), "truncated model stream");
    }
    #[test]
    fn a_vertex_comes_back_as_it_went_in() {
        let all = cloud(2_500);
        let words = vertices(&all);
        assert!(words.len() % BLOCK == 0 && words.len() / BLOCK <= most_blocks(all.len()));
        let back = whole(&words);
        assert_eq!(back.len(), all.len());
        all.iter().zip(&back).for_each(|(a, b)| same(a, b));
        assert_eq!(heads(&words).map(|h| h.first).collect::<Vec<_>>(), [0, 1024, 2048]);
        // What came out of the format goes through it unchanged.
        let again = whole(&vertices(&back));
        assert!(back.iter().zip(&again).all(|(a, b)| a.pos == b.pos && a.uv == b.uv && a.color == b.color));
    }

    #[test]
    fn a_snapped_vertex_is_the_same_number_in_every_group() {
        let mut all = cloud(3_000);
        snap([&mut all[..]]);
        // Small groups far from the largest coordinate pick a finer grid.
        for part in all.chunks(7) {
            assert!(part.iter().zip(whole(&vertices(part))).all(|(v, back)| back.pos == v.pos));
        }
    }

    #[test]
    fn a_flat_wall_takes_a_fraction_of_its_room() {
        let mut wall: Vec<_> = (0..1024)
            .map(|i| {
                let mut v = ModelVertex::new(Vec3::new((i % 32) as f32 * 0.13, (i / 32) as f32 * 0.11, 12.), Vec3::Z, Vec2::new(0., 2.5));
                v.color = [120 + (i % 9) as u8, 90, 80, 255];
                v
            })
            .collect();
        snap([&mut wall[..]]);
        let bytes = vertices(&wall).len() * 4;
        assert!(bytes < 1024 * 6, "{bytes}");
    }

    #[test]
    fn a_page_keeps_its_triangles() {
        let all = cloud(900);
        let indices: Vec<u32> = (0..3 * 700).map(|i| (i * 7919 % 900) as u32).collect();
        let (words, triangles, moved, order) = page(&all, &indices);
        assert_eq!((triangles.len(), order.len()), (700, indices.len()));
        assert!(order.iter().zip(&indices).all(|(&a, &b)| bytemuck::bytes_of(&moved[a as usize]) == bytemuck::bytes_of(&all[b as usize])));
        assert_eq!(page_indices(&words, &triangles).unwrap(), order);
        assert_eq!(heads(&words).count(), 3);
    }

    #[test]
    fn packed_streams_survive_the_disk() {
        let mut fixed = Stream { vertices: cloud(1_500), indices: (0..1_500).rev().collect(), ..Default::default() };
        fixed.keys = vec![Key::default(); 3];
        let mut page = Stream { vertices: fixed.vertices.clone(), indices: fixed.indices.clone(), keys: fixed.keys.clone(), ..Default::default() };
        let plain = fixed.byte_len();
        fixed.pack();
        page.pack_page();
        for s in [&fixed, &page] {
            let mut bytes = vec![];
            s.write(&mut bytes);
            assert_eq!(bytes.len(), s.byte_len());
            assert!(bytes.len() < plain);
            let back = Stream::read(&bytes).unwrap();
            assert_eq!((&back.groups, &back.triangles, &back.indices), (&s.groups, &s.triangles, &s.indices));
            assert_eq!(bytemuck::cast_slice::<_, u8>(&back.vertices), bytemuck::cast_slice::<_, u8>(&s.vertices));
            assert_eq!(back.keys.len(), 3);
            // Neither a missing group nor a triangle past its group gets in.
            let mut bad = bytes.clone();
            bad[24..28].copy_from_slice(&9u32.to_le_bytes());
            assert!(Stream::read(&bad).is_err());
        }
        let mut bytes = vec![];
        page.triangles[0] |= (GROUP as u32 - 1) << LOCAL_BITS;
        page.write(&mut bytes);
        assert!(Stream::read(&bytes).is_err());
    }

    #[test]
    fn a_group_can_fill_its_last_block_to_the_end() {
        // 48 records of 32 bits after a header of 16 words, skin without bits.
        let source = (0..48u8)
            .map(|k| {
                let mut v = ModelVertex::new(Vec3::X * f32::from(k), Vec3::Y, Vec2::ZERO);
                v.color = [k % 2 * 255, k / 2 % 2 * 255, k / 4 % 2 * 255, k % 4];
                v
            })
            .collect::<Vec<_>>();
        let words = vertices(&source);
        assert_eq!((words.len(), words[4] >> 16), (BLOCK, 32));
        assert!(bytemuck::cast_slice::<_, u8>(&whole(&words)) == bytemuck::cast_slice::<_, u8>(&source));
    }
    #[test]
    fn damaged_groups_are_refused() {
        let words = vertices(&cloud(40));
        assert!(Head::read(&words[..words.len() - 1]).is_none());
        for at in [4, 9, 13, 15] {
            let mut bad = words.clone();
            bad[at] ^= 0x0101_0101;
            assert!(Head::read(&bad).is_none(), "{at}");
        }
        assert!(Head::read(&vec![0; 64]).is_none());
    }
}
