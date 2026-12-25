//! Levels that stand unpacked beside the outputs of the cuts. A placement far
//! away draws one whole level frame after frame, and so do all its copies. So
//! the triangles of such a level are unpacked once, into the front of every
//! output, and all that draw it start there. A level that found no room, or
//! whose turn has not come, is unpacked into the shared output for each
//! placement, as nodes are.
//!
//! The corners name the vertices of the level's page, so a level stays only
//! while its page does. For the card each level is one more entry behind the
//! addresses of the pages: where it starts, and whether it is there. It marks
//! those that it draws like pages, too.
use super::*;

/// Indices that may be unpacked in one frame.
const RATION: usize = 3 << 20;
/// Indices that one workgroup unpacks, whole triangles. As UNPACKED in
/// refinement.wgsl.
const TASK: usize = 3072;
/// Observed frames after which a level that nothing drew gives way to others.
const HOLD: u64 = 90;

struct Level {
    page: u32,
    /// Where it starts in the foundation, or 0 when it is all of a page.
    first: u32,
    count: u32,
    /// Its indices of triangles whose back never shows, at the front.
    closed: u32,
    /// Whether joints move it.
    skinned: bool,
    at: Option<u32>,
}

pub(super) struct Kept {
    /// Entries of pages before those of levels.
    pages: usize,
    levels: Vec<Level>,
    /// The first level of each group.
    starts: Vec<u32>,
    /// The levels that are all of a page.
    of: BTreeMap<u32, usize>,
    /// Indices in front of every output.
    pub room: usize,
    /// First and count of what nobody has.
    gaps: BTreeMap<u32, u32>,
    /// What the card has yet to unpack, a workgroup each. The level, and where
    /// that starts and goes, which of its indices, and how many. The highest bit
    /// tells triangles of a page from plain indices.
    tasks: RefCell<Vec<(usize, [u32; 4])>>,
    unpack: w::ComputePipeline,
}
impl Kept {
    /// `most` is what may lie in front of an output.
    pub fn new(d: &Device, module: &w::ShaderModule, groups: &[Group], used: &BTreeSet<usize>, pages: usize, most: usize) -> Self {
        let (mut levels, mut of) = (vec![], BTreeMap::new());
        let starts = (0..groups.len())
            .map(|i| {
                let start = levels.len() as u32;
                for a in groups[i].apex.iter().take(MAX_APEX).filter(|_| used.contains(&i)) {
                    if a.page != 0 {
                        of.insert(a.page, levels.len());
                    }
                    levels.push(Level { page: a.page, first: a.first, count: a.count, closed: a.closed, skinned: !groups[i].bones.is_empty(), at: None });
                }
                start
            })
            .collect();
        // A binding may start at every 64th index.
        let room = levels.iter().map(|l| l.count as usize).sum::<usize>().next_multiple_of(64).min(most / 64 * 64);
        let gaps = BTreeMap::from_iter((room > 0).then_some((0, room as u32)));
        Self { pages, levels, starts, of, room, gaps, tasks: Default::default(), unpack: cs(d, module, "unpack_levels") }
    }
    /// Entries behind those of the pages.
    pub fn len(&self) -> usize {
        self.levels.len()
    }
    /// The level that is all of a page.
    pub fn level(&self, page: u32) -> Option<usize> {
        self.of.get(&page).copied()
    }
    /// What tells a level apart into clumps: whether joints move it, and its
    /// indices of triangles whose back never shows.
    pub fn tells(&self, level: usize) -> (bool, u32) {
        (self.levels[level].skinned, self.levels[level].closed)
    }
    /// The levels in the foundation, their indices there and what `tells` has.
    pub fn founded(&self) -> Vec<(usize, std::ops::Range<usize>, (bool, u32))> {
        let own = self.levels.iter().enumerate().filter(|(_, l)| l.page == 0);
        own.map(|(k, l)| (k, l.first as usize..(l.first + l.count) as usize, self.tells(k))).collect()
    }
    /// The first level of each level's group.
    pub fn heads(&self) -> Vec<u32> {
        let mut heads = vec![0; self.levels.len()];
        for (k, &start) in self.starts.iter().enumerate() {
            let end = self.starts.get(k + 1).map_or(heads.len(), |&n| n as usize);
            heads[start as usize..end].fill(start);
        }
        heads
    }
    /// The entry of a group's first level.
    pub fn entry(&self, group: usize) -> u32 {
        self.pages as u32 + self.starts.get(group).copied().unwrap_or(0)
    }
    /// How many levels stand there, and their indices.
    pub fn held(&self) -> (usize, usize) {
        self.levels.iter().filter(|l| l.at.is_some()).fold((0, 0), |(n, sum), l| (n + 1, sum + l.count as usize))
    }
    fn tell(&self, q: &Queue, addresses: &Buffer, level: usize) {
        let at = self.levels[level].at;
        q.write_buffer(addresses, (self.pages + level) as u64 * 8, bytemuck::cast_slice(&[at.unwrap_or(0), u32::from(at.is_some())]));
    }
    fn release(&mut self, q: &Queue, addresses: &Buffer, level: usize) {
        let l = &mut self.levels[level];
        let Some(mut at) = l.at.take() else { return };
        let mut count = l.count;
        self.tasks.get_mut().retain(|t| t.0 != level);
        if let Some((&before, &n)) = self.gaps.range(..at).next_back().filter(|(f, n)| *f + *n == at) {
            self.gaps.remove(&before);
            (at, count) = (before, count + n);
        }
        if let Some(n) = self.gaps.remove(&(at + count)) {
            count += n;
        }
        self.gaps.insert(at, count);
        self.tell(q, addresses, level);
    }
    /// A page came, moved or goes.
    pub fn lose(&mut self, q: &Queue, addresses: &Buffer, page: u32) {
        if let Some(&level) = self.of.get(&page) {
            self.release(q, addresses, level);
        }
    }
    fn take(&mut self, count: u32) -> Option<u32> {
        // The smallest gap that will do leaves the large ones to large levels.
        let (&at, &n) = self.gaps.iter().filter(|(_, n)| **n >= count).min_by_key(|(_, n)| **n)?;
        self.gaps.remove(&at);
        if n > count {
            self.gaps.insert(at + count, n - count);
        }
        Some(at)
    }
    /// Find a place for what the cuts drew lately. `needed` has the last frame
    /// that each entry was marked in, up to `seen`, and `offsets` the pages.
    pub fn follow(&mut self, q: &Queue, addresses: &Buffer, offsets: &[[u32; 2]], needed: &[u64], seen: u64) {
        // What gave way may only be written over once its frame is encoded.
        if self.room == 0 || !self.tasks.get_mut().is_empty() {
            return;
        }
        let pages = self.pages;
        let last = |level: usize| needed.get(pages + level).copied().unwrap_or(0);
        let mut fresh = (0..self.levels.len())
            .filter(|&k| self.levels[k].at.is_none() && self.levels[k].count > 0 && self.levels[k].count as usize <= self.room && last(k) > 0 && last(k) + 8 >= seen)
            .collect::<Vec<_>>();
        if fresh.is_empty() {
            return;
        }
        // Large ones first, which cost the most as they are.
        fresh.sort_by_key(|&k| std::cmp::Reverse(self.levels[k].count));
        let mut old = (0..self.levels.len()).filter(|&k| self.levels[k].at.is_some() && last(k) + HOLD < seen).collect::<Vec<_>>();
        old.sort_by_key(|&k| std::cmp::Reverse(last(k)));
        let mut done = 0;
        for k in fresh {
            let Level { page, first, count, .. } = self.levels[k];
            if done > 0 && done + count as usize > RATION {
                continue;
            }
            // Triangles of a page have their words counted three times there.
            let (source, packed) = match offsets.get(page as usize) {
                _ if page == 0 => (first, 0),
                Some(&[at, 1]) => (at / 3, 1 << 31),
                _ => continue,
            };
            let mut at = self.take(count);
            while at.is_none()
                && let Some(gone) = old.pop()
            {
                self.release(q, addresses, gone);
                at = self.take(count);
            }
            let Some(at) = at else { continue };
            self.levels[k].at = Some(at);
            self.tell(q, addresses, k);
            for from in (0..count).step_by(TASK) {
                self.tasks.get_mut().push((k, [source, at, from, (count - from).min(TASK as u32) | packed]));
            }
            done += count as usize;
        }
    }
    /// Unpack what `follow` found a place for, in front of every output, before
    /// any cut of the frame.
    pub fn unpack(&self, d: &Device, e: &mut w::CommandEncoder, source: &Buffer, outputs: &[&Buffer]) {
        let tasks = self.tasks.take();
        if tasks.is_empty() {
            return;
        }
        let rows = tasks.into_iter().map(|t| t.1).collect::<Vec<_>>();
        let list = upload(d, "levels to unpack", B::STORAGE, &rows);
        let groups = outputs.iter().map(|out| group(d, &self.unpack, &[buf(6, source), buf(7, out), buf(19, &list)])).collect::<Vec<_>>();
        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("unpack levels"), timestamp_writes: None });
        pass.set_pipeline(&self.unpack);
        for g in &groups {
            pass.set_bind_group(0, g, &[]);
            pass.dispatch_workgroups(rows.len() as u32, 1, 1);
        }
    }
    /// What stands in front of one output goes in front of a new one, too.
    pub fn carry(&self, d: &Device, q: &Queue, from: &Buffer, to: &Buffer) {
        if self.held().0 > 0 {
            let mut e = d.create_command_encoder(&Default::default());
            e.copy_buffer_to_buffer(from, 0, to, 0, self.room as u64 * 4);
            q.submit([e.finish()]);
        }
    }
}
