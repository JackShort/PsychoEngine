//! Unsupported controller contacts on the rounded edge of a riser.
use super::*;

#[test]
fn an_unweighted_foot_descends_to_its_own_support_before_replanning() {
    for sign in [-1., 1.] {
        for [x, y, z] in [
            [1.1946499, 16.02754, 3.4893508],
            [1.2183949, 16.112494, 3.0074413],
            [1.2183949, 16.112494, 2.8125],
        ] {
            let (t, mut p, m, g) = stairs(
                [x * sign, y + 0.77, z],
                [0.3125 * sign, 16.54, 1.5625],
                0.295,
                Some(16.),
            );
            let mut last = y;
            let mut edge = false;
            let mut lowest = y;
            let a = journey(&m, &t, &mut p, &g, 220, 3, |tick, p, _| {
                let b = p.pose("walker").unwrap();
                let height = b.translation[1] - 0.77;
                lowest = lowest.min(height);
                edge |= !b.grounded
                    && b.movement
                        .as_ref()
                        .is_some_and(|m| m.blocked && m.hits.iter().any(|h| h.normal[1] > 0.));
                assert!(
                    height >= 15.999 && height - last <= 0.299 && last - height <= 0.055,
                    "{tick} {last} {height}"
                );
                last = height;
            });
            let r = a.agents.report("walker").unwrap();
            assert!(edge && a.seen.contains("falling"), "{x} {r}");
            assert!(a.arrived.contains_key("walker"), "{x} {r}");
            assert!(lowest <= 16.001, "{lowest}");
            assert!(r["plans"].as_u64().unwrap() <= 2, "{r}");
        }
    }
}

#[test]
fn a_side_contact_cannot_snap_to_a_lower_deck_or_a_void() {
    for void in [false, true] {
        let start = [1.1946499, 16.79754, 3.4893508];
        let (t, mut p, mut prior, g) = stairs(start, [0.3125, 16.135, 3.4375], 0.295, Some(15.5));
        if void {
            p.remove("ground").unwrap();
        }
        prior
            .config
            .profiles
            .get_mut("walk")
            .unwrap()
            .support_radius = Some(0.03);
        let m = Mesh::bake(&prior.config, &t, -2., &p).unwrap();
        let mut contact = false;
        let run = journey(&m, &t, &mut p, &g, 10, 3, |_, p, _| {
            let pose = p.pose("walker").unwrap();
            contact |= pose.movement.as_ref().is_some_and(|m| m.blocked);
            assert!(!pose.grounded);
            assert!((pose.translation[1] - start[1]).abs() < 0.001);
        });
        assert!(contact && !run.seen.contains("falling"), "{:?}", run.seen);
    }
}
