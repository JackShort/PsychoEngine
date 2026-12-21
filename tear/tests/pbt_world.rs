//! P-WORLD: tear-pbt properties for PsychoEngine world simulation primitives:
//! streamed level cell extents/addresses/rebasing, curved physics solids,
//! terrain height fields, and BVH spatial point index.

use std::collections::BTreeSet;
use tear_pbt::prelude::*;
use world::{
    Shape, Terrain, Landform,
    geometry::PointIndex,
    levels::{
        cells::{Address, Cell, Grid},
        stream::{self, Extent, MAX_CELLS},
    },
};

#[tear_pbt::test(runs = 300)]
fn p_world_1_stream_extent_volume_never_overflows_or_wraps() {
    let coord = gens::one_of([
        gens::i32_range(-10..=10),
        gens::i32_range(-10_000_000..=10_000_000),
        gens::i32_range(i32::MIN..=i32::MAX),
    ]);
    let cell = gens::tuple((coord.clone(), coord.clone(), coord));
    property(gens::tuple((cell.clone(), cell)), |cx, (a, b)| {
        let min = [a.0, a.1, a.2];
        let max = [b.0, b.1, b.2];
        let ext = Extent { min, max };
        let ordered = (0..3).all(|i| min[i] <= max[i]);
        let vol = ext.volume();
        if !ordered {
            cx.collect("empty-extent");
            prop_assert_eq!(vol, 0, "P-WORLD-1@empty-volume");
            prop_assert!(!ext.contains(min) || !ext.contains(max), "P-WORLD-1@empty-contains");
        } else {
            cx.collect("valid-extent");
            // Exact arbitrary-precision volume via u128 to check against overflow/wrapping!
            let dx = (i128::from(max[0]) - i128::from(min[0]) + 1) as u128;
            let dy = (i128::from(max[1]) - i128::from(min[1]) + 1) as u128;
            let dz = (i128::from(max[2]) - i128::from(min[2]) + 1) as u128;
            let exact = dx * dy * dz;
            if exact > u128::from(MAX_CELLS) {
                cx.collect("over-cap");
                prop_assert!(
                    vol > MAX_CELLS,
                    "P-WORLD-1@no-wrap-bypass: exact={exact} > MAX_CELLS, but volume()={vol}"
                );
            } else {
                prop_assert_eq!(vol as u128, exact, "P-WORLD-1@exact-volume");
            }
            prop_assert!(ext.contains(min), "P-WORLD-1@contains-min");
            prop_assert!(ext.contains(max), "P-WORLD-1@contains-max");
        }
    })
    // Pinned BUG-007 counterexamples: huge extents must saturate instead of panicking or wrapping to 0.
    .example(((0, 0, 0), (2980, 618_810_541, 10_000_000)))
    .example(((0, 0, 0), (4_194_303, 4_194_303, 1_048_575)))
    .check();
}

#[tear_pbt::test(runs = 300)]
fn p_world_2_cell_address_rebase_and_naming_algebra() {
    let params = gens::tuple((
        gens::u32_range(8..=2048),
        gens::tuple((
            gens::i32_range(-5..=5),
            gens::i32_range(-5..=5),
            gens::i32_range(-5..=5),
        )),
        gens::tuple((
            gens::i32_range(-5..=5),
            gens::i32_range(-5..=5),
            gens::i32_range(-5..=5),
        )),
        gens::tuple((
            gens::i32_range(-3000..=3000),
            gens::i32_range(-3000..=3000),
            gens::i32_range(-3000..=3000),
        )),
    ));
    property(params, |cx, (size, o1, o2, p_raw)| {
        let c1: Cell = [o1.0, o1.1, o1.2];
        let c2: Cell = [o2.0, o2.1, o2.2];
        // Stream implicit cell name <-> parse bijection.
        prop_assert_eq!(stream::parse(&stream::name(c1)), Some(c1), "P-WORLD-2@name-parse");

        let p = [
            p_raw.0 as f32 * 0.5,
            p_raw.1 as f32 * 0.5,
            p_raw.2 as f32 * 0.5,
        ];
        let addr = Address::new(c1, p, size).expect("P-WORLD-2@addr-new");
        let half = size as f32 * 0.5;
        for axis in 0..3 {
            prop_assert!(
                addr.local[axis] >= -half - 1e-4 && addr.local[axis] <= half + 1e-4,
                "P-WORLD-2@local-bounds: local[{}]={} for size={}",
                axis,
                addr.local[axis],
                size
            );
        }
        let back = addr.relative(c1, size).expect("P-WORLD-2@relative-self");
        for axis in 0..3 {
            prop_assert!(
                (back[axis] - p[axis]).abs() <= 1e-3,
                "P-WORLD-2@self-roundtrip: {} vs {}",
                back[axis],
                p[axis]
            );
        }

        // Rebase round-trip when destination stays within 10,000 m local frame.
        let mut grid = Grid {
            size,
            origins: Default::default(),
            terrain: None,
            visibility: None,
            collision: None,
            focus: None,
            prefetch: None,
            rates: Default::default(),
            tracks: Default::default(),
            stream: None,
        };
        grid.origins.insert("a".into(), c1);
        grid.origins.insert("b".into(), c2);
        if let Ok(rebased) = grid.rebase("a", "b", p) {
            if let Ok(restored) = grid.rebase("b", "a", rebased) {
                for axis in 0..3 {
                    prop_assert!(
                        (restored[axis] - p[axis]).abs() <= 2e-3,
                        "P-WORLD-2@rebase-inverse: {} vs {}",
                        restored[axis],
                        p[axis]
                    );
                }
                cx.collect("rebase-roundtrip");
            }
        }
    })
    .check();
}

#[tear_pbt::test(runs = 250)]
fn p_world_3_curved_solid_bounds_reach_and_signed_distance() {
    let params = gens::tuple((
        gens::bool(),
        gens::i32_range(5..=200),
        gens::i32_range(5..=200),
        gens::tuple((
            gens::i32_range(-50..=50),
            gens::i32_range(-50..=50),
            gens::i32_range(-50..=50),
        )),
        gens::tuple((
            gens::i32_range(-100..=100),
            gens::i32_range(-100..=100),
            gens::i32_range(-100..=100),
        )),
        gens::tuple((
            gens::i32_range(-100..=100),
            gens::i32_range(-100..=100),
            gens::i32_range(-100..=100),
        )),
    ));
    property(params, |cx, (is_cone, r_i, h_i, c_i, a_i, d_i)| {
        let alen = ((a_i.0 as f64).powi(2) + (a_i.1 as f64).powi(2) + (a_i.2 as f64).powi(2)).sqrt();
        assume!(alen > 1e-3);
        let axis = [
            (a_i.0 as f64 / alen) as f32,
            (a_i.1 as f64 / alen) as f32,
            (a_i.2 as f64 / alen) as f32,
        ];
        let center = [c_i.0 as f32 * 0.1, c_i.1 as f32 * 0.1, c_i.2 as f32 * 0.1];
        let radius = r_i as f32 * 0.05;
        let half_height = h_i as f32 * 0.05;
        let shape = if is_cone {
            Shape::Cone {
                radius,
                half_height,
                center,
                axis,
            }
        } else {
            Shape::Cylinder {
                radius,
                half_height,
                center,
                axis,
            }
        };
        shape.validate().expect("P-WORLD-3@valid-solid");
        let (min, max) = shape.revolved_bounds().expect("P-WORLD-3@bounds");
        for i in 0..3 {
            prop_assert!(min[i] <= max[i], "P-WORLD-3@ordered-bounds");
            prop_assert!(
                min[i] <= center[i] + 1e-4 && center[i] <= max[i] + 1e-4,
                "P-WORLD-3@center-in-bounds"
            );
        }
        // Center is inside the solid -> non-positive signed distance.
        let d_center = shape
            .revolved_distance(center.map(f64::from))
            .expect("P-WORLD-3@dist-center");
        prop_assert!(d_center <= 1e-4, "P-WORLD-3@center-inside: {d_center}");

        // A point clearly past max corner must be strictly outside (> 0).
        let outside = [
            f64::from(max[0]) + 1.0,
            f64::from(max[1]) + 1.0,
            f64::from(max[2]) + 1.0,
        ];
        let d_out = shape.revolved_distance(outside).expect("P-WORLD-3@dist-out");
        prop_assert!(d_out > 0.0, "P-WORLD-3@outside-positive: {d_out}");

        let dir = [d_i.0 as f32 * 0.1, d_i.1 as f32 * 0.1, d_i.2 as f32 * 0.1];
        let neg = [-dir[0], -dir[1], -dir[2]];
        let r1 = shape.revolved_reach(dir).expect("P-WORLD-3@reach");
        let r2 = shape.revolved_reach(neg).expect("P-WORLD-3@reach-neg");
        prop_assert!(r1.is_finite() && r1 >= 0.0, "P-WORLD-3@reach-nonneg");
        prop_assert!((r1 - r2).abs() <= 1e-3, "P-WORLD-3@reach-symmetric");
        cx.collect(if is_cone { "cone" } else { "cylinder" });
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_world_4_point_index_exact_parity_with_bruteforce() {
    let params = gens::tuple((
        gens::vec(
            gens::tuple((
                gens::i32_range(-200..=200),
                gens::i32_range(-200..=200),
                gens::i32_range(-200..=200),
            )),
            0..=64,
        ),
        gens::tuple((
            gens::i32_range(-200..=200),
            gens::i32_range(-200..=200),
            gens::i32_range(-200..=200),
        )),
        gens::tuple((
            gens::i32_range(-200..=200),
            gens::i32_range(-200..=200),
            gens::i32_range(-200..=200),
        )),
    ));
    property(params, |cx, (pts, a, b)| {
        let points: Vec<[f32; 3]> = pts
            .into_iter()
            .map(|(x, y, z)| [x as f32 * 0.5, y as f32 * 0.5, z as f32 * 0.5])
            .collect();
        let min = [a.0 as f64 * 0.5, a.1 as f64 * 0.5, a.2 as f64 * 0.5];
        let max = [b.0 as f64 * 0.5, b.1 as f64 * 0.5, b.2 as f64 * 0.5];
        let index = PointIndex::new(points.clone()).expect("P-WORLD-4@index");
        let mut got = BTreeSet::new();
        index.visit(min, max, |i, p| {
            assert_eq!(points[i], p);
            got.insert(i);
        });
        let expected: BTreeSet<usize> = points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                (0..3)
                    .all(|d| min[d] <= f64::from(p[d]) && f64::from(p[d]) <= max[d])
                    .then_some(i)
            })
            .collect();
        prop_assert_eq!(got, expected, "P-WORLD-4@bvh-parity");
        cx.collect("bvh-query");
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_world_5_terrain_height_always_finite_across_landforms() {
    let params = gens::tuple((
        gens::u8_range(0..=4),
        gens::u32_range(0..=10_000),
        gens::i32_range(-2000..=2000),
        gens::i32_range(-2000..=2000),
    ));
    property(params, |cx, (kind, seed, x_i, z_i)| {
        let mut t = Terrain::default();
        t.seed = seed;
        t.form = match kind {
            0 => Landform::Flat,
            1 => Landform::Hills,
            2 => Landform::Island,
            3 => Landform::Valley,
            _ => Landform::Void,
        };
        if t.form == Landform::Valley {
            t = Terrain::valley();
        }
        t.validate().expect("P-WORLD-5@terrain-validate");
        let h = t.height(x_i as f32 * 0.5, z_i as f32 * 0.5);
        prop_assert!(h.is_finite(), "P-WORLD-5@height-finite: got {h}");
        cx.collect("terrain-sample");
    })
    .check();
}
