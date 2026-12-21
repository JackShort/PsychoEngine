use super::*;

#[test]
fn per_method_fuel_is_reserved_charged_and_enforced() {
    let mut p = counter();
    p.manifest.limits.fuel = MAX_FUEL;
    let calls = |n| json!({"calls":vec![json!({"tick":1,"method":"peek","args":{"delta":2}});n]});
    assert!(
        p.test_simulation("meter", &calls(5))
            .unwrap_err()
            .contains("reserved fuel")
    );
    let set = |p: &mut Plugin, f| {
        p.manifest
            .simulation
            .as_mut()
            .unwrap()
            .methods
            .get_mut("peek")
            .unwrap()
            .fuel = Some(f)
    };
    set(&mut p, 1000);
    let report = p.test_simulation("meter", &calls(64)).unwrap();
    assert_eq!(report["methods"][0]["cost"]["fuelLimit"], 1000);
    let actual = report["methods"][0]["cost"]["fuel"].as_u64().unwrap();
    assert!((2..1000).contains(&actual));
    assert_eq!(report["fuel"].as_u64(), Some(64 * actual));
    assert!(
        p.test_simulation("meter", &calls(65))
            .unwrap_err()
            .contains("64 calls")
    );
    for cap in [0, MAX_FUEL + 1] {
        set(&mut p, cap);
        assert!(
            p.test_simulation("meter", &calls(1))
                .unwrap_err()
                .contains("methods.peek.fuel")
        )
    }
    set(&mut p, actual - 1);
    assert!(
        p.test_simulation("meter", &calls(1))
            .unwrap_err()
            .to_lowercase()
            .contains("fuel")
    );
    set(&mut p, actual);
    assert_eq!(
        p.test_simulation("meter", &calls(1)).unwrap()["methods"][0]["result"]["value"],
        2
    );
}

#[test]
fn phase_limits_are_checked_and_reflected_in_hook_costs() {
    let mut p = accumulator();
    let set = |p: &mut Plugin, v| {
        p.manifest
            .simulation
            .as_mut()
            .unwrap()
            .system_fuel
            .insert(Phase::PostPhysics, v);
    };
    set(&mut p, 4200);
    let r = p.test_simulation("meter", &json!({})).unwrap();
    assert_eq!(r["hooks"][0]["prePhysics"]["fuelLimit"], 50000);
    assert_eq!(r["hooks"][0]["postPhysics"]["fuelLimit"], 4200);
    set(&mut p, 1);
    assert!(
        p.test_simulation("meter", &json!({}))
            .unwrap_err()
            .to_lowercase()
            .contains("fuel")
    );
    set(&mut p, 50001);
    assert!(
        p.test_simulation("meter", &json!({}))
            .unwrap_err()
            .contains("systemFuel")
    );
    set(&mut p, 4200);
    p.manifest
        .simulation
        .as_mut()
        .unwrap()
        .systems
        .remove(&Phase::PostPhysics);
    assert!(
        p.test_simulation("meter", &json!({}))
            .unwrap_err()
            .contains("systemFuel")
    );
}
fn rebalance(phase: &str, extra: &str) -> Plugin {
    let id = wire::key("sample");
    let code = format!(
        r#"(module
    (import "psy_v2" "mass" (func $r (param i32 i32 i32 i32 i32) (result i32)))
    (import "psy_v2" "set_mass" (func $w (param i32 i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)
    (func $write i32.const {id} i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $w drop)
    (func (export "step") (param i32) (result i32)
      i32.const {id} i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $r drop
      i32.const 0 f32.const 12 f32.store
      i32.const 16 f32.const 0.25 f32.store
      {extra} call $write i32.const 0))"#
    );
    guest(
        &code,
        json!({"systems":[phase],"components":{"Part":{"fields":{}}}}),
    )
}

#[test]
fn mass_writes_need_a_bound_dynamic_body_one_owner_and_a_grant() {
    let case = json!({"gravity":[0.,0.,0.],"entities":[{"id":"sample","at":[0,5,0],"body":{"mass":8.},"components":{"Part":{}}}]});
    let mut p = rebalance("prePhysics", "");
    let r = p.test_simulation("meter", &case).unwrap();
    let m = &r["entities"]["sample"]["massProperties"];
    assert_eq!(m["mass"], 12.);
    assert_eq!(m["centerOfMass"][0], 0.25);
    assert_eq!(m["autoInertia"], true);
    for (phase, body, expected) in [
        ("postPhysics", "", "require prePhysics"),
        ("prePhysics", "call $write", "conflicting mass"),
        (
            "prePhysics",
            "i32.const 28 i32.const 4 i32.store",
            "invalid mass properties flags",
        ),
        (
            "prePhysics",
            "i32.const 0 f32.const nan f32.store",
            "Mass must be",
        ),
        (
            "prePhysics",
            "i32.const 28 i32.const 0 i32.store i32.const 4 f32.const 900 f32.store",
            "principal moments",
        ),
    ] {
        let err = rebalance(phase, body)
            .test_simulation("meter", &case)
            .unwrap_err();
        assert!(err.contains(expected), "{err}");
    }
    for (key, value) in [
        ("kind", json!("kinematic")),
        ("kind", json!("static")),
        ("enabled", json!(false)),
    ] {
        let mut bad = case.clone();
        bad["entities"][0]["body"][key] = value;
        let err = p.test_simulation("meter", &bad).unwrap_err();
        assert!(err.contains("enabled dynamic body"), "{err}");
    }
    let mut bad = case.clone();
    bad["entities"][0]["components"] = json!({});
    assert!(
        p.test_simulation("meter", &bad)
            .unwrap_err()
            .contains("no component binding")
    );
    p.grants.remove("body.mass");
    assert!(
        p.test_simulation("meter", &case)
            .unwrap_err()
            .contains("body.mass")
    );
}

#[test]
fn mixed_writers_and_traps_restore_the_entire_tick() {
    for (extra, change, error) in [
        ("", "mass:9", "conflicting mass"),
        ("call $write unreachable", "force:[1,0,0]", "unreachable"),
    ] {
        let mut p = scenario(
            rebalance("prePhysics", extra),
            json!({"meter":{"Part":{}}}),
            &format!(
                "return {{step(f){{return {{state:{{count:1}},actors:{{sample:{{{change}}}}}}}}}}}"
            ),
        );
        p.scene.entities[1].components.body = Some(crate::Body::default());
        let mut r = run(&p);
        let before = r.recording();
        let err = r.step().unwrap_err();
        assert!(err.to_lowercase().contains(error), "{err}");
        assert_eq!(r.recording(), before);
    }
}
#[test]
fn project_limits_compose_and_cannot_raise_releases() {
    let mut p = accumulator();
    p.manifest.limits.fuel = MAX_FUEL;
    let s = p.manifest.simulation.as_mut().unwrap();
    s.system_fuel.insert(Phase::PostPhysics, 92000);
    let original = p.clone();
    let mut play = Play::default();
    for i in 0..9 {
        play.plugins.insert(format!("unit-{i}"), p.clone());
    }
    assert!(Plan::compile(&play).unwrap_err().contains(&MAX_PHASE_FUEL.to_string()));
    for i in 0..9 {
        play.set_plugin_budget(
            &format!("unit-{i}"),
            FuelBudget {
                system_fuel: Map::from([(Phase::PrePhysics, 1_000_000)]),
                ..Default::default()
            },
        )
        .unwrap();
    }
    Plan::compile(&play).unwrap();
    let id = "unit-4";
    let prior = play.plugin_budgets.clone();
    for pair in [
        (Phase::PrePhysics, 0),
        (Phase::PrePhysics, MAX_FUEL + 1),
        (Phase::PostPhysics, 92001),
        (Phase::Animation, 15),
    ] {
        assert!(
            play.set_plugin_budget(
                id,
                FuelBudget {
                    system_fuel: Map::from([pair]),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
    assert_eq!(prior, play.plugin_budgets);
    assert_eq!(original, play.plugins[id]);
    let resolved = FuelBudget::resolve(&play.plugins[id], play.plugin_budgets.get(id)).unwrap();
    assert_eq!(resolved.system_fuel[&Phase::PostPhysics], 92000);
    play.plugins.remove(id);
    assert!(Plan::compile(&play).unwrap_err().contains("pluginBudgets"));
}

#[test]
fn project_method_fuel_applies_at_reservation_and_during_execution() {
    let mut p = counter();
    p.manifest.limits.fuel = MAX_FUEL;
    let policy = |n| FuelBudget {
        method_fuel: Map::from([("peek".to_owned(), n)]),
        ..Default::default()
    };
    let case = json!({"calls":vec![json!({"tick":1,"method":"peek","args":{"delta":2}});64]});
    let report = p
        .test_simulation_with_budget("observe", &case, Some(&policy(900)))
        .unwrap();
    let actual = report["methods"][0]["cost"]["fuel"].as_u64().unwrap();
    assert!((2..900).contains(&actual));
    assert_eq!(report["fuel"], 64 * actual);
    assert!(
        p.test_simulation_with_budget("observe", &case, Some(&policy(actual - 1)))
            .unwrap_err()
            .contains("fuel")
    );
    let per_call = MAX_PHASE_FUEL / 64;
    assert!(
        p.test_simulation_with_budget("observe", &case, Some(&policy(per_call + 1)))
            .unwrap_err()
            .contains("reserved")
    );
    assert!(
        p.test_simulation_with_budget("observe", &case, Some(&policy(per_call)))
            .is_ok()
    );
}

#[test]
fn encoded_capacity_is_checked_before_any_module_is_loaded() {
    let mut play = Play::default();
    let mut guest = accumulator();
    guest.wasm = "a".repeat(MAX_ENCODED / 8);
    for i in 0..8 {
        play.plugins.insert(format!("unit-{i}"), guest.clone());
    }
    // Deliberately invalid digest. Reaching the per-guest diagnostic means
    // that the aggregate boundary itself was accepted.
    assert!(Plan::compile(&play).unwrap_err().contains("digest"));
    play.plugins
        .get_mut("unit-5")
        .unwrap()
        .wasm
        .push_str("aaaa");
    assert!(Plan::compile(&play).unwrap_err().contains(&MAX_ENCODED.to_string()));
}
