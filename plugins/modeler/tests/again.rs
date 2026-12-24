//! A build after an edit reuses what earlier builds measured. The answers must
//! be those of a build that starts from nothing.
use pe_modeler::kernel::{check, eval, finish, glb, recipe};
use serde_json::Map;

const RECIPE: &str = r#"
const base = part("base", [box(0.6, 0.05, 0.6).on([0, 0, 0]), box(0.05, 0.2, 0.05).at([LOOSE, 0.3, 0])], { collider: "hulls" })
const cup = part("cup", box(0.2, 0.2, 0.2).shell(0.02, { open: "top" }).at([0, 0.15, 0]), { parent: base, collider: "hulls" })
const post = part("post", box(0.05, 0.4, 0.05).at([0.2, 0.249, 0.2]), { parent: base })
part("arm", box(0.03, 0.03, 0.3).at([0.2, HEIGHT, 0.03]), {
  parent: post, joint: hinge({ axis: "y", at: [0.2, HEIGHT, 0.2], limits: [0, SWING] }) })
part("tray", box(0.1, 0.02, 0.1).at([-0.2, 0.0605, -0.2]), { parent: base, joint: slider({ axis: "x", limits: [0, 0.3] }) })
clip("wave", { seconds: 2, tracks: { arm: [[0, 0], [2, SWING]] } })
"#;

#[test]
fn a_warm_build_measures_what_a_cold_one_does() {
    let mut shapes = eval::Cache::default();
    let (mut seen, mut fits) = (check::Cache::default(), glb::Fits::default());
    let mut codes = std::collections::BTreeSet::new();
    // Each differs from the one before in one place, and some come back. The
    // arm clears the cup or meets it, and a block floats or rests.
    let edits = [
        ["0.2", "0.434", "90"], ["0.2", "0.2", "90"], ["0", "0.2", "90"], ["0", "0.2", "20"],
        ["0.2", "0.2", "20"], ["0.2", "0.2", "90"], ["0.2", "0.434", "90"], ["0.09", "0.434", "90"],
    ];
    for [loose, height, swing] in edits {
        let text = RECIPE.replace("LOOSE", loose).replace("HEIGHT", height).replace("SWING", swing);
        let doc = recipe::program(&text, &Map::new()).unwrap().doc;
        let (model, _) = eval::evaluate(&doc, &mut shapes).unwrap();
        let cold = check::check(&model, &doc);
        for _ in 0..2 {
            assert_eq!(check::check_with(&model, &doc, &mut seen), cold, "{loose} {height} {swing}");
            assert_eq!(glb::metadata_with(&model, &mut fits), glb::metadata(&model));
        }
        codes.extend(cold.findings.into_iter().map(|f| f.code));
    }
    // The edits must reach the measurements that are kept.
    println!("{codes:?}");
    for code in ["joint_collision", "loose_pieces"] {
        assert!(codes.contains(code), "{codes:?}");
    }
}

/// Finish `plain` and each edit of it from nothing, then with what the other
/// left behind, both ways.
fn edits_finish_like_new_models(plain: &str, edits: &[(&str, String)]) {
    let bake = |source: &str, cache: &mut finish::Cache| {
        let doc = recipe::program(source, &Map::new()).unwrap_or_else(|f| panic!("{f}")).doc;
        let (mut m, _) = eval::evaluate(&doc, &mut eval::Cache::default()).unwrap_or_else(|f| panic!("{f}"));
        let options = finish::Options { limit: Some(512), ..Default::default() };
        finish::finish(&mut m, &doc.finish, &options, cache).unwrap();
        glb::write(&m).unwrap()
    };
    let first = bake(plain, &mut finish::Cache::default());
    let mut bad = vec![];
    for (what, edit) in edits {
        let fresh = bake(edit, &mut finish::Cache::default());
        assert!(fresh != first, "{what} changes nothing here");
        let (mut there, mut back) = (finish::Cache::default(), finish::Cache::default());
        bake(plain, &mut there);
        bake(edit, &mut back);
        let same = [bake(edit, &mut there) == fresh, bake(plain, &mut there) == first, bake(plain, &mut back) == first];
        bad.extend((same != [true; 3]).then(|| format!("{what} {same:?}")));
    }
    assert!(bad.is_empty(), "there, back again, undone: {bad:?}");
}

/// The textures of a model are kept by its shape, so each thing that shapes them
/// has to count.
#[test]
fn an_edit_finishes_like_a_fresh_model() {
    let rig = "rig([{ name: \"b\", head: [0, 0, 0], tail: [0, 1, 0], radius: 3 }], { skin: [\"low\"] })";
    let stack = |opacity: f64, detail: f64, atlas: u32, join: &str, more: &str| {
        format!(
            "part(\"low\", union(box(1, 0.05, 1), box(0.9, 0.02, 0.9).move([0, 0.037, 0])), {{ material: material(\"wall\", \"plaster\") }})
part(\"pane\", box(0.9, 0.02, 0.9).move([0, 0.058, 0]), {{ material: material(\"g\", \"glass\", {{ opacity: {opacity} }}), parent: \"low\"{join} }})
const cup = (cut) => box(0.25, 0.25, 0.25).cut(box(0.125, 0.125, 0.125).move([0, 0.125, 0]), cut)
part(\"one\", cup(\"a\").move([1, 0, 0]), {{ material: \"wall\", joint: spin({{ axis: \"y\", at: [1, 0, 0] }}) }})
part(\"two\", cup(\"{more}\").move([2, 0, 0]), {{ material: \"wall\", joint: spin({{ axis: \"y\", at: [2, 0, 0] }}) }})
finish({{ atlas: {atlas}, detail: {{ low: {detail} }} }})\n"
        )
    };
    let turn = ", joint: hinge({ axis: \"y\", at: [0, 0.058, 0], limits: [0, 90] })";
    let plain = stack(1., 1., 256, "", "a");
    edits_finish_like_new_models(
        &plain,
        &[
            ("bones", format!("{plain}{rig}")),
            ("glass", stack(0.4, 1., 256, "", "a")),
            ("detail", stack(1., 2., 256, "", "a")),
            ("atlas", stack(1., 1., 512, "", "a")),
            ("joint", stack(1., 1., 256, turn, "a")),
            ("name", stack(1., 1., 256, "", "b")),
        ],
    );
}
/// The same for a model so large that its walls repeat images of their own.
#[test]
fn an_edit_of_a_large_model_finishes_like_a_fresh_one() {
    let wall = |look: &str, sign: &str, joint: &str, finish: &str| {
        format!(
            "part(\"wall\", box(8, 5, 1).on([0, 0, 0]), {{ material: material(\"m\", \"brick\", {{ {look} }}), decals: [{sign}]{joint} }})
part(\"floor\", box(9, 0.1, 9).on([0, -0.1, 0]), {{ material: material(\"n\", \"oak\", {{ dirt: 0.4 }}) }})
finish({{ {finish} }})\n"
        )
    };
    let sign = |x: f64, text: &str| format!("{{ text: \"{text}\", at: \"front\", size: 0.5, offset: [{x}, 0] }}");
    let (look, a) = ("dirt: 0.4", sign(0., "A"));
    edits_finish_like_new_models(
        &wall(look, &a, "", ""),
        &[
            ("dirt", wall("dirt: 0.6", &a, "", "")),
            ("scale", wall("dirt: 0.4, scale: 1.5", &a, "", "")),
            ("seed", wall("dirt: 0.4, seed: 3", &a, "", "")),
            ("wear", wall("dirt: 0.4, wear: 0.5", &a, "", "")),
            ("color", wall("dirt: 0.4, color: \"#803020\"", &a, "", "")),
            ("relief", wall("dirt: 0.4, relief: \"cast\"", &a, "", "")),
            ("another sign", wall(look, &sign(0., "B"), "", "")),
            ("a sign elsewhere", wall(look, &sign(2., "A"), "", "")),
            ("no sign", wall(look, "", "", "")),
            ("spin", wall(look, &a, ", joint: spin({ axis: \"y\", at: [0, 0, 0] })", "")),
            ("one image", wall(look, &a, "", "repeat: false")),
            ("a layer", wall("dirt: 0.4, layers: [{ color: \"#406030\", on: { slope: \"top\" } }]", &a, "", "")),
            ("brushing", wall("dirt: 0.4, anisotropy: { strength: 0.5 }", &a, "", "")),
            ("masks", wall(look, &a, "", "masks: true")),
        ],
    );
}
/// The same for layers, whose masks are measured once and kept.
#[test]
fn an_edit_of_a_layer_finishes_like_a_fresh_model() {
    let post = |layers: &str, more: &str, x: f64, finish: &str| {
        format!(
            "part(\"low\", union(box(0.6, 0.1, 0.6).on([0, 0, 0]), box(0.2, 0.3, 0.2).on([0, 0.1, 0])), {{ material: material(\"m\", \"steel\", {{ layers: [{layers}]{more} }}) }})
part(\"pipe\", cylinder(0.03, 0.4).on([{x}, 0.1, 0.2]), {{ material: material(\"n\", \"copper\") }})
finish({{ {finish} }})\n"
        )
    };
    let coat = "{ name: \"coat\", preset: \"paint\", color: \"#2c5f8f\", except: { edges: { width: mm(14), strength: 0.8 } } }";
    let dust = "{ name: \"dust\", color: \"#a3967f\", amount: 0.7, on: { slope: \"top\", corners: mm(20), near: { part: \"pipe\", width: mm(40) }, height: { below: 0.05 } } }";
    let both = format!("{coat}, {dust}");
    let of = |from: &str, to: &str| {
        assert!(both.contains(from), "{from}");
        post(&both.replace(from, to), "", 0.2, "")
    };
    edits_finish_like_new_models(
        &post(&both, "", 0.2, ""),
        &[
            ("width", of("mm(14)", "mm(24)")),
            ("strength", of("0.8", "0.4")),
            ("color", of("#2c5f8f", "#8f2c2c")),
            ("amount", of("0.7", "0.3")),
            ("slope", of("\"top\"", "\"front\"")),
            ("height", of("below: 0.05", "above: 0.3")),
            ("near", of("mm(40)", "mm(90)")),
            ("cavities", of("corners: mm(20)", "cavities: mm(90)")),
            ("one layer less", post(coat, "", 0.2, "")),
            ("the other order", post(&format!("{dust}, {coat}"), "", 0.2, "")),
            ("the part it is near", post(&both, "", -0.2, "")),
            ("brushing", post(&both, ", anisotropy: { strength: 0.8 }", 0.2, "")),
            ("masks", post(&both, "", 0.2, "masks: true")),
        ],
    );
}

/// What a session keeps from one build to the next.
#[derive(Default)]
struct Kitchen {
    shapes: eval::Cache,
    seen: check::Cache,
    looks: finish::Cache,
    fits: glb::Fits,
}
/// The facts, the findings and the file. Every texture is in the file as a
/// PNG, so one changed texel changes it.
type Dish = (String, String, Vec<u8>);
fn build(text: &str, k: &mut Kitchen) -> Result<Dish, String> {
    let told = |f: Box<pe_modeler::kernel::Fault>| format!("{f:?}");
    let doc = recipe::program(text, &Map::new()).map_err(told)?.doc;
    let (mut model, _) = eval::evaluate(&doc, &mut k.shapes).map_err(told)?;
    let found = check::check_with(&model, &doc, &mut k.seen);
    let facts = glb::metadata_with(&model, &mut k.fits);
    let options = finish::Options { limit: Some(256), ..Default::default() };
    finish::finish(&mut model, &doc.finish, &options, &mut k.looks).map_err(told)?;
    Ok((format!("{facts:?}"), format!("{found:?}"), glb::write(&model).map_err(told)?))
}
fn pool(n: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}

#[test]
fn the_same_recipe_gives_the_same_bytes_cold_warm_and_on_one_thread() {
    for (name, source, from, to) in [
        ("crate", include_str!("../recipes/crate.psy"), "box(width - cm(4)", "box(width - cm(4.1)"),
        ("turret", include_str!("../recipes/turret.psy"), "const pod = box(0.14", "const pod = box(0.141"),
        ("guard", include_str!("../recipes/guard.psy"), "const buckle = box(0.062", "const buckle = box(0.0621"),
    ] {
        assert!(source.contains(from), "{name}");
        let texts = [source.to_owned(), source.replacen(from, to, 1)];
        let cold = texts.each_ref().map(|t| build(t, &mut Kitchen::default()).unwrap());
        assert!(cold[0].2 != cold[1].2, "{name}: the edit shows");
        assert!(build(&texts[0], &mut Kitchen::default()).unwrap() == cold[0], "{name}: twice from nothing");
        assert!(pool(1).install(|| build(&texts[0], &mut Kitchen::default())).unwrap() == cold[0], "{name}: on one thread");
        let mut warm = Kitchen::default();
        for i in [0, 1, 0] {
            assert!(build(&texts[i], &mut warm).unwrap() == cold[i], "{name}: warm, version {i}");
        }
    }
}

/// The same for a whole house, whose textures the recipe leaves to the engine.
#[test]
fn a_house_is_the_same_cold_and_warm() {
    let plain = include_str!("../recipes/cottage.psy");
    let edit = plain.replacen("doorWide = 0.98", "doorWide = 0.981", 1);
    assert!(edit != plain && !plain.contains("atlas"));
    let cold = build(plain, &mut Kitchen::default()).unwrap();
    assert!(pool(3).install(|| build(plain, &mut Kitchen::default())).unwrap() == cold, "from nothing, on other threads");
    let mut warm = Kitchen::default();
    assert!(build(&edit, &mut warm).unwrap().2 != cold.2, "the edit shows");
    assert!(build(plain, &mut warm).unwrap() == cold, "after another version");
    assert!(build(plain, &mut warm).unwrap() == cold, "after itself");
}

/// Steele, Lea and Flood, "Fast Splittable Pseudorandom Number Generators".
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}
/// The recipe with one number, colour, name or choice in it changed.
fn edited(text: &str, rng: &mut Rng) -> String {
    let words = [("true", "false"), ("false", "true"), ("wear:", "dirt:"), ("dirt:", "wear:"), ("steel", "glass"), ("glass", "steel"), ("hinge(", "spin("), ("parent:", "touches:")];
    if rng.below(5) == 0 {
        let (from, to) = words[rng.below(words.len())];
        let at: Vec<usize> = text.match_indices(from).map(|m| m.0).collect();
        if !at.is_empty() {
            let at = at[rng.below(at.len())];
            return format!("{}{to}{}", &text[..at], &text[at + from.len()..]);
        }
    }
    // Numbers that no letter or point touches, and not those in comments.
    let bytes = text.as_bytes();
    let (mut spans, mut i) = (vec![], 0);
    while i < bytes.len() {
        if text[i..].starts_with("//") {
            i += text[i..].find('\n').unwrap_or(text.len() - i);
        } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            i += bytes[i..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
        } else if bytes[i] == b'#' {
            let long = bytes[i + 1..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
            spans.extend((long == 6).then_some((i + 1, i + 7)));
            i += 1 + long;
        } else if bytes[i].is_ascii_digit() {
            let long = bytes[i..].iter().take_while(|b| b.is_ascii_digit() || **b == b'.').count();
            spans.push((i, i + long));
            i += long;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    let (from, to) = spans[rng.below(spans.len())];
    let old = &text[from..to];
    let new = if from > 0 && bytes[from - 1] == b'#' {
        format!("{:06x}", rng.below(1 << 24))
    } else {
        let x: f64 = old.parse().unwrap_or(1.);
        match rng.below(6) {
            0 if x.fract() == 0. => format!("{}", x + 1.),
            1 => format!("{}", (x * 1.3 * 1e4).round() / 1e4),
            2 => format!("{}", (x * 0.8 * 1e4).round() / 1e4),
            _ => format!("{}", (x * 1.01 * 1e4).round() / 1e4),
        }
    };
    format!("{}{new}{}", &text[..from], &text[to..])
}

/// Glass over another part, equal wheels with and without signs, a mirrored
/// part, bones and a clip.
const MIXED: &str = r##"
const wall = material("wall", "plaster", { dirt: 0.4 })
const red = material("red", "paint", { color: "#a03020" })
const low = part("low", union(box(1, 0.05, 1), box(0.9, 0.02, 0.9).move([0, 0.037, 0])), { material: wall })
part("pane", box(0.9, 0.02, 0.9).move([0, 0.058, 0]), { material: material("clear", "glass", { opacity: 0.4 }), parent: low })
const wheel = cylinder(0.125, 0.0625).cut(box(0.05, 1, 0.05), "slot").bevel("top", 0.01, { segments: 2 })
part("left", wheel.move([1, 0.5, 0]), { material: red, joint: spin({ axis: "y", at: [1, 0.5, 0] }), decals: [{ sign: "stripe", at: "top", size: 0.05 }] })
part("right", wheel.move([2, 0.5, 0]), { material: red, joint: spin({ axis: "y", at: [2, 0.5, 0] }) })
part("lid", box(0.3, 0.1, 0.2).cut(cylinder(0.03, 1).move([0.08, 0, 0]), "hole").mirror("x", { both: false }).move([-1, 0.4, 0]), {
  material: red, joint: hinge({ axis: "x", at: [-1, 0.35, 0.1], limits: [0, 80] }) })
part("arm", capsule(0.05, 0.6).move([0, 1, 0]), { material: wall })
rig([{ name: "upper", head: [0, 0.7, 0], tail: [0, 1, 0], radius: 0.1 }, { name: "lower", parent: "upper", head: [0, 1, 0], tail: [0, 1.3, 0], radius: 0.1 }], { skin: ["arm"] })
clip("open", { seconds: 2, tracks: { lid: [[0, 0], [2, 60]] } })
finish({ atlas: 256, detail: { left: 2 } })
"##;
/// Walls that repeat an image of their own.
const LARGE: &str = r##"
part("wall", box(8, 5, 1).on([0, 0, 0]), { material: material("m", "brick", { dirt: 0.4 }), decals: [{ text: "A", at: "front", size: 0.5, offset: [1, 0] }] })
part("floor", box(9, 0.1, 9).on([0, -0.1, 0]), { material: material("n", "oak", { dirt: 0.4, seed: 2 }) })
part("post", cylinder(0.1, 3).on([3, 0, 2]), { material: "n" })
"##;

/// Layers over a brushed metal, placed by every kind of mask, and the masks
/// themselves.
const LAYERED: &str = r##"
const drum = material("drum", "steel", { wear: 0.2, anisotropy: { strength: 0.8 }, layers: [
  { name: "coat", preset: "paint", color: "#2c5f8f", except: { edges: { width: 0.014, strength: 0.8 } } },
  { name: "dust", color: "#a3967f", amount: 0.7, on: { slope: "top", corners: 0.02 } },
  { name: "soot", color: "#202020", soft: 1, on: { near: { part: "pipe", width: 0.04 }, height: { below: 0.05, width: 0.03 }, cavities: 0.1 } }] })
part("low", union(box(0.6, 0.1, 0.6).on([0, 0, 0]), box(0.2, 0.3, 0.2).on([0, 0.1, 0])), { material: drum })
part("pipe", cylinder(0.03, 0.4).on([0.2, 0.1, 0.2]), { material: material("n", "copper") })
finish({ masks: { edges: 0.01 } })
"##;

/// Equal parts that share their texels, until an edit moves one to where it
/// looks different.
const TWINS: &str = r##"
const m = material("m", "steel", { dirt: 0.4, layers: [{ preset: "rust", on: { height: { below: 0.6 }, near: { part: "bar", width: 0.1 }, cavities: 0.03 } }] })
part("bar", box(1.6, 0.05, 0.05).on([0, 1.52, 0.2]), { material: material("n", "oak") })
part("a", box(0.3, 0.3, 0.2).on([-0.6, 0.7, 0]), { material: m, joint: slider({ axis: "z", at: [-0.6, 0.7, 0], limits: [0, 0.1] }) })
part("b", box(0.3, 0.3, 0.2).on([-0.2, 0.7, 0]), { material: m, joint: slider({ axis: "z", at: [-0.2, 0.7, 0], limits: [0, 0.1] }) })
part("c", box(0.3, 0.3, 0.2).on([0.2, 0.9, 0]), { material: m, joint: slider({ axis: "z", at: [0.2, 0.9, 0], limits: [0, 0.1] }) })
part("d", box(0.3, 0.3, 0.2).on([0.6, 1.2, 0]), { material: m, joint: slider({ axis: "z", at: [0.6, 1.2, 0], limits: [0, 0.1] }) })
"##;

/// `MODELER_EDITS` sets how many edits each recipe gets, the small ones six times
/// as many, and `MODELER_SEED` which.
#[test]
fn random_edits_build_what_fresh_builds_do() {
    let of = |name: &str, usual: u64| std::env::var(name).ok().and_then(|x| x.parse().ok()).unwrap_or(usual);
    let (edits, seed) = (of("MODELER_EDITS", 1), of("MODELER_SEED", 1));
    let mut bad = vec![];
    for (name, source) in [
        ("mixed", MIXED),
        ("large", LARGE),
        ("layered", LAYERED),
        ("twins", TWINS),
        ("lantern", include_str!("../recipes/lantern.psy")),
        ("chest", include_str!("../recipes/chest.psy")),
        ("sword", include_str!("../recipes/sword.psy")),
        ("desk", include_str!("../recipes/desk.psy")),
    ] {
        let mut rng = Rng(seed);
        let edits = if source.len() < 2500 { edits * 6 } else { edits };
        let (mut warm, mut good, mut faults) = (Kitchen::default(), vec![source.to_owned()], 0);
        build(source, &mut warm).unwrap();
        for step in 0..edits {
            // Now and then back to something older, as an undo does.
            let last = good.len() - 1;
            let text = if rng.below(4) == 0 { good[rng.below(good.len())].clone() } else { edited(&good[last], &mut rng) };
            let kept = build(&text, &mut warm);
            let threads = [1, 3, 8][step as usize % 3];
            let fresh = pool(threads).install(|| build(&text, &mut Kitchen::default()));
            let same = match (&kept, &fresh) {
                (Ok(a), Ok(b)) => (a.0 == b.0, a.1 == b.1, a.2 == b.2),
                (a, b) => (a == b, true, true),
            };
            if same != (true, true, true) {
                let change: Vec<_> = good[last].lines().zip(text.lines()).filter(|(a, b)| a != b).collect();
                bad.push(format!("{name} seed {seed} step {step} on {threads}: facts, findings, file {same:?}\n{change:#?}\n{:?}\n{:?}", kept.as_ref().err(), fresh.as_ref().err()));
            }
            if fresh.is_ok() { good.push(text) } else { faults += 1 }
        }
        println!("{name}: {edits} edits, {faults} faults");
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}
