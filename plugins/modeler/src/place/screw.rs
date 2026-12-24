//! A screw that turns and climbs. Physics has none, so it is a hinge and a
//! slider with a small body between them, which a script links.
use serde_json::{Value, json};

/// The body between the two joints of the screw `key`.
pub(super) fn slide(key: &str) -> String {
    format!("{key}.slide")
}
/// The script that links the screws, on its own or after other rules.
pub(super) fn link(screws: &[Value], rules: Option<&str>) -> String {
    let table = json!(screws).to_string().replace("},{", "},\n  {");
    let own = include_str!("../screw.psy").replace("SCREW_TABLE", &table).replace("ID_EXAMPLE", screws[0]["id"].as_str().unwrap_or_default());
    match rules {
        Some(r) => r.replace("return { step }", &format!("{own}return {{ step: (f) => ({{ ...step(f), joints: turnScrews(f, f.state) }}) }}")),
        None => format!("{own}\nfunction step(f) {{\n  return {{ state: f.state, joints: turnScrews(f, f.state) }}\n}}\nreturn {{ step }}\n"),
    }
}
/// `linked` says that the game script does it already.
pub(super) fn notice(screws: &[Value], linked: bool) -> Option<String> {
    let first = &screws.first()?["id"];
    let how = if linked {
        "The game script links them every tick with `turnScrews`.".to_owned()
    } else {
        format!("`script` links them every tick: pass it to script.set, or call its `turnScrews` from your own step. Without it {first} turns half a turn and does not move along.")
    };
    let which = if screws.len() == 1 { format!("{first} is") } else { format!("each of the {} screws is", screws.len()) };
    Some(format!("Physics has no screw joint, so {which} two, with one more small body that has no picture. {how}"))
}
