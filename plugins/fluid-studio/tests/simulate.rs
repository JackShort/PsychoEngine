//! What a simulation has to hold, whatever it looks like. Each test prints its
//! numbers: `cargo test -p pe-fluid-studio --features worker --test simulate -- --nocapture`.
#![cfg(feature = "worker")]
use pe_fluid_studio::{
    order::{Camera, Channel, Order, Shot, Word},
    worker,
    gpu::{
        Gpu,
        solver::{Solver, Stop, Take},
    },
    recipe,
    volume::Volume,
};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// One simulation at a time, on one device. None on a machine without one.
fn card() -> Option<(&'static Gpu, MutexGuard<'static, ()>)> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    card_turn::take();
    let gpu = GPU.get_or_init(|| Gpu::open().map_err(|e| eprintln!("skipped, no graphics card: {e}")).ok()).as_ref()?;
    Some((gpu, turn))
}
fn doc(source: &str) -> pe_fluid_studio::doc::Doc {
    recipe::run(source, &Default::default()).unwrap_or_else(|e| panic!("{e}")).doc
}
/// Run to the end and hand every frame to `see`.
fn play<'a>(gpu: &'a Gpu, source: &str, mut see: impl FnMut(&Solver, i64)) -> Take<'a> {
    let doc = doc(source);
    let mut take = Take::new(gpu, &doc).unwrap();
    while take.frame < i64::from(doc.frames()) {
        take.advance().unwrap_or_else(|e| panic!("{e:?}"));
        see(&take.solver, take.frame);
    }
    take
}

const PLUME: &str = "fluid({ cell: 0.04, seconds: 1.5 })\nsource(\"smoke\", sphere(0.2).at(0, 0.3, 0), { smoke: 1, heat: 250 })\nturbulence({ strength: 2, scale: 0.4 })";
const BLAST: &str = "fluid({ cell: 0.08, seconds: 1 })\nground()\nburst(\"blast\", sphere(0.5).at(0, 0.5, 0), { fuel: 3, heat: 1500, spread: 6, rough: 1 })\nburning({ rate: 5, soot: 1.2, expand: 3 })\nbreakup({ strength: 20, scale: 0.25 })";

#[test]
fn the_same_recipe_gives_the_same_volume() {
    let Some((gpu, _turn)) = card() else { return };
    for source in [PLUME, BLAST] {
        let run = |source: &str| {
            let mut seen = vec![];
            play(gpu, source, |s, f| if f % 12 == 0 { seen.push(s.volume().unwrap().digest()) });
            seen
        };
        let first = run(source);
        println!("{first:?}");
        assert_eq!(first, run(source));
        assert_ne!(first, run(&source.replace("seconds", "seed: 2, seconds")));
    }
}

#[test]
fn little_swelling_is_left_after_the_pressure() {
    let Some((gpu, _turn)) = card() else { return };
    for (name, source, most) in [("plume", PLUME, 0.03), ("explosion", BLAST, 0.03)] {
        let t = play(gpu, source, |_, _| {}).solver.tally;
        println!("{name}: {:.4} 1/s on average, {:.4} at worst, at most {:.2} % of what there was, {} steps", t.swelling_mean, t.swelling, t.swelling_share * 100., t.steps);
        assert!(t.swelling_share < most, "{name} {}", t.swelling_share);
    }
}

/// Air that is drawn in from outside the bricks once ran faster and faster in
/// long runs with fine cells.
#[test]
fn a_long_run_does_not_blow_itself_up() {
    let Some((gpu, _turn)) = card() else { return };
    let doc = recipe::scaled(include_str!("../recipes/chimney.psy"), &Default::default(), 1.5).unwrap().doc;
    let mut take = Take::new(gpu, &doc).unwrap();
    let mut fastest = 0f32;
    while take.frame < i64::from(doc.frames()) {
        take.advance().unwrap_or_else(|e| panic!("{e:?}"));
        fastest = fastest.max(take.solver.moment().fastest);
    }
    println!("fastest {fastest:.2} m/s over {} steps", take.solver.tally.steps);
    assert!(fastest < 6., "{fastest}");
}

/// The pressure takes away any push that only points out from or in to a point.
/// These two have to move the gas all the same.
#[test]
fn a_shock_throws_smoke_out_and_attraction_gathers_it() {
    let Some((gpu, _turn)) = card() else { return };
    // A flat cloud around the middle, and how far from there its smoke is.
    let spread = |force: &str| {
        let source = format!("fluid({{ cell: 0.05, seconds: 0.8 }})\nburst(\"cloud\", box(2, 0.5, 2).at(0, 0, 0), {{ smoke: 1, heat: 0, rough: 0 }})\n{force}");
        let v = play(gpu, &source, |_, _| {}).solver.volume().unwrap();
        let (mut sum, mut all) = (0f64, 0f64);
        for (b, p) in v.places.iter().enumerate() {
            for i in 0..512i32 {
                let at = [i % 8, i / 8 % 8, i / 64];
                let far = (0..3).map(|k| ((p[k] * 8 + at[k]) as f32 + 0.5) * v.cell + v.origin[k]).map(|x| x * x).sum::<f32>().sqrt();
                let smoke = f64::from(v.gas[b * 512 + i as usize][0].to_f32());
                sum += smoke * f64::from(far);
                all += smoke;
            }
        }
        (sum / all, all)
    };
    let still = spread("");
    let shocked = spread("shock({ at: [0, 0, 0], start: 0.2, speed: 10, radius: 3, strength: 200 })");
    let gathered = spread("attract({ at: [0, 0, 0], strength: 8, radius: 3 })");
    println!("smoke lies {:.3} m out, {:.3} after a shock, {:.3} with attraction. Amount {:.0}, {:.0}, {:.0}", still.0, shocked.0, gathered.0, still.1, shocked.1, gathered.1);
    assert!(shocked.0 > still.0 * 1.05 && gathered.0 < still.0 * 0.97);
}

/// Smoke goes around a ball in its way, does not speed up without end, and
/// none of it gets inside.
#[test]
fn smoke_flows_around_a_collider() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.04, seconds: 2 })\nground()\ncollider(\"ball\", sphere(0.2).at(0, 1, 0))\nsource(\"smoke\", sphere(0.2).at(0, 0.3, 0), { smoke: 1, heat: 250 })";
    let mut fastest = 0f32;
    let take = play(gpu, source, |s, _| fastest = fastest.max(s.moment().fastest));
    let v = take.solver.volume().unwrap();
    let (mut inside, mut above) = (0f32, 0f32);
    for (b, p) in v.places.iter().enumerate() {
        for i in 0..512 {
            let c = glam::Vec3::new((p[0] * 8 + i % 8) as f32, (p[1] * 8 + i / 8 % 8) as f32, (p[2] * 8 + i / 64) as f32) + 0.5;
            let at = glam::Vec3::from(v.origin) + c * v.cell;
            let smoke = v.gas[b * 512 + i as usize][0].to_f32();
            if at.distance(glam::Vec3::Y) < 0.2 - v.cell {
                inside = inside.max(smoke);
            } else if at.y > 1.3 {
                above += smoke;
            }
        }
    }
    let share = take.solver.tally.swelling_share;
    println!("fastest {fastest:.2} m/s, inside {inside}, above {above:.1}, divergence {:.2} %", share * 100.);
    // Lift over 3 m of height at 250 K cannot give more than this.
    assert!(fastest < 7. && inside == 0. && above > 10. && share < 0.03);
}

#[test]
fn a_full_memory_ends_the_run_and_says_so() {
    let Some((gpu, _turn)) = card() else { return };
    let small = doc("fluid({ cell: 0.02, seconds: 3, memory: 64 })\nsource(\"smoke\", sphere(0.2).at(0, 0.3, 0), { smoke: 1, heat: 400 })");
    let mut take = Take::new(gpu, &small).unwrap();
    let mut before = Volume::default();
    let stop = loop {
        match take.advance() {
            Ok(()) => before = take.solver.volume().unwrap(),
            Err(stop) => break stop,
        }
        assert!(take.frame < 72, "it all went into 64 MiB");
    };
    let Stop::Full { bricks, room } = stop else { panic!("{stop:?}") };
    println!("frame {} needs {bricks} bricks and has room for {room}, {} MiB", take.frame + 1, Solver::memory(bricks));
    assert!(bricks > room && Solver::memory(bricks) >= 64 && !before.places.is_empty());
    assert!(take.solver.tally.bytes <= 64 << 20, "{} bytes in use", take.solver.tally.bytes);
}

#[test]
fn smoke_that_only_drifts_stays_all_there() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.04, seconds: 3 })\nburst(\"puff\", sphere(0.3).at(0, 0.5, 0), { smoke: 1, heat: 120 })\nturbulence({ strength: 3, scale: 0.4 })\ngas({ cool: 0.3 })";
    let mut all = vec![];
    let mut warm = vec![];
    let t = play(gpu, &source.replace("cool: 0.3", "cool: 0"), |s, _| {
        let v = s.volume().unwrap();
        all.push(v.smoke());
        warm.push(v.gas.iter().map(|g| f64::from(g[1].to_f32())).sum::<f64>());
    })
    .solver
    .tally;
    let heat = warm[warm.len() - 1] / warm[4] - 1.;
    println!("heat {:+.3} %", heat * 100.);
    // Without the correction half as much again came from nothing.
    assert!(heat.abs() < 0.01, "{heat}");
    // From the frame after the source stops.
    let (first, last) = (all[4], all[all.len() - 1]);
    println!("{first:.5} to {last:.5} m3, {:+.3} %. Dropped {:.6}, largest correction of a step {:.3} %", (last / first - 1.) * 100., t.dropped, t.corrected * 100.);
    assert!((last / first - 1.).abs() < 0.002);
}

#[test]
fn a_puff_that_moves_on_gives_its_bricks_back() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.05, seconds: 4 })\nburst(\"puff\", sphere(0.3).at(0, 0, 0), { smoke: 1, heat: 0 })\ngas({ swirl: 0 })\nwind([3, 0, 0])";
    let mut row = vec![];
    let take = play(gpu, source, |s, _| row.push(s.bricks()));
    let end = take.solver.volume().unwrap();
    let (lo, hi) = end.range().unwrap();
    let t = &take.solver.tally;
    println!("bricks {:?}, woken {}, freed {}, at the end from {lo} to {hi}", row.iter().step_by(24).collect::<Vec<_>>(), t.woken, t.freed);
    assert!(lo.x > 8., "smoke stayed behind at {}", lo.x);
    // 12 m on, it has passed some 30 bricks, and holds about as many as before.
    assert!(row[row.len() - 1] < row[12] * 2 && t.freed > 400);
}

/// Morton, Taylor and Turner 1956: the front of a plume from a steady source
/// of heat rises as F^(1/4) t^(3/4), counted from the point that the plume
/// seems to come from. The factor follows from the speed on the axis,
/// A F^(1/3) z^(-1/3) with A from 3.4 to 4.7 in the experiments that Shabbir
/// and George 1992 compare, and from the front, which moves at 0.6 of it
/// (Turner 1962): 2.1 to 2.7.
///
/// That point is somewhere between the ground and 1.49 m below, where it would
/// be for a source that already blows as fast as its plume. Hunt and Kaye 2001
/// show that it comes closer for a source at rest like this one. So there is a
/// factor for either end, and measured ones have to lie between.
#[test]
fn a_plume_rises_as_fast_as_measured_ones() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.05, seconds: 4 })\nground()\nsource(\"heat\", sphere(0.25).at(0, 0.25, 0), { smoke: 1, heat: 60, rough: 0 })\nturbulence({ strength: 0.5, scale: 0.3 })\ngas({ cool: 0 })";
    let doc = doc(source);
    let mut rows = vec![];
    play(gpu, source, |s, f| {
        if f % 12 == 0 && f >= 36 {
            // Nothing takes lift away, so its growth is what the source gives.
            let v = s.volume().unwrap();
            let lift = v.gas.iter().map(|g| f64::from(g[1].to_f32())).map(|t| 9.81 * t / (f64::from(doc.air) + t)).sum::<f64>() * f64::from(v.cell).powi(3);
            let top = s.moment().visible.unwrap().1[1];
            rows.push((f64::from(f as f32 / doc.fps), lift, f64::from(top)));
        }
    });
    let (first, last) = (rows[0], rows[rows.len() - 1]);
    let flux = (last.1 - first.1) / (last.0 - first.0);
    // The best line through z^(4/3) over t.
    let factor = |below: f64| {
        let n = rows.len() as f64;
        let points = rows.iter().map(|r| (r.0, (r.2 + below).powf(4. / 3.)));
        let (mt, mz) = points.clone().fold((0., 0.), |s, p| (s.0 + p.0 / n, s.1 + p.1 / n));
        let slope = points.clone().map(|p| (p.0 - mt) * (p.1 - mz)).sum::<f64>() / points.map(|p| (p.0 - mt).powi(2)).sum::<f64>();
        slope.powf(0.75) / flux.powf(0.25)
    };
    let (low, high) = (factor(0.), factor(0.25 / (6. / 5. * 0.12) - 0.25));
    println!("front {:?}", rows.iter().map(|r| (r.0, (r.2 * 100.).round() / 100.)).collect::<Vec<_>>());
    println!("flux {flux:.3} m4/s3, factor {low:.2} to {high:.2}, measured plumes 2.1 to 2.7");
    assert!(low < 2.7 && high > 2.1);
}

#[test]
fn thousands_of_bricks_at_once() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.02, seconds: 0.25 })\nburst(\"cloud\", box(3, 1.6, 3).at(0, 0, 0), { smoke: 1, heat: 100, rough: 0 })";
    let t = play(gpu, source, |_, _| {}).solver.tally;
    println!("{} bricks, {:.1} million cells, {} MiB, {:.2} s for {} steps: {:.0} ms for a million cells and step", t.bricks_most, t.cells_most as f64 / 1e6, t.bytes >> 20, t.seconds, t.steps, t.seconds * 1e9 / t.work);
    assert!(t.bricks_most > 5000, "{}", t.bricks_most);
}

#[test]
fn a_loop_ends_where_it_began() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.05, seconds: 1, warm: 1.5 })\nground()\nsource(\"fire\", sphere(0.2).at(0, 0.2, 0), { fuel: 1, smoke: 0.2 })\nturbulence({ strength: 4, scale: 0.3, speed: 2 })\nrepeat({ seconds: 1.5, blend: 0.6 })";
    let mut all = vec![];
    play(gpu, source, |s, f| if f >= 0 { all.push(s.volume().unwrap()) });
    let last = all.len() - 1;
    let step: Vec<f32> = all.windows(2).map(|w| w[0].differs(&w[1])).collect();
    let typical = step.iter().sum::<f32>() / step.len() as f32;
    let far = all[0].differs(&all[last / 2]);
    println!("{} frames. Last to first {:.5}, one frame to the next {typical:.4} ({:.4} at most), first to middle {far:.4}", all.len(), all[last].differs(&all[0]), step.iter().fold(0f32, |a, b| a.max(*b)));
    assert!(all[last].differs(&all[0]) < typical * 0.1);
    // No frame on the way jumps.
    assert!(step.iter().all(|s| *s < typical * 2.));
}

/// Noise from cell to cell once rubbed the edge of smoke off within seconds,
/// and a strong swirl fed it. What is left of the thickness per litre of smoke
/// tells how much of it has become haze.
#[test]
fn smoke_of_a_blast_stays_solid_when_the_turbulence_has_settled() {
    let Some((gpu, _turn)) = card() else { return };
    let haze = |more: &str| {
        let source = format!(
            "fluid({{ cell: 0.09, seconds: 3 }})\nground()\nburst(\"blast\", sphere(0.6).at(0, 0.6, 0), {{ fuel: 3, heat: 1600, smoke: 0.5, spread: 8, rough: 1 }})\nburning({{ rate: 5, soot: 1.5, expand: 3 }})\n{more}"
        );
        let mut out = 0.;
        play(gpu, &source, |s, f| {
            if f == 72 {
                let v = s.volume().unwrap();
                let (mut thin, mut all) = (0., 0.);
                for g in &v.gas {
                    let g = f64::from(g[0].to_f32());
                    all += f64::from(u8::from(g > 0.002));
                    thin += f64::from(u8::from(g > 0.002 && g < 0.04));
                }
                out = thin / all;
            }
        });
        out
    };
    let stirred = haze("gas({ swirl: 6 })\nturbulence({ strength: 12, scale: 0.8 })\nbreakup({ strength: 14, scale: 0.36 })");
    let settled = haze("gas({ swirl: 1.5, clear: 0.02 })\nturbulence({ strength: 12, scale: 0.8, settle: 0.4 })\nbreakup({ strength: 14, scale: 0.36, settle: 0.4 })");
    println!("haze after 3 s: {:.0} % of the cells with smoke stirred for ever, {:.0} % settled", stirred * 100., settled * 100.);
    assert!(settled < stirred * 0.85);
}

/// Combs of two cells must not stand in the speed.
#[test]
fn no_comb_stands_in_the_flow() {
    let Some((gpu, _turn)) = card() else { return };
    let mut comb = 0f64;
    play(gpu, &PLUME.replace("seconds: 1.5", "seconds: 3").replace("turb", "gas({ swirl: 4 })\nturb"), |s, f| {
        if f == 72 {
            let v = s.volume().unwrap();
            let (mut fast, mut slow) = (0., 0.);
            for brick in v.motion.as_chunks::<512>().0 {
                // Upward speed along x, inside a brick.
                for row in brick.as_chunks::<8>().0 {
                    let u: Vec<f64> = row.iter().map(|c| f64::from(c[1].to_f32())).collect();
                    for w in u.windows(5) {
                        fast += (6. * w[2] - 4. * (w[1] + w[3]) + w[0] + w[4]).powi(2) / 256.;
                        slow += (w[2] - w.iter().sum::<f64>() / 5.).powi(2);
                    }
                }
            }
            comb = fast / slow;
        }
    });
    println!("waves of two cells: {:.1} % of what changes over five", comb * 100.);
    assert!(comb < 0.08, "{comb}");
}

/// A film is drawn while a second simulation passes, as its volumes would fill
/// the disk. That must show the gas of the first one.
#[test]
fn a_film_drawn_in_passing_is_the_run_that_was_kept() {
    let Some((gpu, _turn)) = card() else { return };
    let folder = std::env::temp_dir().join(format!("fluid-film-{}", std::process::id()));
    let camera = Camera { azimuth: 0., elevation: 0., zoom: 1., at: Some([0., 0.7, 0.]), span: Some([1.6, 1.6]), width: 96, height: 96 };
    let shots: Vec<Shot> = [8, 24].iter().flat_map(|f| [Channel::Light, Channel::Glow].map(|channel| Shot { frame: *f, channel, camera: camera.clone() })).collect();
    let film = |name: &str, passing: bool| -> Vec<Vec<f32>> {
        let here = folder.join(name);
        std::fs::create_dir_all(&here).unwrap();
        let order = Order { doc: doc(BLAST), run: here.join("run"), keep: vec![], shots: shots.clone(), passing };
        std::fs::write(here.join("order.json"), serde_json::to_vec(&order).unwrap()).unwrap();
        let mut kept = usize::MAX;
        worker::work(gpu, &here, &mut |w| {
            if let Word::Done { run, .. } = w {
                kept = run.kept.len();
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(kept, if passing { 0 } else { 2 });
        let read = |i| std::fs::read(here.join(Order::picture(i))).unwrap().chunks_exact(2).map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32()).collect();
        (0..shots.len()).map(read).collect()
    };
    let (kept, passed) = (film("kept", false), film("passed", true));
    let _ = std::fs::remove_dir_all(&folder);
    // Equal says no to a number that is none.
    assert!(kept == passed && kept.iter().all(|p| p.len() == 96 * 96 * 4));
    let mean = |p: &[f32], k: usize| p.iter().skip(k).step_by(4).sum::<f32>() / 9216.;
    println!("cover {:.3}, sun {:.3}, sky {:.3}, fire {:.3}", mean(&kept[2], 3), mean(&kept[2], 0), mean(&kept[2], 2), mean(&kept[1], 0));
    assert!(mean(&kept[2], 3) > 0.05 && mean(&kept[2], 0) > 0. && mean(&kept[1], 0) > 0.05);
}
