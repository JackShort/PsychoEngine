//! A JavaScript Number has no integer-vs-float spelling. Restore the exact
//! original lock inputs after a lossless client round trip. Never recompute
//! pins, relax the hash comparison or conflate two distinct integers.
use serde_json::Value;

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() != y.is_f64() => {
            let (f, i) = if x.is_f64() { (x, y) } else { (y, x) };
            i.as_i64()
                .is_some_and(|n| n.unsigned_abs() < (1u64 << 53) && Some(n as f64) == f.as_f64())
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same(v, w))
        }
        _ => a == b,
    }
}

pub(crate) fn exact_pins(game: &world::Game, next: &mut Value) -> anyhow::Result<()> {
    if game.package_lock.is_empty() {
        return Ok(());
    }
    let Some(play) = game.host() else {
        return Ok(());
    };
    let field=if game.play.is_some(){"play"}else{"passive"};
    let Some(changed) = next.get_mut(field).and_then(|p| p.get_mut("plugins")) else {
        return Ok(());
    };
    for key in game.package_lock.keys() {
        let (Some(old), Some(new)) = (play.plugins.get(key), changed.get_mut(key)) else {
            continue;
        };
        let exact = serde_json::to_value(old)?;
        if same(&exact, new) {
            *new = exact
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_integers_and_distinct_adjacent_values() {
        assert!(same(
            &json!([{"max":1e13},-12.]),
            &json!([{"max":10000000000000u64},-12])
        ));
        assert!(!same(&json!(1e13), &json!(10000000000001u64)));
        assert!(!same(
            &json!(9007199254740992.0),
            &json!(9007199254740993u64)
        ));
        assert!(!same(&json!(1.01), &json!(1)));
        assert!(!same(&json!({"a":null}), &json!({"b":null})));
        assert!(!same(&json!([0.0, 1]), &json!([0])));
        assert!(same(&json!(0), &json!(-0.0)));
    }
}
