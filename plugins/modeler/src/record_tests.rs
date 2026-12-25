//! Asset files that somebody edited by hand, and recipes that would write one
//! nobody could read.
use super::tests::{Lab, code};
use super::*;

const CART: &str = "part(\"box\", box(1, 1, 1))\npart(\"lid\", box(1, 0.1, 1).at([0, 0.55, 0]), { parent: \"box\", touches: [\"box\"], material: material(\"steel\") })";

/// The stored form of a model with a part that was brought back.
fn kept() -> (Lab, Value) {
    let lab = Lab::new();
    lab.build(json!({"id":"cart","quality":"draft","source":CART,"views":[]})).unwrap();
    let first = lab.head();
    lab.build(json!({"id":"cart","quality":"draft","source":CART.replace("1, 0.1, 1", "1, 0.2, 1"),"views":[]})).unwrap();
    lab.build(json!({"id":"cart","restore":{"part":"lid","revision":first},"views":[]})).unwrap();
    let value = lab.project().assets["cart"].settings[FIELD].clone();
    (lab, value)
}

#[test]
fn a_record_edited_by_hand_is_checked_before_it_is_used() {
    let (_lab, good) = kept();
    Record::read("cart", &good).unwrap();
    let digest = "0123456789abcdef".repeat(4);
    let edits: Vec<(&str, Value)> = vec![
        ("/images", json!({"a.png":"x"})),
        ("/images", json!({"a.png":"é".repeat(32)})),
        ("/images", json!({"a.png":digest.to_uppercase()})),
        ("/kept/lid/images", json!({"a.png@x":""})),
        ("/kept/lid/piece/parts/0/material", json!(99)),
        ("/kept/lid/piece/parts/0/node", json!(4294967295u32)),
        ("/kept/lid/piece/parts/0/name", json!("other")),
        ("/kept/lid/piece/parts/0/colliders", json!([{"kind":"hull","node":50}])),
        ("/kept/lid/piece/parts/0/sockets", json!([{"name":"s","anchor":{"at":"top","home":50}}])),
        ("/kept/lid/piece/parts", json!([])),
        ("/kept/lid/piece/nodes/0", json!({"op":"mirror","of":0,"axis":"x"})),
        ("/kept/lid/piece/nodes/0", json!({"op":"union","items":[4294967295u32]})),
        ("/version", json!(999)),
        ("/source", json!(5)),
        ("/parts", json!({})),
    ];
    for (at, value) in edits {
        let mut bad = good.clone();
        if at.ends_with("/images") || at.ends_with("/colliders") || at.ends_with("/sockets") {
            let (up, key) = at.rsplit_once('/').unwrap();
            bad.pointer_mut(up).unwrap()[key] = value.clone();
        } else {
            *bad.pointer_mut(at).unwrap_or_else(|| panic!("no {at} in {good}")) = value.clone();
        }
        let e = Record::read("cart", &bad).err().unwrap_or_else(|| panic!("{at} = {value} was taken"));
        let shown = engine::error::message("model.inspect", &e);
        assert_eq!(shown["code"], "bad_record", "{shown}");
        assert!(shown["fix"].is_string());
    }
}
/// The check in the place where commands read the record.
#[test]
fn commands_refuse_a_broken_record() {
    let (lab, _) = kept();
    let mut p = lab.project();
    p.assets.get_mut("cart").unwrap().settings[FIELD]["kept"]["lid"]["piece"]["parts"][0]["material"] = json!(99);
    assert_eq!(code(&stored(&p, "cart", "head").err().unwrap()), "bad_record");
}
#[test]
fn a_recipe_cannot_write_what_no_reader_can_read() {
    let lab = Lab::new();
    let source = |n: usize| {
        format!("let a = 1\nfor (let i = 0; i < {n}; i++) a = [a]\n{CART}\npart(\"arm\", box(1, 1, 1).at([0, 2, 0]), {{ joint: hinge({{ at: \"front\", axis: \"y\", physics: {{ a }} }}) }})")
    };
    for n in [90, 100, 119, 124, 200] {
        let made = lab.build(json!({"id":format!("m{n}"),"quality":"draft","source":source(n),"views":[]}));
        if let Err(e) = made {
            assert_eq!(code(&e), "too_deep", "{e:#}");
            assert!(n > 90);
        }
        // Whatever happened, the project still works.
        lab.build(json!({"id":"plain","quality":"draft","source":CART.replace("0.55", &format!("0.5{n}")),"views":[]})).unwrap();
    }
}
