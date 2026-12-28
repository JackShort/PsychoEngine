//! What a simulation has to hold, whatever it looks like. Each test prints its
//! numbers: `cargo test -p pe-fluid-studio --features worker --test simulate -- --nocapture`.
#![cfg(feature = "worker")]
use pe_fluid_studio::{
    order::{Camera, Channel, Order, Shot, Word},
    worker,
    gpu::{
        Gpu,
        draw::{Lamps, Painter},
        solver::{Solver, Stop, Take},
    },
    recipe,
    volume::Volume,
};
use half::f16;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// One simulation at a time, on one device. None on a machine without one.
fn card() -> Option<(&'static Gpu, MutexGuard<'static, ()>)> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    card_turn::take();
    let without = |why: String| {
        let need = std::env::var("PSYCHOENGINE_TESTS_NEED_GPU").is_ok_and(|v| v == "1");
        assert!(!need, "no graphics card for this test, and PSYCHOENGINE_TESTS_NEED_GPU=1 asks for one: {why}");
        eprintln!("skipped, no graphics card: {why}");
    };
    let gpu = GPU.get_or_init(|| Gpu::open().map_err(without).ok()).as_ref()?;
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
fn transported_mass_is_never_negative() {
    let Some((gpu, _turn)) = card() else { return };
    let mut peak = [0.0_f32; 3];
    for source in [BLAST, PLUME] {
        play(gpu, source, |s, frame| {
            let volume = s.volume().unwrap();
            for cell in &volume.gas {
                // Channel 1 is temperature relative to ambient and can legitimately be negative.
                for (slot, channel) in [0, 2, 3].into_iter().enumerate() {
                    let mass = cell[channel].to_f32();
                    assert!(mass.is_finite() && mass >= 0., "frame {frame}, channel {channel}, {mass}");
                    peak[slot] = peak[slot].max(mass);
                }
            }
        });
    }
    assert!(peak.iter().all(|&v| v > 0.));
}

/// A driver can refuse a shader that every check of ours accepts. This says so
/// within seconds, and simulates nothing.
#[test]
fn every_pipeline_opens() {
    let Some((gpu, _turn)) = card() else { return };
    println!("{} with {}", gpu.name, gpu.backend);
    let opened = Solver::new(gpu, &doc(PLUME)).map(drop).and(Painter::new(gpu).map(drop));
    // The pressure's kernels come last in `Solver::new`, after its own check.
    opened.and(gpu.finish()).unwrap_or_else(|e| panic!("{} with {}: {e}", gpu.name, gpu.backend));
}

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

/// Flames that rise straight up once parted into stripes as wide as a cell:
/// each column of cells had a speed of its own.
#[test]
fn rising_flames_do_not_part_into_stripes() {
    let Some((gpu, _turn)) = card() else { return };
    let source = "fluid({ cell: 0.025, seconds: 1.5 })\nground()\nsource(\"fire\", cone(0.2, 0.14, 0.08).at(0, 0.09, 0), { fuel: 0.5, heat: 1300, velocity: [0, 0.3, 0], rough: 1, grain: 0.09, flicker: 4 })\nburning({ rate: 5, heat: 2000, soot: 0.08, expand: 0.6 })\ngas({ lift: 0.6, cool: 0.8, fade: 0.3 })\nturbulence({ strength: 2, scale: 0.25, speed: 2 })";
    let v = play(gpu, source, |_, _| {}).solver.volume().unwrap();
    let table = v.table();
    let cell = |c: [i32; 3]| table.get(c.map(|x| x.div_euclid(8))).map(|b| b as usize * 512 + c.iter().rev().fold(0, |i, x| i * 8 + x.rem_euclid(8) as usize));
    // How much the change from one cell to the next changes itself, beside the
    // change over two. It is 3 for noise and near 0 for what is smooth.
    let rough = |of: &dyn Fn(usize) -> f32| {
        let (mut bends, mut slopes) = (0f64, 0f64);
        for (b, p) in v.places.iter().enumerate() {
            for k in (0..512).filter(|k| v.gas[b * 512 + k][1].to_f32() > 150.) {
                let c = [p[0] * 8 + k as i32 % 8, p[1] * 8 + k as i32 / 8 % 8, p[2] * 8 + k as i32 / 64];
                for side in [[1, 0, 0], [0, 0, 1]] {
                    let [Some(l), Some(r)] = [-1, 1].map(|d| cell(std::array::from_fn(|a| c[a] + d * side[a]))) else { continue };
                    let (l, m, r) = (f64::from(of(l)), f64::from(of(b * 512 + k)), f64::from(of(r)));
                    bends += (l - 2. * m + r).powi(2);
                    slopes += (r - l).powi(2);
                }
            }
        }
        bends / slopes
    };
    let (rise, flame) = (rough(&|i| v.motion[i][1].to_f32()), rough(&|i| v.gas[i][3].to_f32()));
    println!("from column to column: speed {rise:.2}, flame {flame:.2}");
    assert!(rise < 0.4 && flame < 0.8, "{rise} {flame}");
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
    println!("frame {} needs {bricks} bricks and has room for {room}, {} MiB", take.frame + 1, take.solver.memory(bricks));
    assert!(bricks > room && take.solver.memory(bricks) >= 64 && !before.places.is_empty());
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
    let camera = Camera { azimuth: 0., elevation: 0., zoom: 1., at: Some([0., 0.7, 0.]), span: Some([1.6, 1.6]), hide: false, right: false, width: 96, height: 96 };
    let shots: Vec<Shot> = [8, 24].iter().flat_map(|f| [Channel::Light, Channel::Glow].map(|channel| Shot { frame: *f, channel, camera: camera.clone() })).collect();
    let film = |name: &str, passing: bool| -> Vec<Vec<f32>> {
        let here = folder.join(name);
        std::fs::create_dir_all(&here).unwrap();
        let source = doc(BLAST);
        let mut settings = pe_fluid_studio::resample::Settings::new(24, &source.look, source.air);
        settings.heat = Some([500., 1400.]);
        settings.follow = true;
        let lattice = Some(pe_fluid_studio::order::Lattice {
            frames: vec![8, 24], bounds: ([-2., 0., -2.], [2., 4., 2.]), settings,
        });
        let order = Order { doc: source, run: here.join("run"), keep: vec![], shots: shots.clone(), lattice, passing };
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
        let read = |i| std::fs::read(here.join(Order::picture(i))).unwrap().as_chunks::<2>().0.iter().map(|b| f16::from_le_bytes(*b).to_f32()).collect();
        (0..shots.len()).map(read).collect()
    };
    let (kept, passed) = (film("kept", false), film("passed", true));
    // A replay should give exactly the same focused grids as sampling the cached frames.
    // The worker must write both even if the retained volume cache is empty.
    for number in [8, 24] {
        let file = pe_fluid_studio::order::sample(number);
        let grid = |name: &str| std::fs::read(folder.join(name).join(&file)).unwrap();
        let reference = grid("kept");
        assert!(reference.len() >= 24 * 24 * 24 * 12 && reference[24..].iter().any(|&b| b != 0));
        assert!(reference == grid("passed"), "lattice at frame {number}");
    }
    let _ = std::fs::remove_dir_all(&folder);
    // Equal says no to a number that is none.
    assert!(kept == passed && kept.iter().all(|p| p.len() == 96 * 96 * 4));
    let mean = |p: &[f32], k: usize| p.iter().skip(k).step_by(4).sum::<f32>() / 9216.;
    println!("cover {:.3}, sun {:.3}, sky {:.3}, fire {:.3}", mean(&kept[2], 3), mean(&kept[2], 0), mean(&kept[2], 2), mean(&kept[1], 0));
    assert!(mean(&kept[2], 3) > 0.05 && mean(&kept[2], 0) > 0. && mean(&kept[1], 0) > 0.05);
}

/// Smoke that the wind carries along and nothing stirs.
const DRIFT: &str = "fluid({ cell: 0.05, seconds: 1.5, fps: 20 })\nburst(\"puff\", sphere(0.5), { smoke: 3, heat: 0, velocity: [1, 0, 0], rough: 0, seconds: 0.05 })\nwind([1, 0, 0])\ngas({ swirl: 0 })\nlook({ smoke: \"#808080\", density: 30 })";
const SKIN: &str = "\ndetail({ size: 0.4, depth: 0.7, rough: 0.7 })";

#[test]
fn detail_leaves_the_simulation_alone() {
    let Some((gpu, _turn)) = card() else { return };
    let last = |source: &str| play(gpu, source, |_, _| ()).solver.volume().unwrap();
    let (plain, fine) = (last(BLAST), last(&format!("{BLAST}{SKIN}")));
    assert!(plain.places == fine.places && plain.gas == fine.gas && plain.motion == fine.motion);
    assert_eq!((plain.drift.len(), fine.drift.len()), (0, fine.places.len() * 64));
    let mut file = vec![];
    fine.write(&mut file).unwrap();
    assert!(Volume::read(&file).unwrap() == fine);
}

/// The marks say how far the gas has come, or its bumps would swim on it.
#[test]
fn marks_drift_with_the_gas() {
    let Some((gpu, _turn)) = card() else { return };
    let mut far = vec![];
    play(gpu, &format!("{DRIFT}{SKIN}"), |s, f| {
        if f == 10 || f == 30 {
            let v = s.volume().unwrap();
            let (mut sum, mut all) = ([0f64; 3], 0.);
            for (block, marks) in v.drift.iter().enumerate() {
                let c = [block % 4, block / 4 % 4, block / 16 % 4].map(|c| c * 2);
                let smoke = f64::from(v.gas[block / 64 * 512 + c[0] + 8 * (c[1] + 8 * c[2])][0].to_f32());
                (0..3).for_each(|k| sum[k] += smoke * f64::from(marks[0][k].to_f32()));
                all += smoke;
            }
            far.push(sum.map(|s| s / all));
        }
    });
    println!("drifted {:.3?} m in 0.5 s and {:.3?} m in 1.5 s, in a wind of 1 m/s", far[0], far[1]);
    assert!((far[1][0] - far[0][0] - 1.).abs() < 0.05);
    assert!(far.iter().all(|f| f[1].abs() < 0.02 && f[2].abs() < 0.02));
}

/// Pictures of what the sky and the sun throw back, with a camera that goes
/// along with the wind.
fn follow(gpu: &Gpu, source: &str, frames: &[u32]) -> Vec<Vec<f32>> {
    pictures(gpu, source, frames, Channel::Light)
}
fn pictures(gpu: &Gpu, source: &str, frames: &[u32], channel: Channel) -> Vec<Vec<f32>> {
    let folder = std::env::temp_dir().join(format!("fluid-detail-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let doc = doc(source);
    let camera = |f: u32| Camera { azimuth: 0., elevation: 0., zoom: 1., at: Some([doc.wind[0] * f as f32 / doc.fps, 0., 0.]), span: Some([1.6, 1.6]), hide: false, right: false, width: 128, height: 128 };
    let shots: Vec<Shot> = frames.iter().map(|f| Shot { frame: *f, channel, camera: camera(*f) }).collect();
    let order = Order { doc: doc.clone(), run: folder.join("run"), keep: vec![], shots, lattice: None, passing: true };
    std::fs::write(folder.join("order.json"), serde_json::to_vec(&order).unwrap()).unwrap();
    worker::work(gpu, &folder, &mut |_| Ok(())).unwrap();
    let read = |i| std::fs::read(folder.join(Order::picture(i))).unwrap().as_chunks::<2>().0.iter().map(|b| f16::from_le_bytes(*b).to_f32()).collect();
    let out = (0..frames.len()).map(read).collect();
    let _ = std::fs::remove_dir_all(&folder);
    out
}

#[test]
fn bumps_stay_on_the_gas_and_are_finer_than_it() {
    let Some((gpu, _turn)) = card() else { return };
    let away = |a: &[f32], b: &[f32]| (a.iter().zip(b).map(|(a, b)| f64::from(a - b).powi(2)).sum::<f64>() / a.len() as f64).sqrt();
    // How far nine pixels in a square lie from the 81 around them, which are
    // two cells wide, where nothing but smoke is to be seen.
    let shape = |p: &[f32]| {
        let mean = |x: usize, y: usize, r: usize, k: usize| (y - r..=y + r).flat_map(|y| (x - r..=x + r).map(move |x| (x, y))).map(|(x, y)| f64::from(p[(x + 128 * y) * 4 + k])).sum::<f64>() / ((2 * r + 1) as f64).powi(2);
        let all: Vec<f64> = (4..124).flat_map(|y| (4..124).map(move |x| (x, y))).filter(|(x, y)| mean(*x, *y, 4, 3) > 0.98).map(|(x, y)| (mean(x, y, 1, 0) - mean(x, y, 4, 0)).powi(2)).collect();
        assert!(all.len() > 1000);
        (all.iter().sum::<f64>() / all.len() as f64).sqrt()
    };
    let plain = follow(gpu, DRIFT, &[10, 14]);
    let fine = follow(gpu, &format!("{DRIFT}{SKIN}"), &[10, 14]);
    let (bumps, swims, same) = (away(&plain[0], &fine[0]), away(&fine[0], &fine[1]), away(&plain[0], &plain[1]));
    let cover = |p: &[f32]| p.iter().skip(3).step_by(4).sum::<f32>();
    println!("bumps change a picture by {bumps:.4}. After 0.2 s in the wind it differs by {swims:.4}, without them by {same:.4}. Finer than two cells {:.4} and {:.4}, cover {:.0} and {:.0}", shape(&plain[0]), shape(&fine[0]), cover(&plain[0]), cover(&fine[0]));
    assert!(bumps > 0.02 && swims - same < bumps * 0.35);
    assert!(shape(&fine[0]) > shape(&plain[0]) * 2.);
    // Bumps are cut out of the gas. Rounding it adds less than a cell.
    assert!(cover(&fine[0]) < cover(&plain[0]) * 1.05);
}

#[test]
fn crisp_narrows_the_edge_and_leaves_the_rest() {
    let Some((gpu, _turn)) = card() else { return };
    // Pixels that hide a tenth to nine tenths of what is behind them, and all
    // that a picture hides.
    let edge = |p: &[f32]| p.iter().skip(3).step_by(4).filter(|a| (0.1..0.9).contains(*a)).count() as f32;
    let cover = |p: &[f32]| p.iter().skip(3).step_by(4).sum::<f32>();
    let of = |recipe: &str, crisp: f32| follow(gpu, &format!("{recipe}\ndetail({{ size: 0.4, depth: 0, crisp: {crisp} }})"), &[14]).remove(0);
    let (soft, sharp) = (of(DRIFT, 0.), of(DRIFT, 1.));
    println!("the edge is {} pixels, sharpened {}. Cover {:.0} and {:.0}", edge(&soft), edge(&sharp), cover(&soft), cover(&sharp));
    assert!(edge(&sharp) < edge(&soft) * 0.6);
    // The faint rim outside the edge is gone, and it hid a little.
    assert!((0.8..1.02).contains(&(cover(&sharp) / cover(&soft))));
}

/// Light of a fire in a picture, and how much it changes from pixel to pixel
/// sideways and upward.
fn light(p: &[f32]) -> [f64; 3] {
    let at = |x: usize, y: usize| f64::from(p[(x + 128 * y) * 4]).min(1.);
    let mut out = [0.; 3];
    for (x, y) in (0..127).flat_map(|y| (0..127).map(move |x| (x, y))) {
        out[0] += at(x, y);
        out[1] += (at(x + 1, y) - at(x, y)).abs();
        out[2] += (at(x, y + 1) - at(x, y)).abs();
    }
    out
}

#[test]
fn licks_draw_flames_out_and_leave_smoke_alone() {
    let Some((gpu, _turn)) = card() else { return };
    let with = |recipe: &str, licks: f32| format!("{recipe}\ndetail({{ size: 0.12, depth: 0.7, licks: {licks} }})");
    let fire = "fluid({ cell: 0.03, seconds: 1.5, fps: 20 })\nground(-0.7)\nsource(\"pan\", cone(0.3, 0.2, 0.1).at(0, -0.6, 0), { fuel: 0.6, heat: 1300, velocity: [0, 1, 0], rough: 1, grain: 0.1 })\nburning({ soot: 0.05 })";
    // One moment of a fire says little: the change that is asked for below lies between 1.03 and 1.29.
    let of = |licks: f32| pictures(gpu, &with(fire, licks), &[20, 24, 28], Channel::Glow).iter().map(|p| light(p)).fold([0.; 3], |a, b| [0, 1, 2].map(|k| a[k] + b[k]));
    let (round, drawn) = (of(0.), of(1.));
    let across = |l: [f64; 3]| l[1] / l[2];
    println!("light {:.0} and {:.0}, change sideways for each upward {:.2} and {:.2}", round[0], drawn[0], across(round), across(drawn));
    // Streaks lie side by side, and what is torn away gives no light.
    assert!(across(drawn) > across(round) * 1.05);
    assert!((0.4..1.02).contains(&(drawn[0] / round[0])));
    let smoke = |licks: f32| follow(gpu, &with(DRIFT, licks), &[14]).remove(0);
    assert!(smoke(0.) == smoke(1.));
}

#[test]
fn cracks_cool_the_creases_of_a_fireball() {
    let Some((gpu, _turn)) = card() else { return };
    let of = |cracks: f32| pictures(gpu, &format!("{BALL}\ndetail({{ size: 0.35, depth: 0.7, rough: 0.4, crisp: 1, cracks: {cracks} }})"), &[2], Channel::Glow).remove(0);
    // In the middle of the ball, the darkest tenth against the brightest.
    let gaps = |p: &[f32]| {
        let mut all: Vec<f32> = (44..84).flat_map(|y| (44..84).map(move |x| (x, y))).map(|(x, y)| p[(x + 128 * y) * 4]).collect();
        all.sort_by(f32::total_cmp);
        let mean = |part: &[f32]| part.iter().sum::<f32>() / part.len() as f32;
        (mean(&all[..160]), mean(&all[1440..]))
    };
    let (whole, cracked) = (gaps(&of(0.)), gaps(&of(0.8)));
    println!("light in the gaps and on the heads {whole:.3?}, with cracks {cracked:.3?}");
    // The gaps go dark, and the heads keep most of their light.
    assert!(cracked.0 / cracked.1 < 0.5 * whole.0 / whole.1);
    assert!(cracked.1 > 0.5 * whole.1);
}
/// Hot black smoke that stands still. Pale smoke would throw light into the cracks.
const BALL: &str = "fluid({ cell: 0.03, seconds: 0.5, fps: 20 })\nburst(\"ball\", sphere(0.6), { smoke: 3, heat: 2200, rough: 0, seconds: 0.05 })\ngas({ swirl: 0, lift: 0, cool: 0 })\nlook({ smoke: \"#0a0a0a\", density: 30 })";

#[test]
fn bumps_come_round_with_a_loop() {
    let Some((gpu, _turn)) = card() else { return };
    let source = format!("fluid({{ cell: 0.05, warm: 1.5 }})\nground()\nsource(\"smoke\", sphere(0.25).at(0, 0.3, 0), {{ smoke: 2, heat: 200 }})\nturbulence({{ strength: 3, scale: 0.3, speed: 2 }})\ngas({{ fade: 0.8 }})\nrepeat({{ seconds: 1.5, blend: 0.6 }}){SKIN}");
    let mut all = vec![];
    play(gpu, &source, |s, f| if f >= 0 { all.push(s.volume().unwrap()) });
    // How far apart two moments are in what counts of their marks, in metres.
    let apart = |a: &Volume, b: &Volume| {
        let table = b.table();
        let (mut sum, mut n) = (0f64, 0f64);
        for (i, p) in a.places.iter().enumerate() {
            let Some(j) = table.get(*p) else { continue };
            for k in 0..64 {
                let (x, y) = (&a.drift[i * 64 + k], &b.drift[j as usize * 64 + k]);
                let c = [k % 4, k / 4 % 4, k / 16].map(|c| c * 2);
                let smoke = f64::from(a.gas[i * 512 + c[0] + 8 * (c[1] + 8 * c[2])][0].to_f32());
                for set in 0..2 {
                    let way = (0..3).map(|d| f64::from(x[set][d].to_f32() - y[set][d].to_f32()).powi(2)).sum::<f64>().sqrt();
                    sum += smoke * f64::from(a.turns[set].min(b.turns[set])) * way;
                }
                n += smoke;
            }
        }
        sum / n
    };
    let last = all.len() - 1;
    let (seam, step) = (apart(&all[last], &all[0]), apart(&all[0], &all[1]));
    println!("marks from last to first {seam:.4} m, one frame to the next {step:.4} m; turns {:?} and {:?}", all[last].turns, all[0].turns);
    assert!((all[last].turns[0] - all[0].turns[0]).abs() < 0.05);
    assert!(seam < step);
}

/// Black smoke throws light back only once, so how much comes back from a deep
/// bank of it follows from the height of the sun alone, however thick it is
/// (Seeliger 1887). Shade that is known once for each cell makes thick smoke too dark,
/// which only `detail` mends.
#[test]
fn the_sun_reaches_as_deep_into_smoke_as_it_should() {
    let Some((gpu, _turn)) = card() else { return };
    const FLAT: &str = "\ndetail({ size: 0.5, depth: 0.001 })";
    let painter = Painter::new(gpu).unwrap();
    let camera = Camera { azimuth: 0., elevation: 0., zoom: 1., at: Some([0.; 3]), span: Some([0.4, 0.4]), hide: false, right: false, width: 32, height: 32 };
    // The sun of a film stands to the left, above and a little before the smoke.
    let toward = 0.35 / (0.8f32.powi(2) + 0.35f32.powi(2) + 0.5f32.powi(2)).sqrt();
    let right = toward / (1. + toward) / (4. * std::f32::consts::PI * 0.42);
    for (density, more) in [(12, ""), (12, FLAT), (40, FLAT), (120, FLAT)] {
        let doc = doc(&format!("fluid({{ cell: 0.05 }})\nsource(\"none\", sphere(0.5), {{ smoke: 1 }})\nlook({{ smoke: \"#000000\", density: {density} }}){more}"));
        let mut v = Volume { cell: 0.05, turns: [1., 0.], ..Volume::default() };
        for n in 0..16 * 16 * 3 {
            v.places.push([n % 16 - 8, n / 16 % 16 - 8, n / 256]);
            v.gas.extend((0..512).map(|c| [f16::from_f32(f32::from(u8::from(n / 256 * 8 + c / 64 >= 3))), f16::ZERO, f16::ZERO, f16::ZERO]));
        }
        v.motion = vec![[f16::ZERO; 4]; v.gas.len()];
        v.drift = vec![[[f16::ZERO; 4]; 2]; v.gas.len() / 8];
        v.bound();
        let scene = painter.scene(&doc, &v, ([-3.2; 3], [3.2; 3]), Lamps::of(Channel::Light, &camera)).unwrap();
        let picture = painter.numbers(&scene, &camera, Channel::Light).unwrap();
        let back = picture.iter().map(|p| p[0]).sum::<f32>() / picture.len() as f32;
        println!("density {density}{}: {back:.4} of the sun comes back, {:+.1} % from {right:.4}", if more.is_empty() { "" } else { " with detail" }, (back / right - 1.) * 100.);
        assert!((back / right - 1.).abs() < if density == 12 { 0.03 } else { 0.12 });
    }
}

/// A film that is never mirrored can be lit from the right as well. A block of
/// smoke then looks like its own mirror image.
#[test]
fn a_film_is_lit_from_the_side_where_its_sun_stands() {
    let Some((gpu, _turn)) = card() else { return };
    let painter = Painter::new(gpu).unwrap();
    let doc = doc("fluid({ cell: 0.05 })\nsource(\"none\", sphere(0.5), { smoke: 1 })\nlook({ density: 6 })");
    let mut v = Volume { cell: 0.05, turns: [1., 0.], ..Volume::default() };
    v.places = (0..8).map(|n| [n % 2 - 1, n / 2 % 2 - 1, n / 4 - 1]).collect();
    v.gas = vec![[f16::ONE, f16::ZERO, f16::ZERO, f16::ZERO]; 8 * 512];
    v.motion = vec![[f16::ZERO; 4]; v.gas.len()];
    v.bound();
    const EDGE: usize = 32;
    let film = |right| {
        let camera = Camera { azimuth: 0., elevation: 0., zoom: 1., at: Some([0.; 3]), span: Some([1., 1.]), hide: false, right, width: EDGE as u32, height: EDGE as u32 };
        let scene = painter.scene(&doc, &v, ([-0.5; 3], [0.5; 3]), Lamps::of(Channel::Light, &camera)).unwrap();
        painter.numbers(&scene, &camera, Channel::Light).unwrap()
    };
    let (left, right) = (film(false), film(true));
    let apart = |at: &dyn Fn(usize) -> usize| (0..EDGE * EDGE).map(|i| (right[i][0] - left[at(i)][0]).abs()).sum::<f32>() / left.iter().map(|p| p[0]).sum::<f32>();
    let (mirrored, same) = (apart(&|i| i / EDGE * EDGE + EDGE - 1 - i % EDGE), apart(&|i| i));
    println!("beside its mirror image {:.2} %, beside itself {:.1} %", mirrored * 100., same * 100.);
    assert!(mirrored < 0.03 && same > 0.2);
}

/// The floor of a picture is as bright as the fire on it, however thick its gas is
/// and whatever `detail` does to its edges. A lamp in a game is as strong as the
/// drawn fire too, so both light their ground alike.
#[test]
fn the_floor_gets_the_light_of_the_fire_that_one_sees() {
    let Some((gpu, _turn)) = card() else { return };
    let painter = Painter::new(gpu).unwrap();
    for (smoke, soot, detail) in [(0., 0.002, ""), (0., 1., ""), (0., 1., "\ndetail({ size: 0.3, depth: 0.1 })"), (0.3, 0.1, "")] {
        let doc = doc(&format!("fluid({{ cell: 0.05 }})\nground()\nsource(\"fire\", sphere(0.2), {{ fuel: 1, heat: 1500 }})\nlook({{ density: 40, stage: \"night\", exposure: 4 }}){detail}"));
        let block = |hot: f32| {
            let mut v = Volume { cell: 0.05, turns: [1., 0.], ..Volume::default() };
            v.places = (0..8).map(|n| [n % 2 - 1, n / 2 % 2, n / 4 - 1]).collect();
            v.gas = vec![[smoke, hot, 0., soot].map(f16::from_f32); 8 * 512];
            v.motion = vec![[f16::ZERO; 4]; v.gas.len()];
            v.drift = vec![[[f16::ZERO; 4]; 2]; v.gas.len() / 8];
            v.bound();
            v
        };
        let look = |v: &Volume, channel, at, span: f32, elevation| {
            let camera = Camera { azimuth: 0., elevation, zoom: 1., at: Some(at), span: Some([span; 2]), hide: false, right: false, width: 128, height: 128 };
            let scene = painter.scene(&doc, v, ([-3., 0., -3.], [3., 3., 3.]), Lamps::of(channel, &camera)).unwrap();
            let all = painter.numbers(&scene, &camera, channel).unwrap();
            all.iter().map(|p| f64::from(p[0])).sum::<f64>() / all.len() as f64
        };
        // The film's curve backwards, for a small part of the floor beside a line.
        let floor = |hot| {
            let y = look(&block(hot), Channel::Beauty, [4.1, 0., 0.3], 0.1, 89.8);
            let y = if y <= 0.04045 { y / 12.92 } else { ((y + 0.055) / 1.055).powf(2.4) };
            let (a, b, c) = (2.51 - 2.43 * y, 0.03 - 0.59 * y, -0.14 * y);
            ((b * b - 4. * a * c).sqrt() - b) / (2. * a) / 4.
        };
        let got = floor(1500.) - floor(0.);
        // Fire is 3 times as bright on this stage as in a film's picture.
        let sent = 3. * 9. * look(&block(1500.), Channel::Glow, [0., 0.4, 0.], 3., 0.);
        // Thin fire sends it from everywhere, on average from the middle. Of a thick one
        // only the side shines, and that is nearer.
        let spots = (0..64).map(|n| (0.05 + 0.1 * f64::from(n / 8), 0.05 + 0.1 * f64::from(n % 8) - 0.4));
        let gets = |high: f64, side: f64, ahead: f64| high * ahead / (ahead * ahead + high * high + (side - 0.3f64).powi(2)).powi(2);
        let thick = spots.map(|(high, side)| gets(high, side, 3.7) / 64.).sum::<f64>();
        let far = 4.1f64.hypot(0.3);
        let geometry = if soot + smoke > 0.05 { thick } else { 0.4 / (far * far + 0.16).powf(1.5) };
        let right = 0.32 / std::f64::consts::PI * sent * geometry;
        println!("smoke {smoke}, soot {soot}{}: the floor gets {got:.5}, {:+.1} % from {right:.5}", if detail.is_empty() { "" } else { " with detail" }, (got / right - 1.) * 100.);
        assert!((got / right - 1.).abs() < 0.2);
    }
}

// A single advected row with a varying face velocity and two occupied cells.
// Before the fix, the first-order value was 0.09 at the centre. The reverse
// trace clamps that to zero, then the mixing term still subtracts 0.001349.
// Test the actual two kernels, with a negative temperature to guard its sign.
#[test]
fn gas_diffusion_preserves_nonnegative_mass_and_signed_heat() {
    let Some((gpu, _turn)) = card() else { return };
    let src = concat!(include_str!("../src/shaders/common.wgsl"), include_str!("../src/shaders/advect.wgsl"));
    let there = gpu.kernel("gas there", src, "gas_there", "urrrrrrwr");
    let back = gpu.kernel("gas back", src, "gas_back", "urrrrrrwr");
    const N: usize = 3 * 512;
    let mut step = [[0_f32; 4]; 16];
    step[0] = [1., 1., 0., 0.]; // dt = cell = 1
    let params = gpu.uniform(&step);
    let links = gpu.filled("links", &[0_u32; 3 * 27]);
    let places = gpu.filled("places", &[[0_i32; 4]; 3]);
    let list = gpu.filled("active", &[2_u32]);
    let mut velocities = [[0_f32; 4]; N];
    let mut kinds = [0_u32; N];
    let mut gas = [[0_f32; 4]; N];
    let mid = 2 * 512 + 3 + 8 * (3 + 8 * 3);
    for i in 2 * 512..N {
        kinds[i] = 1;
        velocities[i][0] = 0.4 + 0.2 * ((i % 8) as f32 - 3.);
        gas[i][1] = -2.;
    }
    gas[mid - 1] = [0.2, -2., 0.2, 0.2];
    gas[mid + 1] = [0.85, -2., 0.85, 0.85];
    let flow = gpu.filled("flow", &velocities);
    let kinds = gpu.filled("kinds", &kinds);
    let start = gpu.filled("start", &gas);
    let size = (N * 16) as u64;
    let half = gpu.buffer("there", size);
    let end = gpu.buffer("back", size);
    let mut work = gpu.work();
    work.bricks(&there, &[&params, &links, &places, &list, &flow, &start, &start, &half, &kinds], 1);
    work.bricks(&back, &[&params, &links, &places, &list, &flow, &start, &half, &end, &kinds], 1);
    work.go();
    let read = gpu.fetch(&[(&half, size), (&end, size)]).unwrap();
    let half: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&read[0]);
    let end: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(&read[1]);
    assert!((half[mid][0] - 0.09).abs() < 1e-5, "{:?}", half[mid]);
    assert!((end[mid][1] + 2.).abs() < 1e-5, "{:?}", end[mid]);
    for k in [0, 2, 3] {
        assert!(end[mid - 1][k] > 0.);
        assert!(end[2 * 512..].iter().all(|g| g[k].is_finite() && g[k] >= 0.), "{:?}", end[mid]);
    }
}
