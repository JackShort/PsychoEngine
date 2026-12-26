//! What stays loaded of a scene, in several files.
//!
//! `foundation.mesh` has the fixed scenery and the small models. Each large model has a file of its
//! own, named by its contents, so that a change to one model leaves the files of all others as they
//! are. A reader puts the files one after the other, `foundation.mesh` first and the rest in the
//! order of their names, and `Geometry::decode_for` makes the same geometry of them as if it had
//! been one file.
//!
//! A large model begins and ends on a border of a vertex group. Its packed groups are then the same
//! wherever it lies among the others, apart from the number of their first vertex.
use super::{Geometry, Page};
use crate::trace::Coarse;
use crate::visual::{Key, ModelVertex, MorphDelta, Stream, pack};
use bytemuck::Zeroable;
use pack::{BLOCK, GROUP};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The least geometry, in bytes, for which a model gets a file of its own. A small scene has none.
/// Up to a group of vertices is spent on the borders, a few hundredths of a model of this size.
pub const LARGE: usize = 256 << 10;
/// Before the digest in the name of a file with one model.
pub const PREFIX: &str = "foundation-";

/// Places in the lists of a stream: vertices, indices, keys, packed clips, blend shapes and
/// triangles for rays.
pub type Place = [u32; 6];

/// One more file of the foundation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub bytes: usize,
    /// The sources of the models in it, and where each begins in the whole. More than one if they
    /// have the same contents.
    pub models: Vec<String>,
    pub at: Vec<Place>,
}

/// What one large model has in the stream of all.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Share {
    pub slot: u32,
    pub from: Place,
    pub to: Place,
}
impl Share {
    fn range(&self, list: usize) -> Range<usize> {
        self.from[list] as usize..self.to[list] as usize
    }
}

/// The shares with their triangles for rays. The cook makes those last, for all models in the order
/// of their slots, which both lists here have. A model can have none, as rays then see it as it is
/// drawn. Its place is still behind those of all models before it. Any further to the front, and a
/// reader takes the triangles of these for ones that come after it, and moves their numbers too far.
pub fn with_rays(shares: &[Share], coarse: &[Coarse]) -> Vec<Share> {
    let (mut end, mut models) = (0, coarse.iter().peekable());
    let mut before = |slot: u32| {
        while let Some(c) = models.next_if(|c| c.slot < slot) {
            end = c.pieces.iter().filter(|p| p[1] > 0).map(|p| p[0] + p[1]).max().unwrap_or(end);
        }
        end
    };
    let place = |share: &Share| {
        let mut share = *share;
        (share.from[5], share.to[5]) = (before(share.slot), before(share.slot + 1));
        share
    };
    shares.iter().map(place).collect()
}
/// Bytes of packed geometry, about.
pub fn weight(stream: &Stream) -> usize {
    stream.vertices.len() * 16 + stream.indices.len() * 4
}
/// Repeat the last vertex up to the border of a group.
pub fn pad(stream: &mut Stream) {
    if let Some(&last) = stream.vertices.last() {
        stream.vertices.resize(stream.vertices.len().next_multiple_of(GROUP), last);
    }
}

/// Every element of `list` that no range takes.
fn left<T: Copy>(list: &[T], taken: impl Iterator<Item = Range<usize>>) -> Vec<T> {
    let (mut out, mut at) = (vec![], 0);
    for r in taken {
        out.extend_from_slice(&list[at..r.start]);
        at = r.end;
    }
    out.extend_from_slice(&list[at..]);
    out
}
fn renumber(groups: &mut [u32], to: impl Fn(u32) -> u32) {
    let mut at = 0;
    while at < groups.len() {
        let blocks = pack::Head::read(&groups[at..]).expect("groups were packed here or read before").blocks;
        groups[at] = to(groups[at]);
        at += blocks * BLOCK;
    }
}

/// Take the models of `shares`, which are in the order of the stream, out of it.
fn split(whole: &Stream, shares: &[Share]) -> (Stream, Vec<Stream>) {
    let starts = pack::starts(&whole.groups);
    let word = |vertex: usize| starts.get(vertex.div_ceil(GROUP)).map_or(whole.groups.len(), |&b| b as usize * BLOCK);
    let words = |s: &Share| word(s.range(0).start)..word(s.range(0).end);
    let parts = shares
        .iter()
        .map(|s| {
            let base = s.from[0];
            let relative = |list: &[u32]| list.iter().map(|i| i - base).collect::<Vec<_>>();
            let mut groups = whole.groups[words(s)].to_vec();
            renumber(&mut groups, |first| first - base);
            Stream {
                vertices: whole.vertices[s.range(0)].to_vec(),
                indices: relative(&whole.indices[s.range(1)]),
                keys: whole.keys[s.range(2)].to_vec(),
                packed: whole.packed[s.range(3)].to_vec(),
                deltas: whole.deltas[s.range(4)].to_vec(),
                traced: relative(&whole.traced[s.range(5)]),
                groups,
                ..Default::default()
            }
        })
        .collect();
    let taken = |list| shares.iter().map(move |s: &Share| s.range(list));
    // What is left numbers its own vertices, so it does not change with a model before it either.
    let own = |i: u32| i - shares.iter().take_while(|s| s.from[0] <= i).map(|s| s.to[0] - s.from[0]).sum::<u32>();
    let mut rest = Stream {
        vertices: left(&whole.vertices, taken(0)),
        indices: left(&whole.indices, taken(1)),
        keys: left(&whole.keys, taken(2)),
        packed: left(&whole.packed, taken(3)),
        deltas: left(&whole.deltas, taken(4)),
        traced: left(&whole.traced, taken(5)),
        groups: left(&whole.groups, shares.iter().map(words)),
        ..Default::default()
    };
    rest.indices.iter_mut().chain(&mut rest.traced).for_each(|i| *i = own(*i));
    renumber(&mut rest.groups, own);
    (rest, parts)
}

/// Puts the parts back between the rest, in the order of the stream. The vertices stay packed until
/// all is there, so that no model takes the room of its vertices twice.
struct Join {
    out: Stream,
    rest: Stream,
    /// Where each group of the rest starts, in blocks.
    starts: Vec<u32>,
    /// The lengths of the rest, how much of it is in `out`, and how long the lists of `out` are.
    all: [usize; 6],
    used: [usize; 6],
    have: [usize; 6],
}
/// The numbers of `list`, moved by `by`.
fn moved(list: &[u32], by: u32) -> impl Iterator<Item = u32> + '_ {
    list.iter().map(move |i| i.wrapping_add(by))
}
/// The lengths of the lists of a stream that is still packed.
fn lengths(s: &Stream) -> [usize; 6] {
    let vertices = pack::heads(&s.groups).map(|h| h.count).sum();
    [vertices, s.indices.len(), s.keys.len(), s.packed.len(), s.deltas.len(), s.traced.len()]
}
/// The same out of the bytes of a file, without reading the lists, and the blocks of its groups.
fn lengths_in(file: &[u8]) -> Option<([usize; 6], usize)> {
    let word = |at: u64| Some(u64::from(u32::from_le_bytes(file.get(usize::try_from(at).ok()?..)?.get(..4)?.try_into().ok()?)));
    let [vertices, indices, keys, blocks, triangles] = [word(4)?, word(8)?, word(12)?, word(16)?, word(20)?];
    let mut at = 24 + (blocks * BLOCK as u64 + if triangles == 0 { indices } else { triangles }) * 4 + keys * size_of::<Key>() as u64;
    let packed = word(at)?;
    at += 4 + packed * 4;
    let deltas = word(at)?;
    at += 4 + deltas * size_of::<MorphDelta>() as u64;
    let traced = if at == file.len() as u64 { 0 } else { word(at + 4)? };
    let end = at + if traced == 0 { 0 } else { 8 + traced * 4 };
    (end == file.len() as u64).then_some(([vertices, indices, keys, packed, deltas, traced].map(|n| n as usize), blocks as usize))
}
impl Join {
    /// `counts` are the lengths of the whole, and `blocks` what its groups take.
    fn new(rest: Stream, counts: [usize; 6], blocks: usize) -> Self {
        let mut out = Stream::default();
        // In one piece, or a browser keeps the room of every step on the way.
        out.indices.reserve_exact(counts[1]);
        out.keys.reserve_exact(counts[2]);
        out.packed.reserve_exact(counts[3]);
        out.deltas.reserve_exact(counts[4]);
        out.traced.reserve_exact(counts[5]);
        out.groups.reserve_exact(blocks * BLOCK);
        Self { out, starts: pack::starts(&rest.groups), all: lengths(&rest), rest, used: [0; 6], have: [0; 6] }
    }
    /// The rest up to the element `to` of each of its lists. Its models have only their own
    /// vertices, so everything up to here moves by the parts so far.
    fn rest_to(&mut self, to: [usize; 6]) -> Option<()> {
        let (rest, from) = (&self.rest, self.used);
        if (0..6).any(|k| to[k] < from[k] || to[k] > self.all[k]) {
            return None;
        }
        let by = (self.have[0] - from[0]) as u32;
        self.out.indices.extend(moved(&rest.indices[from[1]..to[1]], by));
        self.out.keys.extend_from_slice(&rest.keys[from[2]..to[2]]);
        self.out.packed.extend_from_slice(&rest.packed[from[3]..to[3]]);
        self.out.deltas.extend_from_slice(&rest.deltas[from[4]..to[4]]);
        self.out.traced.extend(moved(&rest.traced[from[5]..to[5]], by));
        let word = |vertex: usize| self.starts.get(vertex.div_ceil(GROUP)).map_or(rest.groups.len(), |&b| b as usize * BLOCK);
        let start = self.out.groups.len();
        self.out.groups.extend_from_slice(rest.groups.get(word(from[0])..word(to[0]))?);
        renumber(&mut self.out.groups[start..], |first| first.wrapping_add(by));
        for k in 0..6 {
            self.have[k] += to[k] - from[k];
        }
        self.used = to;
        Some(())
    }
    /// None if the part does not fit there.
    fn part(&mut self, at: Place, part: &Stream) -> Option<()> {
        let own = lengths(part);
        if !(at[0] as usize).is_multiple_of(GROUP) || own[0] == 0 || !own[0].is_multiple_of(GROUP) {
            return None;
        }
        let mut to = self.used;
        for k in 0..6 {
            to[k] += (at[k] as usize).checked_sub(self.have[k])?;
        }
        self.rest_to(to)?;
        let out = &mut self.out;
        out.indices.extend(moved(&part.indices, at[0]));
        out.keys.extend_from_slice(&part.keys);
        out.packed.extend_from_slice(&part.packed);
        out.deltas.extend_from_slice(&part.deltas);
        out.traced.extend(moved(&part.traced, at[0]));
        let start = out.groups.len();
        out.groups.extend_from_slice(&part.groups);
        renumber(&mut out.groups[start..], |first| first.wrapping_add(at[0]));
        for k in 0..6 {
            self.have[k] += own[k];
        }
        Some(())
    }
    fn end(mut self) -> Option<Stream> {
        self.rest_to(self.all)?;
        drop(self.rest);
        unpack(&mut self.out, self.have[0]);
        Some(self.out)
    }
}
/// The vertices of all groups, on all processors where there are threads.
fn unpack(stream: &mut Stream, count: usize) {
    if crate::work::threads(count) < 2 {
        stream.vertices.reserve_exact(count);
        pack::heads(&stream.groups).for_each(|h| h.unpack(&mut stream.vertices));
        return;
    }
    const AT_ONCE: usize = 64;
    let mut vertices = vec![ModelVertex::zeroed(); count];
    let (mut words, mut places, mut items) = (&stream.groups[..], &mut vertices[..], vec![]);
    while !words.is_empty() {
        let (length, count) = pack::heads(words).take(AT_ONCE).fold((0, 0), |sum, h| (sum.0 + h.blocks * BLOCK, sum.1 + h.count));
        let (some, after) = words.split_at(length);
        let (place, left) = std::mem::take(&mut places).split_at_mut(count);
        (words, places) = (after, left);
        items.push((some, place));
    }
    crate::work::each(items.into_iter(), |(words, place)| {
        let mut own = Vec::with_capacity(place.len());
        pack::heads(words).for_each(|h| h.unpack(&mut own));
        place.copy_from_slice(&own);
    });
    stream.vertices = vertices;
}

impl Geometry {
    /// Like `encode` for the foundation, with a file for each large model.
    pub fn encode_foundation(mut self, shares: &[Share], source: impl Fn(u32) -> String) -> (Page, Vec<u8>, Vec<Vec<u8>>) {
        let mut shares = shares.iter().filter(|s| s.to[0] > s.from[0] && s.to[1] > s.from[1]).copied().collect::<Vec<_>>();
        // Clips of models that have no geometry here need some of it beside them.
        let first = |list: usize| shares.iter().map(|s| s.range(list).len()).sum::<usize>();
        if first(0) == self.visuals.vertices.len() && (first(2) != self.visuals.keys.len() || first(3) != self.visuals.packed.len() || first(5) != self.visuals.traced.len()) {
            shares.pop();
        }
        if shares.is_empty() || self.visuals.groups.is_empty() {
            let (page, bytes) = self.encode(0, "foundation", 0);
            return (page, bytes, vec![]);
        }
        let counts = [self.visuals.vertices.len(), self.visuals.indices.len(), self.visuals.blocks()].map(|n| n as u32);
        let (rest, parts) = split(&self.visuals, &shares);
        self.visuals = rest;
        let (mut page, bytes) = self.encode(0, "foundation", 0);
        [page.visual_vertices, page.visual_indices, page.visual_blocks] = counts;
        let made = crate::work::spread(&parts, |p| p.byte_len(), |p| {
            let mut out = Vec::with_capacity(p.byte_len());
            p.write(&mut out);
            (format!("{PREFIX}{}", &world::digest(&out)[..32]), out)
        });
        let mut files = std::collections::BTreeMap::<String, (Part, Vec<u8>)>::new();
        for ((name, data), share) in made.into_iter().zip(&shares) {
            let (part, _) = files.entry(name.clone()).or_insert_with(|| (Part { name, bytes: data.len(), ..Default::default() }, data));
            part.models.push(source(share.slot));
            part.at.push(share.from);
        }
        let (parts, files) = files.into_values().unzip();
        page.parts = parts;
        (page, bytes, files)
    }
    /// The bytes of its header and of the fixed scenery, before the models.
    pub fn fixed_bytes(file: &[u8]) -> Option<usize> {
        let n = |k: usize| Some(u32::from_le_bytes(file.get(k * 4..k * 4 + 4)?.try_into().ok()?) as usize);
        let end = n(2)?.checked_mul(super::VERTEX_BYTES)?.checked_add(n(3)?.checked_mul(4)?)?;
        let end = end.checked_add(n(4)?.checked_mul(size_of::<super::Cluster>())?)?.checked_add(20)?;
        (n(0)? == super::MAGIC as usize && end <= file.len()).then_some(end)
    }
}
/// Put the parts of a page back between the rest. `files` has them one after the other.
pub(super) fn whole(page: &Page, rest: &[u8], files: &[u8], native: bool) -> Result<Stream, String> {
    let rest = Stream::packed_for(rest, native)?;
    if rest.groups.is_empty() != rest.indices.is_empty() {
        return Err("the foundation has files of models, but its own are not packed".into());
    }
    let mut items = vec![];
    // A file counts once for each place that it has in the whole.
    let (mut all, mut blocks) = (lengths(&rest), rest.blocks());
    let mut files = files;
    for part in &page.parts {
        let (file, after) = files.split_at_checked(part.bytes).ok_or_else(|| fault(part))?;
        let (own, own_blocks) = lengths_in(file).ok_or_else(|| fault(part))?;
        for at in &part.at {
            all = std::array::from_fn(|k| all[k].saturating_add(own[k]));
            blocks = blocks.saturating_add(own_blocks);
            items.push((*at, part, file));
        }
        files = after;
    }
    if [page.visual_vertices, page.visual_indices, page.visual_blocks].map(|n| n as usize) != [all[0], all[1], blocks] {
        return Err("the files of the foundation do not have the geometry that it lists".into());
    }
    items.sort_by_key(|item| item.0);
    let read = |(_, part, file): &(Place, &Part, &[u8])| {
        let named = part.name.strip_prefix(PREFIX).is_some_and(|d| d.len() == 32 && world::digest(file).starts_with(d));
        if !named { Err(fault(part)) } else { Stream::packed_for(file, native).map_err(|e| format!("{}: {e}", fault(part))) }
    };
    let mut join = Join::new(rest, all, blocks);
    // Only a few are there twice at a time, once as a part and once in the whole.
    for some in items.chunks(crate::work::threads(items.len()).max(1)) {
        for (stream, (at, part, _)) in crate::work::spread(some, |item| item.2.len(), read).into_iter().zip(some) {
            join.part(*at, &stream?).ok_or_else(|| fault(part))?;
        }
    }
    let out = join.end().ok_or("the files of the foundation do not fit together")?;
    out.validate_for(native)?;
    Ok(out)
}
fn fault(part: &Part) -> String {
    format!("invalid geometry of {} in {}.mesh", part.models.join(", "), part.name)
}
#[cfg(test)]
mod tests;
