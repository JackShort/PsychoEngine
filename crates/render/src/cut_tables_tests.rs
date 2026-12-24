use super::*;
use art::refinement::{Bone, Node};

fn block<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut context) {
            return v;
        }
        std::thread::yield_now();
    }
}
pub(super) fn gpu() -> Option<(Device, Queue)> {
    let mut options = w::InstanceDescriptor::new_without_display_handle();
    options.backends = w::Backends::from_env().unwrap_or(options.backends);
    let instance = w::Instance::new(options);
    let adapter = block(instance.request_adapter(&w::RequestAdapterOptions::default())).ok()?;
    eprintln!("{:?}", adapter.get_info().backend);
    let required_limits = adapter.limits();
    block(adapter.request_device(&w::DeviceDescriptor { required_limits, ..Default::default() })).ok()
}
pub(super) fn read<T: Pod>(d: &Device, q: &Queue, b: &Buffer) -> Vec<T> {
    let copy = empty(d, "read", B::MAP_READ | B::COPY_DST, b.size() as usize);
    let mut e = d.create_command_encoder(&Default::default());
    e.copy_buffer_to_buffer(b, 0, &copy, 0, b.size());
    q.submit([e.finish()]);
    copy.map_async(w::MapMode::Read, .., |r| r.unwrap());
    d.poll(w::PollType::wait_indefinitely()).unwrap();
    bytemuck::pod_collect_to_vec(&copy.get_mapped_range(..).unwrap())
}

/// Two roots, the first over `leaves` leaves. Skinned groups have two joints.
fn group(slot: u32, leaves: u32, skinned: bool) -> Group {
    let s = slot as f32;
    let leaf = Node { min: [-1., s, 0.], max: [1., s + 1., 1.], geometry: [32 + slot, 0, 384], children: [0; 2], error: 0. };
    let roots = [Node { geometry: [0, slot * 200, 96], children: [2, leaves], error: 0.5 + s, ..leaf }, Node { geometry: [0, slot * 200 + 96, 3], ..leaf }];
    let nodes = roots.into_iter().chain((0..leaves).map(|i| Node { geometry: [32 + slot, i * 384, 384], ..leaf })).collect::<Vec<_>>();
    let bones = if skinned { nodes.iter().enumerate().map(|(k, n)| (0..=k as u16 % 2).map(|j| Bone(j, n.min, n.max)).collect()).collect() } else { vec![] };
    Group { slot, nodes, bones, roots: 2, pixels: 1.25, ..Default::default() }
}

struct Rig {
    d: Device,
    q: Queue,
    groups: Vec<Group>,
    jobs: Jobs,
    ledger: Ledger,
    cuts: Cuts,
    /// Copies in live cells: their group and rows.
    copies: Vec<(usize, Option<usize>)>,
}
impl Rig {
    fn new(groups: Vec<Group>, shared: &[usize]) -> Option<Self> {
        let (d, q) = gpu()?;
        let mut jobs = Jobs::default();
        shared.iter().for_each(|&g| {
            jobs.add(g, 7);
        });
        let mut ledger = Ledger::new(&groups, (0..groups.len()).collect(), &jobs);
        let cuts = Cuts::new(&d, &groups, &jobs, &ledger.reserved, false, 1 << 20, false).unwrap().unwrap();
        ledger.open(cuts.room(), cuts.limits);
        Some(Self { d, q, groups, jobs, ledger, cuts, copies: vec![] })
    }
    /// One frame. Returns whether the tables were replaced in it.
    fn frame(&mut self, at_once: bool) -> bool {
        let mut replaced = false;
        for _ in 0..8 {
            let wanted = self.copies.iter().fold(self.ledger.shared(), |s, c| s.add(self.ledger.load(c.0)));
            self.ledger.expect(wanted, at_once);
            for (g, row) in self.copies.iter_mut().filter(|c| c.1.is_none()) {
                *row = self.ledger.claim(*g);
            }
            while self.jobs.rows.len() < self.ledger.len() {
                self.jobs.add(0, 0);
            }
            if !self.cuts.follow(&self.d, &self.q, &self.groups, &mut self.ledger, at_once) {
                break;
            }
            replaced = true;
        }
        self.jobs.reset();
        self.cuts.prepare(&self.q, &self.jobs, -1., false);
        replaced
    }
    /// Frames until every copy has its rows and no change is on its way.
    fn settle(&mut self) -> usize {
        for i in 0..20_000 {
            self.frame(false);
            if self.cuts.moving.is_none() && self.copies.iter().all(|c| c.1.is_some()) {
                return i;
            }
        }
        panic!("the tables never settle")
    }
    fn leave(&mut self, keep: impl Fn(usize) -> bool) {
        let mut i = 0;
        for (_, row) in self.copies.extract_if(.., |_| (!keep(i), i += 1).0) {
            row.into_iter().for_each(|r| self.ledger.release(r));
        }
    }
    /// The card holds exactly the copies that stand, and nothing between them.
    fn check(&self) {
        let c = &self.cuts;
        assert_eq!((c.elements.len(), c.floor_rows.len()), (self.jobs.rows.len(), self.jobs.rows.len()));
        assert!(c.elements.len() <= c.room.rows && c.nodes_end <= c.room.nodes);
        let nodes = read::<Record>(&self.d, &self.q, &c.nodes);
        let floors = read::<Floor>(&self.d, &self.q, &c.floors);
        let ranges = c.skinned_gpu.as_ref().map(|s| (read::<Record>(&self.d, &self.q, &s.rest_nodes), read::<[u32; 2]>(&self.d, &self.q, &s.bone_ranges)));
        let mut wanted = vec![Record::default(); nodes.len()];
        let mut joints = vec![[0; 2]; nodes.len()];
        for (row, e) in c.elements.iter().enumerate().filter(|(_, e)| e.nodes[1] > 0) {
            let (g, span) = self.ledger.row(row).unwrap();
            assert_eq!((e.slot as usize, e.nodes), (g, span));
            let at = span[0] as usize;
            wanted[at..at + span[1] as usize].copy_from_slice(&records(&self.groups[g], span[0], row as u32));
            if let Some(list) = c.skinned_gpu.as_ref().and_then(|s| s.spans.get(&g)) {
                joints[at..at + list.len()].copy_from_slice(list);
            }
            assert_eq!(bytemuck::bytes_of(&floors[row]), bytemuck::bytes_of(&floor(&self.groups[g])));
        }
        let same = |a: &[Record], b: &[Record]| bytemuck::cast_slice::<_, u8>(a) == bytemuck::cast_slice::<_, u8>(b);
        assert!(same(&nodes, &wanted));
        assert!(same(&c.records(&self.groups), &wanted[..c.nodes_end]));
        if let Some((rest, ranges)) = ranges {
            assert!(same(&rest, &wanted) && ranges == joints);
        }
        for (g, row) in self.copies.iter().filter_map(|c| Some((c.0, c.1?))) {
            assert_eq!(self.ledger.row(row).unwrap().0, g);
        }
    }
    /// Mark what every node chose with its row and place, and return the rows.
    fn mark(&self) -> Vec<usize> {
        let mut status = vec![[0u32; 4]; self.cuts.room.nodes.max(1)];
        let rows = self.copies.iter().filter_map(|c| c.1).chain(0..self.ledger.shared().rows).collect::<Vec<_>>();
        for &row in &rows {
            let [first, count] = self.cuts.elements[row].nodes;
            (0..count).for_each(|k| status[(first + k) as usize] = [row as u32 + 1, k, 3, 4]);
        }
        self.q.write_buffer(&self.cuts.status, 0, bytemuck::cast_slice(&status));
        rows
    }
    fn marked(&self, rows: &[usize]) {
        let status = read::<[u32; 4]>(&self.d, &self.q, &self.cuts.status);
        for &row in rows {
            let [first, count] = self.cuts.elements[row].nodes;
            assert!((0..count).all(|k| status[(first + k) as usize] == [row as u32 + 1, k, 3, 4]), "row {row} forgot what it chose");
        }
    }
}

#[test]
fn the_card_follows_the_cells_through_growth_and_shrinking() {
    let groups = || (0..6).map(|i| group(i, 200 + i * 131, i == 2)).collect::<Vec<_>>();
    for shared in [&[][..], &[0, 2, 5]] {
        let Some(mut rig) = Rig::new(groups(), shared) else { return };
        rig.check();
        // The opening waits for its room and draws nothing coarse.
        rig.copies = (0..12).map(|i| (i % 6, None)).collect();
        assert!(rig.frame(true));
        assert!(rig.copies.iter().all(|c| c.1.is_some()) && rig.cuts.moving.is_none());
        rig.check();
        let small = rig.cuts.bytes;
        // More arrive than fit. What stands keeps its rows and what it chose
        // until the larger tables take over between two frames.
        let rows = rig.mark();
        rig.copies.extend((0..150).map(|i| (i % 6, None)));
        let mut moves = rig.cuts.moves;
        while rig.cuts.moves == moves {
            rig.frame(false);
        }
        rig.marked(&rows);
        rig.settle();
        rig.check();
        assert!(rig.cuts.bytes > 2 * small && rig.cuts.bytes == rig.cuts.weigh());
        // Others of the same models come and go without a change of room.
        moves = rig.cuts.moves;
        for turn in 0..6 {
            rig.leave(|i| (i + turn) % 5 != 0);
            rig.copies.extend((0..20).map(|i| ((i * 7 + turn) % 6, None)));
            rig.settle();
            rig.check();
        }
        assert_eq!(rig.cuts.moves, moves);
        // Most leave. The rest move together into smaller tables.
        rig.leave(|i| i % 9 == 0);
        let rows = rig.mark();
        let large = rig.cuts.bytes;
        while rig.cuts.moves == moves {
            rig.frame(false);
        }
        rig.marked(&rows);
        rig.settle();
        rig.check();
        assert!(rig.cuts.bytes < large / 2, "{} of {large}", rig.cuts.bytes);
    }
}
