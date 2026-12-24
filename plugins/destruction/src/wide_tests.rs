//! Assemblies past 32 parts and 96 bonds, and loose groups that no body was made for (`split`).

use crate::events::{Event, Observations};
use crate::graph::{Graph, NONE, Spec};
use crate::rig::{Rig, Wall, members, set};
use crate::schema::{ContactTailComponent, HistoryComponent};
use crate::sets::{Edge, Flags, PartSet, Size};
use crate::sim::{CollectionRuntime, DestructionState};
use crate::{B, H, LIMIT, MISSING, N, POOL, T, events, partition, rank};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::plugin::PluginState;

fn wall(rig: &Rig) -> &CollectionRuntime {
    &rig.state
        .as_any()
        .downcast_ref::<DestructionState>()
        .unwrap()
        .collections["wall"]
}

/// Load a saved state into a copy of the rig. The rest of the world stays as it is.
fn reload(rig: &Rig) -> Rig {
    let bytes = rig.state.snapshot();
    let mut copy = rig.clone();
    let mut state = DestructionState::default();
    state.restore(&bytes).unwrap();
    assert_eq!(state.snapshot(), bytes);
    // Not the bytes alone: every array is as long as it was.
    assert!(state.collections["wall"] == *wall(rig));
    copy.state = Box::new(state);
    copy
}

fn accept(rig: &mut Rig, method: &str, args: Value) -> Value {
    let reply = rig.send(method, args.clone());
    assert_eq!(reply["accepted"], true, "{method} {args}: {reply}");
    reply
}

/// All events after a sequence number, page by page.
fn events_after(rig: &Rig, mut after: u64) -> Vec<(u64, u64, u64, u64)> {
    let mut out = Vec::new();
    loop {
        let page = rig.ask("events", json!({"after": after}));
        assert_eq!(page["missed"], 0, "{page}");
        let count = page["count"].as_u64().unwrap() as usize;
        if count == 0 {
            return out;
        }
        let at = |key: &str, i: usize| page[key][i].as_u64().unwrap();
        out.extend(
            (0..count).map(|i| (at("kind", i), at("part", i), at("bond", i), at("cause", i))),
        );
        after = at("sequence", count - 1);
    }
}

/// Bodies that carry parts, by name, with their parts.
fn bodies(rig: &Rig) -> Vec<(String, BTreeSet<usize>)> {
    let now: Vec<Option<String>> =
        serde_json::from_value(rig.ask("handoff", json!({}))["now"].clone()).unwrap();
    let mut out: Vec<(String, BTreeSet<usize>)> = Vec::new();
    for (i, id) in now
        .into_iter()
        .enumerate()
        .filter_map(|(i, id)| Some((i, id?)))
    {
        match out.iter_mut().find(|(name, _)| *name == id) {
            Some((_, parts)) => drop(parts.insert(i)),
            None => out.push((id, [i].into())),
        }
    }
    out
}

/// 25 by 12 blocks with bodies for every block and for rectangles of several sizes.
fn hall() -> Wall {
    let (cols, rows) = (25, 12);
    let block = |x: usize, y: usize, w: usize, h: usize| -> Vec<usize> {
        (y..y + h)
            .flat_map(|row| (x..x + w).map(move |col| row * cols + col))
            .collect()
    };
    let mut groups = Vec::new();
    for (w, h) in [(5, 4), (3, 3), (2, 2)] {
        for y in (0..=rows - h).step_by(h) {
            for x in (0..=cols - w).step_by(w) {
                groups.push(block(x, y, w, h));
            }
        }
    }
    Wall {
        groups,
        split: true,
        rate: 64,
        active: 600,
        impulse_scale: 0.0,
        ..Wall::new(cols, rows)
    }
}

#[test]
fn a_hall_of_300_parts_breaks_collapses_and_resumes_from_a_save() {
    let hall = hall();
    let n = hall.parts();
    assert!(
        n >= 300 && hall.edges().len() >= 900,
        "{n} parts and {} bonds",
        hall.edges().len()
    );
    let mut rig = hall.rig();
    rig.run(2);
    assert_eq!(rig.ask("signal", json!({}))["supported"], set(0..n, n));

    // Three holes at three places, one of them over several ticks.
    rig.begin();
    let ball = |x: f32, y: f32, r: f32| json!({"shape": 1, "point": [x, y, 0], "extent": [r, 0, 0], "mode": 3});
    let hit = |rig: &mut Rig, request: u32, mut args: Value| {
        args["request"] = json!(request);
        args["cause"] = json!(70 + request);
        accept(rig, "apply", args)
    };
    hit(&mut rig, 1, ball(-4.0, 4.0, 0.7));
    hit(&mut rig, 2, ball(3.0, 5.0, 0.8));
    rig.finish().unwrap();
    rig.begin();
    let mut slow = ball(0.0, 3.0, 0.9);
    slow["duration"] = json!(5);
    hit(&mut rig, 3, slow);
    rig.finish().unwrap();
    rig.run(12);
    let holes = wall(&rig).dispatch.load;
    assert!(holes > 5, "{holes} loose bodies");
    assert!(wall(&rig).dispatch.supported.count() > 200);

    // Cut through the third row. All above it comes down in the largest bodies that fit.
    rig.begin();
    accept(
        &mut rig,
        "detach",
        json!({"request": 4, "group": set(50..n, n), "cause": 99}),
    );
    rig.finish().unwrap();
    while wall(&rig).dispatch.effective == 0 || wall(&rig).dispatch.next_supported.count() > 50 {
        rig.step();
    }
    assert_ne!(wall(&rig).dispatch.effective, 0, "a handoff is under way");

    let mut copy = reload(&rig);
    assert_eq!(copy.state.digest(), rig.state.digest());
    for _ in 0..150 {
        rig.step();
        copy.step();
        assert_eq!(copy.state.digest(), rig.state.digest(), "tick {}", rig.tick);
    }
    let rt = wall(&rig);
    assert_eq!(rt.dispatch.supported.count(), 50);
    assert!(
        rt.dispatch.landed.count() > 100,
        "{} parts have landed",
        rt.dispatch.landed.count()
    );
    let all = bodies(&rig);
    assert!(
        all.iter().any(|(_, parts)| parts.len() == 20),
        "a body of five by four parts fell whole"
    );
    // A body carries exactly the parts that it was made for.
    let pool = hall.pool();
    for (id, parts) in &all {
        let made: BTreeSet<usize> = match id.strip_prefix("wall.piece") {
            Some(row) => pool[row.parse::<usize>().unwrap()]
                .iter()
                .copied()
                .collect(),
            None => [id.strip_prefix("wall.pin").unwrap().parse().unwrap()].into(),
        };
        assert_eq!(*parts, made, "{id}");
    }
    let inspect = rig.ask("inspect", json!({"group": set([n - 1], n)}));
    assert_eq!(inspect["active"], json!(all.len() - 50));
    assert_eq!(inspect["attached"], false);
}

#[test]
fn a_wide_wall_uses_words_and_pairs_everywhere() {
    let hall = hall();
    let n = hall.parts();
    let words = n.div_ceil(32);
    let mut rig = hall.rig();
    rig.step();
    let empty = json!(vec![0; words]);
    let signal = rig.ask("signal", json!({}));
    assert_eq!(signal["restoring"], empty);
    assert_eq!(members(&signal["supported"]), (0..n).collect());
    let handoff = rig.ask("handoff", json!({}));
    assert_eq!(
        (
            handoff["now"].as_array().unwrap().len(),
            handoff["next"].as_array().unwrap().len()
        ),
        (n, n)
    );
    let edge = hall.edges()[700];
    assert_eq!(
        rig.ask("connection", json!({"bond": Wall::bond(700)}))["edge"],
        json!(edge)
    );
    let bonds = hall.edges().len();
    let picked = rig.ask("select", json!({"group": set([200], n)}));
    assert_eq!(
        picked["affected"].as_array().unwrap().len(),
        bonds.div_ceil(32)
    );
    assert_eq!(picked["weights"].as_array().unwrap().len(), bonds);
    assert_eq!(
        members(&picked["affected"]),
        hall.border(&[200].into()).into_iter().collect()
    );
    let field = rig.ask("field", json!({"field": 1}));
    assert_eq!(
        field["affected"].as_array().unwrap().len(),
        bonds.div_ceil(32)
    );
    let support = rig.ask("support", json!({"part": Wall::part(n - 1)}));
    for key in ["group", "reachable", "pins"] {
        assert_eq!(support[key].as_array().unwrap().len(), words, "{key}");
    }
    assert_eq!(
        (&support["count"], &support["group"]),
        (&json!(12), &set([n - 1], n))
    );

    // An integer names parts of the lowest word, whatever the width.
    let same = |a: Value, b: Value| {
        assert_eq!(
            rig.ask("select", json!({"group": a})),
            rig.ask("select", json!({"group": b}))
        )
    };
    same(json!(1 << 30), set([30], n));
    same(json!([1 << 30]), set([30], n));
    // One part too many, a part that is no number, and too many words.
    rig.begin();
    for bad in [set([n], n + 32), json!([1, "2"]), json!(vec![0; 129])] {
        let reply = rig.send("detach", json!({"request": 1, "group": bad}));
        assert_eq!(
            (&reply["accepted"], &reply["code"]),
            (&json!(false), &json!(crate::RANGE)),
            "{bad}"
        );
        assert_eq!(
            rig.ask("clearance", json!({"group": bad}))["code"],
            json!(crate::RANGE)
        );
        assert_eq!(
            rig.ask("inspect", json!({"group": bad}))["available"],
            false
        );
    }
    // A repeated request answers the same in either form, and another group is another request.
    let first = accept(&mut rig, "detach", json!({"request": 1, "group": 1 << 30}));
    assert_eq!(
        rig.send("detach", json!({"request": 1, "group": set([30], n)})),
        first
    );
    assert_eq!(
        rig.send("detach", json!({"request": 1, "group": set([30, 299], n)}))["code"],
        json!(crate::ID)
    );
    accept(
        &mut rig,
        "detach",
        json!({"request": 2, "group": set([299, 298], n)}),
    );
    assert_eq!(
        rig.send("detach", json!({"request": 2, "group": set([299], n)}))["code"],
        json!(crate::ID)
    );
    rig.finish().unwrap();
}

/// The lengths and forms go by the number of parts and bonds, not by what is in a set.
#[test]
fn the_form_changes_at_33_parts() {
    for (cols, rows) in [(8, 4), (11, 3)] {
        let wall = Wall::new(cols, rows);
        let n = wall.parts();
        let mut rig = wall.rig();
        rig.step();
        let read = |rig: &Rig| {
            let rt = self::wall(rig);
            (
                json!(rt.collection.original),
                json!(rt.dispatch.moved),
                json!(rt.links.edge[0]),
                rig.state.snapshot()[4],
            )
        };
        let (anchors, moved, edge, version) = read(&rig);
        if n == 32 {
            assert_eq!(
                (anchors, moved, edge, version),
                (json!(255), json!(0), json!(3), 1)
            );
        } else {
            assert_eq!(
                (anchors, moved, edge, version),
                (json!([2047, 0]), json!([0, 0]), json!([0, 1]), 2)
            );
        }
        let mut copy = reload(&rig);
        copy.run(3);
    }
    // One mask of two parts means the same bond as their indices, in both sizes.
    let small = Size {
        parts: 32,
        bonds: 1,
    };
    let mut edge = Edge::Pair([4, 1]);
    edge.fit(small.parts);
    assert_eq!(edge, Edge::Mask(0b10010));
    edge.fit(33);
    assert_eq!(edge, Edge::Pair([1, 4]));
}

#[test]
fn array_lengths_grow_only_with_the_assembly() {
    let small = Size { parts: 3, bonds: 4 };
    assert_eq!(
        (
            small.part_rows(),
            small.bond_rows(),
            small.ring_rows(),
            small.tail_rows()
        ),
        (N, B, H, T)
    );
    assert_eq!((Size::SMALL.ring_rows(), Size::SMALL.tail_rows()), (H, T));
    let wide = Size {
        parts: 1000,
        bonds: 3800,
    };
    assert_eq!(
        (wide.part_rows(), wide.bond_rows(), wide.flag_words()),
        (1000, 3800, 119)
    );
    assert!(wide.ring_rows() >= 3800 + 5 * 1000 + 64);
}

/// The most that one tick can bring: every bond breaks, every part changes its anchor, comes loose,
/// falls asleep, lands and enters water with all the contacts that are kept for it, and 64 cues.
/// Nothing may push anything else out.
#[test]
fn a_full_tick_of_events_fits() {
    for size in [
        Size::SMALL,
        Size {
            parts: 33,
            bonds: 0,
        },
        Size {
            parts: 40,
            bonds: 400,
        },
        Size {
            parts: 700,
            bonds: 2500,
        },
    ] {
        let mut history = HistoryComponent::default();
        let mut tail = ContactTailComponent::default();
        history.fit(size);
        tail.fit(size);
        let mut count = 0u32;
        let mut event = |kind: u32| {
            count += 1;
            Event {
                kind,
                cause: count,
                ..Default::default()
            }
        };
        for tick in 1..=3 {
            let own = size.parts;
            for (kind, times) in [
                (events::BURST, 64),
                (events::BREAK, size.bonds),
                (events::ANCHOR, own),
                (events::DETACH, own),
            ] {
                (0..times).for_each(|_| events::push_regular(&mut history, tick, event(kind)));
            }
            let mut log = Observations::new(tick, size);
            for _ in 0..own {
                (0..rank::KEEP).for_each(|_| log.push(&mut history, event(events::CONTACT)));
                log.push(&mut history, event(events::SLEEP));
                log.push(&mut history, event(events::LAND));
                // Counted since assemblies can be wide. The ring of a small one keeps its length.
                if !size.small() {
                    log.push(&mut history, event(events::ENTER));
                }
            }
            log.finish(&mut history, &mut tail);
            let all = 64 + size.bonds + own * (rank::KEEP + if size.small() { 4 } else { 5 });
            let last = history.sequence;
            assert_eq!(last, tick * all as u32);
            let mut seen: Vec<u64> = (last - all as u32 + 1..=last)
                .map(|sequence| events::query("wall", Some(&history), Some(&tail), sequence))
                .map(|row| {
                    if row["available"] == json!(true) {
                        row["cause"].as_u64().unwrap()
                    } else {
                        0
                    }
                })
                .collect();
            seen.sort_unstable();
            assert!(
                seen.into_iter()
                    .eq(u64::from(last) - all as u64 + 1..=u64::from(last)),
                "{size:?}, tick {tick}"
            );
        }
    }
}

/// Break every bond in one tick and read all of its events page by page.
#[test]
fn breaking_everything_at_once_loses_no_event() {
    let wall = Wall {
        split: true,
        rate: 4000,
        impulse_scale: 0.0,
        ..Wall::new(20, 15)
    };
    let (n, bonds) = (wall.parts(), wall.edges().len());
    let mut rig = wall.rig();
    rig.step();
    let before = rig.ask("signal", json!({}))["sequence"].as_u64().unwrap();
    rig.begin();
    accept(
        &mut rig,
        "apply",
        json!({"request": 1, "mode": 3, "cause": 5}),
    );
    rig.finish().unwrap();
    rig.step();
    let events = events_after(&rig, before);
    let count = |kind: u32| {
        events
            .iter()
            .filter(|(k, ..)| *k == u64::from(kind))
            .count()
    };
    assert_eq!(
        (count(events::BREAK), count(events::DETACH)),
        (bonds, n - 20)
    );
}

/// A row of parts, all but the first loose once bond `cut` breaks.
fn row(parts: usize, groups: Vec<Vec<usize>>, split: bool) -> Wall {
    Wall {
        groups,
        split,
        impulse_scale: 0.0,
        ..Wall::new(1, parts)
    }
}

#[test]
fn a_loose_group_without_a_body_falls_only_with_split() {
    let pairs = vec![vec![2, 3], vec![3, 4], vec![4, 5, 6]];
    // Off: refused, and nothing changes.
    let mut rig = row(8, pairs.clone(), false).rig();
    rig.step();
    let before = rig.state.digest();
    rig.begin();
    let reply = rig.send(
        "detach",
        json!({"request": 1, "bond": Wall::bond(0), "cause": 7}),
    );
    assert_eq!(
        (&reply["accepted"], &reply["code"]),
        (&json!(false), &json!(POOL))
    );
    assert_eq!(rig.state.digest(), before);

    // On: the largest body first, then the first of the pool among equals. The rest are single.
    let mut rig = row(8, pairs, true).rig();
    rig.step();
    let before = rig.ask("signal", json!({}))["sequence"].as_u64().unwrap();
    rig.begin();
    accept(
        &mut rig,
        "detach",
        json!({"request": 1, "bond": Wall::bond(0), "cause": 7}),
    );
    rig.finish().unwrap();
    let mut copy = reload(&rig);
    for rig in [&mut rig, &mut copy] {
        rig.step();
        let got = bodies(rig);
        let want: Vec<(String, BTreeSet<usize>)> = [
            ("pin0", 0..1),
            ("piece1", 1..2),
            ("piece8", 2..4),
            ("piece10", 4..7),
            ("piece7", 7..8),
        ]
        .map(|(id, parts)| (format!("wall.{id}"), parts.collect()))
        .into();
        assert_eq!(got, want);
        // The bonds between the bodies are really broken, for the reason that loosened the group.
        let broken: Vec<_> = events_after(rig, before)
            .into_iter()
            .filter(|e| e.0 == u64::from(events::BREAK))
            .collect();
        assert_eq!(
            broken,
            [0, 1, 3, 6].map(|k| (
                u64::from(events::BREAK),
                Wall::part(k) as u64,
                Wall::bond(k) as u64,
                7
            ))
        );
        rig.run(20);
        assert_eq!(bodies(rig), want, "pieces do not join again");
        assert_eq!(wall(rig).dispatch.pending, 0);
    }
    assert_eq!(rig.state.digest(), copy.state.digest());

    // A part without any body still refuses, however the group is divided.
    let mut rig = Wall {
        singles: false,
        ..row(8, vec![vec![1, 2, 3], vec![4, 5, 6]], true)
    }
    .rig();
    rig.step();
    rig.begin();
    assert_eq!(
        rig.send("detach", json!({"request": 1, "bond": Wall::bond(0)}))["code"],
        json!(POOL)
    );
}

#[test]
fn released_anchors_and_restored_walls_divide_and_join() {
    // Four by four. The upper rows have bodies for each half only.
    let cols = 4;
    let half = |x: usize| -> Vec<usize> {
        (1..4)
            .flat_map(|y| [y * cols + x, y * cols + x + 1])
            .collect()
    };
    let wall = Wall {
        groups: vec![half(0), half(2)],
        split: true,
        rate: 3,
        impulse_scale: 0.0,
        ..Wall::new(cols, 4)
    };
    let n = wall.parts();
    let mut rig = wall.rig();
    rig.step();
    rig.begin();
    accept(
        &mut rig,
        "detach",
        json!({"request": 1, "group": set(cols..n, n), "cause": 21}),
    );
    rig.finish().unwrap();
    // Three bonds a tick. The division comes with the last of them, in the same handoff.
    let cut = wall.border(&(cols..n).collect()).len();
    let mut ticks = 0;
    while self::wall(&rig).dispatch.pending != 0 || self::wall(&rig).dispatch.effective != 0 {
        rig.step();
        ticks += 1;
        assert!(ticks < 40);
    }
    assert_eq!(ticks, cut.div_ceil(3));
    let all: Vec<BTreeSet<usize>> = bodies(&rig)
        .into_iter()
        .map(|(_, parts)| parts)
        .filter(|p| p.len() > 1)
        .collect();
    assert_eq!(
        all,
        [half(0), half(2)].map(|parts| parts.into_iter().collect::<BTreeSet<_>>())
    );
    // Breaking a bond inside one half while the other lies still divides only that half.
    rig.run(30);
    rig.begin();
    accept(
        &mut rig,
        "detach",
        json!({"request": 2, "group": set([half(0)[0]], n), "cause": 22}),
    );
    rig.finish().unwrap();
    rig.run(10);
    let all = bodies(&rig);
    assert!(all.iter().any(|(_, p)| p.iter().copied().eq(half(2))));
    assert_eq!(
        all.iter()
            .filter(|(id, _)| id.starts_with("wall.piece"))
            .count(),
        7
    );

    // Put all of it back, over a save in the middle of the handoff.
    for i in 0..wall.pool().len() {
        let far = [40.0 + 3.0 * i as f32, 2.0, 0.0];
        let id = format!("wall.piece{i}");
        rig.physics
            .apply(
                &id,
                world::physics::BodyAction::Teleport {
                    translation: far,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
            )
            .unwrap();
    }
    rig.begin();
    accept(&mut rig, "restore", json!({"request": 3, "group": 0}));
    rig.finish().unwrap();
    let mut rig = reload(&rig);
    rig.step();
    assert_eq!(rig.ask("signal", json!({}))["supported"], set(0..n, n));
    assert!(self::wall(&rig).links.failed.is_empty() && self::wall(&rig).links.goal.is_empty());

    // Letting go of the anchors divides the whole wall. No bond was asked to break.
    rig.begin();
    let before = rig.ask("signal", json!({}))["sequence"].as_u64().unwrap();
    accept(
        &mut rig,
        "detach",
        json!({"request": 4, "group": set(0..n, n), "cause": 33}),
    );
    rig.finish().unwrap();
    rig.run(2);
    let causes: BTreeSet<u64> = events_after(&rig, before)
        .iter()
        .filter(|e| e.0 == u64::from(events::BREAK))
        .map(|e| e.3)
        .collect();
    assert_eq!(causes, [33].into());
    assert_eq!(
        bodies(&rig).len(),
        2 + cols,
        "both halves and the lowest row"
    );
}

/// Two groups that come loose in one change keep their own causes.
#[test]
fn forced_cuts_carry_the_cause_of_their_own_group() {
    let wall = Wall {
        split: true,
        braced: false,
        impulse_scale: 0.0,
        ..Wall::new(6, 3)
    };
    let n = wall.parts();
    let mut rig = wall.rig();
    rig.step();
    let before = rig.ask("signal", json!({}))["sequence"].as_u64().unwrap();
    rig.begin();
    let (left, right) = ([12, 13], [16, 17]);
    accept(
        &mut rig,
        "detach",
        json!({"request": 1, "group": set(left, n), "cause": 41}),
    );
    accept(
        &mut rig,
        "detach",
        json!({"request": 2, "group": set(right, n), "cause": 42}),
    );
    rig.finish().unwrap();
    rig.step();
    let causes: Vec<(u64, u64)> = events_after(&rig, before)
        .iter()
        .filter(|e| e.0 == 1 || e.0 == u64::from(events::DETACH))
        .map(|e| (e.1, e.3))
        .collect();
    for (group, cause) in [(left, 41), (right, 42)] {
        for part in group.map(|i| u64::from(Wall::part(i))) {
            assert!(
                causes.contains(&(part, cause)),
                "{part} {cause}: {causes:?}"
            );
        }
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % below
    }
    fn flags(&mut self, count: usize, one_in: usize) -> Flags {
        let mut out = Flags::sized(count);
        (0..count).for_each(|k| out.mark(k, self.next(one_in) == 0));
        out
    }
}

/// What the solver should find, worked out with sets and no lookups: names per part, supported
/// parts, forced cuts.
type Found = (Vec<String>, BTreeSet<usize>, BTreeSet<usize>);

fn slow_solve(
    g: &Spec,
    failed: &BTreeSet<usize>,
    pins: &BTreeSet<usize>,
) -> Result<Found, BTreeSet<u32>> {
    let n = g.part_ids.len();
    let edges: Vec<[usize; 2]> = g
        .edge
        .iter()
        .map(|e| e.ends().unwrap().map(|i| i as usize))
        .collect();
    let flood = |from: usize, within: &BTreeSet<usize>| {
        let mut out: BTreeSet<usize> = [from].into();
        loop {
            let size = out.len();
            for (k, [i, j]) in edges.iter().enumerate() {
                if !failed.contains(&k)
                    && within.contains(i)
                    && within.contains(j)
                    && (out.contains(i) || out.contains(j))
                {
                    out.extend([*i, *j]);
                }
            }
            if out.len() == size {
                return out;
            }
        }
    };
    let every: BTreeSet<usize> = (0..n).collect();
    let mut names = vec![String::new(); n];
    let mut supported = BTreeSet::new();
    let mut cuts = BTreeSet::new();
    let mut wrong = BTreeSet::new();
    let mut loose = 0;
    let made: Vec<BTreeSet<usize>> = g.masks.iter().map(|m| m.iter().collect()).collect();
    for i in 0..n {
        let group = flood(i, &every);
        if group.first() != Some(&i) {
            continue;
        }
        if group.iter().any(|i| pins.contains(i)) {
            for i in &group {
                match &g.hold[*i] {
                    Some(id) => names[*i] = id.clone(),
                    None => drop(wrong.insert(MISSING)),
                }
            }
            supported.extend(&group);
            continue;
        }
        let mut left = group.clone();
        while !left.is_empty() {
            let fits = |row: &usize| {
                if g.split || made[*row] == group {
                    let set = &made[*row];
                    set.is_subset(&left) && flood(*set.first().unwrap(), set) == *set
                } else {
                    false
                }
            };
            // The exact body if there is one, else the largest, and the first of those.
            let best = (0..made.len())
                .filter(fits)
                .max_by_key(|row| (made[*row].len(), std::cmp::Reverse(*row)));
            let Some(row) = best else {
                wrong.insert(POOL);
                loose += 1;
                break;
            };
            loose += 1;
            for i in &made[row] {
                left.remove(i);
                names[*i] = g.pool[row].clone().unwrap();
            }
        }
        cuts.extend((0..edges.len()).filter(|k| {
            let [i, j] = edges[*k];
            !failed.contains(k) && group.contains(&i) && names[i] != names[j]
        }));
    }
    if loose > g.limit {
        wrong.insert(LIMIT);
    }
    if wrong.is_empty() {
        Ok((names, supported, cuts))
    } else {
        Err(wrong)
    }
}

fn random_spec(r: &mut Random, trial: usize) -> Spec {
    let n = 2 + r.next(if trial % 25 == 0 { 70 } else { 12 });
    let b = 1 + r.next(3 * n);
    let mut edges = BTreeSet::new();
    for _ in 0..b {
        // Mostly near neighbours, so that groups of all sizes come about.
        let i = r.next(n);
        let j = if r.next(4) == 0 {
            r.next(n)
        } else {
            (i + 1 + r.next(3)) % n
        };
        if i != j {
            edges.insert([i.min(j) as u32, i.max(j) as u32]);
        }
    }
    let edge: Vec<Edge> = edges.into_iter().map(Edge::Pair).collect();
    let mut masks: Vec<BTreeSet<usize>> = Vec::new();
    for i in 0..n {
        if trial % 5 != 0 || r.next(9) != 0 {
            masks.push([i].into());
        }
    }
    for _ in 0..r.next(3 * n) {
        let (from, len) = (r.next(n), 2 + r.next(6));
        let set: BTreeSet<usize> = (from..n.min(from + len))
            .filter(|_| r.next(7) != 0)
            .collect();
        if !set.is_empty() && !masks.contains(&set) {
            masks.insert(r.next(masks.len() + 1), set);
        }
    }
    let mut hold: Vec<_> = (0..n).map(|i| Some(format!("h{i}"))).collect();
    if trial % 7 == 0 {
        hold[r.next(n)] = None;
    }
    Spec {
        revision: 1,
        part_ids: (1..=n as u32).collect(),
        bonds: (1..=edge.len() as u32).collect(),
        edge,
        hold,
        free: false,
        split: trial % 4 != 0,
        rate: 1 + r.next(6) as u32,
        limit: if trial % 6 == 0 {
            1 + r.next(n) as u32
        } else {
            2 * n as u32
        },
        pool: (0..masks.len()).map(|i| Some(format!("p{i}"))).collect(),
        masks: masks
            .into_iter()
            .map(|set| set.into_iter().collect())
            .collect(),
    }
}

#[test]
fn solver_and_preflight_match_a_naive_reference() {
    let mut r = Random(0x5eed_cafe_f00d);
    let mut tally = [[0usize; 2]; 4];
    for trial in 0..2_000 {
        let spec = random_spec(&mut r, trial);
        let (n, b) = (spec.part_ids.len(), spec.bonds.len());
        let g = Graph::new(spec.clone());
        let pins: PartSet = (0..n).filter(|_| r.next(n) < 2).collect();
        let held: BTreeSet<usize> = pins.iter().collect();
        let chance = 1 + r.next(5);
        let start = r.flags(b, chance);
        let set = |f: &Flags| -> BTreeSet<usize> { f.iter().collect() };

        let fast = g.solve(&start, &pins);
        match (&fast, slow_solve(&spec, &set(&start), &held)) {
            (Ok(fast), Ok((names, supported, cuts))) => {
                let mut got = vec![None; n];
                g.name(&fast.owners, &mut got);
                assert_eq!(
                    got,
                    names.into_iter().map(Some).collect::<Vec<_>>(),
                    "trial {trial}"
                );
                assert_eq!(fast.supported.iter().collect::<BTreeSet<_>>(), supported);
                assert_eq!(
                    fast.cuts
                        .iter()
                        .map(|k| *k as usize)
                        .collect::<BTreeSet<_>>(),
                    cuts
                );
                assert!(spec.split || cuts.is_empty());
                let count = (0..n)
                    .filter(|i| !pins.has(*i))
                    .filter_map(|i| {
                        let slot = fast.owners.slot[i];
                        (slot != NONE
                            && fast.owners.first(slot) == Some(i)
                            && g.row(slot).is_some())
                        .then_some(())
                    })
                    .count();
                assert_eq!(fast.count as usize, count);
                // Once the cuts have broken too, the answer is the same and asks for no more.
                let mut after = start.clone();
                fast.cuts.iter().for_each(|k| after.mark(*k as usize, true));
                let again = g.solve(&after, &pins).unwrap();
                assert!(
                    again.owners == fast.owners
                        && again.cuts.is_empty()
                        && again.count == fast.count
                );
                tally[usize::from(spec.split)][usize::from(!cuts.is_empty())] += 1;
            }
            (Err(code), Err(codes)) => assert!(
                codes.contains(code),
                "trial {trial}: {code} is none of {codes:?}"
            ),
            (fast, slow) => panic!("trial {trial}: {fast:?} but {slow:?}"),
        }

        // Follow the ticks to a random goal. The check beforehand must come to the same end.
        let goal = match trial % 5 {
            0 => {
                let mut all = start.clone();
                (0..b).for_each(|k| all.mark(k, true));
                all
            }
            1 => {
                let mut more = r.flags(b, 3);
                more.add(&start);
                more
            }
            _ => {
                let chance = 1 + r.next(4);
                r.flags(b, chance)
            }
        };
        if !g.pending(&start, &goal) {
            continue;
        }
        let (mut now, mut then) = (set(&start), set(&goal));
        let mut wrong = None;
        while wrong.is_none() && now != then {
            for k in now
                .symmetric_difference(&then)
                .copied()
                .take(spec.rate as usize)
                .collect::<Vec<_>>()
            {
                if !now.remove(&k) {
                    now.insert(k);
                }
            }
            match slow_solve(&spec, &now, &held) {
                Ok((_, _, cuts)) => {
                    now.extend(&cuts);
                    then.extend(&cuts);
                }
                Err(codes) => wrong = Some(codes),
            }
        }
        let quick = if spec.split {
            partition::divided(&g, start.clone(), goal.clone(), &pins)
        } else {
            partition::preflight(&g, &start, &goal, &pins)
        };
        assert_eq!(
            quick.is_ok(),
            wrong.is_none(),
            "trial {trial}: {quick:?} but {wrong:?}"
        );
        tally[2 + usize::from(spec.split)][usize::from(quick.is_ok())] += 1;
    }
    assert!(
        tally.iter().skip(1).flatten().all(|count| *count > 50),
        "{tally:?}"
    );
}

/// Random commands at a wide wall. What was accepted must never fail in a later tick, and a save
/// at any tick goes on in the same way.
#[test]
fn accepted_commands_never_fail_later() {
    for trial in 0..6u64 {
        let mut r = Random(trial * 7919 + 13);
        let (cols, rows) = (6 + r.next(6), 5 + r.next(4));
        let n = cols * rows;
        let groups: BTreeSet<Vec<usize>> = (0..40)
            .map(|_| {
                let (a, b) = (r.next(cols), r.next(rows));
                let (c, d) = (a + 1 + r.next(cols - a), b + 1 + r.next(rows - b));
                (b..d)
                    .flat_map(|y| (a..c).map(move |x| y * cols + x))
                    .collect()
            })
            .filter(|group: &Vec<usize>| group.len() > 1)
            .collect();
        let wall = Wall {
            groups: groups.into_iter().collect(),
            split: trial != 0,
            // Without a body for every part, breaks are refused now and then.
            singles: trial % 3 != 2,
            active: if trial == 4 { 12 } else { 400 },
            rate: 1 + r.next(12) as u32,
            impulse_scale: 0.05,
            ..Wall::new(cols, rows)
        };
        let mut rig = wall.rig();
        let mut request = 1;
        let mut answers = [0; 2];
        let mut copy: Option<Rig> = None;
        for tick in 1..=120u32 {
            rig.begin();
            if let Some(copy) = &mut copy {
                copy.begin();
            }
            for _ in 0..r.next(3) {
                let some = |r: &mut Random| -> Vec<usize> {
                    (0..1 + r.next(3)).map(|_| r.next(n)).collect()
                };
                let group = set(some(&mut r), n);
                let bond = Wall::bond(r.next(wall.edges().len()));
                let point = [
                    r.next(100) as f32 * 0.05 - 2.5,
                    r.next(100) as f32 * 0.03,
                    0.0,
                ];
                let (method, mut args) = match r.next(8) {
                    0 | 1 => (
                        "apply",
                        json!({"mode": 3, "shape": 1, "point": point, "extent": [0.7, 0, 0], "cause": 3}),
                    ),
                    2 => (
                        "apply",
                        json!({"amount": 0.7, "duration": 9, "delay": 2, "shape": 1, "point": point, "extent": [1.5, 0, 0]}),
                    ),
                    3 => ("detach", json!({"group": group, "cause": 4})),
                    4 => ("detach", json!({"bond": bond, "cause": 5})),
                    5 => ("connect", json!({"bond": bond})),
                    6 => ("anchor", json!({"group": group, "release": r.next(2) == 0})),
                    _ => (
                        "restore",
                        json!({"group": if r.next(2) == 0 { json!(0) } else { group }}),
                    ),
                };
                args["request"] = json!(request);
                let reply = rig.send(method, args.clone());
                if let Some(copy) = &mut copy {
                    assert_eq!(copy.send(method, args), reply);
                }
                let accepted = reply["accepted"] == json!(true);
                answers[usize::from(accepted)] += 1;
                request += u32::from(accepted);
            }
            rig.finish()
                .unwrap_or_else(|e| panic!("trial {trial}, tick {tick}: {e}"));
            if let Some(copy) = &mut copy {
                copy.finish().unwrap();
                assert_eq!(
                    copy.state.digest(),
                    rig.state.digest(),
                    "trial {trial}, tick {tick}"
                );
            }
            if tick % 40 == 7 {
                copy = Some(reload(&rig));
            }
        }
        assert!(
            answers.iter().all(|count| *count > 10),
            "trial {trial}: {answers:?}"
        );
    }
}

#[test]
fn damaged_wide_saves_are_refused() {
    let mut rig = Wall {
        split: true,
        ..Wall::new(10, 5)
    }
    .rig();
    rig.begin();
    accept(
        &mut rig,
        "apply",
        json!({"request": 1, "mode": 3, "shape": 1, "point": [0, 2, 0], "extent": [0.8, 0, 0]}),
    );
    rig.finish().unwrap();
    let saved = rig.state.snapshot();
    assert_eq!(&saved[..8], b"PEDE\x02\0\0\0");
    let load = |bytes: &[u8]| DestructionState::default().restore(bytes);
    load(&saved).unwrap();
    for end in (0..saved.len()).step_by(97) {
        assert!(
            load(&saved[..end]).is_err(),
            "{end} bytes of {}",
            saved.len()
        );
    }
    // Any damage gives an error or another valid state. It never panics or asks for a huge buffer.
    let mut r = Random(77);
    for _ in 0..3_000 {
        let mut bytes = saved.clone();
        let at = 8 + r.next(bytes.len() - 12);
        let word = [u32::MAX, 1 << 30, 5000, 0][r.next(4)];
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
        let _ = load(&bytes);
    }
    // The old version has no room for it.
    let mut old = saved;
    old[4] = 1;
    assert!(load(&old).is_err());
}
