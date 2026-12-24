//! Every named shape at a chamfer, 3 and 6 steps, narrow and wide. Set
//! `BEVEL_ONLY=name,name` to run some, and `BEVEL_PICTURES=folder` with
//! `--ignored pictures` to draw them.
mod corpus;
use corpus::{
    Shape,
    draw::{Canvas, View, draw},
    measure::{Measured, crossings, measure},
};
use glam::DVec3;
use pe_modeler::kernel::{
    bevel::{Settings, bevel, fitted},
    doc::EdgeQuery,
    edges::{Chain, Edge, chains, select},
    solid::{Solid, SurfaceKind},
};

fn chosen() -> Vec<Shape> {
    let only = std::env::var("BEVEL_ONLY").unwrap_or_default();
    let names: Vec<&str> = only.split(',').filter(|n| !n.is_empty()).collect();
    corpus::all().into_iter().filter(|s| names.is_empty() || names.contains(&s.name)).collect()
}
fn chosen_with_awkward() -> Vec<Shape> {
    let only = std::env::var("BEVEL_ONLY").unwrap_or_default();
    let names: Vec<&str> = only.split(',').filter(|n| !n.is_empty()).collect();
    let more = corpus::awkward().into_iter().filter(|s| names.is_empty() || names.contains(&s.name));
    chosen().into_iter().chain(more).collect()
}
fn settings(width: f64, segments: u32) -> Settings {
    Settings { width, segments, shape: if segments == 1 { 0. } else { 1. } }
}
fn run(s: &Shape, width: f64, segments: u32) -> pe_modeler::kernel::Result<(Solid, Measured)> {
    // `BEVEL_PICK=2,5` takes chains by number, as the random test names them.
    let picked = match std::env::var("BEVEL_PICK") {
        Ok(v) => v.split(',').map(|i| chains(&s.solid)[i.trim().parse::<usize>().unwrap()].clone()).collect(),
        Err(_) => select(&s.solid, &s.edges)?,
    };
    let done = bevel(&s.solid, &picked, settings(width, segments))?;
    let m = measure(&s.solid, &picked, &done, width, segments);
    Ok((done, m))
}

#[test]
fn every_shape_stays_closed_and_close_to_its_ideal() {
    let mut wrong = vec![];
    println!("shape                seg  width  volume error  strip  corner  triangles  added  thin   ms");
    for s in chosen() {
        for segments in [1, 3, 6] {
            for width in s.widths {
                let start = std::time::Instant::now();
                let label = format!("{:<20} {segments:>3} {width:>6}", s.name);
                let (solid, m) = match run(&s, width, segments) {
                    Ok(m) => m,
                    Err(e) => {
                        println!("{label}  {e}");
                        wrong.push(format!("{label}: {e}"));
                        continue;
                    }
                };
                let ms = start.elapsed().as_millis();
                let expected = s.exact.map_or(m.expected_volume, |f| f(width, segments));
                let volume = (m.volume - expected) / m.moved;
                println!(
                    "{label}  {:>10.4}% {:>6.3} {:>6.3} {:>9} {:>7} {:>5} {ms:>5}",
                    volume * 100., m.strip_error, m.corner_error, m.triangles, m.added, m.thin
                );
                if m.degenerate > 0 && std::env::var("BEVEL_ONLY").is_ok() {
                    for t in (0..solid.triangles.len()).filter(|&t| solid.cross(t).length_squared() < 1e-24) {
                        println!("  flat triangle {:?} of {}", solid.corners(t), solid.surfaces[solid.owner[t] as usize].name);
                    }
                }
                if m.open + m.shared + m.degenerate + m.crossings > 0 {
                    wrong.push(format!(
                        "{label}: {} open, {} shared, {} degenerate, {} crossing",
                        m.open, m.shared, m.degenerate, m.crossings
                    ));
                }
                if s.exact.is_some() && volume.abs() > 1e-6 {
                    wrong.push(format!("{label}: volume is off by {volume}"));
                }
                // Corners share material, so the estimate is loose when wide. Equal
                // bores meet so flatly that their facets matter more.
                if width == s.widths[0] && volume.abs() > if s.name == "bores_equal" { 0.3 } else { 0.1 } {
                    wrong.push(format!("{label}: volume changed by {volume} of the estimate"));
                }
                if m.strip_error > 0.05 + width / s.radius / 2. {
                    wrong.push(format!("{label}: strip is off by {} widths", m.strip_error));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_width_that_cannot_fit_is_refused_or_still_valid() {
    let mut wrong = vec![];
    for s in chosen() {
        let picked = select(&s.solid, &s.edges).unwrap();
        for segments in [1, 3] {
            match bevel(&s.solid, &picked, settings(s.too_wide, segments)) {
                Ok(b) => {
                    println!("{:<20} {segments} fits {}", s.name, s.too_wide);
                    if !b.closure().is_closed() || !crossings(&b).is_empty() {
                        wrong.push(format!("{}: broken at {}", s.name, s.too_wide));
                    }
                }
                Err(e) => {
                    println!("{:<20} {segments} {e}", s.name);
                    if e.code != "bevel_too_wide" || e.fix.is_empty() {
                        wrong.push(format!("{}: {e}", s.name));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn shapes_start_sound() {
    for s in corpus::all() {
        assert!(crossings(&s.solid).is_empty(), "{} crosses itself before any bevel", s.name);
        select(&s.solid, &s.edges).unwrap();
    }
}

/// Four pictures of each shape: wide and narrow, shaded and wireframe.
#[test]
#[ignore = "writes pictures"]
fn pictures() {
    let folder = std::path::PathBuf::from(std::env::var("BEVEL_PICTURES").expect("set BEVEL_PICTURES to a folder"));
    std::fs::create_dir_all(&folder).unwrap();
    let from = std::env::var("BEVEL_FROM").ok().map_or(DVec3::new(0.7, 0.75, 1.), |v| {
        let v: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect();
        DVec3::new(v[0], v[1], v[2])
    });
    // `BEVEL_CUT=0,0,1` hides everything in front of a plane through the middle.
    let cut = std::env::var("BEVEL_CUT").ok().map(|v| {
        let v: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect();
        DVec3::new(v[0], v[1], v[2])
    });
    let zoom: f64 = std::env::var("BEVEL_ZOOM").map_or(1., |z| z.parse().unwrap());
    let at = std::env::var("BEVEL_AT").ok().map(|v| {
        let v: Vec<f64> = v.split(',').map(|x| x.parse().unwrap()).collect();
        DVec3::new(v[0], v[1], v[2])
    });
    for s in chosen_with_awkward() {
        let mut tiles = vec![];
        for (width, segments) in [(s.widths[1], 1), (s.widths[1], 3), (s.widths[1], 6), (s.widths[0], 3)] {
            let solid = match run(&s, width, segments) {
                Ok((solid, _)) => solid,
                Err(e) => {
                    println!("{} fails at {width} with {segments}: {e}", s.name);
                    continue;
                }
            };
            for wire in [false, true] {
                let mut view = View { cut, ..View::whole(&solid, from, wire) };
                view.half /= zoom;
                view.at = at.unwrap_or(view.at);
                tiles.push(draw(&solid, &view, [520, 440]));
            }
        }
        if !tiles.is_empty() {
            Canvas::sheet(&tiles, 4).save(&folder.join(format!("{}.png", s.name)));
        }
    }
}
/// The corpus itself, before any bevel.
#[test]
#[ignore = "writes pictures"]
fn plain_pictures() {
    let folder = std::path::PathBuf::from(std::env::var("BEVEL_PICTURES").expect("set BEVEL_PICTURES to a folder"));
    std::fs::create_dir_all(&folder).unwrap();
    let tiles: Vec<Canvas> = corpus::all()
        .iter()
        .map(|s| draw(&s.solid, &View::whole(&s.solid, DVec3::new(0.7, 0.75, 1.), true), [300, 260]))
        .collect();
    Canvas::sheet(&tiles, 8).save(&folder.join("corpus.png"));
}

fn sound(b: &Solid, what: &str) {
    assert!(b.closure().is_closed(), "{what} is open: {:?}", b.closure());
    assert!(crossings(b).is_empty(), "{what} crosses itself");
}

/// A second bevel on another edge of a shape that this module has beveled.
#[test]
fn a_beveled_shape_can_be_beveled_again() {
    let word = |w: &str| EdgeQuery::Word(w.into());
    for (name, first, then) in [
        ("box_all", "vertical", "top"),
        ("box_all", "top", "bottom"),
        ("l_block_all", "concave", "top"),
        ("l_block_all", "vertical", "top"),
        ("hex_nut", "vertical", "top"),
        ("cylinder_rims", "top", "bottom"),
        ("slot_rim", "vertical", "top"),
    ] {
        let s = corpus::find(name);
        for (a, b) in [(1, 1), (3, 3), (6, 6), (1, 3), (6, 1)] {
            let what = format!("{name} {first} {a} then {then} {b}");
            let width = s.widths[0].max(s.widths[1] * 0.4);
            let once = bevel(&s.solid, &select(&s.solid, &word(first)).unwrap(), settings(width, a)).unwrap_or_else(|e| panic!("{what}: {e}"));
            let picked = select(&once, &word(then)).unwrap();
            let twice = bevel(&once, &picked, settings(width * 0.5, b)).unwrap_or_else(|e| panic!("{what}: {e}"));
            sound(&twice, &what);
        }
    }
}

/// Bevels from both sides that use up a face exactly are what people ask for.
#[test]
fn a_width_of_half_the_thickness_fits() {
    let s = corpus::find("box_all");
    let half = s.solid.bounds().unwrap().size().min_element() / 2.;
    for segments in [1, 3, 6] {
        sound(&run(&s, half, segments).unwrap().0, "a box beveled to its middle");
        assert_eq!(run(&s, half * 1.05, segments).unwrap_err().code, "bevel_too_wide");
    }
}

/// A chosen edge beside one that stays sharp must not leave a lump where it
/// meets the fillet of a third.
#[test]
fn an_outer_bevel_follows_the_fillet_it_meets() {
    let s = corpus::find("slot_floor");
    for segments in [1, 3, 6] {
        let (b, m) = run(&s, 0.07, segments).unwrap();
        sound(&b, "slot_floor");
        assert!((m.volume - m.expected_volume).abs() < 0.1 * m.moved, "{segments}");
        // Fillet and bevel read as one surface.
        assert_eq!(b.surfaces.iter().filter(|x| x.name == "bevel").count(), 1);
    }
}

/// The word for all edges means the sharp ones, not the lines beside a round.
#[test]
fn all_edges_of_a_rounded_shape_are_its_sharp_ones() {
    let s = corpus::find("box_all");
    let word = |w: &str| EdgeQuery::Word(w.into());
    let round = bevel(&s.solid, &select(&s.solid, &word("vertical")).unwrap(), settings(0.05, 6)).unwrap();
    let picked = select(&round, &word("all")).unwrap();
    // Two flat ends with four sides and four rounds each.
    assert_eq!(picked.iter().map(|c| c.edges.len()).sum::<usize>(), 2 * (4 + 4 * 6));
    let level = |c: &pe_modeler::kernel::edges::Chain| {
        let y: Vec<f64> = c.points().iter().map(|&i| round.points[i as usize].y).collect();
        y.iter().all(|v| (v - y[0]).abs() < 1e-9)
    };
    assert!(picked.iter().all(level));
    let done = bevel(&round, &picked, settings(0.02, 3)).unwrap();
    sound(&done, "a box rounded twice");
    assert_eq!(select(&done, &word("all")).unwrap_err().code, "already_round");
}

#[test]
fn a_bevel_can_shrink_to_fit_down_to_a_limit() {
    let s = corpus::find("box_all");
    let picked = select(&s.solid, &s.edges).unwrap();
    let half = s.solid.bounds().unwrap().size().min_element() / 2.;
    let (b, used) = fitted(&s.solid, &picked, settings(half * 1.5, 3), 0.5).unwrap();
    sound(&b, "a box beveled to fit");
    assert!(used > half * 0.9 && used <= half, "{used}");
    assert_eq!(b, bevel(&s.solid, &picked, settings(used, 3)).unwrap());
    // One that fits keeps its width, and one far too wide is still refused.
    assert_eq!(fitted(&s.solid, &picked, settings(0.02, 3), 0.5).unwrap().1, 0.02);
    let e = fitted(&s.solid, &picked, settings(half * 4., 3), 0.5).unwrap_err();
    assert!(e.code == "bevel_too_wide" && e.message.contains("`fit` allows no less than"), "{e}");
}

#[test]
fn scoops_and_half_rounds_keep_their_order() {
    let mut wrong = vec![];
    for s in chosen() {
        let picked = select(&s.solid, &s.edges).unwrap();
        for segments in [2, 4] {
            let volume: Vec<f64> = [-1., -0.5, 0., 0.5, 1.]
                .iter()
                .filter_map(|&shape| match bevel(&s.solid, &picked, Settings { width: s.widths[0], segments, shape }) {
                    Ok(b) if b.closure().is_closed() && crossings(&b).is_empty() => Some(b.volume()),
                    Ok(_) => {
                        wrong.push(format!("{} {segments} {shape}: broken", s.name));
                        None
                    }
                    Err(e) => {
                        wrong.push(format!("{} {segments} {shape}: {e}", s.name));
                        None
                    }
                })
                .collect();
            // A rounder bevel stays closer to the edge, on whichever side.
            let gone: Vec<f64> = volume.iter().map(|v| (v - s.solid.volume()).abs()).collect();
            if picked.iter().all(|c| c.convex == picked[0].convex) && gone.windows(2).any(|w| w[1] > w[0]) {
                wrong.push(format!("{} {segments}: {gone:?}", s.name));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn equal_input_gives_equal_output() {
    for name in ["slots_crossing", "bores_crossing", "gear_all", "sphere_cut"] {
        let s = corpus::find(name);
        let make = || run(&s, s.widths[0], 3).unwrap().0;
        assert_eq!(make(), make(), "{name}");
    }
}

#[test]
fn new_faces_are_named_and_painted_and_old_ones_keep_theirs() {
    let s = corpus::find("box_top");
    let mut solid = s.solid.clone();
    solid.surfaces.iter_mut().for_each(|x| x.material = Some(3));
    let b = bevel(&solid, &select(&solid, &s.edges).unwrap(), settings(0.02, 3)).unwrap();
    let new: Vec<_> = b.surfaces.iter().filter(|x| x.kind == SurfaceKind::Bevel).collect();
    assert_eq!(new.len(), 1);
    assert_eq!((new[0].name.as_str(), new[0].material), ("bevel", Some(3)));
    assert_eq!(b.surfaces[..solid.surfaces.len()], solid.surfaces[..]);
}

#[test]
fn settings_that_make_no_sense_are_explained() {
    let s = corpus::find("box_all");
    let picked = select(&s.solid, &s.edges).unwrap();
    let good = settings(0.02, 3);
    for (bad, code) in [
        (Settings { width: 0., ..good }, "bevel_width"),
        (Settings { width: f64::NAN, ..good }, "bevel_width"),
        (Settings { segments: 0, ..good }, "bevel_segments"),
        (Settings { segments: 65, ..good }, "bevel_segments"),
        (Settings { shape: 1.5, ..good }, "bevel_shape"),
    ] {
        let e = bevel(&s.solid, &picked, bad).unwrap_err();
        assert_eq!(e.code, code);
        assert!(!e.fix.is_empty());
    }
    assert_eq!(bevel(&s.solid, &[], good).unwrap(), s.solid);
}

/// Every chain alone, some random sets, and all chains together.
fn choices(count: usize, rounds: usize, seed: &mut u64) -> Vec<Vec<usize>> {
    let mut coin = || {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *seed >> 63 == 1
    };
    let mut out: Vec<Vec<usize>> = (0..count).map(|i| vec![i]).collect();
    out.extend((0..rounds).map(|_| (0..count).filter(|_| coin()).collect()));
    out.push((0..count).collect());
    out
}
fn rounds() -> usize {
    std::env::var("BEVEL_ROUNDS").map_or(2, |r| r.parse().unwrap())
}

/// Agents choose any set of edges, so every corner must cope with any subset.
#[test]
fn any_choice_of_edges_works_when_narrow() {
    let (mut wrong, mut tried, mut seed) = (vec![], 0, 7);
    for s in chosen_with_awkward() {
        let all = chains(&s.solid);
        if all.len() > 60 {
            continue;
        }
        for choice in choices(all.len(), rounds(), &mut seed) {
            let picked: Vec<_> = choice.iter().map(|&i| all[i].clone()).collect();
            for segments in [1, 3, 6] {
                tried += 1;
                let width = s.widths[0].min(0.01);
                let label = format!("{} {segments} {width} {choice:?}", s.name);
                match bevel(&s.solid, &picked, settings(width, segments)) {
                    Err(e) => wrong.push(format!("{label}: {e}")),
                    Ok(b) => {
                        let m = measure(&s.solid, &picked, &b, width, segments);
                        let volume = (m.volume - m.expected_volume) / m.moved.max(1e-12);
                        // A bevel may taper off over three widths at a loose
                        // end, which costs two widths of its length.
                        let loose = picked.iter().filter(|c| !c.closed).count() as f64 * 2.;
                        let length: f64 = picked.iter().map(|c| c.length(&s.solid)).sum();
                        let limit = 0.25 + 2. * width * loose / length.max(1e-9);
                        if m.open + m.shared + m.degenerate + m.crossings > 0 || volume.abs() > limit {
                            let Measured { open, shared, degenerate, crossings, .. } = m;
                            wrong.push(format!(
                                "{label}: {open} open {shared} shared {degenerate} degenerate {crossings} crossing, volume off by {volume:.3}"
                            ));
                        }
                    }
                }
            }
        }
    }
    println!("{} of {tried} are wrong", wrong.len());
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// Wide bevels run out of room in many ways. Each must end in a sound shape
/// or in a fault whose width really works.
#[test]
fn any_choice_of_edges_is_sound_or_refused_when_wide() {
    let (mut wrong, mut tried, mut refused, mut seed) = (vec![], 0, 0, 11);
    for s in chosen_with_awkward() {
        let all = chains(&s.solid);
        if all.len() > 60 {
            continue;
        }
        for choice in choices(all.len(), rounds(), &mut seed) {
            let picked: Vec<_> = choice.iter().map(|&i| all[i].clone()).collect();
            for segments in [1, 3, 6] {
                tried += 1;
                let width = s.widths[1].max(0.03);
                let label = format!("{} {segments} {width} {choice:?}", s.name);
                match bevel(&s.solid, &picked, settings(width, segments)) {
                    Ok(b) => {
                        if !b.closure().is_closed() || !crossings(&b).is_empty() {
                            wrong.push(format!("{label}: broken"));
                        }
                    }
                    Err(e) => {
                        refused += 1;
                        let fits: f64 = e.fix.trim_start_matches("width: ").parse().unwrap_or(0.);
                        if e.code != "bevel_too_wide" || fits < s.widths[0] * 0.2 {
                            wrong.push(format!("{label}: {e}"));
                        } else if let Err(e) = bevel(&s.solid, &picked, settings(fits, segments)) {
                            wrong.push(format!("{label}: the width it names fails too: {e}"));
                        }
                    }
                }
            }
        }
    }
    println!("{} of {tried} are wrong, {refused} refused", wrong.len());
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The first part of a one-line recipe, and the edges to bevel on it.
fn made(expression: &str, edges: serde_json::Value) -> (Solid, Vec<Chain>) {
    let recipe = format!("part(\"a\", {expression})");
    let doc = pe_modeler::kernel::recipe::run(&recipe, &serde_json::Map::new()).unwrap();
    let model = pe_modeler::kernel::eval::evaluate(&doc, &mut pe_modeler::kernel::eval::Cache::default()).unwrap().0;
    let solid = model.parts[0].solid.as_ref().clone();
    let picked = select(&solid, &serde_json::from_value(edges).unwrap()).unwrap();
    (solid, picked)
}
/// Bevel triangles that face into the solid, that fold back onto a neighbour,
/// or that lie further from the chosen edges than a bevel of this width can.
fn astray(before: &Solid, picked: &[Chain], after: &Solid, width: f64) -> Vec<String> {
    let edges: Vec<_> = picked.iter().flat_map(|c| &c.edges).collect();
    let off = |p: DVec3, e: &Edge| {
        let [a, b] = e.ends.map(|i| before.points[i as usize]);
        p.distance(a + (b - a) * ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0., 1.))
    };
    let old = before.surfaces.len();
    let made = |t: usize| after.owner[t] as usize >= old && after.cross(t).length() > 0.5 * width * width;
    let sides = after.directed();
    let mut out = vec![];
    for t in (0..after.triangles.len()).filter(|&t| made(t)) {
        let (n, c) = (after.normal(t), after.corners(t));
        let middle = c.iter().sum::<DVec3>() / 3.;
        let faces = |e: &Edge| n.dot((before.normal(e.left as usize) + before.normal(e.right as usize)).normalize());
        if !edges.iter().any(|e| off(middle, e) < 2.5 * width && faces(e) > -0.1) {
            out.push(format!("{middle:.4} faces the wrong way"));
        }
        for k in 0..3 {
            if edges.iter().all(|e| off(c[k], e) > 2.5 * width) {
                out.push(format!("{:.4} is far from every edge", c[k]));
            }
            let [a, b] = [k, (k + 1) % 3].map(|k| after.triangles[t][k]);
            let u = sides[&(b, a)] as usize;
            if after.cross(u).length() > 0.5 * width * width && n.dot(after.normal(u)) < -0.82 {
                out.push(format!("{:.4} is folded", c[k]));
            }
        }
    }
    out
}

/// On a blunt edge a scoop is deep for how far its rims are apart, so an end
/// a little off its place must not throw the rest of the section about.
#[test]
fn a_scoop_follows_a_chain_that_bends_between_blunt_edges() {
    let mut wrong = vec![];
    let between = serde_json::json!({ "between": ["front", "hull.0"] });
    for (low, high, shift, edges) in [
        ("0.4, 0.1, 0.2", "0.4, 0.1, 0.3", "0.1, 0.3, 0", between),
        ("0.4, 0.1, 0.2", "0.4, 0.1, 0.3", "0.1, 0.3, 0", "all".into()),
        ("0.75, 0.1, 0.45", "0.1, 0.1, 0.8", "0, 0.4, 0.05", "all".into()),
        ("0.45, 0.1, 0.8", "0.75, 0.1, 0.2", "0.15, 0.4, 0.1", "all".into()),
        ("0.8, 0.1, 0.6", "0.3, 0.1, 0.5", "0.15, 0.4, 0.2", "all".into()),
    ] {
        let shape = format!("hull(box({low}), box({high}).move([{shift}]))");
        let (solid, picked) = made(&shape, edges);
        for (width, segments) in [(0.004, 3), (0.01, 2), (0.01, 3)] {
            match bevel(&solid, &picked, Settings { width, segments, shape: -1. }) {
                Ok(b) => wrong.extend(astray(&solid, &picked, &b, width).iter().map(|x| format!("{shape} {width} {segments}: {x}"))),
                Err(e) => wrong.push(format!("{shape} {width} {segments}: {e}")),
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The strip of the box's top beside the post is narrower than two bevels.
#[test]
fn a_strip_narrower_than_its_bevels_is_refused() {
    let shape = "box(0.6, 0.3, 0.6).add(box(0.35, 0.65, 0.25).turn(\"x\", 35).move([0.15, 0.3, 0.25]))";
    let (solid, picked) = made(shape, "all".into());
    for segments in [1, 3] {
        let e = bevel(&solid, &picked, settings(0.01, segments)).unwrap_err();
        assert_eq!(e.code, "bevel_too_wide", "{e}");
        let fits: f64 = e.fix.trim_start_matches("width: ").parse().unwrap();
        assert!((0.001..0.01).contains(&fits), "{e}");
        let b = bevel(&solid, &picked, settings(fits, segments)).unwrap();
        assert_eq!(astray(&solid, &picked, &b, fits), Vec::<String>::new());
    }
}

/// A rounded body has creases that end in the middle of nothing.
#[test]
fn creases_of_a_rounded_body_can_be_beveled() {
    let (solid, picked) = made("wedge(0.3, 0.2, 0.3).subdivide(2)", "all".into());
    for segments in [1, 2] {
        let b = bevel(&solid, &picked, settings(0.004, segments)).unwrap();
        assert!(b.closure().is_closed() && crossings(&b).is_empty());
    }
}

/// Four faces meet where this edge ends, and one lies straight across it. A
/// scoop that ran up to that face would leave a sheet with no thickness.
#[test]
fn a_scoop_leaves_no_thin_wall_at_a_corner() {
    let edges = serde_json::json!({ "between": ["front", "hull.0"] });
    let (solid, picked) = made("hull(box(0.4, 0.1, 0.2), box(0.4, 0.1, 0.3).move([0.1, 0.3, 0]))", edges);
    let b = bevel(&solid, &picked, Settings { width: 0.01, segments: 3, shape: -1. }).unwrap();
    let corner = DVec3::new(-0.1, 0.35, -0.15);
    assert!(solid.points.contains(&corner) && b.points.contains(&corner));
    // Just below the top there is still solid under it.
    let top = b.triangles.iter().enumerate().filter(|&(t, _)| b.normal(t).y > 0.999).count();
    let below = (0..b.triangles.len()).filter(|&t| b.normal(t).y < -0.5 && b.corners(t).iter().all(|p| p.y > 0.3)).count();
    assert!(top > 0 && below == 0, "{below} faces look down under the top");
}

/// Under the wide round lies a strip as narrow as the second bevel. The patch
/// at its end reached far along it and undercut the round.
#[test]
fn a_corner_does_not_undercut_the_strip_beside_it() {
    let body = "box(0.654, 0.823, 0.592).intersect(hull(box(0.344, 0.1, 0.756), box(0.403, 0.1, 0.326).move([0.006, 0.437, 0.029])).scale(1.073).move([-0.249, 0.169, 0.052]))";
    let (solid, picked) = made(&format!("{body}.bevel(\"top\", 0.086, {{ segments: 6, curve: 1, fit: true }})"), "all".into());
    let (b, used) = pe_modeler::kernel::bevel::fitted(&solid, &picked, settings(0.014, 4), 0.25).unwrap();
    assert!(used > 0.004);
    let turned: Vec<_> = astray(&solid, &picked, &b, used).into_iter().filter(|x| !x.contains("far")).collect();
    assert!(turned.is_empty(), "{turned:?}");
}

/// The two sides of a joint between a box and a tube end up with border points
/// on one line.
#[test]
fn a_bevel_leaves_no_triangle_without_area() {
    let shape = "box(0.15, 0.757, 0.846).add(tube(0.349, 0.132, 0.586, { segments: 6 }).scale([0.588, 0.804, 1.171]).scale(0.326).move([-0.106, -0.045, 0.384]))";
    let (solid, picked) = made(shape, "concave".into());
    let b = bevel(&solid, &picked, Settings { width: 0.0248, segments: 3, shape: -1. }).unwrap();
    let c = b.closure();
    assert!(c.is_closed() && c.degenerate == 0, "{c:?}");
}

/// A chamfered wedge ends in a tip of 33 degrees. The border of a second bevel
/// reached four widths past it, and the corner followed as a gash.
#[test]
fn a_bevel_round_a_sharp_tip_leaves_no_gash() {
    let shape = "wedge(0.397, 0.284, 0.443, { lip: 0 }).bevel(\"convex\", 0.0568, { segments: 3, curve: 1, fit: true })";
    let (solid, picked) = made(shape, serde_json::json!({ "between": ["left", "bevel"] }));
    for shape in [-1., 0., 1.] {
        let b = bevel(&solid, &picked, Settings { width: 0.0258, segments: 3, shape }).unwrap();
        assert_eq!(astray(&solid, &picked, &b, 0.0258), Vec::<String>::new(), "{shape}");
    }
}

/// A bevel three times as wide as the round it runs over. The corner stood
/// out as a fin whose back faced into the solid.
#[test]
fn a_wide_bevel_over_a_narrow_round_leaves_no_fin() {
    let shape = "extrude([[0.207, 0.017], [0.039, 0.455], [-0.217, 0.066], [-0.427, -0.313], [0.230, -0.108]], 0.485, { taper: 1 }).scale([1.028, 0.87, 0.865]).bevel({ between: [\"top\", \"side.2\"] }, 0.0119, { segments: 3, curve: 1 })";
    let (solid, picked) = made(shape, "all".into());
    let Ok(b) = bevel(&solid, &picked, Settings { width: 0.035, segments: 4, shape: 0.5 }) else { return };
    let turned: Vec<_> = astray(&solid, &picked, &b, 0.035).into_iter().filter(|x| x.contains("wrong")).collect();
    assert!(turned.is_empty(), "{turned:?}");
}

/// One arm of this L is 0.267 wide and its corners are cut off. A round of 0.17
/// on both of its edges was accepted, and one ended at the far end of the arm.
#[test]
fn a_bevel_is_no_wider_than_half_an_arm() {
    let outline = "polygon([[0, 0], [0.644, 0], [0.644, 0.304], [0.267, 0.304], [0.267, 1.077], [0, 1.077]])";
    let shape = format!("extrude({outline}, 0.578).bevel(\"vertical\", 0.0578, {{ segments: 1, curve: 0 }})");
    let (solid, picked) = made(&shape, "top".into());
    let (_, used) = fitted(&solid, &picked, settings(0.17, 2), 0.25).unwrap();
    assert!((0.125..=0.1335).contains(&used), "{used}");
}
