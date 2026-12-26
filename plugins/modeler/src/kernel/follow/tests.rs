use super::*;

fn follow(way: Way, round: bool) -> Follow {
    Follow { leader: 0, way, round, keeps: None }
}

#[test]
fn values_go_straight_between_pairs_and_hold_beyond_them() {
    let f = follow(Way::Values(vec![[-1., 2.], [0., 0.], [2., 1.]]), false);
    for (x, y) in [(-5., 2.), (-1., 2.), (-0.5, 1.), (0., 0.), (1., 0.5), (2., 1.), (9., 1.)] {
        assert!((f.value(x) - y).abs() < 1e-12, "{x}: {}", f.value(x));
    }
    assert_eq!(f.range([-0.5, 1.]), [0., 1.]);
    assert_eq!(f.range([-3., 3.]), [0., 2.]);
    assert_eq!(f.steepest(), 2.);
}

#[test]
fn a_curve_has_its_points_and_slopes() {
    // The cube of x, which a cubic can follow exactly.
    let p = |x: f64| [x, x * x * x, 3. * x * x];
    let f = follow(Way::Curve(vec![p(-1.), p(0.5), p(2.)]), false);
    for k in 0..=30 {
        let x = -1. + f64::from(k) * 0.1;
        assert!((f.value(x) - x * x * x).abs() < 1e-12, "{x}");
    }
    let most = (0..300).map(|k| (f.value(-1. + f64::from(k + 1) * 0.01) - f.value(-1. + f64::from(k) * 0.01)).abs() * 100.).fold(0., f64::max);
    assert!(f.steepest() >= most, "{} {most}", f.steepest());
}

#[test]
fn an_endless_leader_begins_again_after_a_turn() {
    // A cam comes back, a crank goes on.
    let cam = follow(Way::Values(vec![[0., 0.], [TAU / 2., 0.1], [TAU, 0.]]), true);
    let crank = follow(Way::Values(vec![[0., 0.], [TAU / 2., 1.], [TAU, TAU]]), true);
    for x in [-7., -1., 0.3, 2., 5., 40.] {
        assert!((cam.value(x) - cam.value(x + TAU)).abs() < 1e-12);
        assert!((crank.value(x) + TAU - crank.value(x + TAU)).abs() < 1e-9);
    }
    assert_eq!(cam.rise(), 0.);
    let [lo, hi] = cam.range([-4., 4.]);
    assert!(lo.abs() < 1e-12 && (hi - 0.1).abs() < 1e-12, "{lo} {hi}");
}
