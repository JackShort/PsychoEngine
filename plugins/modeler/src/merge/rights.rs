//! Who made a model, under what licence, and whether a game may carry it.
//! These stand beside the recipe, so no recipe tells how to join them.
use super::{Side, WORDS};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Asset;

/// What a caller may choose a side for, beside the things in a recipe.
pub const ITEMS: [&str; 3] = ["asset:license", "asset:author", "asset:distribute"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rights {
    pub license: String,
    pub author: String,
    pub distribute: bool,
    /// The side each changed item came from.
    pub from: [Vec<&'static str>; 2],
    pub notice: Option<String>,
}
impl Rights {
    pub fn give(&self, to: &mut Asset) {
        (to.license, to.author, to.distribute) = (self.license.clone(), self.author.clone(), self.distribute);
    }
    /// Add what was decided to the report of a merge.
    pub fn tell(&self, report: &mut Value) {
        for (word, items) in WORDS.iter().zip(&self.from) {
            if let Some(list) = report[*word].as_array_mut() {
                list.extend(items.iter().map(|i| json!(i)));
            }
        }
        if let Some(n) = &self.notice {
            report["rights"] = json!(n);
        }
    }
}

/// Take each from the side that changed it. The error lists what both changed
/// to different things. Without a choice a model is not given away unless both
/// sides allow it.
pub fn merge(base: Option<&Asset>, sides: [&Asset; 2], choose: &BTreeMap<String, Side>, all: Option<Side>) -> Result<Rights, Vec<Value>> {
    let mut out = Rights::default();
    let mut conflicts = vec![];
    let mut decide = |item: &'static str, get: &dyn Fn(&Asset) -> Value| -> Value {
        let (was, [ours, theirs]) = (base.map(get), sides.map(get));
        let side = match choose.get(item) {
            Some(&side) => side,
            None if ours == theirs => return ours,
            None if was.as_ref() == Some(&theirs) => 0,
            None if was.as_ref() == Some(&ours) => 1,
            None => match (all, &ours) {
                (Some(side), _) => side,
                (None, Value::Bool(yes)) => {
                    out.notice = Some("One side does not allow this model in a game that is given to others, so the merged model does not either. Pass choose with asset:distribute to decide otherwise.".into());
                    usize::from(*yes)
                }
                _ => {
                    conflicts.push(json!({"item":item,"ours":ours,"theirs":theirs}));
                    0
                }
            },
        };
        let value = if side == 0 { ours } else { theirs };
        if was.as_ref() != Some(&value) {
            out.from[side].push(item);
        }
        value
    };
    let license = decide(ITEMS[0], &|a| json!(a.license));
    let author = decide(ITEMS[1], &|a| json!(a.author));
    let distribute = decide(ITEMS[2], &|a| json!(a.distribute));
    if !conflicts.is_empty() {
        return Err(conflicts);
    }
    let text = |v: Value| v.as_str().unwrap_or_default().to_owned();
    (out.license, out.author, out.distribute) = (text(license), text(author), distribute == true);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn asset(license: &str, distribute: bool) -> Asset {
        serde_json::from_value(json!({"digest":"","format":"model","source":"","license":license,"author":"a","distribute":distribute})).unwrap()
    }
    #[test]
    fn the_side_that_changed_the_rights_decides_them() {
        let (old, free, closed) = (asset("MIT", true), asset("CC0-1.0", true), asset("MIT", false));
        for sides in [[&free, &closed], [&closed, &free]] {
            let made = merge(Some(&old), sides, &BTreeMap::new(), None).unwrap();
            assert_eq!((made.license.as_str(), made.distribute), ("CC0-1.0", false));
        }
        // Allowed again on one side, and untouched on the other.
        assert!(merge(Some(&closed), [&closed, &old], &BTreeMap::new(), None).unwrap().distribute);
    }
    #[test]
    fn two_licences_are_a_conflict_and_the_stricter_answer_wins_a_doubt() {
        let (old, one, two) = (asset("MIT", true), asset("CC0-1.0", true), asset("CC-BY-4.0", true));
        let told = merge(Some(&old), [&one, &two], &BTreeMap::new(), None).unwrap_err();
        assert_eq!(told, [json!({"item":"asset:license","ours":"CC0-1.0","theirs":"CC-BY-4.0"})]);
        let choose = BTreeMap::from([("asset:license".to_owned(), 1)]);
        assert_eq!(merge(Some(&old), [&one, &two], &choose, None).unwrap().license, "CC-BY-4.0");
        assert_eq!(merge(Some(&old), [&one, &two], &BTreeMap::new(), Some(0)).unwrap().license, "CC0-1.0");
        // Made on both branches, so nothing says who changed it.
        for sides in [[&old, &asset("MIT", false)], [&asset("MIT", false), &old]] {
            let made = merge(None, sides, &BTreeMap::new(), None).unwrap();
            assert!(!made.distribute && made.notice.is_some());
        }
    }
}
