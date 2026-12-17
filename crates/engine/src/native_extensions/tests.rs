use super::*;

fn offset() -> Pin {
    let mut example = json!({});
    guide::example("native.install", &mut example);
    example.as_object_mut().unwrap().remove("id");
    serde_json::from_value(example).unwrap()
}
#[test]
fn discoverable_exchange_can_be_planned_without_an_executable() {
    let pin = offset();
    pin.check("garden.offset").unwrap();
    let c = Case {
        method: "offset".into(),
        args: json!({"delta":[0,1,2],"point":[0,0,0]}),
    };
    let counts = process::Plan::new("garden.offset", &pin, &[c], true)
        .unwrap()
        .report();
    assert_eq!(counts["inputBytes"], 5 * 28 + 20 + 2 * 24);
    assert_eq!(counts["outputBytes"], 5 * 28 + 2 * 12);
    assert_eq!(counts["resets"], 1);
}
const GUEST: &str = "garden.offset";
fn args() -> Case {
    Case {
        method: "offset".into(),
        args: json!({"delta":[0.25,-0.5,1.25],"point":[3.,5.,7.]}),
    }
}
fn sample() -> Value {
    json!({"position":[3.25,4.5,8.25]})
}

#[test]
fn project_data_cannot_specify_a_launcher_or_trust_override() {
    let pin = offset();
    for name in [
        "trusted",
        "approval",
        "executable",
        "args",
        "env",
        "cwd",
        "policy",
    ] {
        let mut raw = json!(pin);
        raw[name] = json!(true);
        assert!(serde_json::from_value::<Pin>(raw).is_err());
        let mut raw = json!(pin);
        raw["manifest"][name] = json!(true);
        assert!(serde_json::from_value::<Pin>(raw).is_err());
    }
    let mut bad = pin.clone();
    bad.grants.insert("network".into());
    assert!(bad.check(GUEST).is_err());
    let mut denied = pin.clone();
    denied.grants.remove("bake.transform");
    assert!(denied.check(GUEST).is_err());
    assert_ne!(denied.hash(GUEST).unwrap(), pin.hash(GUEST).unwrap());
    assert_eq!(
        denied.manifest.identity(GUEST).unwrap(),
        pin.manifest.identity(GUEST).unwrap()
    );
    assert_ne!(
        pin.manifest.identity(GUEST).unwrap(),
        pin.manifest.identity("garden.alt").unwrap()
    );
}

#[test]
fn plan_charges_lifecycle_and_repeat_bytes_before_launch() {
    let mut pin = offset();
    for limit in [0, 9, MAX_MS + 1] {
        pin.manifest.limits.timeout_ms = limit;
        assert!(pin.check(GUEST).is_err());
    }
    let mut pin = offset();
    let make = |v: &Pin, c: &[Case], repeat: bool| process::Plan::new(GUEST, v, c, repeat);
    assert!(make(&pin, &[], false).is_err());
    assert!(make(&pin, &vec![args(); MAX_CASES + 1], false).is_err());
    pin.manifest.limits.input_bytes = 128;
    assert!(make(&pin, &[args()], false).is_ok());
    assert!(make(&pin, &[args()], true).is_err());
    pin.manifest.limits.input_bytes = 208;
    pin.manifest.limits.output_bytes = 163;
    assert!(make(&pin, &[args()], true).is_err());
    pin.manifest.limits.output_bytes = 164;
    assert!(make(&pin, &[args()], true).is_ok());
    let mut invalid = args();
    invalid.args["extra"] = json!(1);
    assert!(make(&pin, &[invalid], false).is_err());
}

#[test]
fn invalid_fields_and_duplicate_targets_are_refused() {
    let pin = offset();
    let mut bad = pin.clone();
    bad.manifest.methods.get_mut("offset").unwrap().mode =
        world::plugins::simulation::Mode::Command;
    assert!(bad.check(GUEST).is_err());
    let mut bad = pin.clone();
    let param = bad
        .manifest
        .methods
        .get_mut("offset")
        .unwrap()
        .params
        .get_mut("delta")
        .unwrap();
    param.kind = world::plugins::simulation::Kind::Entity;
    assert!(bad.check(GUEST).is_err());
    for binding in [
        json!({"target":"transform","entity":"marker","property":"rotation"}),
        json!({"target":"state","key":"constructor"}),
    ] {
        let mut bad = pin.clone();
        bad.grants.insert("bake.state".into());
        bad.web = serde_json::from_value(
            json!({"kind":"bake","method":"offset","outputs":{"position":binding}}),
        )
        .unwrap();
        assert!(bad.check(GUEST).is_err());
    }
    let mut p = crate::project::template("blank").unwrap();
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    validate(&p).unwrap();
    p.game
        .native_extensions
        .insert("garden.other".into(), json!(pin));
    assert!(validate(&p).is_err());
}

#[test]
fn baked_proof_matches_exact_grants_and_target_values() {
    let mut pin = offset();
    let mut p = crate::project::template("blank").unwrap();
    let slot = Binding::Transform {
        entity: "camera".into(),
        property: Property::Translation,
    };
    let Web::Bake { outputs, .. } = &mut pin.web else {
        unreachable!()
    };
    outputs.insert("position".into(), slot.clone());
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    assert!(web(&p).is_err());
    pin.proof = Some(Proof {
        pin: pin.hash(GUEST).unwrap(),
        cases: vec![args()],
        results: vec![sample()],
        portable_runtime: None,
    });
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    assert!(web(&p).is_err());
    slot.apply(&mut p, &sample()["position"]).unwrap();
    web(&p).unwrap();
    let replay = p.simulation_id();
    p.game.native_extensions.clear();
    assert_eq!(p.simulation_id(), replay);
    pin.grants.insert("bake.state".into());
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    assert!(validate(&p).is_err());
}

#[test]
fn deployed_query_needs_code_sdk_results_and_permissions() {
    use world::plugins::Plugin;
    let mut pin = offset();
    let mut p = crate::project::template("blank").unwrap();
    let permissions = Set::from(["method.read".into(), "method.write".into()]);
    let manifest = serde_json::from_value(json!({
        "abi":2,"profile":"simulation-v2","version":"1.0.0","targets":["web","headless"],
        "capabilities":permissions,"imports":["psy_v2.param","psy_v2.result"],
        "limits":{"fuel":50000,"memoryPages":1,"hostCalls":64,"outputs":4},
        "simulation":{"methods":pin.manifest.methods}
    }))
    .unwrap();
    let wasm = Plugin::from_wat(
        manifest,
        permissions,
        include_str!("../../../../examples/native/offset.wat"),
    )
    .unwrap();
    let plugin = "shift";
    pin.web = Web::Portable {
        plugin: plugin.into(),
        digest: wasm.digest.clone(),
    };
    let runtime = world::fingerprint(&(&wasm, p.game.package_lock.get(plugin)));
    pin.proof = Some(Proof {
        pin: pin.hash(GUEST).unwrap(),
        cases: vec![args()],
        results: vec![sample()],
        portable_runtime: Some(runtime),
    });
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    assert!(web(&p).is_err());
    p.game
        .play
        .as_mut()
        .unwrap()
        .plugins
        .insert(plugin.into(), wasm);
    web(&p).unwrap();
    let sdk = p.game.play.as_mut().unwrap().sdk.take();
    assert!(web(&p).is_err());
    p.game.play.as_mut().unwrap().sdk = sdk;
    p.game.native_extensions.get_mut(GUEST).unwrap()["proof"]["results"][0]["position"][1] =
        json!(2.);
    assert!(web(&p).is_err());
    p.game.native_extensions.insert(GUEST.into(), json!(pin));
    p.game
        .play
        .as_mut()
        .unwrap()
        .plugins
        .get_mut(plugin)
        .unwrap()
        .grants
        .clear();
    assert!(web(&p).is_err());
}
