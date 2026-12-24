use super::*;

/// A standing building touches itself in thousands of places. A script receives every contact that
/// physics allows.
#[test]
fn a_script_receives_thousands_of_contacts() {
    let mut project = crate::fixtures::example();
    let source = "return {step(f){return {state:{contacts:f.contacts.length}}}}";
    project
        .scripts
        .insert(project.game.rules.clone(), source.into());
    for i in 0..1600 {
        let at = [(i % 40) as f32, 50., (i / 40) as f32];
        let block = json!({"id": format!("block{i}"), "name": "Block", "components": {
            "Transform": {"translation": at},
            "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}}}});
        project
            .scene
            .entities
            .push(serde_json::from_value(block).unwrap());
    }
    let mut run = Run::new(&project, &cook_rules(source).unwrap(), 1, 0).unwrap();
    run.advance(3).unwrap();
    let contacts = run.state.play.as_ref().unwrap().state["contacts"]
        .as_u64()
        .unwrap();
    assert!(contacts >= 2 * 39 * 40, "{contacts}");
}
