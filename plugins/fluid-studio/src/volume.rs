//! One moment of a simulation as sparse bricks, in the form that pictures,
//! files and other renderers read.
//!
//! A brick is 8 by 8 by 8 cells. `places` says where each one is, `most` how
//! much it can hold at any point inside, and `gas` and `motion` have its cells,
//! x first, then y, then z. Where there is no brick there is no smoke. A value
//! lies at the middle of its cell, and between them it goes over linearly.
use glam::Vec3;
use half::f16;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const EDGE: i32 = 8;
pub const CELLS: usize = 512;
const MAGIC: &[u8; 8] = b"PEFLUID1";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    /// Edge of a cell in metres.
    pub cell: f32,
    /// Where the corner of brick 0, 0, 0 lies.
    pub origin: [f32; 3],
    /// Seconds since the first picture.
    pub time: f32,
    /// Brick positions in bricks, sorted.
    pub places: Vec<[i32; 3]>,
    /// The most smoke, heat, fuel and flame at any point of each brick, with
    /// what its neighbors bring in at the sides.
    pub most: Vec<[f32; 4]>,
    /// Smoke, heat in kelvin above the air, fuel and flame of each cell.
    pub gas: Vec<[f16; 4]>,
    /// Metres per second at the middle of each cell, and the turning in 1/s.
    pub motion: Vec<[f16; 4]>,
    /// For every 2 by 2 by 2 cells, how many metres its gas has drifted since
    /// either set of marks was laid: two rows of x, y, z and nothing. Empty
    /// without `detail`.
    pub drift: Vec<[[f16; 4]; 2]>,
    /// How much either set of marks counts. They take turns.
    pub turns: [f32; 2],
}

/// The way from a brick position to its number.
pub enum Table {
    /// A box of numbers, for bricks that lie close together.
    Dense { min: [i32; 3], size: [i32; 3], at: Vec<u32> },
    Sparse(HashMap<[i32; 3], u32>),
}
/// More places than this and a table of all of them would waste memory.
const DENSE: i64 = 1 << 24;
impl Table {
    /// `value` gives the number stored for each of `places`.
    pub fn new(places: impl Iterator<Item = ([i32; 3], u32)> + Clone) -> Self {
        let Some((min, size)) = bounds(places.clone().map(|p| p.0)) else { return Self::Sparse(HashMap::new()) };
        if size.iter().map(|&s| i64::from(s)).product::<i64>() > DENSE {
            return Self::Sparse(places.collect());
        }
        let mut out = Self::Dense { min, size, at: vec![u32::MAX; size.iter().map(|&s| s as usize).product()] };
        for (p, v) in places {
            if let Self::Dense { min, size, at } = &mut out {
                let i = std::array::from_fn::<_, 3, _>(|k| (p[k] - min[k]) as usize);
                at[i[0] + size[0] as usize * (i[1] + size[1] as usize * i[2])] = v;
            }
        }
        out
    }
    #[inline]
    pub fn get(&self, p: [i32; 3]) -> Option<u32> {
        match self {
            Self::Dense { min, size, at } => {
                let i: [i32; 3] = std::array::from_fn(|k| p[k] - min[k]);
                if (0..3).any(|k| i[k] < 0 || i[k] >= size[k]) {
                    return None;
                }
                let v = at[(i[0] + size[0] * (i[1] + size[1] * i[2])) as usize];
                (v != u32::MAX).then_some(v)
            }
            Self::Sparse(map) => map.get(&p).copied(),
        }
    }
}
pub fn bounds(places: impl Iterator<Item = [i32; 3]>) -> Option<([i32; 3], [i32; 3])> {
    let mut range: Option<([i32; 3], [i32; 3])> = None;
    for p in places {
        let (a, b) = range.get_or_insert((p, p));
        for k in 0..3 {
            a[k] = a[k].min(p[k]);
            b[k] = b[k].max(p[k]);
        }
    }
    range.map(|(a, b)| (a, std::array::from_fn(|k| b[k] - a[k] + 1)))
}

#[derive(Serialize, Deserialize)]
struct Head {
    cell: f32,
    origin: [f32; 3],
    time: f32,
    bricks: usize,
    #[serde(default)]
    drifts: usize,
    #[serde(default)]
    turns: [f32; 2],
}

impl Volume {
    /// Lowest and highest corner in metres.
    pub fn range(&self) -> Option<(Vec3, Vec3)> {
        let (min, size) = bounds(self.places.iter().copied())?;
        let edge = self.cell * EDGE as f32;
        let at = |p: [i32; 3]| Vec3::from(self.origin) + Vec3::from(p.map(|x| x as f32)) * edge;
        Some((at(min), at(std::array::from_fn(|k| min[k] + size[k]))))
    }
    /// Smoke in units of one cubic metre of thickness 1.
    pub fn smoke(&self) -> f64 {
        self.gas.iter().map(|g| f64::from(g[0].to_f32())).sum::<f64>() * f64::from(self.cell).powi(3)
    }
    /// Root mean square difference in smoke and flame, over the cells of both.
    pub fn differs(&self, other: &Self) -> f32 {
        let (mine, table) = (self.table(), other.table());
        let empty = [[f16::ZERO; 4]; CELLS];
        let cells = |v: &'_ Self, b: Option<u32>| -> Vec<[f16; 4]> { b.map_or(&empty[..], |b| &v.gas[b as usize * CELLS..][..CELLS]).to_vec() };
        let both = self.places.iter().chain(other.places.iter().filter(|p| mine.get(**p).is_none()));
        let (mut sum, mut count) = (0f64, 0usize);
        for p in both {
            for (a, b) in cells(self, mine.get(*p)).iter().zip(cells(other, table.get(*p))) {
                sum += [0, 3].map(|k| f64::from(a[k].to_f32() - b[k].to_f32()).powi(2)).iter().sum::<f64>();
                count += 1;
            }
        }
        (sum / count.max(1) as f64).sqrt() as f32
    }
    pub fn table(&self) -> Table {
        Table::new(self.places.iter().enumerate().map(|(i, p)| (*p, i as u32)))
    }
    /// Fill `most`. A point near a side is mixed from cells of two bricks.
    pub fn bound(&mut self) {
        let table = self.table();
        let own: Vec<[[f32; 4]; 27]> = (0..self.places.len()).map(|b| self.sides(b)).collect();
        self.most = self
            .places
            .iter()
            .enumerate()
            .map(|(b, p)| {
                let mut most = own[b][13];
                for n in 0..27 {
                    let step = [n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1];
                    if n != 13
                        && let Some(other) = table.get(std::array::from_fn(|k| p[k] + step[k]))
                    {
                        // Its side toward this brick.
                        let side = own[other as usize][(26 - n) as usize];
                        most = std::array::from_fn(|c| most[c].max(side[c]));
                    }
                }
                most
            })
            .collect();
    }
    /// The most in the cells of a brick that touch each of its 26 neighbors,
    /// and in all of them.
    fn sides(&self, brick: usize) -> [[f32; 4]; 27] {
        let mut out = [[0f32; 4]; 27];
        for (i, g) in self.gas[brick * CELLS..(brick + 1) * CELLS].iter().enumerate() {
            let g = g.map(f16::to_f32);
            let c = [i % 8, i / 8 % 8, i / 64];
            // The steps to neighbors that this cell touches, on each axis.
            let [x, y, z] = c.map(|c| if c == 0 { 0..=1 } else if c == 7 { 1..=2 } else { 1..=1 });
            for x in x {
                for y in y.clone() {
                    for z in z.clone() {
                        let o = &mut out[x + 3 * y + 9 * z];
                        *o = std::array::from_fn(|k| o[k].max(g[k]));
                    }
                }
            }
        }
        out
    }
    pub fn digest(&self) -> String {
        let mut hash = blake3::Hasher::new();
        for part in self.parts() {
            hash.update(part);
        }
        hash.finalize().to_hex()[..16].to_owned()
    }
    fn parts(&self) -> [&[u8]; 5] {
        [bytemuck::cast_slice(&self.places), bytemuck::cast_slice(&self.most), bytemuck::cast_slice(&self.gas), bytemuck::cast_slice(&self.motion), bytemuck::cast_slice(&self.drift)]
    }
    pub fn bytes(&self) -> usize {
        self.parts().iter().map(|p| p.len()).sum()
    }
    /// A file with a short head in JSON and then the tables as they are in
    /// memory, lowest byte first.
    pub fn write(&self, to: &mut impl std::io::Write) -> std::io::Result<()> {
        let head = serde_json::to_vec(&Head { cell: self.cell, origin: self.origin, time: self.time, bricks: self.places.len(), drifts: self.drift.len(), turns: self.turns })?;
        to.write_all(MAGIC)?;
        to.write_all(&(head.len() as u32).to_le_bytes())?;
        to.write_all(&head)?;
        self.parts().iter().try_for_each(|p| to.write_all(p))
    }
    pub fn read(data: &[u8]) -> Option<Self> {
        let rest = data.strip_prefix(MAGIC)?;
        let (size, rest) = rest.split_first_chunk::<4>()?;
        let (head, mut rest) = rest.split_at_checked(u32::from_le_bytes(*size) as usize)?;
        let head: Head = serde_json::from_slice(head).ok()?;
        let n = head.bricks;
        fn take<T: bytemuck::Pod>(rest: &mut &[u8], count: usize) -> Option<Vec<T>> {
            let (part, left) = rest.split_at_checked(count.checked_mul(size_of::<T>())?)?;
            *rest = left;
            Some(bytemuck::pod_collect_to_vec(part))
        }
        let out = Self {
            cell: head.cell,
            origin: head.origin,
            time: head.time,
            places: take(&mut rest, n)?,
            most: take(&mut rest, n)?,
            gas: take(&mut rest, n.checked_mul(CELLS)?)?,
            motion: take(&mut rest, n * CELLS)?,
            drift: take(&mut rest, head.drifts)?,
            turns: head.turns,
        };
        rest.is_empty().then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Volume {
        let mut v = Volume { cell: 0.1, origin: [0.; 3], time: 1.5, places: vec![[-1, 0, 0], [0, 0, 0], [5, 2, 0]], ..Volume::default() };
        v.gas = vec![[f16::ZERO; 4]; 3 * CELLS];
        v.motion = v.gas.clone();
        v.drift = vec![[[f16::ONE; 4]; 2]; 3 * CELLS / 8];
        v.turns = [0.25, 0.75];
        // The last cell in x of the first brick touches the second.
        v.gas[7][0] = f16::from_f32(3.);
        v.gas[CELLS + 100][1] = f16::from_f32(500.);
        v.bound();
        v
    }
    #[test]
    fn a_file_brings_back_what_was_written() {
        let v = sample();
        let mut file = vec![];
        v.write(&mut file).unwrap();
        assert_eq!(Volume::read(&file).unwrap(), v);
        assert_eq!(Volume::read(&file).unwrap().digest(), v.digest());
        assert!(Volume::read(&file[..file.len() - 1]).is_none());
        assert!(Volume::read(b"PEFLUID1").is_none());
    }
    #[test]
    fn a_bound_counts_what_reaches_over_from_the_next_brick() {
        let v = sample();
        assert_eq!(v.most, [[3., 0., 0., 0.], [3., 500., 0., 0.], [0.; 4]]);
        assert_eq!(v.range().unwrap().0, glam::vec3(-0.8, 0., 0.));
        assert!((v.smoke() - 0.003).abs() < 1e-9);
    }
    #[test]
    fn far_bricks_are_found_too() {
        let list = [[0, 0, 0], [1_000_000, -5, 7], [3, 3, 3]];
        let far = Table::new(list.iter().enumerate().map(|(i, p)| (*p, i as u32)));
        assert!(matches!(far, Table::Sparse(_)));
        let near = Table::new([([0, 0, 0], 4), ([3, 3, 3], 9)].into_iter());
        assert!(matches!(near, Table::Dense { .. }));
        assert_eq!((far.get(list[1]), far.get([1, 0, 0]), near.get([3, 3, 3]), near.get([9, 0, 0])), (Some(1), None, Some(9), None));
    }
}
