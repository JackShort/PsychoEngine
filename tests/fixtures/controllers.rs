//! A portable controller guest, built as docs/controller-extensions.md shows.
//! Compile with only the Rust guest SDK returned by plugin.inspect.
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
const WALK: u32 = key("walk");
const FIRST: u32 = key("e000");
const GATE: u32 = key("gate");
const OUT: u32 = key("proof");
type Stats = [u32; 44];

fn inspect_nav(stats: &mut Stats) {
    let n = navigation::<NavProfile>(0, 0, 0, 0, &mut []);
    if n == 0 {
        return;
    } // plugin.run's deliberately unconfigured scene
    assert_eq!(n, 2);
    stats[12] = n as u32;
    let mut profiles = [NavProfile::default(); 2];
    assert_eq!(navigation(0, 0, 0, 0, &mut profiles), 2);
    assert_eq!(profiles[0].profile, WALK);
    assert_eq!(profiles[1].profile, key("wide"));
    let count = profiles[0].cell_count;
    let mut selected = [NavProfile::default(); 1];
    assert_eq!(navigation(WALK, FIRST, 0, 0, &mut selected), 1);
    let profile = selected[0];
    assert_eq!(profile.version, NAV_VERSION);
    assert_eq!(profile.tick, stats[0]);
    assert_eq!(profile.width, 16);
    assert_eq!(profile.height, 16);
    assert_eq!(profile.body_height, 1.);
    assert_eq!(profile.radius, 0.2);
    assert_eq!(profile.cell_count, count);
    assert_ne!(profile.live_revision, profiles[0].live_revision);
    assert_eq!(navigation(WALK, 0, NAV_BAKED, 0, &mut selected), 1);
    assert_eq!(selected[0].live_revision, [0; 8]);
    assert_eq!(selected[0].static_revision, profile.static_revision);
    stats[24..32].copy_from_slice(&profile.static_revision);
    stats[32..40].copy_from_slice(&profile.live_revision);

    // Every span and its contiguous directed-edge indices.
    let n = navigation::<NavCell>(WALK, FIRST, 0, 0, &mut []);
    assert_eq!(n, count as usize);
    let mut cells = [NavCell::default(); 128];
    let mut seen_edges = 0;
    for start in (0..n).step_by(128) {
        let take = navigation(WALK, FIRST, 0, start, &mut cells);
        assert_eq!(take, 128.min(n - start));
        if start == 0 {
            assert_eq!(take, 128);
        }
        for (i, c) in cells[..take].iter().enumerate() {
            assert_eq!(c.cell, (start + i) as u32);
            assert_eq!(c.first_edge, seen_edges);
            seen_edges += c.edge_count;
            assert_eq!(c.support, GROUND);
            assert!(c.clearance_radius > 0.2 && c.clearance_height >= 1.);
            assert_eq!(c.flags & (NAV_TERRAIN | NAV_LIVE), NAV_TERRAIN | NAV_LIVE);
            assert!(c.floor[1].abs() < 0.001 && c.normal[1] > 0.999);
            if c.flags & NAV_BLOCKED != 0 {
                stats[16] += 1;
            }
            if c.blocked_by == GATE {
                stats[17] += 1;
            }
            stats[13] += 1;
        }
    }
    assert_eq!(navigation(WALK, 0, NAV_BAKED, usize::MAX, &mut cells), 0);
    assert_eq!(navigation(WALK, 0, NAV_BAKED, 0, &mut cells), 128);
    assert!(
        cells
            .iter()
            .all(|c| c.flags & (NAV_BLOCKED | NAV_LIVE) == 0)
    );
    assert_eq!(seen_edges, profile.edge_count);
    let n = navigation::<NavEdge>(WALK, 0, NAV_BAKED, 0, &mut []);
    assert_eq!(n, seen_edges as usize);
    let mut edges = [NavEdge::default(); 128];
    assert_eq!(navigation(WALK, FIRST, 0, 0, &mut edges), 128);

    for start in (0..n).step_by(128) {
        let take = navigation(WALK, 0, NAV_BAKED, start, &mut edges);
        assert_eq!(take, 128.min(n - start));
        for (i, e) in edges[..take].iter().enumerate() {
            assert!(e.cost_mm > 0 && e.from < count && e.to < count);
            if e.flags & NAV_DIAGONAL != 0 {
                assert!(e.sides.iter().all(|s| *s < count));
                stats[40] += 1;
            }
            if e.flags & NAV_LINK != 0 {
                assert_eq!(e.link, key("crossing"));
                let mut live = [NavEdge::default(); 1];
                assert_eq!(navigation(WALK, FIRST, 0, start + i, &mut live), 1);
                assert_eq!(live[0].cost_mm, e.cost_mm);
                if live[0].flags & NAV_BLOCKED != 0 {
                    assert_eq!(live[0].blocked_by, GATE);
                    stats[18] += 1;
                }
                stats[22] = e.cost_mm;
                stats[41] += 1;
            }
            stats[14] += 1;
        }
    }
    let mut links = [NavLink::default(); 2];
    let n = navigation(WALK, FIRST, 0, 0, &mut links);
    assert_eq!(n, 1);
    let l = links[0];
    assert_eq!(l.kind, NAV_DOOR);
    assert_eq!(l.body, GATE);
    assert!(l.cells[0] < count && l.cells[1] < count);
    assert_eq!(l.flags & NAV_BIDIRECTIONAL, NAV_BIDIRECTIONAL);
    stats[15] = n as u32;
    stats[19] = u32::from(l.flags & NAV_BLOCKED != 0);
    stats[20] = l.id;
    stats[21] = l.width.to_bits();
    assert_eq!(navigation(key("wide"), 0, 0, 0, &mut links), 1);
    assert!(links[0].flags & NAV_UNAVAILABLE != 0);
    assert_eq!(links[0].cells, [NAV_NONE; 2]);
}

fn read(ids: &[u32], stats: &mut Stats) {
    let mut rows = [Movement::default(); 64];
    let mut hits = [Hit::default(); 1024];
    assert_eq!(movement(ids, &mut rows, &mut hits), ids.len());
    let mut next = 0;
    for (id, m) in ids.iter().zip(&rows) {
        assert_eq!(m.version, CONTROLLER_VERSION);
        assert_eq!(*id, m.entity);
        assert_eq!(m.tick, stats[0]);
        assert_eq!(
            m.flags & (MOVEMENT_READY | MOVEMENT_TRUNCATED),
            MOVEMENT_READY
        );
        assert_eq!(m.first_hit, next);
        assert_eq!(m.hit_count, m.total_hits);
        next += m.hit_count;
        if m.flags & MOVEMENT_GROUNDED != 0 {
            stats[2] += 1;
        }
        if m.flags & MOVEMENT_BLOCKED != 0 {
            stats[3] += 1;
        }
        stats[4] += m.hit_count;
        for h in &hits[m.first_hit as usize..next as usize] {
            if h.id == GATE {
                assert!(h.normal[0] < -0.9);
                stats[5] += 1;
            }
        }
        if *id == FIRST {
            stats[6] = m.support;
            stats[7] = m.flags;
            stats[8] = m.translation[0].to_bits();
            stats[9] = m.displacement[0].to_bits();
            stats[10] = m.normal[1].to_bits();
            stats[42] = m.total_hits;
            let mut probe = [Movement::default(); 1];
            assert_eq!(movement(&[FIRST], &mut probe, &mut []), 1);
            assert_eq!(probe[0].total_hits, m.total_hits);
            assert_eq!(probe[0].hit_count, 0);
            assert_eq!(probe[0].flags & MOVEMENT_TRUNCATED != 0, m.total_hits > 0);
            stats[43] = probe[0].flags;
        }
    }
    stats[11] += 1;
}

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    let mut stats: Stats = [0; 44];
    if token == key("last") {
        let mut raw = [0; 176];
        let n = channel(OUT, &mut raw);
        if n != 0 {
            assert_eq!(n, raw.len());
            for (v, bytes) in stats.iter_mut().zip(raw.chunks_exact(4)) {
                *v = u32::from_le_bytes(bytes.try_into().unwrap());
            }
        }
        result(key("rows"), &stats);
        return 0;
    }
    let tick = frame().tick;
    stats[0] = tick;
    let page = if tick % 2 == 0 { 32 } else { 64 };
    let mut ids = [0; 64];
    let mut requests = [Move::default(); 64];
    let mut start = 0;
    loop {
        let n = members(key("Walker"), start, &mut ids[..page]);
        if n == 0 {
            break;
        }
        if token == PRE_PHYSICS {
            for (v, id) in requests.iter_mut().zip(&ids[..n]) {
                let dx = if *id == FIRST { 0.40 } else { 0.035 };
                *v = Move::new(*id, [dx, -0.01, 0.]);
            }
            assert_eq!(move_batch(&requests[..n]), n);
        } else {
            assert_eq!(token, POST_PHYSICS);
            read(&ids[..n], &mut stats);
        }
        start += n;
    }
    if token == POST_PHYSICS {
        stats[1] = start as u32;
        stats[23] = page as u32;
        inspect_nav(&mut stats);
        publish(OUT, &stats);
    }
    0
}
