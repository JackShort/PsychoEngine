use super::*;
use crate::residency::{Demand, HOLD, Residency};

pub(crate) fn block<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut context) {
            return v;
        }
        std::thread::yield_now();
    }
}
fn gpu() -> Option<(Device, Queue)> {
    let instance = wgpu::Instance::default();
    let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    block(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}
pub(crate) fn read(d: &Device, q: &Queue, b: &Buffer) -> Vec<u32> {
    let copy = empty(d, "read", B::MAP_READ | B::COPY_DST, b.size() as usize);
    let mut e = d.create_command_encoder(&Default::default());
    e.copy_buffer_to_buffer(b, 0, &copy, 0, b.size());
    q.submit([e.finish()]);
    copy.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let out = bytemuck::pod_collect_to_vec(&copy.get_mapped_range(..).unwrap());
    copy.unmap();
    out
}

const WORDS: usize = pack::BLOCK;
const FIXED: [usize; 2] = [7, 11];

/// The blocks that the triangles of a page start from, from its first.
fn starts([blocks, words]: [u32; 2]) -> Vec<u32> {
    (0..words.div_ceil(pack::RUN as u32 + 1)).map(|k| k * 7 % blocks).collect()
}

/// A model of a streamed cell among the pages. Its indices name their blocks themselves.
fn plain(page: u32) -> bool {
    page % 5 == 2
}
/// The words of such a page whose vertices start at block `first`.
fn plain_words([blocks, words]: [u32; 2], first: u32) -> Vec<u32> {
    (0..words).map(|k| (first + k % blocks) << pack::LOCAL_BITS | k & (pack::GROUP as u32 - 1)).collect()
}

struct Rig {
    d: Device,
    q: Queue,
    vertices: Buffer,
    indices: Buffer,
    relocation: Option<Relocation>,
    making: Option<Making>,
    r: Residency,
    starts: Starts,
    pages: Vec<(u32, u32)>,
}
impl Rig {
    fn new(pages: Vec<(u32, u32)>, budget: usize) -> Option<Self> {
        let (d, q) = gpu()?;
        let r = Residency::new(budget, WORDS * 4, &pages);
        let (v, i) = r.pool();
        let usage = B::COPY_SRC | B::COPY_DST | B::STORAGE;
        let vertices = empty(&d, "v", usage, (FIXED[0] + v as usize) * WORDS * 4);
        let indices = empty(&d, "i", usage | B::INDEX, (FIXED[1] + i as usize) * 4);
        q.write_buffer(&vertices, 0, bytemuck::cast_slice(&vec![9u32; FIXED[0] * WORDS]));
        q.write_buffer(&indices, 0, bytemuck::cast_slice(&vec![5u32; FIXED[1]]));
        let largest = pages.iter().fold([0; 2], |a, p| [a[0].max(p.0), a[1].max(p.1)]);
        let relocation = Some(Relocation::new(&d, largest, true));
        Some(Self { d, q, vertices, indices, relocation, making: None, r, starts: BTreeMap::new(), pages })
    }
    /// Load a page as `Visuals::install` does. Every block and triangle names
    /// its page and place, after the blocks that the triangles start from.
    fn load(&mut self, page: u32, frame: u64, need: &Demand) -> bool {
        let (v, i) = self.pages[page as usize - 32];
        let Some(room) = self.r.admit(page, v, i, frame, need) else { return false };
        assert!(room.moves.is_empty());
        let first = FIXED[0] as u32 + room.vertex;
        let vertices = (0..v).flat_map(|k| [page << 16 | k; WORDS]).collect::<Vec<_>>();
        let words = if plain(page) {
            plain_words([v, i], first)
        } else {
            let starts = starts([v, i]);
            let mut words = pack::run_heads(&starts, first);
            words.extend((words.len() as u32..i).map(|k| page << 16 | k));
            self.starts.insert(page, starts);
            words
        };
        self.q.write_buffer(&self.vertices, u64::from(first) * WORDS as u64 * 4, bytemuck::cast_slice(&vertices));
        self.q.write_buffer(&self.indices, (FIXED[1] as u64 + u64::from(room.index)) * 4, bytemuck::cast_slice(&words));
        true
    }
    /// One step. New buffers are waited for, so it is still only when
    /// nothing is left to do.
    fn step(&mut self) -> Step {
        let largest = self.pages.iter().fold([0; 2], |a, p| [a[0].max(p.0), a[1].max(p.1)]);
        loop {
            let step = Store {
                device: &self.d, vertices: &mut self.vertices, indices: &mut self.indices, fixed: FIXED, starts: &self.starts,
                relocation: &mut self.relocation, making: &mut self.making, largest,
            }
            .step(&self.q, &mut self.r, [u32::MAX; 2]);
            if !matches!(step, Step::Still) || self.making.is_none() {
                return step;
            }
            std::thread::yield_now();
        }
    }
    /// Every resident page reads back whole through its own addresses.
    fn check(&self) {
        let vertices = read(&self.d, &self.q, &self.vertices);
        let indices = read(&self.d, &self.q, &self.indices);
        assert_eq!(vertices.len(), (FIXED[0] + self.r.pool().0 as usize) * WORDS);
        assert_eq!(indices.len(), FIXED[1] + self.r.pool().1 as usize);
        assert!(vertices[..FIXED[0] * WORDS].iter().all(|&w| w == 9) && indices[..FIXED[1]].iter().all(|&w| w == 5));
        for (&page, e) in self.r.resident() {
            let [v, i] = [e.vertex[1], e.index[1]];
            let first = FIXED[0] + e.vertex[0] as usize;
            assert!((0..v).all(|k| vertices[(first + k as usize) * WORDS..][..WORDS] == [page << 16 | k; WORDS]), "page {page}");
            let words = &indices[FIXED[1] + e.index[0] as usize..][..i as usize];
            if plain(page) {
                assert_eq!(words, plain_words([v, i], first as u32), "page {page}");
                continue;
            }
            let heads = starts([v, i]);
            let (at, triangles) = words.split_at(heads.len());
            assert_eq!(at, pack::run_heads(&heads, first as u32), "page {page}");
            assert!(triangles.iter().zip(heads.len() as u32..).all(|(&w, k)| w == page << 16 | k), "page {page}");
        }
    }
}

/// Pages of many sizes, some of them much richer in triangles than others, so
/// the two pools never fill alike.
fn pages() -> Vec<(u32, u32)> {
    (0..90u32).map(|k| (4 + k * 37 % 20, 150 + 3 * (k * 53 % 300))).collect()
}
fn bytes(p: &(u32, u32)) -> usize {
    p.0 as usize * WORDS * 4 + p.1 as usize * 4
}

#[test]
fn the_pool_shrinks_and_grows_in_place_and_every_page_stays_whole() {
    let pages = pages();
    let all = pages.iter().map(bytes).sum::<usize>();
    let Some(mut rig) = Rig::new(pages, all) else { return };
    let idle = Demand { seen: 0, needed: vec![0; 200] };
    for page in 32..122 {
        assert!(rig.load(page, 1, &idle));
    }
    rig.check();
    let start = rig.r.pool_bytes();
    assert_eq!(start, all);

    // Every third page is in use. They need a third of the pool.
    let seen = 100;
    let needed = (0..200).map(|p| if p % 3 == 0 { seen } else { 0 }).collect();
    let need = Demand { seen, needed };
    rig.r.retarget(all / 2);
    rig.r.trim(&need);
    let kept = rig.r.resident().map(|(&p, _)| p).collect::<Vec<_>>();
    assert!((32..122).filter(|p| p % 3 == 0).all(|p| kept.contains(&p)));
    let mut slides = 0;
    loop {
        match rig.step() {
            Step::Still => panic!("the pool never reached its size"),
            Step::Moved(moves) => {
                slides += 1;
                assert!(moves.len() <= crate::residency::SLIDE_PAGES && slides < 20);
            }
            Step::Replaced => break,
        }
        rig.check();
    }
    rig.check();
    assert!(slides > 1);
    assert!(rig.r.pool_bytes() < all * 6 / 10, "{} of {all}", rig.r.pool_bytes());
    assert_eq!(rig.r.resident().map(|(&p, _)| p).collect::<Vec<_>>(), kept);
    assert!(matches!(rig.step(), Step::Still));

    // Back to all of it in one step, with room for the pages that left.
    rig.r.retarget(all);
    assert!(matches!(rig.step(), Step::Replaced));
    assert_eq!(rig.r.pool_bytes(), all);
    rig.check();
    for page in (32..122).filter(|p| !kept.contains(p)) {
        assert!(rig.load(page, seen, &need));
    }
    rig.check();
    assert_eq!(rig.r.report(&need)["resizes"], 2);
}

#[test]
fn pages_in_use_are_never_dropped_to_reach_a_smaller_pool() {
    let pages = pages();
    let all = pages.iter().map(bytes).sum::<usize>();
    let Some(mut rig) = Rig::new(pages, all) else { return };
    let mut need = Demand { seen: 0, needed: vec![0; 200] };
    for page in 32..122 {
        assert!(rig.load(page, 1, &need));
    }
    need = Demand { seen: 50, needed: vec![50; 200] };
    rig.r.retarget(all / 4);
    assert!(rig.r.trim(&need).is_empty());
    assert!((rig.r.crowd(&need, std::iter::empty()) - 4.).abs() < 0.01);
    assert!(matches!(rig.step(), Step::Still));
    assert_eq!(rig.r.pool_bytes(), all);
    // The view asks for less, as it does with a wider error limit.
    need.seen += HOLD;
    for page in 32..50 {
        need.needed[page] = need.seen;
    }
    rig.r.trim(&need);
    while !matches!(rig.step(), Step::Replaced) {}
    rig.check();
    assert!(rig.r.pool_bytes() < all * 3 / 10);
    assert!((32..50).all(|p| rig.r.entry(p).is_some()));
}

#[test]
fn one_step_can_move_every_page() {
    let pages = pages();
    let all = pages.iter().map(bytes).sum::<usize>();
    let Some(mut rig) = Rig::new(pages, all) else { return };
    let idle = Demand { seen: 0, needed: vec![0; 200] };
    for page in 32..122 {
        assert!(rig.load(page, 1, &idle));
    }
    // Every page is in use but two at the front and two near the end, so the
    // free space lies at both ends.
    let seen = 100;
    let need = Demand { seen, needed: (0..200).map(|p| if matches!(p, 32 | 33 | 119 | 120) { 0 } else { seen }).collect() };
    rig.r.retarget(all * 97 / 100);
    assert!(!rig.r.trim(&need).is_empty());
    // One run of all the free space takes every page between those.
    let (v, i) = rig.r.pool();
    let held = rig.r.resident().fold([0, 0], |n, (_, e)| [n[0] + e.vertex[1], n[1] + e.index[1]]);
    let moves = rig.r.gather(v - held[0], i - held[1]);
    assert!(moves.len() > 80, "{}", moves.len());
    rig.relocation.as_ref().unwrap().apply(&rig.d, &rig.q, &rig.vertices, &rig.indices, FIXED, &moves, &rig.starts);
    rig.check();
}
