//! What a recipe gives depends on the recipe alone, never on what was built
//! before it: shapes, names, digests, notes, findings and faults, to the byte.
use pe_modeler::kernel::{check, eval, glb, recipe};
use serde_json::Map;

#[derive(Default)]
struct Kitchen {
    shapes: eval::Cache,
    seen: check::Cache,
    fits: glb::Fits,
}
/// Everything that comes out of one build. A fault is an outcome too.
#[derive(PartialEq)]
struct Outcome {
    text: String,
    file: Vec<u8>,
}
fn build(text: &str, k: &mut Kitchen, checked: bool) -> Outcome {
    let fault = |f: &pe_modeler::kernel::Fault| Outcome { text: format!("{f:?}"), file: vec![] };
    let doc = match recipe::program(text, &Map::new()) {
        Ok(run) => run.doc,
        Err(f) => return fault(&f),
    };
    let model = match eval::evaluate(&doc, &mut k.shapes) {
        Ok((model, _)) => model,
        Err(f) => return fault(&f),
    };
    let mut out = format!("{:?} {:?}\n", eval::notes(&doc, &k.shapes), eval::narrowed(&doc, &k.shapes));
    for p in &model.parts {
        out += &format!("{} {} {:?} {:?}\n", p.name, p.digest, p.origin, p.solid);
    }
    if checked {
        out += &format!("{:?}\n{:?}", check::check_with(&model, &doc, &mut k.seen), glb::metadata_with(&model, &mut k.fits));
    }
    let file = glb::write(&model).unwrap_or_else(|f| format!("{f:?}").into_bytes());
    Outcome { text: out, file }
}
fn compare(text: &str, warm: &mut Kitchen, checked: bool, what: &str) -> bool {
    let (a, b) = (build(text, warm, checked), build(text, &mut Kitchen::default(), checked));
    if a != b {
        let at = a.text.bytes().zip(b.text.bytes()).position(|(x, y)| x != y).unwrap_or(0);
        let near = |s: &str| s.chars().skip(at.saturating_sub(80)).take(200).collect::<String>();
        panic!("{what}: a warm build differs.\nWarm: {}\nCold: {}\n{text}", near(&a.text), near(&b.text));
    }
    !b.file.is_empty()
}

struct Dice(u64);
impl Dice {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % n as u64) as usize
    }
    /// On a coarse grid, so that some tools touch, repeat or miss.
    fn at(&mut self, reach: usize) -> f64 {
        (self.roll(2 * reach + 1) as f64 - reach as f64) * 0.1
    }
}

/// A shape made step by step. Every step has a name, so parts can read any.
#[derive(Clone, Default)]
struct Draft {
    base: String,
    steps: Vec<String>,
    /// Steps that make a part of their own.
    read: Vec<usize>,
}
impl Draft {
    fn text(&self) -> String {
        let mut out = format!("const wood = material(\"wood\", {{ color: \"#885522\" }})\nconst s0 = {}\n", self.base);
        for (i, s) in self.steps.iter().enumerate() {
            out += &format!("const s{} = s{i}{s}\n", i + 1);
        }
        out += &format!("part(\"whole\", s{})\n", self.steps.len());
        for (n, r) in self.read.iter().enumerate() {
            out += &format!("part(\"read{n}\", s{}.at([{}, 0, 0]))\n", r.min(&self.steps.len()), 3 * (n + 1));
        }
        out
    }
}
fn base(d: &mut Dice) -> String {
    let size = [0.8, 1., 1.2][d.roll(3)];
    match d.roll(4) {
        0 => format!("cylinder({}, 0.4)", size * 0.6),
        1 => format!("box({size}, 0.3, 1).paint(wood)"),
        _ => format!("box({size}, 0.3, 1)"),
    }
}
fn step(d: &mut Dice) -> String {
    let (x, z) = (d.at(5), d.at(5));
    let label = ["", ", \"a\"", ", \"b\""][d.roll(3)];
    let paint = ["", "", ".paint(wood)"][d.roll(3)];
    match d.roll(16) {
        0..=5 => format!(".cut(cylinder({}, 1).move([{x}, 0, {z}]){paint}{label})", [0.05, 0.08, 0.12][d.roll(3)]),
        6..=8 => format!(".cut(box(0.1, 1, 0.1).turn(\"y\", {}).move([{x}, 0, {z}]){label})", [0, 20, 45][d.roll(3)]),
        9 => format!(".cut([sphere(0.1).move([{x}, 0.15, {z}]), sphere(0.1).move([{z}, 0.15, {x}])]{label})"),
        10 => format!(".add(box(0.2, 0.2, 0.2).move([{x}, 0.2, {z}]))"),
        11 => format!(".bevel(\"top\", {}, {{ fit: true }})", [0.01, 0.05, 0.4][d.roll(3)]),
        12 => format!(".shell({}, {{ open: \"top\" }})", [0.02, 0.05][d.roll(2)]),
        13 => format!(".turn(\"y\", {})", [0, 15, 90][d.roll(3)]),
        14 => ".paint(wood)".into(),
        _ => format!(".move([{x}, -0, {z}])"),
    }
}

fn session(seed: u64, edits: usize) -> (usize, usize) {
    let mut d = Dice::new(seed);
    let mut now = Draft { base: base(&mut d), ..Draft::default() };
    let mut past = vec![now.clone()];
    let mut warm = Kitchen::default();
    let mut good = 0;
    for turn in 0..edits {
        let n = now.steps.len();
        match d.roll(12) {
            0..=4 => now.steps.push(step(&mut d)),
            5 => now.steps.insert(d.roll(n + 1), step(&mut d)),
            6 if n > 0 => _ = now.steps.remove(d.roll(n)),
            7 if n > 0 => now.steps[d.roll(n)] = step(&mut d),
            8 => now.read = vec![d.roll(n + 1)],
            9 => now.read.push(d.roll(n + 1)),
            10 => now = past[d.roll(past.len())].clone(),
            _ => now.base = base(&mut d),
        }
        // A step that cannot be built is seen once and taken back.
        if compare(&now.text(), &mut warm, turn % 4 == 0, &format!("seed {seed}, edit {turn}")) {
            good += 1;
            past.push(now.clone());
        } else {
            now = past[past.len() - 1].clone();
        }
    }
    (good, edits - good)
}

#[test]
fn a_cut_added_to_a_cut_gives_what_a_fresh_build_gives() {
    let mut warm = Kitchen::default();
    let first = r#"part("p", box(1, 0.2, 1).cut(cylinder(0.1, 1).move([0.3, 0, 0.3]), "a"))"#;
    let more = first.replace("\"a\"))", "\"a\").cut(cylinder(0.12, 1).move([-0.3, 0, -0.3]), \"b\").cut(box(0.1, 1, 0.1).turn(\"y\", 20).move([-0.3, 0, 0.3]), \"c\"))");
    for text in [first, &more, first] {
        assert!(compare(text, &mut warm, true, "plate"));
    }
}
#[test]
fn random_edits_and_undos_never_show() {
    let (mut good, mut bad) = (0, 0);
    for seed in 0..4 {
        let (g, b) = session(seed, 20);
        (good, bad) = (good + g, bad + b);
    }
    println!("{good} built, {bad} did not");
    assert!(good > 30 && bad > 3, "{good} built, {bad} did not");
}
#[test]
#[ignore = "takes minutes"]
fn random_edits_for_longer() {
    // Other seeds: `SEED=2000 cargo test --test edits longer -- --ignored --nocapture`.
    let first = std::env::var("SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1000);
    for seed in first..first + 10 {
        let (good, bad) = session(seed, 30);
        println!("seed {seed}: {good} built, {bad} did not");
    }
}

/// The recipe with one of its numbers a little larger.
fn nudge(text: &str, which: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut spots = vec![];
    let mut i = 0;
    let mut quote = None;
    while i < bytes.len() {
        let c = bytes[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                i += 1;
            }
            None if text[i..].starts_with("//") => i += text[i..].find('\n').unwrap_or(text.len() - i),
            None if matches!(c, b'"' | b'\'' | b'`') => {
                quote = Some(c);
                i += 1;
            }
            None if c.is_ascii_digit() && !(i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')) => {
                let end = (i..bytes.len()).find(|&k| !(bytes[k].is_ascii_digit() || bytes[k] == b'.')).unwrap_or(bytes.len());
                if text[i..end].contains('.') && text[i..end].parse::<f64>().is_ok_and(|x| x > 0.) {
                    spots.push((i, end));
                }
                i = end;
            }
            None => {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    let &(a, b) = spots.get(which % spots.len().max(1))?;
    let x: f64 = text[a..b].parse().ok()?;
    Some(format!("{}{}{}", &text[..a], x * 1.03, &text[b..]))
}
/// Edits to every example, or only to the shorter half of them.
fn examples(edits: usize, checked: bool, all: bool) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/recipes");
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "psy")).collect();
    files.sort_by_key(|f| (std::fs::metadata(f).unwrap().len(), f.clone()));
    assert!(files.len() > 10);
    files.truncate(if all { files.len() } else { files.len() / 2 });
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&file).unwrap();
        let mut warm = Kitchen::default();
        assert!(compare(&text, &mut warm, checked, &name), "{name} does not build");
        for i in 0..edits {
            let Some(edited) = nudge(&text, 7 + i * 13) else { break };
            compare(&edited, &mut warm, checked, &format!("{name}, edit {i}"));
        }
        assert!(compare(&text, &mut warm, checked, &format!("{name}, undone")));
        println!("{name}: {edits} edits");
    }
}
#[test]
fn an_edit_to_an_example_gives_what_a_fresh_build_gives() {
    examples(1, false, false);
}
#[test]
#[ignore = "takes minutes"]
fn many_edits_to_the_examples() {
    examples(1, true, true);
}
