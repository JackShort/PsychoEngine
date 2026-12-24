//! Where each entity of a scene lies in its list, so that finding one by its ID
//! takes the same time in a large scene as in a small one.
//!
//! Anything may change the list of a scene, and nothing tells this table. It is
//! therefore only a hint: what it names is compared with the ID, and what it
//! does not know is searched for. An old table costs time, and never misses an
//! entity or takes one for another.
//!
//! Where an ID occurs twice, which validation refuses, an old table may give
//! another entity with that ID than the first one in the list.
use crate::Entity;
use std::sync::{
    RwLock,
    atomic::{AtomicU32, Ordering},
};

/// Below this many entities a search is as fast.
const FEW: usize = 32;
/// A new table takes about as long as this many searches.
const SEARCHES: u32 = 32;

/// The table is no part of a scene's value: every copy starts without one, and
/// two scenes that differ only here are equal.
#[derive(Default)]
pub struct Places {
    /// A row plus one, or 0 for a free slot. An ID lies in the first free slot
    /// from its own on. At most half are taken.
    slots: RwLock<Vec<u32>>,
    searches: AtomicU32,
}

fn slot(id: &str, mask: usize) -> usize {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    (hash ^ (hash >> 32)) as usize & mask
}

impl Places {
    pub(crate) fn find<'a>(&self, list: &'a [Entity], id: &str) -> Option<&'a Entity> {
        if list.len() < FEW {
            return list.iter().find(|e| e.id == id);
        }
        if let Some(e) = self.known(list, id) {
            return Some(e);
        }
        let found = list.iter().find(|e| e.id == id);
        if self.searches.fetch_add(1, Ordering::Relaxed) + 1 >= SEARCHES {
            self.renew(list);
        }
        found
    }
    fn known<'a>(&self, list: &'a [Entity], id: &str) -> Option<&'a Entity> {
        let slots = self.slots.read().ok()?;
        let mask = slots.len().checked_sub(1)?;
        let mut at = slot(id, mask);
        while let Some(row) = slots[at].checked_sub(1) {
            if let Some(e) = list.get(row as usize).filter(|e| e.id == id) {
                return Some(e);
            }
            at = (at + 1) & mask;
        }
        None
    }
    fn renew(&self, list: &[Entity]) {
        let Ok(mut slots) = self.slots.write() else { return };
        slots.clear();
        slots.resize((list.len() * 2).next_power_of_two(), 0);
        let mask = slots.len() - 1;
        for (row, e) in (1u32..).zip(list) {
            let mut at = slot(&e.id, mask);
            while slots[at] != 0 {
                at = (at + 1) & mask;
            }
            slots[at] = row;
        }
        self.searches.store(0, Ordering::Relaxed);
    }
}

impl Clone for Places {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl PartialEq for Places {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for Places {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Places")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(id: String) -> Entity {
        serde_json::from_value(serde_json::json!({"id":id,"name":"Part","components":{"Transform":{}}})).unwrap()
    }

    #[test]
    fn an_entity_is_found_whatever_happened_to_the_list() {
        let mut p = crate::fixtures::example();
        p.scene.entities = (0..1000).map(|i| entity(format!("part-{i}"))).collect();
        let whole = |p: &crate::Project| {
            for _ in 0..2 {
                for (i, e) in p.scene.entities.iter().enumerate() {
                    assert!(std::ptr::eq(p.by_id(&e.id).unwrap(), &p.scene.entities[i]), "{}", e.id);
                }
                for id in ["", "part", "part-1000", "gone"] {
                    assert!(p.by_id(id).is_none());
                }
            }
        };
        let known = |p: &crate::Project| {
            let list = &p.scene.entities;
            list.iter().filter(|e| p.scene.places.known(list, &e.id).is_some()).count()
        };
        whole(&p);
        assert_eq!(known(&p), 1000);
        // Another name, another order, a shorter and a longer list.
        p.scene.entities[7].id = "renamed".into();
        assert!(p.by_id("part-7").is_none() && p.by_id("renamed").is_some());
        p.scene.entities.reverse();
        whole(&p);
        p.scene.entities.truncate(300);
        assert!(p.by_id("part-0").is_none());
        whole(&p);
        p.scene.entities.extend((2000..5000).map(|i| entity(format!("part-{i}"))));
        whole(&p);
        assert_eq!(known(&p), 3300);
        // A copy is equal and finds its own entities.
        let copy = p.clone();
        assert_eq!((known(&copy), copy == p), (0, true));
        whole(&copy);
        // The first of two with one ID, as in the list.
        p.scene.entities[3000].id = p.scene.entities[20].id.clone();
        let twice = p.clone();
        for _ in 0..100 {
            let e = twice.by_id(&twice.scene.entities[20].id).unwrap();
            assert!(std::ptr::eq(e, &twice.scene.entities[20]));
        }
    }

    /// Random edits that the table never hears of, against a search of the list,
    /// from several threads at once.
    #[test]
    fn random_edits_never_change_what_is_found() {
        for repeated in [false, true] {
            let mut seed = 0x9e37_79b9_7f4a_7c15u64;
            let mut random = move |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 16) as usize % n
            };
            let (mut p, mut next, mut later) = (crate::fixtures::example(), 300, 0);
            p.scene.entities = (0..300).map(|i| entity(format!("part-{i}"))).collect();
            for _ in 0..400 {
                let list = &mut p.scene.entities;
                let (a, b) = (random(list.len()), random(list.len()));
                let new = if repeated { list[b].id.clone() } else { format!("part-{next}") };
                next += 1;
                match random(7) {
                    0 => list.push(entity(new)),
                    1 => list.insert(a, entity(new)),
                    2 => list[a].id = new,
                    3 => list.swap(a, b),
                    4 => list.sort_by(|a, b| b.id.cmp(&a.id)),
                    5 if list.len() > 100 => drop(list.remove(a)),
                    _ => list.truncate(list.len().max(101) - 1),
                }
                let p = &p;
                later += std::thread::scope(|s| {
                    let look = |from: usize| {
                        let list = &p.scene.entities;
                        let mut later = 0;
                        for i in (from..next + 5).step_by(3) {
                            let id = format!("part-{i}");
                            let (found, first) = (p.by_id(&id), list.iter().find(|e| e.id == id));
                            assert_eq!(found.map(|e| &e.id), first.map(|e| &e.id));
                            later += usize::from(!found.zip(first).is_none_or(|(a, b)| std::ptr::eq(a, b)));
                        }
                        later
                    };
                    let threads = [0, 1, 2].map(|from| s.spawn(move || look(from)));
                    threads.into_iter().map(|t| t.join().unwrap()).sum::<usize>()
                });
            }
            assert!(repeated || later == 0, "{later} times another one than the first");
        }
    }

    /// Each parent is checked once, and still every entity below a wrong one is named.
    #[test]
    fn a_deep_scene_is_checked_and_every_wrong_parent_named() {
        let mut p = crate::fixtures::example();
        let mut add = |id: &str, parent: &str| {
            let mut e = entity(id.into());
            e.parent = (!parent.is_empty()).then(|| parent.into());
            p.scene.entities.push(e);
        };
        for i in (0..4096).rev() {
            add(&format!("n{i}"), &if i == 0 { String::new() } else { format!("n{}", i - 1) });
        }
        for (id, parent) in [("end", "n4095"), ("a", "b"), ("b", "c"), ("c", "a"), ("below", "a"),
            ("lost", "nobody"), ("under", "lost"), ("wide", "n7"), ("in-wide", "wide"), ("deeper", "in-wide")] {
            add(id, parent);
        }
        p.scene.entities.iter_mut().find(|e| e.id == "wide").unwrap().components.transform.scale = [2.; 3];
        let start = std::time::Instant::now();
        let found: Vec<_> = p.issues().into_iter().map(|i| format!("{} {}", i.path, i.rule)).collect();
        assert_eq!(found, [
            "a transform.cycle", "b transform.cycle", "c transform.cycle", "below transform.cycle",
            "lost parent.missing", "under parent.missing",
            "in-wide transform.parent_scale", "deeper transform.parent_scale",
        ]);
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}
