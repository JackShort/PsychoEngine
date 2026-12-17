//! The new frame and legacy mass operations share a single writer quota.
use super::*;

fn tilted(phase: &str, actions: &str) -> Plugin {
    let key = wire::key("sample");
    let code = format!(
        r#"(module
      (import "psy_v2" "mass_frame" (func $read (param i32 i32 i32 i32 i32) (result i32)))
      (import "psy_v2" "set_mass_frame" (func $write (param i32 i32 i32 i32 i32) (result i32)))
      (import "psy_v2" "mass" (func $old_read (param i32 i32 i32 i32 i32) (result i32)))
      (import "psy_v2" "set_mass" (func $old_write (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func $send i32.const {key} i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $write drop)
      (func $legacy i32.const {key} i32.const 128 i32.const 0 i32.const 0 i32.const 0 call $old_write drop)
      (func (export "step") (param i32) (result i32)
        i32.const {key} i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $read drop
        i32.const {key} i32.const 128 i32.const 0 i32.const 0 i32.const 0 call $old_read drop
        i32.const 4 f32.const 2 f32.store
        i32.const 8 f32.const 4 f32.store
        i32.const 12 f32.const 5 f32.store
        i32.const 28 i32.const 0 i32.store
        i32.const 40 f32.const 0.38268343 f32.store
        i32.const 44 f32.const 0.92387953 f32.store
        {actions} i32.const 0))"#
    );
    guest(
        &code,
        json!({"systems":[phase],"components":{"Part":{"fields":{}}}}),
    )
}

fn probe() -> Value {
    json!({"gravity":[0,0,0],"entities":[{"id":"sample","body":{"mass":1},"components":{"Part":{}}}]})
}

#[test]
fn both_read_layouts_and_replacement_semantics() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<wire::MassProperties>(), 32);
    assert_eq!(size_of::<wire::Body>(), 128);
    assert_eq!(size_of::<wire::MassFrame>(), 48);
    assert_eq!(offset_of!(wire::MassFrame, inertia_orientation), 32);
    let mut case = probe();
    let writer = tilted("prePhysics", "call $send");
    let out = writer.test_simulation("meter", &case).unwrap();
    let frame = &out["entities"]["sample"]["massProperties"];
    assert_eq!(frame["inertia"], json!([2., 4., 5.]));
    assert!(frame["inertiaOrientation"][2].as_f64().unwrap() > 0.38);
    let old = tilted(
        "prePhysics",
        r#"
        i32.const 132 f32.load f32.const 3 f32.ne if unreachable end
        i32.const 136 f32.load f32.const 3 f32.ne if unreachable end
        i32.const 140 f32.load f32.const 5 f32.ne if unreachable end
        call $legacy"#,
    );
    case["entities"][0]["body"]["inertia"] = frame["inertia"].clone();
    case["entities"][0]["body"]["inertiaOrientation"] = frame["inertiaOrientation"].clone();
    let out = old.test_simulation("meter", &case).unwrap();
    let frame = &out["entities"]["sample"]["massProperties"];
    assert_eq!(frame["inertia"], json!([3., 3., 5.]));
    assert_eq!(frame["inertiaOrientation"], json!([0., 0., 0., 1.]));
}

#[test]
fn rotated_mass_edits_need_authorization_phase_and_valid_data() {
    let case = probe();
    for (phase, command, reason) in [
        ("postPhysics", "call $send", "require prePhysics"),
        (
            "prePhysics",
            "i32.const 40 f32.const nan f32.store call $send",
            "inertiaOrientation",
        ),
        (
            "prePhysics",
            "i32.const 44 f32.const 0 f32.store call $send",
            "inertiaOrientation",
        ),
        (
            "prePhysics",
            "i32.const 28 i32.const 1 i32.store call $send",
            "inertiaOrientation",
        ),
        ("prePhysics", "call $legacy call $send", "conflicting mass"),
        ("prePhysics", "call $send call $legacy", "conflicting mass"),
    ] {
        let msg = tilted(phase, command)
            .test_simulation("meter", &case)
            .unwrap_err();
        assert!(msg.contains(reason), "{msg}");
    }
    let mut guest = tilted("prePhysics", "call $send");
    let mut unbound = case.clone();
    unbound["entities"][0]["components"] = json!({});
    assert!(
        guest
            .test_simulation("meter", &unbound)
            .unwrap_err()
            .contains("no component binding")
    );
    guest.grants.remove("body.mass");
    assert!(
        guest
            .test_simulation("meter", &case)
            .unwrap_err()
            .contains("body.mass")
    );
}

#[test]
fn conflicting_sources_and_post_write_trap_do_not_commit() {
    for (action, script, reason) in [
        (
            "call $send",
            "inertia:[1,1,1],inertiaOrientation:[0,0,1,0]",
            "conflicting mass",
        ),
        ("call $send unreachable", "force:[1,2,3]", "unreachable"),
    ] {
        let mut project = scenario(
            tilted("prePhysics", action),
            json!({"meter":{"Part":{}}}),
            &"return {step(f){return {state:{count:1},actors:{sample:{CHANGE}}}}}"
                .replace("CHANGE", script),
        );
        project.scene.entities[1].components.body = Some(crate::Body::default());
        let mut runtime = run(&project);
        let saved = runtime.recording();
        let error = runtime.step().unwrap_err();
        assert!(error.to_ascii_lowercase().contains(reason), "{error}");
        assert_eq!(runtime.recording(), saved);
    }
}
