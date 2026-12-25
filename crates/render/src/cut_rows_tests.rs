use super::*;
use art::refinement::Node;

/// A root over `leaves` leaves of 384 indices each.
fn group(slot: u32, leaves: u32) -> Group {
    let leaf = Node { min: [-1.; 3], max: [1.; 3], geometry: [32, 0, 384], children: [0; 2], error: 0. };
    let root = Node { geometry: [0, 0, 96], children: [1, leaves], error: 0.1, ..leaf };
    let nodes = std::iter::once(root).chain((0..leaves).map(|i| Node { geometry: [32, i * 384, 384], ..leaf })).collect();
    Group { slot, nodes, roots: 1, pixels: 1.25, ..Default::default() }
}
const BINDING: u64 = 1 << 30;
/// The tables of a world whose cells place `groups`, with nothing standing.
fn open(groups: &[Group], limits: Limits, budget: usize) -> Ledger {
    let mut l = Ledger::new(groups, (0..groups.len()).collect(), &Jobs::default());
    assert!(l.open(Room::default(), (limits, BINDING, budget)));
    l
}
/// Every node belongs to one row or one gap, and no two gaps touch.
fn check(l: &Ledger) {
    let mut spans = l.rows.iter().map(|r| r.span).filter(|s| s[1] > 0).collect::<Vec<_>>();
    let taken = spans.len();
    spans.extend(l.gaps.iter().map(|(&a, &n)| [a, n]));
    spans.sort_unstable();
    let mut at = 0;
    for [first, count] in spans {
        assert_eq!(first, at, "{:?}", l.gaps);
        at = first + count;
    }
    assert_eq!(at as usize, l.room.nodes);
    assert!(l.gaps.iter().zip(l.gaps.iter().skip(1)).all(|(a, b)| a.0 + a.1 < *b.0));
    assert_eq!(taken + l.empty.len(), l.rows.len());
    let idle = l.idle.values().map(Vec::len).sum::<usize>();
    assert_eq!((idle, l.held.rows), (l.order.len(), taken - idle));
}
/// Stand these copies, by key, and finish every change of room. Returns how
/// often the room changed.
fn stand(l: &mut Ledger, now: &mut BTreeMap<u32, (usize, Option<usize>)>, copies: &[(u32, usize)]) -> usize {
    let gone = now.keys().copied().filter(|k| !copies.iter().any(|c| c.0 == *k)).collect::<Vec<_>>();
    for k in gone {
        if let Some((_, Some(row))) = now.remove(&k) {
            l.release(row);
        }
    }
    copies.iter().for_each(|&(k, g)| {
        now.entry(k).or_insert((g, None));
    });
    let wanted = now.values().fold(l.shared(), |s, c| s.add(l.load(c.0)));
    let mut moves = 0;
    loop {
        l.expect(wanted, true);
        for (g, row) in now.values_mut().filter(|c| c.1.is_none()) {
            *row = l.claim(*g);
        }
        check(l);
        let Some(plan) = l.plan() else { return moves };
        l.moved(&plan);
        check(l);
        moves += 1;
        assert!(moves < 8, "the room never settles");
    }
}
fn cell(k: u32, models: &[usize]) -> Vec<(u32, usize)> {
    models.iter().enumerate().map(|(i, &g)| (k * 100 + i as u32, g)).collect()
}

#[test]
fn the_room_follows_the_live_cells_and_not_the_world() {
    let near = (0..10).map(|i| group(i, 684)).collect::<Vec<_>>();
    let world = (0..60).map(|i| group(i, 684)).collect::<Vec<_>>();
    let cells = (0..25).flat_map(|c| cell(c, &(0..10).collect::<Vec<_>>())).collect::<Vec<_>>();
    let mut rooms = vec![];
    for groups in [&near, &world] {
        let mut l = open(groups, Limits::PORTABLE, 8 << 20);
        let mut now = BTreeMap::new();
        assert!(stand(&mut l, &mut now, &cells) > 0);
        assert!(now.values().all(|c| c.1.is_some()), "a copy lacks its rows");
        let need = 250 * 685;
        assert!(l.room.nodes >= need && l.room.nodes <= need * 3 / 2, "{:?}", l.room);
        assert!(l.room.rows >= 250 && l.room.output == 8 << 20);
        rooms.push(l.room);
    }
    assert_eq!(rooms[0], rooms[1], "fifty more models in other regions cost room");
    // Two cells need far less.
    let mut l = open(&world, Limits::PORTABLE, 8 << 20);
    stand(&mut l, &mut BTreeMap::new(), &cells[..20]);
    assert!(l.room.nodes < rooms[0].nodes / 3 && l.room.output < 8 << 20);
}

#[test]
fn a_walk_along_a_border_changes_nothing_and_a_long_calm_shrinks_once() {
    let groups = (0..4).map(|i| group(i, 300 + i * 90)).collect::<Vec<_>>();
    let mut l = open(&groups, Limits::PORTABLE, 2 << 20);
    let mut now = BTreeMap::new();
    let row = |x: u32| (x..x + 5).flat_map(|x| (0..5).flat_map(move |z| cell(x * 16 + z, &[(x % 4) as usize, (z % 4) as usize, 1]))).collect::<Vec<_>>();
    stand(&mut l, &mut now, &row(0));
    // Both columns stand while one leaves, as during a handover.
    let both = row(0).into_iter().chain(row(1)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    stand(&mut l, &mut now, &both);
    let room = l.room;
    l.changes.clear();
    for i in 0..4 * CALM {
        let step = [&row(0), &both, &row(1), &both][i as usize / 7 % 4].clone();
        assert_eq!(stand(&mut l, &mut now, &step), 0, "frame {i}");
    }
    assert_eq!(l.room, room);
    // The rows a cell left are still there when it returns.
    assert!(l.changes.is_empty(), "{} rows written again", l.changes.len());
    // An almost empty place gives the room back, late and only once.
    let few = cell(9999, &[0]);
    let (mut moves, mut first) = (0, None);
    for i in 0..5 * CALM {
        let n = stand(&mut l, &mut now, &few);
        moves += n;
        if n > 0 {
            first = first.or(Some(i));
        }
    }
    assert!(moves == 1 && first.unwrap() >= CALM - 1, "{moves} at {first:?}");
    assert!(l.room.nodes < room.nodes / 4 && l.room.output < room.output);
    assert!(now.values().all(|c| c.1.is_some()));
}

#[test]
fn a_teleport_swaps_every_row_a_few_at_a_time() {
    let groups = (0..20).map(|i| group(i, 684)).collect::<Vec<_>>();
    let mut l = open(&groups, Limits::PORTABLE, 8 << 20);
    let mut now = BTreeMap::new();
    let place = |at: u32, first: usize| (0..25).flat_map(|c| cell(at + c, &(first..first + 10).collect::<Vec<_>>())).collect::<Vec<_>>();
    stand(&mut l, &mut now, &place(0, 0));
    let room = l.room;
    l.changes.clear();
    now.values().for_each(|c| l.release(c.1.unwrap()));
    let mut there = place(1000, 10).into_iter().map(|(_, g)| (g, None)).collect::<Vec<(usize, Option<usize>)>>();
    let wanted = there.iter().fold(l.shared(), |s, c| s.add(l.load(c.0)));
    let mut frames = 0;
    while there.iter().any(|c| c.1.is_none()) {
        l.expect(wanted, false);
        for (g, row) in there.iter_mut().filter(|c| c.1.is_none()) {
            *row = l.claim(*g);
        }
        let written = l.changes.drain(..).filter(|c| matches!(c, Change::Write(_))).count() * 685;
        assert!(written > 0 && written <= RATION + 685, "{written} nodes in a frame");
        assert_eq!(l.plan(), None);
        check(&l);
        frames += 1;
    }
    assert!((4..=8).contains(&frames), "{frames}");
    assert_eq!(l.room, room);
}

#[test]
fn cells_that_share_a_model_hold_rows_of_their_own_and_pass_them_on() {
    let groups = [group(3, 20), group(5, 20)];
    let mut l = open(&groups, Limits::PORTABLE, 1 << 20);
    assert_eq!((l.group(3, 0), l.group(5, 0), l.group(4, 0)), (Some(0), Some(1), None));
    let mut now = BTreeMap::new();
    stand(&mut l, &mut now, &[(1, 0), (2, 0)]);
    let [a, b] = [now[&1].1.unwrap(), now[&2].1.unwrap()];
    let [(g, first), (h, second)] = [l.row(a).unwrap(), l.row(b).unwrap()];
    assert!(a != b && g == h && first[0] + first[1] <= second[0]);
    l.changes.clear();
    // The next cell with that model takes the rows of the one that left.
    stand(&mut l, &mut now, &[(2, 0), (3, 0)]);
    assert_eq!(now[&3].1, Some(a));
    assert!(l.changes.is_empty());
    // Another model gets new ones.
    stand(&mut l, &mut now, &[(2, 0), (4, 1)]);
    assert!(now[&4].1.is_some_and(|r| r != a) && l.changes == [Change::Write(now[&4].1.unwrap())]);
}

#[test]
fn a_full_room_leaves_copies_without_rows_and_takes_them_back() {
    let groups = (0..3).map(|i| group(i, 99 + i)).collect::<Vec<_>>();
    // Each takes two blocks.
    let limits = Limits { placed_nodes: 5_800, ..Limits::PORTABLE };
    let mut l = open(&groups, limits, 1 << 20);
    let all = (0..60).map(|k| (k, k as usize % 3)).collect::<Vec<_>>();
    let mut now = BTreeMap::new();
    stand(&mut l, &mut now, &all);
    assert_eq!(l.room.nodes, 5_760);
    let held = now.values().filter(|c| c.1.is_some()).count();
    assert!((43..=45).contains(&held), "{held}");
    assert!(!l.possible(now.values().fold(Load::default(), |s, c| s.add(l.load(c.0)))));
    // As others leave, the rest find room, also between the gaps.
    stand(&mut l, &mut now, &all.iter().copied().filter(|c| c.0 % 2 == 0).collect::<Vec<_>>());
    assert!(now.values().all(|c| c.1.is_some()));
    // The card refuses more. What stands keeps its rows, and it asks again.
    let mut l = open(&groups, Limits::PORTABLE, 1 << 20);
    let mut now = BTreeMap::new();
    stand(&mut l, &mut now, &all[..20]);
    let room = l.room;
    let wanted = (0..200).fold(Load::default(), |s, k| s.add(l.load(k % 3)));
    l.expect(wanted, true);
    assert!(l.plan().is_some());
    l.refused();
    assert!((0..CALM - 1).all(|_| l.plan().is_none()));
    assert_eq!(l.room, room);
    assert!((0..3).any(|_| l.plan().is_some_and(|p| p.room.nodes > room.nodes)));
}

#[test]
fn nodes_move_together_when_only_gaps_are_left() {
    let groups = [group(0, 99), group(1, 399)];
    let limits = Limits { placed_nodes: 5_120, ..Limits::PORTABLE };
    let mut l = open(&groups, limits, 1 << 20);
    let mut now = BTreeMap::new();
    stand(&mut l, &mut now, &(0..40).map(|k| (k, 0)).collect::<Vec<_>>());
    // Every second copy leaves. No gap holds the larger model.
    let mut left = (0..40).step_by(2).map(|k| (k, 0)).collect::<Vec<_>>();
    left.extend((100..105).map(|k| (k, 1)));
    assert_eq!(stand(&mut l, &mut now, &left), 1);
    assert!(now.values().all(|c| c.1.is_some()));
}
