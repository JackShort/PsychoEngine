//! Cuts that run together must give what they give one at a time.
use super::{build, tests::read, *};
use crate::kernel::solid::Solid;
use serde_json::{Value, json};
use std::time::Instant;

/// A plate, and one cut after another with a labelled tool at each place.
fn chain(tools: &[Value]) -> Doc {
    let mut nodes = vec![json!({"op":"box","size":[2.,0.2,2.],"line":1})];
    let mut last = 0;
    for (i, t) in tools.iter().enumerate() {
        nodes.push(t.clone());
        let label = if i % 2 == 0 { "bore" } else { "slot" };
        nodes.push(json!({"op":"cut","from":last,"tools":[nodes.len() - 1],"label":label,"line":i + 2}));
        last = nodes.len() - 1;
    }
    read(json!({"version":1,"budget":{},"nodes":nodes,"parts":[{"name":"plate","node":last}]}))
}
fn drill(x: f64, z: f64, radius: f64) -> Value {
    json!({"op":"mesh","points":[[x - radius,-1,z - radius],[x + radius,-1,z - radius],[x + radius,-1,z + radius],[x - radius,-1,z + radius],
        [x - radius,1,z - radius],[x + radius,1,z - radius],[x + radius,1,z + radius],[x - radius,1,z + radius]],
        "faces":[[0,1,2,3],[7,6,5,4],[0,4,5,1],[1,5,6,2],[2,6,7,3],[3,7,4,0]],"names":["wall"]})
}
/// Node after node, as if every cut were read by something else too.
fn slowly(doc: &Doc) -> Result<Shape> {
    let mut done: Vec<Shape> = vec![];
    for n in &doc.nodes {
        let inputs: Vec<&Shape> = n.op.inputs().into_iter().map(|r| &done[r as usize]).collect();
        done.push(build::run(&n.op, &inputs).map_err(|e| e.line(n.line))?.0);
    }
    Ok(done.remove(doc.parts[0].node as usize))
}
fn names(s: &Solid) -> Vec<&str> {
    let mut out: Vec<&str> = s.surfaces.iter().map(|x| x.name.as_str()).collect();
    out.sort_unstable();
    out
}
fn same(tools: &[Value], what: &str) -> bool {
    let doc = chain(tools);
    match (evaluate(&doc, &mut Cache::default()), slowly(&doc)) {
        (Ok((m, _)), Ok(b)) => {
            let (a, b) = (&m.parts[0].solid, &b.solid);
            assert!(a.closure().is_closed(), "{what}");
            assert!((a.volume() - b.volume()).abs() < 1e-9, "{what}: {} and {}", a.volume(), b.volume());
            assert_eq!((a.triangles.len(), names(a)), (b.triangles.len(), names(b)), "{what}");
            let edges = |s: &Solid| {
                let name = |t: u32| s.surfaces[s.owner[t as usize] as usize].name.clone();
                let mut out: Vec<_> = crate::kernel::edges::chains(s).iter().map(|c| (name(c.edges[0].left), name(c.edges[0].right), c.convex, c.closed)).collect();
                out.sort();
                out
            };
            assert_eq!(edges(a), edges(b), "{what}");
            true
        }
        (Err(a), Err(b)) => {
            assert_eq!((a.code, a.message, a.fix, a.line), (b.code, b.message, b.fix, b.line), "{what}");
            false
        }
        (a, b) => panic!("{what}: {:?} and {:?}", a.err(), b.err()),
    }
}

#[test]
fn a_row_of_cuts_matches_cutting_one_at_a_time() {
    let (mut good, mut bad) = (0, 0);
    for seed in 0..40u64 {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut roll = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        // On a coarse grid, so that many tools touch, repeat or fall off.
        let far = if seed % 2 == 0 { 9 } else { 12 };
        let tools: Vec<Value> = (0..2 + roll(8))
            .map(|_| drill(roll(far) as f64 * 0.2 - 0.8, roll(9) as f64 * 0.2 - 0.8, [0.05, 0.1, 0.15][roll(3) as usize]))
            .collect();
        if same(&tools, &format!("seed {seed}")) { good += 1 } else { bad += 1 }
    }
    assert!(good > 10 && bad > 5, "{good} built and {bad} did not");
}
#[test]
fn a_cut_that_something_else_reads_is_still_made() {
    let mut doc = chain(&[drill(0.5, 0.5, 0.1), drill(-0.5, 0.5, 0.1), drill(-0.5, -0.5, 0.1)]);
    doc.parts.push(doc::Part { name: "early".into(), node: 4, ..doc.parts[0].clone() });
    let (m, stats) = evaluate(&doc, &mut Cache::default()).unwrap();
    assert_eq!((stats.nodes, stats.built), (7, 7));
    let v = |i: usize| m.parts[i].solid.volume();
    assert!((v(0) - (0.8 - 3. * 0.008)).abs() < 1e-9 && (v(1) - (0.8 - 2. * 0.008)).abs() < 1e-9);
}
#[test]
fn many_cuts_in_a_row_cost_about_as_much_as_one() {
    let tools: Vec<Value> = (0..64).map(|i| drill(f64::from(i % 8) * 0.22 - 0.77, f64::from(i / 8) * 0.22 - 0.77, 0.05)).collect();
    let doc = chain(&tools);
    let time = |f: &dyn Fn()| (0..3).map(|_| { let t = Instant::now(); f(); t.elapsed() }).min().unwrap();
    let fast = time(&|| { evaluate(&doc, &mut Cache::default()).unwrap(); });
    let slow = time(&|| { slowly(&doc).unwrap(); });
    println!("{fast:?} against {slow:?}");
    assert!(fast * 3 < slow, "{fast:?} against {slow:?}");
}
