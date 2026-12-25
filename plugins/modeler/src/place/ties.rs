//! The joints of a placement among all others in the scene.
use super::{
    Draft, Old, keep,
    past::{joint, joints},
    tell,
};
use anyhow::Result;
use engine::error::fault;
use serde_json::{Value, json};
use world::Project;

/// Put this model's joints in the list of `play` and keep everything else. One
/// is the model's if a draft of it made that joint, whatever others are
/// called. Those that held a body that is `gone` go. Gives the model's joints
/// as they are now.
pub fn connect(p: &Project, olds: &[Old], new: &Draft, play: &mut Value, gone: &dyn Fn(&str) -> bool, notices: &mut Vec<String>) -> Result<Vec<Value>> {
    let has = |j: &Value, end: &str, f: &dyn Fn(&str) -> bool| j[end].as_str().is_some_and(f);
    let ours = |j: &Value| olds.iter().any(|o| has(j, "id", &|id| o.joint(id).is_some_and(|old| old["a"] == j["a"])));
    let (mine, mut rest): (Vec<Value>, Vec<Value>) = joints(p).into_iter().partition(ours);
    let count = mine.len() + rest.len();
    rest.retain(|j| {
        let lost = ["a", "b"].iter().any(|end| has(j, end, gone));
        if lost {
            let id = j["id"].as_str().unwrap_or("without a name");
            notices.push(format!("The joint `{id}` held a body that the model no longer has, so it is gone too."));
        }
        !lost
    });

    let mut out = vec![];
    for written in &new.joints {
        let id = written["id"].as_str().unwrap_or_default();
        if let Some(other) = rest.iter().find(|j| j["id"] == id) {
            return fault(
                "joint_name_taken",
                &format!("The scene has another joint `{id}`, between {} and {}. The model needs that name for its own.", other["a"], other["b"]),
                json!({"joint":id,"fix":"Give that joint another id in game.play.physics.joints, or rename the part in the recipe."}),
            );
        }
        let old: Vec<&Value> = olds.iter().filter_map(|o| o.joint(id)).collect();
        let Some(scene) = mine.iter().find(|j| j["id"] == id) else {
            let whole = ["a", "b"].iter().all(|end| has(written, end, &|e| p.by_id(e).is_some_and(|e| e.components.body.is_some())));
            if !old.is_empty() && whole {
                notices.push(format!("The joint `{id}` was taken out of the scene, so it stays out."));
            } else {
                out.push(written.clone());
            }
            continue;
        };
        let mut kept = vec![];
        let now = keep(scene, &old, &joint(written)?, &mut kept);
        notices.extend(tell(id, &kept, written));
        out.push(now);
    }
    if count + out.len() > 0 {
        let all: Vec<&Value> = rest.iter().chain(&out).collect();
        play["physics"]["joints"] = json!(all);
    }
    Ok(out)
}
