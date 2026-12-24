//! What the renderer's report says is missing from the picture, told once.
use serde_json::Value;
use std::collections::BTreeMap;

/// Reports in a row that a loss must appear in. One comes every 32 frames.
/// Detail that is still loading is there before that.
const LASTING: u32 = 10;

#[derive(Default)]
pub struct Notices(BTreeMap<String, u32>);
impl Notices {
    /// The lines for what has lasted long enough now.
    pub fn follow(&mut self, report: &Value) -> Vec<String> {
        let now = report["notices"].as_array().map(Vec::as_slice).unwrap_or_default();
        // A loss that was told stays told, also when it comes and goes.
        self.0.retain(|kind, seen| *seen >= LASTING || now.iter().any(|n| n["kind"] == kind.as_str()));
        now.iter()
            .filter_map(|n| {
                let seen = self.0.entry(n["kind"].as_str()?.to_owned()).or_default();
                *seen = seen.saturating_add(1);
                (*seen == LASTING).then(|| format!("picture: {} {}", n["message"].as_str().unwrap_or_default(), n["hint"].as_str().unwrap_or_default()))
            })
            .collect()
    }
}

/// The notices of several views, each only once.
pub fn gather(all: &mut Vec<Value>, report: &Value) {
    for n in report["notices"].as_array().into_iter().flatten() {
        if !all.contains(n) {
            all.push(n.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(kinds: &[&str]) -> Value {
        json!({"notices": kinds.iter().map(|k| json!({"kind": k, "message": format!("{k}."), "hint": "Do this."})).collect::<Vec<_>>()})
    }

    #[test]
    fn a_lasting_loss_is_told_once() {
        let mut n = Notices::default();
        let mut told = vec![];
        for k in 0..60 {
            let waiting = k % 5 < 4;
            told.extend(n.follow(&report(if k == 30 { &[] } else if waiting { &["cut", "waiting"] } else { &["cut"] })));
        }
        assert_eq!(told, ["picture: cut. Do this."]);
        assert!(n.follow(&json!({})).is_empty());
    }

    #[test]
    fn views_share_their_notices() {
        let mut all = vec![];
        for r in [report(&["a"]), report(&["a", "b"]), json!({})] {
            gather(&mut all, &r);
        }
        assert_eq!(all.len(), 2);
    }
}
