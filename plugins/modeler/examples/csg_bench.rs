//! How long typical props take to cut, join and hollow.
//! `cargo run --release -p pe-modeler --example csg_bench`
use glam::{DAffine3, DVec3};
use pe_modeler::kernel::{Solid, csg, doc::{Axis, Op}, shapes::build};
use std::time::{Duration, Instant};

fn at(s: &Solid, x: f64, y: f64, z: f64) -> Solid {
    let mut s = s.clone();
    s.transform(DAffine3::from_translation(DVec3::new(x, y, z)));
    s
}
fn time(what: &str, tools: usize, run: impl Fn() -> pe_modeler::kernel::Result<Solid>) {
    let mut best = Duration::MAX;
    let mut made = Solid::default();
    for _ in 0..5 {
        let start = Instant::now();
        made = run().unwrap_or_else(|e| panic!("{what}: {e}"));
        best = best.min(start.elapsed());
    }
    let closed = if made.closure().is_closed() { "" } else { "NOT CLOSED" };
    println!("{what:28} {tools:4}  {:9.2} ms  {:6} triangles {closed}", best.as_secs_f64() * 1e3, made.triangles.len());
}

fn main() -> pe_modeler::kernel::Result<()> {
    let block = |x: f64, y: f64, z: f64| build(&Op::Box { size: [x, y, z], round: 0., segments: None });
    let drill = build(&Op::Cylinder { radius: 0.03, top: None, height: 1., axis: Axis::Y, segments: Some(24) })?;
    for count in [5usize, 50, 500] {
        let side = (count as f64).sqrt().ceil();
        let width = side * 0.1 + 0.05;
        let plate = block(width, 0.1, width)?;
        let place = |s: &Solid, step: f64, y: f64| -> Vec<Solid> {
            (0..count)
                .map(|i| ((i % side as usize) as f64, (i / side as usize) as f64))
                .map(|(x, z)| at(s, (x - side / 2. + 0.5) * step, y, (z - side / 2. + 0.5) * step))
                .collect()
        };
        let holes = place(&drill, 0.1, 0.);
        time("drill apart", count, || csg::cut(&plate, &holes.iter().collect::<Vec<_>>(), Some("hole")));
        let chain = place(&drill, 0.04, 0.);
        time("drill overlapping", count, || csg::cut(&plate, &chain.iter().collect::<Vec<_>>(), Some("hole")));
        let studs = place(&drill, 0.1, 0.55);
        let all: Vec<&Solid> = [&plate].into_iter().chain(&studs).collect();
        time("join studs standing on it", count, || csg::union(&all));
        time("one after another", count.min(50), || {
            holes.iter().take(50).try_fold(plate.clone(), |s, h| csg::cut(&s, &[h], Some("hole")))
        });
    }
    let cup = build(&Op::Cylinder { radius: 0.04, top: None, height: 0.1, axis: Axis::Y, segments: Some(64) })?;
    time("hollow a cup", 1, || csg::shell(&cup, 0.003, &["top".into()]));
    let case = build(&Op::Box { size: [0.3, 0.2, 0.1], round: 0.01, segments: None })?;
    time("hollow a rounded case", 1, || csg::shell(&case, 0.02, &[]));
    let ball = build(&Op::Sphere { radius: 0.5, segments: Some(128) })?;
    let hole = build(&Op::Cylinder { radius: 0.2, top: None, height: 2., axis: Axis::Y, segments: Some(128) })?;
    time("drill a dense ball", 1, || csg::cut(&ball, &[&hole], Some("hole")));
    Ok(())
}
