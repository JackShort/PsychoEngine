//! The pressure that keeps a gas from being squeezed, on sparse bricks.
//!
//! A V-cycle over levels of bricks: 8 bricks of one level share one of the
//! next, whose cells are twice as large. Open air around the bricks has
//! pressure 0. A coarse cell is open air if any of its 8 cells is, and solid
//! only if all are, as McAdams, Sifakis and Teran 2010 do. A coarse cell also
//! keeps how far each of its sides is open. Without that every wall one cell
//! thick would be gone on the next level, and the pressure in a closed room
//! would take several times as many rounds. A wall in the middle of a coarse
//! cell is still lost there.
use super::device::{Gpu, Kernel, Work};
use crate::volume::{CELLS, Table};
use wgpu::Buffer;

pub struct Grid {
    relax: Kernel,
    missing: Kernel,
    gather: Kernel,
    gather_kinds: Kernel,
    spread: Kernel,
    /// For red and black, on the finest level and on the others.
    colors: [[Buffer; 2]; 2],
    levels: Vec<Level>,
    /// Levels in use now.
    used: usize,
    /// For each brick of the simulator, its brick in the first level.
    parents: Buffer,
    room: usize,
}
struct Level {
    room: usize,
    count: u32,
    links: Buffer,
    list: Buffer,
    kinds: Buffer,
    pressure: Buffer,
    want: Buffer,
    rest: Buffer,
    children: Buffer,
    /// For each brick, its brick in the next level.
    parents: Buffer,
}
/// The buffers of the simulator that are the finest level.
#[derive(Clone, Copy)]
pub struct Fine<'a> {
    pub links: &'a Buffer,
    pub list: &'a Buffer,
    pub count: u32,
    pub kinds: &'a Buffer,
    pub pressure: &'a Buffer,
    pub want: &'a Buffer,
    pub rest: &'a Buffer,
}
const BELOW: usize = 2;
const MOST: usize = 12;
/// Bytes of a brick of a coarse level.
pub const COARSE: u64 = CELLS as u64 * 16 + 27 * 4 + 8 * 4 + 8;

impl Level {
    fn new(gpu: &Gpu, room: usize) -> Self {
        let cells = |name| gpu.buffer(name, (room * CELLS * 4) as u64);
        let out = Self {
            room,
            count: 0,
            links: gpu.buffer("coarse links", (room * 27 * 4) as u64),
            list: gpu.buffer("coarse list", (room * 4) as u64),
            kinds: cells("coarse kinds"),
            pressure: cells("coarse pressure"),
            want: cells("coarse want"),
            rest: cells("coarse rest"),
            children: gpu.buffer("children", (room * 8 * 4) as u64),
            parents: gpu.buffer("parents", (room * 4) as u64),
        };
        // Open air has all sides open, the ground none.
        gpu.queue.write_buffer(&out.kinds, 0, bytemuck::cast_slice(&[[0xffff_ff00u32; CELLS], [2; CELLS]]));
        out
    }
}

/// Neighbors of each place, 27 for a slot. Without a brick there it is brick
/// 0, the open air, or brick 1 under the ground.
pub fn links(places: &[([i32; 3], u32)], table: &Table, ground: bool, slots: usize) -> Vec<u32> {
    let mut out = vec![0u32; slots * 27];
    for (p, slot) in places {
        let row = &mut out[*slot as usize * 27..][..27];
        for (n, to) in row.iter_mut().enumerate() {
            let q = [p[0] + n as i32 % 3 - 1, p[1] + n as i32 / 3 % 3 - 1, p[2] + n as i32 / 9 - 1];
            *to = table.get(q).unwrap_or(u32::from(ground && q[1] < 0));
        }
    }
    // The ground goes on in all directions.
    out[27..54].fill(1);
    out
}

impl Grid {
    pub fn new(gpu: &Gpu) -> Self {
        let head = include_str!("../shaders/grid.wgsl");
        let of = |name: &str, code: &str, entry: &str, uses: &str| gpu.kernel(name, &format!("{head}{code}"), entry, uses);
        let relax = include_str!("../shaders/relax.wgsl");
        Self {
            relax: of("relax", relax, "relax", "urrrwrw"),
            missing: of("missing", relax, "missing", "urrrwrw"),
            gather: of("gather", include_str!("../shaders/coarser.wgsl"), "gather", "urrrrrww"),
            gather_kinds: of("gather kinds", include_str!("../shaders/coarser_kinds.wgsl"), "gather_kinds", "urrrrrw"),
            spread: of("spread", include_str!("../shaders/finer.wgsl"), "spread", "urrrrrrw"),
            colors: [1u32, 0].map(|first| [0u32, 1].map(|c| gpu.uniform(&[c, first, 0, 0]))),
            levels: vec![],
            used: 0,
            parents: gpu.buffer("parents", 16),
            room: 0,
        }
    }
    /// Lay out the levels over `solved`, places with their slots.
    pub fn rebuild(&mut self, gpu: &Gpu, solved: &[([i32; 3], u32)], ground: bool, slots: usize) {
        if self.room < slots {
            self.room = slots;
            self.parents = gpu.buffer("parents", (slots * 4) as u64);
        }
        let mut below: Vec<([i32; 3], u32)> = solved.to_vec();
        self.used = 0;
        for l in 0..MOST {
            let mut up: Vec<[i32; 3]> = below.iter().map(|(p, _)| p.map(|x| x >> 1)).collect();
            up.sort_unstable();
            up.dedup();
            let places: Vec<([i32; 3], u32)> = up.into_iter().enumerate().map(|(i, p)| (p, (i + BELOW) as u32)).collect();
            let room = places.len() + BELOW;
            let table = Table::new(places.iter().copied());
            let mut parents = vec![0u32; below.iter().map(|b| b.1 as usize + 1).max().unwrap_or(0)];
            let mut children = vec![0u32; room * 8];
            children[8..16].fill(1);
            for (p, slot) in &below {
                let up = table.get(p.map(|x| x >> 1)).unwrap_or(0);
                let eighth = (p[0] & 1 | (p[1] & 1) << 1 | (p[2] & 1) << 2) as u32;
                parents[*slot as usize] = up << 3 | eighth;
                children[(up * 8 + eighth) as usize] = *slot;
            }
            if ground {
                for (p, slot) in &places {
                    for k in (0..8).filter(|k| p[1] * 2 + (k >> 1 & 1) < 0) {
                        children[*slot as usize * 8 + k as usize] = 1;
                    }
                }
            }
            let write = |b: &Buffer, data: &[u32]| gpu.queue.write_buffer(b, 0, bytemuck::cast_slice(data));
            write(if l == 0 { &self.parents } else { &self.levels[l - 1].parents }, &parents);
            if self.levels.get(l).is_none_or(|v| v.room < room) {
                let fresh = Level::new(gpu, room * 3 / 2 + 8);
                if l < self.levels.len() { self.levels[l] = fresh } else { self.levels.push(fresh) }
            }
            let level = &mut self.levels[l];
            level.count = places.len() as u32;
            write(&level.links, &links(&places, &table, ground, room));
            write(&level.children, &children);
            write(&level.list, &padded(&places, level.room));
            self.used = l + 1;
            if places.len() == 1 || places.len() == below.len() && l > 4 {
                break;
            }
            below = places;
        }
    }
    pub fn bytes(&self) -> u64 {
        self.levels.iter().map(|l| l.room as u64 * COARSE).sum::<u64>() + self.room as u64 * 4
    }
    /// Tell the coarse levels what is gas, once for each layout.
    pub fn kinds(&self, work: &mut Work, fine: &Fine) {
        for l in 0..self.used {
            let v = &self.levels[l];
            let below = if l == 0 { fine.kinds } else { &self.levels[l - 1].kinds };
            work.bricks(&self.gather_kinds, &[self.color(l, 0), &v.links, &v.list, below, &v.children, below, &v.kinds], v.count);
        }
    }
    fn color(&self, level: usize, color: usize) -> &Buffer {
        &self.colors[level.min(1)][color]
    }
    fn sweep(&self, work: &mut Work, level: usize, v: &Fine, first: usize) {
        for c in [first, 1 - first] {
            work.bricks(&self.relax, &[self.color(level, c), v.links, v.list, v.kinds, v.pressure, v.want, v.rest], v.count);
        }
    }
    pub fn cycle(&self, work: &mut Work, fine: &Fine) {
        let level = |l: usize| {
            let v = &self.levels[l - 1];
            Fine { links: &v.links, list: &v.list, count: v.count, kinds: &v.kinds, pressure: &v.pressure, want: &v.want, rest: &v.rest }
        };
        let at = |l: usize| if l == 0 { *fine } else { level(l) };
        for l in 0..self.used {
            let v = at(l);
            for _ in 0..2 {
                self.sweep(work, l, &v, 0);
            }
            work.bricks(&self.missing, &[self.color(l, 0), v.links, v.list, v.kinds, v.pressure, v.want, v.rest], v.count);
            let up = &self.levels[l];
            work.bricks(&self.gather, &[self.color(l, 0), &up.links, &up.list, &up.kinds, &up.children, v.rest, &up.want, &up.pressure], up.count);
        }
        let top = at(self.used);
        for _ in 0..20 {
            self.sweep(work, self.used, &top, 0);
        }
        for l in (0..self.used).rev() {
            let v = at(l);
            let up = &self.levels[l];
            let parents = if l == 0 { &self.parents } else { &self.levels[l - 1].parents };
            work.bricks(&self.spread, &[self.color(l, 0), &up.links, v.list, &up.kinds, parents, &up.pressure, v.kinds, v.pressure], v.count);
            for _ in 0..2 {
                self.sweep(work, l, &v, 1);
            }
        }
    }
}
/// Slots for a dispatch, with zeros after them for the rest of the last row.
pub fn padded(places: &[([i32; 3], u32)], room: usize) -> Vec<u32> {
    let row = super::device::ROW as usize;
    let mut out: Vec<u32> = places.iter().map(|p| p.1).collect();
    if out.len() > row {
        out.resize(out.len().next_multiple_of(row).min(room), 0);
    }
    out
}
