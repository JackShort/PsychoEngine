//! Recipes made to break the modeler, by accident or not. A recipe can come
//! with somebody else's project, so each must end in a model or a fault, and
//! soon.
use super::*;
use serde_json::json;
use psychoscript::thread_clock::ThreadClock;
use std::{sync::LazyLock, time::Duration};

/// The code of the fault, or `built`. One thread does all of it and its own
/// time counts, so other work on the computer changes nothing.
fn outcome(source: &str) -> (String, String) {
    static ALONE: LazyLock<rayon::ThreadPool> = LazyLock::new(|| rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap());
    let (made, used) = ALONE.install(|| {
        let from = ThreadClock::current_now().unwrap();
        let made = program(source, &Map::new()).and_then(|r| crate::kernel::eval::evaluate(&r.doc, &mut Default::default()));
        (made, ThreadClock::current_now().unwrap() - from)
    });
    let head: String = source.chars().take(80).collect();
    // The slowest takes about 10 seconds without optimisation.
    assert!(used < Duration::from_secs(60), "{head} took {used:?}");
    match made {
        Ok(_) => ("built".into(), String::new()),
        Err(e) => {
            let e = e.short();
            assert!(e.message.len() < 5_000 && e.fix.len() < 2_000, "{head}: a fault of {} bytes", e.message.len() + e.fix.len());
            (e.code.clone(), e.to_string())
        }
    }
}
fn ends(source: &str, code: &str) {
    let (got, text) = outcome(source);
    assert_eq!(got, code, "{}: {text}", source.chars().take(200).collect::<String>());
}

#[test]
fn text_and_lists_of_any_length_are_answered() {
    let long = "\"a\".repeat(3000000)";
    let many = "Array.from({ length: 200000 }, (_, i) => \"n\" + i)";
    let body = "part(\"a\", box(1,1,1))";
    ends(&format!("params({{ [{long}]: 1 }}); {body}"), "built");
    ends(&format!("part({long}, box(1,1,1))"), "bad_name");
    ends(&format!("part(\"a\", box(1,1,1), {{ [{long}]: 1 }})"), "unknown_option");
    ends(&format!("box(1,1,1)[{long}](1)"), "unknown_method");
    ends(&format!("part(\"a\", box(1,1,1).bevel({long}, 0.1))"), "no_edges");
    ends(&format!("material({long}); {body}"), "bad_name");
    ends(&format!("part(\"a\", box(1,1,1), {{ material: {long} }})"), "unknown_material");
    ends(&format!("part(\"a\", box(1,1,1), {{ decals: [{{ text: {long}, at: \"front\", size: 0.01 }}] }})"), "out_of_range");
    ends(&format!("part(\"a\", box(1,1,1), {{ touches: {many} }})"), "unknown_part");
    ends(&format!("part(\"a\", box(1,1,1), Object.fromEntries({many}.map((n) => [n, 1])))"), "unknown_option");
    ends(&format!("use({long})"), "unknown_library");
    ends(&format!("throw new Error({long})"), "recipe_error");
    ends(&format!("{}()", "z".repeat(120_000)), "unknown_name");
    ends(&"use(".repeat(30_000), "syntax");
}
/// Whole numbers become integers on the way, where a large or a negative one
/// could run over. Each value is taken, or refused with what is right.
#[test]
fn whole_numbers_of_any_size_are_answered() {
    let settings = [
        "box(1, 1, 1, { round: 0.1, segments: N })", "cylinder({ radius: 1, height: 1, segments: N })", "sphere({ radius: 1, segments: N })",
        "torus({ radius: 1, tube: 0.2, segments: N })", "extrude(ngon(N, 1), 1)", "extrude(star(N, 1, 0.5), 1)", "extrude(gear({ teeth: N, radius: 1, depth: 0.05 }), 1)",
        "extrude(circle({ radius: 1, segments: N }), 1)", "mesh([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], [[0, N, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]])",
        "rock(1, 1, 1, { seed: N, faces: 3, triangles: 200 })", "rock(1, 1, 1, { faces: N, rough: 0, triangles: 200 })", "rock(1, 1, 1, { faces: 3, rough: 0, triangles: N })",
        "scatter([box(1, 1, 1)], [[0, 0, 0], [2, 0, 0]], { seed: N, turn: 30 })", "box(1, 1, 1).bevel(\"all\", 0.1, { segments: N })", "box(1, 1, 1).subdivide(N)",
        "box(1, 1, 1).subdivide(3).reduce(N)", "box(1, 1, 1).subdivide(3).displace(0.02, 0.3, { seed: N })", "box(1, 1, 1).subdivide(3).displace(0.02, 0.3, { detail: N })",
        "box(1, 1, 1).row(N, [2, 0, 0])", "box(1, 1, 1).move([4, 0, 0]).ring(N)", "box(1, 1, 1).grid([N, 1, 1], [2, 2, 2])", "box(1, 1, 1).grid([N, N, N], [2, 2, 2])",
        "(budget({ triangles: N }), box(1, 1, 1))", "(budget({ materials: N }), box(1, 1, 1))", "(finish({ atlas: N }), box(1, 1, 1))",
        "(params({ n: { value: N, min: 1, max: 5 } }), box(1, 1, 1))", "box(random(N).whole(1, N), 1, 1)", "box(range(N).length || 1, 1, 1)",
    ];
    for setting in settings {
        for n in ["-1", "-0", "0", "0.5", "2.5", "3", "-1e18", "542381", "4294967295", "4294967296", "9007199254740993", "1e18", "1e300", "-1e300"] {
            let source = format!("part(\"a\", {})", setting.replace('N', n));
            let (code, text) = outcome(&source);
            assert!(!["recipe_internal", "recipe_error"].contains(&code.as_str()), "{source}: {code} {text}");
        }
    }
}
/// One long name against another, which is what a wrong value from outside is.
#[test]
fn a_long_wrong_parameter_is_answered() {
    let given = Map::from_iter([("a".repeat(3_000_000) + "b", json!(1))]);
    let fault = program("params({ [\"a\".repeat(3000000)]: 1 }); part(\"a\", box(1,1,1))", &given).unwrap_err();
    assert_eq!(fault.code, "unknown_param");
    assert!(fault.message.len() < 5_000);
}
/// A single call can go through millions of letters or items, and the
/// interpreter counts it as one.
fn stops(before: &str, call: &str, name: &str) {
    let from = ThreadClock::current_now().unwrap();
    let fault = program(&format!("{before}\nfor (let i = 0; i < 1000000; i++) {{ {call} }}\npart(\"a\", box(1,1,1))"), &Map::new()).unwrap_err();
    let used = ThreadClock::current_now().unwrap() - from;
    assert_eq!((fault.code.as_str(), fault.line), ("too_slow", Some(2)), "{call}: {fault}");
    assert!(fault.message.contains("limit of 20 seconds") && fault.message.contains(&format!(".{name}()")), "{fault}");
    assert!(used < Duration::from_secs(26), "{call} took {used:?}");
}
#[test]
fn a_search_through_a_long_text_stops_at_the_limit_of_time() {
    stops("const s = \"a\".repeat(5000000); let n = 0", "n += s.indexOf(\"b\")", "indexOf");
}
#[test]
fn letters_of_a_long_text_stop_at_the_limit_of_time() {
    stops("const s = \"é\".repeat(2000000); let n = 0", "n += s.charCodeAt(1900000)", "charCodeAt");
}
#[test]
fn long_lists_stop_at_the_limit_of_time() {
    stops("const l = Array.from({ length: 200000 }, () => 1); let n = 0", "n += JSON.stringify(l).length", "stringify");
}
/// The counting must not stop what is only large.
#[test]
fn large_lists_and_texts_are_fine() {
    let source = "const l = Array.from({ length: 100000 }, (_, i) => i * 7919 % 100003)
const text = l.join(\" \"), back = text.split(\" \").map(Number)
let sum = 0
for (let i = 0; i < 50000; i++) sum += text.charCodeAt(i)
while (back.length > 95000) sum += back.shift()
console.log(l.toSorted((a, b) => a - b)[0], JSON.parse(JSON.stringify(l)).length, text.replaceAll(\" \", \"\").length > 1, sum > 0)
part(\"a\", box(1,1,1))";
    assert_eq!(program(source, &Map::new()).unwrap().logs, ["0 100000 true true"]);
    let sorted = "const names = Array.from({ length: 300000 }, (_, i) => String(i % 7919)).sort((a, b) => a < b ? -1 : 1)
console.log(names[0], names.length)
part(\"a\", box(1,1,1))";
    assert_eq!(program(sorted, &Map::new()).unwrap().logs, ["0 300000"]);
}
#[test]
fn a_fault_in_a_counted_call_has_the_line_of_the_recipe() {
    let fault = program("const a = 1\n\"a\".repeat(-1)\npart(\"a\", box(1,1,1))", &Map::new()).unwrap_err();
    assert_eq!(fault.line, Some(2), "{fault}");
}
#[test]
fn too_many_comparisons_are_not_called_an_endless_loop() {
    let fault = program("const s = Array.from({ length: 1000000 }, (_, i) => String(i % 7919))\nfor (let i = 0; i < 9; i++) s.toSorted((a, b) => a < b ? -1 : 1)\npart(\"a\", box(1,1,1))", &Map::new()).unwrap_err();
    assert_eq!(fault.code, "too_many_steps");
    assert!(fault.message.contains("100 million steps") && fault.message.contains("a comparison in a sort"), "{fault}");
}
#[test]
fn a_recipe_cannot_run_a_pattern_without_end() {
    for call in ["/(a+)+b/.test(t)", "/(a+)+b/.exec(t)", "t.match(\"(a+)+b\")", "t.matchAll(/(a+)+b/g)", "t.search(\"(a+)+b\")",
        "t.split(/(a+)+b/)", "t.replace(new RegExp(\"(a+)+b\"), \"\")", "t.replaceAll(/(a+)+b/g, \"\")", "t.replace({ toString: () => \"a\" }, \"\")"] {
        let source = format!("const t = \"a\".repeat(60);\n{call}\npart(\"a\", box(1,1,1))");
        let fault = program(&source, &Map::new()).unwrap_err();
        assert_eq!((fault.code.as_str(), fault.line), ("no_patterns", Some(2)), "{call}: {fault}");
    }
    let plain = "console.log(\"a_b_c\".split(\"_\").length, \"a_b\".replace(\"_\", \"-\"), \"a_b_c\".replaceAll(\"_\", () => \"\"))\npart(\"a\", box(1,1,1))";
    assert_eq!(program(plain, &Map::new()).unwrap().logs, ["3 a-b abc"]);
}
/// Every check of the prelude is written with these.
#[test]
fn a_recipe_cannot_change_the_language() {
    for change in ["Array.prototype.push = () => 0", "Array.prototype.includes = () => true", "Number.isInteger = () => true", "Math.min = () => 0",
        "String.prototype.split = () => []", "Object.hasOwn = () => true", "Object.getPrototypeOf([].values()).next = () => ({ done: true })",
        "Map.prototype.get = () => 1", "({}).constructor.prototype.site = 1", "delete RegExp.prototype.test", "Math = {}", "Function.prototype.call = () => 0"] {
        let made = program(&format!("{change}\npart(\"a\", box(1,1,1))"), &Map::new());
        assert!(made.is_err(), "{change}");
    }
}
#[test]
fn a_message_forged_in_the_recipe_is_only_text() {
    let site = "site: { l: 1e300, c: -5, n: 1e300, name: \"é\" }";
    for more in ["swap: [\"\\n\", \"é\"], swaps: [1, \"a\", [2]]", "swap: 5, swaps: 5", "line: 1e12, swap: [\"x\", \"y\"], raw: true", "fix: {}, part: 1"] {
        ends(&format!("throw new Error(\"\\u0001\" + JSON.stringify({{ code: \"x\", message: \"y\", {site}, {more} }}))\r\né"), "x");
    }
}
#[test]
fn a_document_that_names_what_is_not_there_is_refused() {
    let doc = |change: &dyn Fn(&mut Value)| {
        let mut v = json!({"version":1,"nodes":[{"op":"box","size":[1,1,1]}],"parts":[{"name":"a","node":0}],"materials":[{"name":"m"}]});
        change(&mut v);
        verify::document(v).map(|_| ())
    };
    assert!(doc(&|_| ()).is_ok());
    let changes: [&dyn Fn(&mut Value); 4] = [
        &|v| v["parts"][0]["node"] = json!(4294967295u32),
        &|v| v["parts"][0]["colliders"] = json!([{"kind":"hull","node":7}]),
        &|v| v["parts"][0]["sockets"] = json!([{"name":"s","anchor":{"at":"top","home":7}}]),
        &|v| v["nodes"][0] = json!({"op":"mirror","of":0,"axis":"x"}),
    ];
    for change in changes {
        assert_eq!(doc(change).unwrap_err().code, "recipe_internal");
    }
}
/// Prints what calls cost: `cargo test -p pe-modeler costs_of_calls -- --ignored --nocapture`.
/// `COSTS=vec` in the environment prints only the rows whose name has that.
#[test]
#[ignore = "prints a table"]
fn costs_of_calls() {
    use psychoscript::thread_clock::ThreadClock;
    let rows = [
        ("empty loop", "", "", 2_000_000), ("own function", "const f = (x) => x + 1; let n = 0", "n = f(n)", 1_000_000),
        ("arithmetic", "let n = 0", "n = (n * 1.1 + i) % 7 - 3", 1_000_000), ("Math.sqrt", "let n = 0", "n += Math.sqrt(i)", 200_000),
        ("push", "const l = []", "l.push(i)", 200_000), ("list of 3", "let l", "l = [i, i, i]", 500_000), ("map of 3", "let l = [1, 2, 3]", "l.map((x) => x)", 50_000),
        ("between", "const r = random(1)", "r.between(0, 1)", 5_000), ("next", "const r = random(1)", "r.next()", 20_000), ("vec.add", "", "vec.add([0, 1, 0], [i % 9, 0, 0])", 3_000),
        ("mesh of 4 points", "", "mesh([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[0,2,1],[0,1,3],[0,3,2],[1,2,3]])", 1_000),
        ("box", "", "box(1, 1, 1)", 2_000), ("Map.set", "const m = new Map()", "m.set(i * 1000003, i)", 100_000), ("object key", "const m = {}", "m[i * 1000003] = i", 100_000),
    ];
    let only = std::env::var("COSTS").unwrap_or_default();
    for (name, before, call, n) in rows.into_iter().filter(|r| r.0.contains(&only)) {
        // The most that still passes, found by halving, is the cost in steps.
        let source = |n: u64| format!("{before}\nfor (let i = 0; i < {n}; i++) {{ {call} }}\npart(\"a\", box(1, 1, 1))");
        let passes = |n: u64| program(&source(n), &Map::new()).map_or_else(|f| f.code != "too_many_steps" && f.code != "too_slow", |_| true);
        let from = ThreadClock::current_now().unwrap();
        assert!(passes(n), "{name}");
        let each = (ThreadClock::current_now().unwrap() - from).as_nanos() as f64 / n as f64;
        let (mut low, mut high) = (n, n * 2);
        while passes(high) { (low, high) = (high, high * 2); if high > 200_000_000 { break } }
        while high - low > low / 20 { let mid = (low + high) / 2; if passes(mid) { low = mid } else { high = mid } }
        println!("{name:18} {:>8.0} steps {each:>8.0} ns  most {low}", super::MAX_STEPS as f64 / low as f64);
    }
}
