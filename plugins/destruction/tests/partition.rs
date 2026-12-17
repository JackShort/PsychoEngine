//! Run via rustc --edition 2024 --test tests/partition.rs -o OUTPUT.
//! Include the exact guest algorithm and compare with an independent BFS.
const N: usize = 32;
const B: usize = 96;
const MISSING: u32 = 1;
const LIMIT: u32 = 2;
const POOL: u32 = 3;
const MALFORMED: u32 = 4;
const CONFLICT: u32 = 5;
#[derive(Clone, Copy)]
struct Flags([u32; 3]);
impl Flags {
    fn has(self, k: usize) -> bool {
        self.0[k / 32] & (1 << (k % 32)) != 0
    }
}
mod graph {
    pub fn take(mask: &mut u32) -> usize {
        let i = mask.trailing_zeros();
        *mask &= *mask - 1;
        i as usize
    }
}
struct Graph {
    n: usize,
    b: usize,
    rate: u32,
    bits: u32,
    limit: u32,
    free: bool,
    edge: [u32; B],
    hold: [u32; N],
    masks: [u32; 64],
    len: usize,
}
#[path = "../src/partition.rs"]
mod partition;

fn oracle(g: &Graph, start: Flags, goal: Flags, pins: u32) -> Vec<u32> {
    let mut broken: Vec<_> = (0..g.b).map(|i| start.has(i)).collect();
    let changes: Vec<_> = (0..g.b).filter(|&i| broken[i] != goal.has(i)).collect();
    let mut needs = vec![];
    for batch in changes.chunks(g.rate as usize) {
        for i in batch {
            broken[*i] = goal.has(*i)
        }
        let mut found = 0u32;
        let mut detached = 0;
        for root in 0..g.n {
            if found & (1 << root) != 0 {
                continue;
            }
            let mut mask = 1 << root;
            loop {
                let prior = mask;
                for (e, x) in broken.iter().enumerate() {
                    if !x && mask & g.edge[e] != 0 {
                        mask |= g.edge[e]
                    }
                }
                if mask == prior {
                    break;
                }
            }
            found |= mask;
            if mask & pins == 0 {
                detached += 1;
                if !needs.contains(&mask) {
                    needs.push(mask)
                }
            } else if (0..g.n).any(|i| mask & (1 << i) != 0 && g.hold[i] == 0) {
                return vec![0];
            }
        }
        if detached > g.limit {
            return vec![0];
        }
    }
    needs
}
fn next(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

#[test]
fn arbitrary_membership_and_mixed_edits() {
    let mut seed = 425189123;
    let (mut passed, mut rejected) = (0, 0);
    for trial in 0..12000 {
        let n = (next(&mut seed) % 31 + 2) as usize;
        let b = (next(&mut seed) % 96 + 1) as usize;
        let bits = u32::MAX >> (32 - n);
        let mut g = Graph {
            n,
            b,
            bits,
            rate: next(&mut seed) % 8 + 1,
            limit: n as u32,
            free: false,
            hold: [1; N],
            edge: [0; B],
            masks: [0; 64],
            len: 0,
        };
        let mut pins = next(&mut seed) & bits;
        if trial % 4 == 0 {
            pins = 0;
            g.free = true;
        }
        if trial % 5 == 0 {
            g.limit = next(&mut seed) % n as u32 + 1
        }
        if trial % 6 == 0 {
            g.hold[(next(&mut seed) as usize) % n] = 0;
        }
        for e in &mut g.edge[..b] {
            let i = next(&mut seed) as usize % n;
            let j = (i + 1 + next(&mut seed) as usize % (n - 1)) % n;
            *e = 1 << i | 1 << j;
        }
        let mut a = Flags(core::array::from_fn(|_| next(&mut seed)));
        let mut z = Flags(core::array::from_fn(|_| next(&mut seed)));
        match trial % 4 {
            0 => z = Flags([u32::MAX; 3]),
            1 => a = Flags([u32::MAX; 3]),
            _ => {}
        }
        if (0..b).all(|k| a.has(k) == z.has(k)) {
            a.0[0] ^= 1
        }
        let needs = oracle(&g, a, z, pins);
        let mut granted = needs.clone();
        if trial % 3 == 0 && !granted.is_empty() {
            granted.swap_remove(next(&mut seed) as usize % granted.len());
        }
        granted.truncate(64);
        g.len = granted.len();
        g.masks[..g.len].copy_from_slice(&granted);
        let expected = needs.iter().all(|m| *m != 0 && granted.contains(m));
        let got = partition::preflight(&g, a, z, pins).is_ok();
        assert_eq!(got, expected, "topology {trial}, seed {seed}");
        if got { passed += 1 } else { rejected += 1 }
    }
    assert!(passed > 3000 && rejected > 3000);
    println!("{passed} admitted, {rejected} rejected");
}
