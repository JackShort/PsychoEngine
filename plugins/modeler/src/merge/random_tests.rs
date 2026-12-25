//! Random edits on both sides of one recipe. Whatever a merge does to a part,
//! it has to be both changes, or one side's version and said so.
use super::super::tests::Lab;
use super::*;

/// A small cabinet as numbers. Two edits that touch different numbers have one
/// right answer, which is the cabinet with both.
#[derive(Clone, Debug, PartialEq)]
struct Cabinet {
    width: f64,
    /// Options in one object on one line, empty at first.
    extra: BTreeMap<&'static str, f64>,
    knob: [f64; 2],
    back: f64,
    feet: [f64; 2],
    oak: &'static str,
    brass: &'static str,
    /// Parts that are added in one place of the text.
    more: BTreeMap<&'static str, f64>,
    /// A parameter that is not there at first.
    depth: Option<f64>,
    swing: f64,
    /// Written another way, for the same model.
    spread: bool,
}
const PARTS: [&str; 3] = ["back", "door", "knob"];
const FIELDS: usize = 16;

impl Cabinet {
    fn new() -> Self {
        Self { width: 0.6, extra: BTreeMap::new(), knob: [0.015, 0.06], back: 0.78, feet: [-0.2, 0.2], oak: "#8a5a2b", brass: "#c0a050", more: BTreeMap::new(), depth: None, swing: 100., spread: false }
    }
    /// Change one thing. `by` tells the changes of two sides apart.
    fn edit(&mut self, field: usize, by: f64) {
        match field {
            0 => self.width = 0.7 + by,
            1..=3 => drop(self.extra.insert(PARTS[field - 1], 0.004 + by / 10.)),
            4 => self.knob[0] = 0.02 + by / 10.,
            5 => self.knob[1] = 0.08 + by / 10.,
            6 => self.back = 0.7 + by / 10.,
            7 | 8 => self.feet[field - 7] *= 1.1 + by,
            9 => self.oak = if by > 0.015 { "#5a3a1b" } else { "#aa7a4b" },
            10 => self.brass = if by > 0.015 { "#d0b060" } else { "#b09040" },
            11 | 12 => drop(self.more.insert(["shelf", "rail"][field - 11], 0.3 + by)),
            13 => self.depth = Some(0.42 + by / 10.),
            14 => self.swing = 90. + by * 100.,
            _ => self.spread = true,
        }
    }
    fn text(&self) -> String {
        let mut out = format!("const p = params({{ width: {{ value: {}, min: 0.3, max: 1.2 }}", self.width);
        if let Some(d) = self.depth {
            out += &format!(", depth: {{ value: {d}, min: 0.2, max: 0.8 }}");
        }
        let list: Vec<String> = self.extra.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        out += " })\n";
        out += &match (list.as_slice(), self.spread) {
            ([], false) => "const extra = {}\n".into(),
            (_, false) => format!("const extra = {{ {} }}\n", list.join(", ")),
            _ => format!("const extra = {{\n{}}}\n", list.iter().map(|l| format!("  {l},\n")).collect::<String>()),
        };
        out += "const add = (name) => extra[name] ?? 0\n";
        out += &format!("const oak = material(\"oak\", \"wood\", {{ color: \"{}\" }})\nconst brass = material(\"brass\", {{ color: \"{}\" }})\n", self.oak, self.brass);
        let depth = if self.depth.is_some() { "p.depth" } else { "0.4" };
        out += &format!("part(\"top\", box(p.width, 0.02, {depth}).at([0, 0.8, 0]), {{ material: oak }})\n");
        out += &format!("part(\"back\", box(p.width, {}, 0.02 + add(\"back\")).at([0, 0.4, 0.19]), {{ material: oak, parent: \"top\" }})\n", self.back);
        out += &format!("part(\"door\", box(p.width - 0.01, 0.76, 0.02 + add(\"door\")).at([0, 0.4, -0.2]), {{ parent: \"top\", material: oak,\n  joint: hinge({{ axis: \"y\", at: [-p.width / 2, 0.4, -0.19], limits: [0, {}] }}) }})\n", self.swing);
        out += &format!("part(\"knob\", sphere({} + add(\"knob\")).at([p.width / 2 - {}, 0.4, -0.22]), {{ parent: \"door\", material: brass }})\n", self.knob[0], self.knob[1]);
        for (name, at) in &self.more {
            out += &format!("part(\"{name}\", box(p.width - 0.03, 0.02, 0.3).at([0, {at}, 0]), {{ parent: \"back\", material: oak }})\n");
        }
        out += &format!("for (const [name, x] of [[\"foot_a\", {}], [\"foot_b\", {}]]) part(name, cylinder(0.02, 0.05).at([x, -0.015, 0]), {{ parent: \"back\" }})\n", self.feet[0], self.feet[1]);
        out
    }
}
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        // A plain linear step, with its better upper bits.
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }
}
fn record(text: &str) -> Record {
    let doc = crate::kernel::recipe::run(text, &Map::new()).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    Record { source: text.into(), quality: "draft".into(), ..Record::describe(&model).unwrap() }
}

#[test]
fn no_random_edit_is_lost_without_a_word() {
    let lab = Lab::new();
    let (project, root) = (lab.project(), lab.project_root());
    let rounds = std::env::var("MODELER_MERGES").ok().and_then(|n| n.parse().ok()).unwrap_or(30);
    let start = Cabinet::new();
    let (mut joined, mut kept, mut asked) = (0, 0, 0);
    for seed in 0..rounds {
        let mut dice = Dice(seed * 7919 + 1);
        let mut sides = [start.clone(), start.clone()];
        let mut both = start.clone();
        let mut fields: [BTreeSet<usize>; 2] = Default::default();
        // Often both fill the empty braces, so that one side's words have to go,
        // and one of them also changes the same part on another line.
        let mut plan: [Vec<usize>; 2] = Default::default();
        if seed % 3 == 0 {
            let k = dice.roll(3);
            plan = [vec![1 + (k + 1 + dice.roll(2)) % 3], vec![1 + k, [6, 14, 5][k]]];
            plan.rotate_left(dice.roll(2));
        }
        for side in [0, 1] {
            for _ in 0..1 + dice.roll(4) {
                plan[side].push(dice.roll(FIELDS));
            }
            for &f in &plan[side] {
                fields[side].insert(f);
                sides[side].edit(f, 0.01 * (side + 1) as f64);
                both.edit(f, 0.01 * (side + 1) as f64);
            }
        }
        let apart = fields[0].is_disjoint(&fields[1]);
        let [ours, theirs] = &sides;
        let shown = || format!("seed {seed}, ours {:?}, theirs {:?}\n--- ours\n{}\n--- theirs\n{}", fields[0], fields[1], ours.text(), theirs.text());
        let case = |choose: &BTreeMap<String, Side>, all| {
            let look = |c: &Cabinet, name: &str| view(&root, record(&c.text()), name).unwrap();
            Case::new(&root, look(&start, "r_base"), [look(ours, "r_ours"), look(theirs, "r_theirs")], choose, all).unwrap()
        };
        let mut given = case(&BTreeMap::new(), None);
        let mut answer = solve(&project, &given, &BTreeMap::new(), None).unwrap();
        if let Answer::Clash(list) = &answer {
            assert!(!apart || list.iter().all(|c| given.by[c["item"].as_str().unwrap()] == By::Clash), "asks about what only one side changed: {list:?}\n{}", shown());
            asked += 1;
            let all = Some(dice.roll(2));
            given = case(&BTreeMap::new(), all);
            answer = solve(&project, &given, &BTreeMap::new(), all).unwrap();
        }
        let Answer::Merged(plan) = answer else { panic!("a choice for everything settles everything\n{}", shown()) };
        // Exactly what a build of the stored merge gives.
        let books = shelf::gather(&project, &plan.source, &plan.libraries, &shelf::Update::Named(vec![])).unwrap().books;
        let mut images = Images::new(&root, None, false);
        let doc = read_recipe(&plan.source, &plan.params, &plan.kept, &books, &mut images).unwrap().doc;
        let got = marks(&doc).unwrap();
        let right = marks(&crate::kernel::recipe::run(&both.text(), &Map::new()).unwrap()).unwrap();
        let names = |key: &str| -> BTreeSet<String> {
            let list = plan.report.get(key);
            let list = list.map(|l| l.as_object().map(|o| o.keys().map(|k| json!(k)).collect()).unwrap_or_else(|| l.as_array().cloned().unwrap_or_default()));
            list.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect()
        };
        let (stored, combined, dropped) = (names("kept"), names("combined"), names("dropped"));
        for key in given.by.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
            let now = got.get(key);
            if apart && now == right.get(key) {
                continue;
            }
            let of = [0, 1].map(|s| given.sides[s].marks.get(key));
            let told = stored.contains(key) || dropped.contains(key);
            let fine = match given.by.get(key) {
                // Only one side changed it, and it is not both changes together.
                Some(By::One(side)) => told && (dropped.contains(key) || now == of[*side]) || !apart && (now == of[*side] || combined.contains(key)),
                Some(By::Chosen(side)) => now == of[*side] || dropped.contains(key),
                Some(By::Both | By::Nobody) => now == of[0] || now == of[1] || told,
                // Taken as both changes together, which is only right if they are.
                Some(By::Clash) => !apart && combined.contains(key),
                None => false,
            } || now.is_none() && key.starts_with("material:");
            assert!(fine, "{key} ({:?}) is neither side's nor both, and the report says {}\n{}\n--- merged\n{}", given.by.get(key), plan.report, shown(), plan.source);
        }
        joined += usize::from(stored.is_empty());
        kept += usize::from(!stored.is_empty());
    }
    println!("{joined} joined as text, {kept} with parts kept beside, {asked} asked first");
    assert!(joined > rounds as usize / 4 && kept + asked > 0, "the edits test all of a merge");
}
