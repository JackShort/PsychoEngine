use super::*;
use serde_json::json;
use std::f64::consts::PI;

fn read(v: serde_json::Value) -> Profile {
    serde_json::from_value(v).unwrap()
}
/// Build and check what every region promises.
fn make(v: serde_json::Value) -> Region {
    let r = region(&read(v.clone()), 1e-4).unwrap_or_else(|e| panic!("{v}: {e}"));
    for a in &r.areas {
        assert!(a.outer.area() > 0. && a.holes.iter().all(|h| h.area() < 0.), "{v}: winding");
        let filled = triangulate(a).unwrap();
        let p: Vec<DVec2> = a.rings().flat_map(|r| r.points.clone()).collect();
        let total: f64 = filled
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| p[i as usize]);
                let x = (b - a).perp_dot(c - a) * 0.5;
                assert!(x > 0., "{v}: a cap triangle has area {x}");
                x
            })
            .sum();
        assert!((total - a.area()).abs() < 1e-9 * total.max(1.), "{v}: caps cover {total} of {}", a.area());
        assert_eq!(filled.len(), p.len() + 2 * a.holes.len() - 2, "{v}: every point is used once");
    }
    r
}
fn code(v: serde_json::Value) -> String {
    let e = region(&read(v.clone()), 1e-4).expect_err(&format!("{v} should fail"));
    assert!(!e.fix.is_empty(), "{e}");
    e.code.clone()
}
fn near(a: f64, b: f64, share: f64) {
    assert!((a - b).abs() <= share * b.abs(), "{a} is not within {share} of {b}");
}

#[test]
fn basic_outlines_have_their_areas() {
    near(make(json!({"kind":"rect","size":[2.,1.]})).area(), 2., 1e-12);
    near(make(json!({"kind":"rect","size":[2.,1.],"round":0.2})).area(), 2. - (4. - PI) * 0.04, 1e-3);
    near(make(json!({"kind":"circle","radius":0.5})).area(), PI * 0.25, 3e-3);
    near(make(json!({"kind":"ellipse","radii":[1.,0.25]})).area(), PI * 0.25, 3e-3);
    near(make(json!({"kind":"ngon","sides":6,"radius":1.})).area(), 1.5 * 3f64.sqrt(), 1e-12);
    near(make(json!({"kind":"star","points":5,"outer":1.,"inner":0.5})).area(), 10. * 0.5 * 0.5 * (PI / 5.).sin(), 1e-12);
    near(make(json!({"kind":"slot","length":1.,"width":0.4})).area(), 0.6 * 0.4 + PI * 0.04, 3e-3);
}

#[test]
fn an_ngon_stands_on_a_flat_side_and_a_star_points_up() {
    let r = make(json!({"kind":"ngon","sides":3,"radius":1.}));
    let p = &r.areas[0].outer.points;
    assert!((p[0].y + 0.5).abs() < 1e-12 && (p[1].y + 0.5).abs() < 1e-12 && p[0].x < p[1].x);
    assert!(p[2].distance(DVec2::Y) < 1e-12);
    assert!(make(json!({"kind":"star","points":5,"outer":1.,"inner":0.5})).areas[0].outer.points[0].distance(DVec2::Y) < 1e-12);
}

#[test]
fn directions_are_exact_mirror_images() {
    for n in [3, 4, 5, 8, 12, 30, 60] {
        for i in 0..n {
            let (a, b) = (unit(i, n), unit(n - i, n));
            assert_eq!((a.x, a.y), (b.x, -b.y), "{i}/{n}");
            if n % 4 == 0 {
                let c = unit(i + n / 4, n);
                assert_eq!((c.x, c.y), (-a.y, a.x), "{i}/{n}");
            }
            assert!((a - DVec2::from_angle(2. * PI * f64::from(i) / f64::from(n))).length() < 1e-14);
        }
    }
}

#[test]
fn outlines_wind_one_way_and_drop_needless_points() {
    let clockwise = make(json!({"kind":"polygon","points":[[0.,0.],[0.,1.],[0.5,1.],[1.,1.],[1.,0.],[1.,0.]]}));
    assert_eq!(clockwise.areas[0].outer.points, [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(DVec2::from_array));
    near(clockwise.area(), 1., 1e-12);
}

#[test]
fn arcs_and_curves_join_smoothly() {
    // A slot drawn by hand: every join is tangent, so it has no corner.
    let hand = make(json!({"kind":"outline","start":[-0.5,-0.2],"segments":[{"to":"line","end":[0.5,-0.2]},
        {"to":"arc","through":[0.7,0.],"end":[0.5,0.2]},{"to":"line","end":[-0.5,0.2]},{"to":"arc","through":[-0.7,0.],"end":[-0.5,-0.2]}]}));
    near(hand.area(), 0.4 + PI * 0.04, 2e-3);
    let r = &hand.areas[0].outer;
    assert!((0..r.len()).all(|i| !r.is_corner(i, CORNER)));
    // The long way round is still an arc through the middle point.
    let most = make(json!({"kind":"outline","start":[0.,-1.],"segments":[{"to":"arc","through":[0.,1.],"end":[-1.,0.]}]}));
    near(most.area(), PI * 0.75 + 0.5, 3e-3);
    // Drawn the other way round, an arc bends the other way.
    let back = make(json!({"kind":"outline","start":[-1.,0.],"segments":[{"to":"arc","through":[0.,1.],"end":[0.,-1.]}]}));
    near(back.area(), most.area(), 1e-9);
    let quadratic = make(json!({"kind":"outline","start":[0.,0.],"segments":[{"to":"line","end":[1.,0.]},{"to":"curve","controls":[[1.,1.]],"end":[0.,1.]}]}));
    near(quadratic.area(), 1. - 1. / 6., 3e-3);
    let cubic = make(json!({"kind":"outline","start":[1.,0.],"segments":[{"to":"curve","controls":[[1.,0.5522847],[0.5522847,1.]],"end":[0.,1.]},{"to":"line","end":[0.,0.]}]}));
    near(cubic.area(), PI / 4., 3e-3);
}

#[test]
fn rounding_uses_exact_arcs_and_shrinks_to_fit() {
    let square = json!({"kind":"rect","size":[1.,1.]});
    let r = make(json!({"kind":"rounded","of":square,"radius":0.1}));
    for p in r.points() {
        let q = p.clamp(DVec2::splat(-0.4), DVec2::splat(0.4));
        assert!((p.distance(q) - 0.1).abs() < 1e-12);
    }
    // Too large a radius gives the largest that fits.
    let ball = make(json!({"kind":"rounded","of":square,"radius":9.}));
    assert!(ball.points().all(|p| (p.length() - 0.5).abs() < 1e-9));
    // Inner corners are filled.
    let l = json!({"kind":"polygon","points":[[0.,0.],[2.,0.],[2.,1.],[1.,1.],[1.,2.],[0.,2.]]});
    let soft = make(json!({"kind":"rounded","of":l,"radius":0.2}));
    near(soft.area(), 3. - 4. * (1. - PI / 4.) * 0.04, 1e-3);
    // One short edge must not shrink the arcs elsewhere.
    let notch = json!({"kind":"polygon","points":[[0.,0.],[2.,0.],[2.,1.],[1.1,1.],[1.1,0.95],[1.,0.95],[1.,1.],[0.,1.]]});
    let r = make(json!({"kind":"rounded","of":notch,"radius":0.3}));
    assert!(r.points().any(|p| p.distance(DVec2::new(0.3, 0.)) < 1e-9));
    // A corner between a line and a curve: a half disc.
    let half = json!({"kind":"outline","start":[-1.,0.],"segments":[{"to":"line","end":[1.,0.]},{"to":"arc","through":[0.,1.],"end":[-1.,0.]}]});
    let soft = make(json!({"kind":"rounded","of":half,"radius":0.2}));
    let ring = &soft.areas[0].outer;
    assert!((0..ring.len()).all(|i| !ring.is_corner(i, 0.0873)));
    // The arc touches the line, and a circle 0.2 inside the big one.
    let touch = (0.8f64 * 0.8 - 0.2 * 0.2).sqrt();
    assert!(ring.points.iter().any(|p| p.distance(DVec2::new(touch, 0.)) < 2e-3), "{:?}", ring.points);
    // Arcs stop short of a hole and of the far side of a narrow neck.
    let plate = json!({"kind":"polygon","points":[[0.,0.],[1.,0.],[1.,1.],[0.,1.]],"holes":[[[0.05,0.05],[0.15,0.05],[0.15,0.15],[0.05,0.15]]]});
    assert_eq!(make(json!({"kind":"rounded","of":plate,"radius":0.4})).areas[0].holes.len(), 1);
    let neck = json!({"kind":"polygon","points":[[0.,0.],[1.,0.],[1.,1.],[0.52,0.02],[0.48,0.02],[0.,1.]]});
    make(json!({"kind":"rounded","of":neck,"radius":0.5}));
    // Points of a coarse circle are not corners.
    let c = make(json!({"kind":"rounded","of":{"kind":"circle","radius":1.,"segments":8},"radius":0.1}));
    assert_eq!(c.areas[0].outer.len(), 8);
}

#[test]
fn booleans_keep_exact_points_and_curves() {
    let square = json!({"kind":"rect","size":[1.,1.]});
    let circle = json!({"kind":"circle","radius":0.25,"segments":16});
    let hole = make(json!({"kind":"cut","from":square,"tools":[circle]}));
    assert_eq!((hole.areas.len(), hole.areas[0].holes.len()), (1, 1));
    assert_eq!(hole.areas[0].outer.points[0], DVec2::splat(-0.5));
    let h = &hole.areas[0].holes[0];
    assert!(h.len() == 16 && h.smooth.iter().all(|&s| s));
    assert!((0..16).all(|i| h.points.contains(&(unit(i, 16) * 0.25))));
    // Half a circle bitten from an edge has two new corners.
    let bite = make(json!({"kind":"cut","from":square,"tools":[{"kind":"moved","of":circle,"by":[0.5,0.]}]}));
    let r = &bite.areas[0].outer;
    assert_eq!((0..r.len()).filter(|&i| r.is_corner(i, CORNER)).count(), 6);
    near(make(json!({"kind":"union","items":[square,{"kind":"moved","of":square,"by":[0.5,0.5]}]})).area(), 1.75, 1e-9);
    assert_eq!(make(json!({"kind":"union","items":[square,{"kind":"moved","of":square,"by":[3.,0.]}]})).areas.len(), 2);
    near(make(json!({"kind":"intersect","items":[square,{"kind":"moved","of":square,"by":[0.5,0.5]}]})).area(), 0.25, 1e-9);
    assert_eq!(code(json!({"kind":"union","items":[square,{"kind":"moved","of":square,"by":[1.,1.]}]})), "outline_pinched");
    assert_eq!(code(json!({"kind":"intersect","items":[square,{"kind":"moved","of":square,"by":[3.,0.]}]})), "outline_empty");
    assert_eq!(code(json!({"kind":"cut","from":circle,"tools":[square]})), "outline_empty");
}

#[test]
fn offsets_grow_and_shrink() {
    let square = json!({"kind":"rect","size":[1.,1.]});
    near(make(json!({"kind":"offset","of":square,"by":0.1})).area(), 1.44, 1e-9);
    near(make(json!({"kind":"offset","of":square,"by":0.1,"round":true})).area(), 1.4 + PI * 0.01, 1e-3);
    near(make(json!({"kind":"offset","of":square,"by":-0.1})).area(), 0.64, 1e-9);
    let circle = make(json!({"kind":"offset","of":{"kind":"circle","radius":0.5,"segments":32},"by":-0.1}));
    assert_eq!(circle.areas[0].outer.len(), 32);
    // A dumbbell splits when its neck closes.
    let bell = json!({"kind":"union","items":[square,{"kind":"moved","of":square,"by":[2.,0.]},{"kind":"rect","size":[4.,0.1]}]});
    assert_eq!(make(json!({"kind":"offset","of":bell,"by":-0.1})).areas.len(), 2);
    // Holes shrink as the solid grows.
    let plate = json!({"kind":"cut","from":square,"tools":[{"kind":"rect","size":[0.4,0.4]}]});
    near(make(json!({"kind":"offset","of":plate,"by":0.1})).area(), 1.44 - 0.04, 1e-9);
    assert_eq!(make(json!({"kind":"offset","of":plate,"by":0.3})).areas[0].holes.len(), 0);
    let e = region(&read(json!({"kind":"offset","of":square,"by":-0.6})), 1e-4).unwrap_err();
    assert_eq!(e.code, "offset_too_big");
    assert!(e.message.contains("-0.5"), "{e}");
}

#[test]
fn gears_have_teeth_that_taper() {
    for (teeth, depth) in [(6, 0.3), (12, 0.16), (24, 0.1), (60, 0.2), (200, 0.01)] {
        let r = make(json!({"kind":"gear","teeth":teeth,"radius":1.,"depth":depth,"bore":0.2}));
        let ring = &r.areas[0].outer;
        let (low, high) = ring.points.iter().map(|p| p.length()).fold((9f64, 0f64), |(a, b), x| (a.min(x), b.max(x)));
        assert!((high - 1.).abs() < 1e-9 && (low - (1. - depth)).abs() < 1e-9);
        // Share of the pitch that is tooth: wide at the root, narrow at the tip.
        let share = |radius: f64| {
            let n = 20_000;
            let inside = (0..n).filter(|&i| check::contains(ring, DVec2::from_angle(2. * PI * (f64::from(i) + 0.37) / f64::from(n)) * radius)).count();
            inside as f64 / f64::from(n)
        };
        let (root, tip) = (share(1. - depth * 0.95), share((1. - depth * 0.05) * (PI / 60.).cos().max(0.9999)));
        assert!(root > 0.5 && root < 0.99 && tip > 0.08 && tip < 0.5, "{teeth} teeth: {root} at the root, {tip} at the tip");
        let corners = (0..ring.len()).filter(|&i| ring.is_corner(i, CORNER)).count();
        assert_eq!(corners, 2 * teeth, "one tip and one valley for each tooth");
    }
}

#[test]
fn an_outline_stretches_each_way_by_its_own_factor() {
    let round = make(json!({"kind":"moved","of":{"kind":"circle","radius":1.},"stretch":[2.,0.5],"by":[3.,0.]}));
    near(round.area(), std::f64::consts::PI, 0.01);
    let (x, y): (Vec<f64>, Vec<f64>) = round.points().map(|p| (p.x, p.y)).unzip();
    let most = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max);
    near(most(&x), 5., 1e-3);
    near(most(&y), 0.5, 1e-3);
}

#[test]
fn bad_outlines_explain_themselves() {
    for (v, want) in [
        (json!({"kind":"polygon","points":[[0.,0.],[1.,1.],[1.,0.],[0.,1.]]}), "outline_crosses"),
        (json!({"kind":"polygon","points":[[0.,0.],[2.,0.],[2.,1.],[1.,0.],[0.,1.]]}), "outline_crosses"),
        (json!({"kind":"polygon","points":[[0.,0.],[1.,0.]]}), "outline_too_few_points"),
        (json!({"kind":"polygon","points":[[0.,0.],[1.,0.],[2.,0.]]}), "outline_too_few_points"),
        (json!({"kind":"polygon","points":[[0.,0.],[4.,0.],[4.,4.],[0.,4.]],"holes":[[[5.,5.],[6.,5.],[6.,6.]]]}), "hole_outside"),
        (json!({"kind":"polygon","points":[[0.,0.],[4.,0.],[4.,4.],[0.,4.]],"holes":[[[3.,3.],[6.,3.],[6.,6.]]]}), "holes_cross"),
        (json!({"kind":"polygon","points":[[0.,0.],[4.,0.],[4.,4.],[0.,4.]],"holes":[[[1.,1.],[3.,1.],[3.,3.]],[[2.,1.5],[2.5,1.5],[2.5,2.]]]}), "holes_cross"),
        (json!({"kind":"rect","size":[1.,0.2],"round":0.2}), "round_too_big"),
        (json!({"kind":"slot","length":0.1,"width":0.2}), "slot_too_short"),
        (json!({"kind":"star","points":5,"outer":0.5,"inner":1.}), "star_inside_out"),
        (json!({"kind":"ngon","sides":2,"radius":1.}), "count_range"),
        (json!({"kind":"gear","teeth":12,"radius":1.,"depth":1.}), "teeth_too_deep"),
        (json!({"kind":"gear","teeth":12,"radius":1.,"depth":0.2,"bore":0.9}), "bore_too_big"),
        (json!({"kind":"outline","start":[0.,0.],"segments":[]}), "outline_empty"),
        (json!({"kind":"outline","start":[0.,0.],"segments":[{"to":"arc","through":[1.,0.],"end":[0.,0.]}]}), "arc_points_repeat"),
        (json!({"kind":"outline","start":[0.,0.],"segments":[{"to":"arc","through":[2.,0.],"end":[1.,0.]}]}), "arc_is_straight"),
        (json!({"kind":"outline","start":[0.,0.],"segments":[{"to":"curve","controls":[],"end":[1.,0.]}]}), "curve_controls"),
        (json!({"kind":"moved","of":{"kind":"circle","radius":1.},"scale":0.}), "size_not_positive"),
        (json!({"kind":"moved","of":{"kind":"circle","radius":1.},"stretch":[1.,0.]}), "size_not_positive"),
        (json!({"kind":"union","items":[]}), "no_items"),
    ] {
        assert_eq!(code(v.clone()), want, "{v}");
    }
}

#[test]
fn many_aligned_holes_fill_without_slivers() {
    // Holes on a grid line up with one another, the hard case for bridges.
    let holes: Vec<Vec<[f64; 2]>> = (0..36)
        .map(|i| (f64::from(i % 6), f64::from(i / 6)))
        .map(|(x, y)| vec![[x + 0.25, y + 0.25], [x + 0.75, y + 0.25], [x + 0.75, y + 0.75], [x + 0.25, y + 0.75]])
        .collect();
    let r = make(json!({"kind":"polygon","points":[[0.,0.],[6.,0.],[6.,6.],[0.,6.]],"holes":holes}));
    near(r.area(), 27., 1e-12);
    let round = json!({"kind":"cut","from":{"kind":"rect","size":[4.,1.]},"tools":(0..7).map(|i| json!({"kind":"moved","of":{"kind":"circle","radius":0.2},"by":[-1.5+0.5*f64::from(i),0.]})).collect::<Vec<_>>()});
    assert_eq!(make(round).areas[0].holes.len(), 7);
}

#[test]
fn a_larger_curve_has_its_points_in_the_same_places() {
    // Sections of a loft are often one outline in several sizes.
    let leaf = |x: f64| {
        make(json!({"kind":"outline","start":[0.,-x],"segments":[
            {"to":"curve","controls":[[0.6 * x, -1.02 * x], [x, -0.6 * x]],"end":[x, 0.]},
            {"to":"line","end":[0., x]}]}))
    };
    let (a, b) = (leaf(0.092), leaf(0.102));
    let (a, b) = (&a.areas[0].outer.points, &b.areas[0].outer.points);
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).for_each(|(p, q)| assert!((*p / 0.092).distance(*q / 0.102) < 1e-9, "{p} {q}"));
}
#[test]
fn many_tools_at_once_give_what_each_alone_would() {
    let frame = |x: f64| json!({"kind":"moved","by":[x,0.],"of":{"kind":"cut","from":{"kind":"rect","size":[3.,3.]},"tools":[{"kind":"rect","size":[1.,1.]}]}});
    // Each covers three quarters of the hole in the other.
    let frames = [frame(0.), frame(1.25)];
    near(make(json!({"kind":"union","items":frames})).area(), 4.25 * 3. - 0.5, 1e-9);
    near(make(json!({"kind":"cut","from":{"kind":"rect","size":[9.,5.]},"tools":frames})).area(), 45. - 12.25, 1e-9);
    let start = std::time::Instant::now();
    let holes: Vec<_> = (0..2401)
        .map(|i| json!({"kind":"moved","of":{"kind":"circle","radius":0.3,"segments":8},"by":[f64::from(i % 49 - 24), f64::from(i / 49 - 24)]}))
        .collect();
    let plate = region(&read(json!({"kind":"cut","from":{"kind":"rect","size":[51.,51.]},"tools":holes})), 1e-4).unwrap();
    assert_eq!(plate.areas[0].holes.len(), 2401);
    assert!(start.elapsed().as_secs_f64() < 30., "{:?}", start.elapsed());
}
