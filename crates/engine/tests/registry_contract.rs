#![deny(clippy::all)]
//! Contract tests for the shared operation registry, schema validation, CLI parsing,
//! handler dispatch parity, and MCP tool surface.
use engine::{
    error,
    mcp::Bridge,
    registry::{self, CliAction, Command},
    service::{GRANTS, Service},
    topics,
    transport::Client,
};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

struct TempLab {
    root: PathBuf,
    project: PathBuf,
    service: Service,
    session: String,
    head: String,
}

impl TempLab {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "pe-reg-contract-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let project = root.join("game");
        let mut service = Service::local();
        service.actor = "contract".into();
        service.allowed = GRANTS.iter().map(|g| (*g).to_string()).collect();
        service.scope = Some(root.clone());
        service.state = root.join("state");
        let created = service
            .call(
                "project.create",
                json!({
                    "path": project,
                    "template": "blank",
                    "id": "contract",
                    "requestKey": "create-contract"
                }),
            )
            .unwrap();
        let opened = service
            .call(
                "session.open",
                json!({
                    "project": project,
                    "branch": "main",
                    "requestKey": "open-contract"
                }),
            )
            .unwrap();
        let session = opened["session"].as_str().unwrap().to_string();
        let head = created["revision"].as_str().unwrap().to_string();
        Self {
            root,
            project,
            service,
            session,
            head,
        }
    }
}

impl Drop for TempLab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn value_for_type(ty: Option<&str>) -> Value {
    match ty {
        Some("object") => json!({}),
        Some("array") => json!([]),
        Some("integer") => json!(1),
        Some("number") => json!(1.5),
        Some("boolean") => json!(false),
        Some("string") => json!("sample"),
        _ => json!("any"),
    }
}

fn wrong_value_for_type(ty: &str) -> Option<Value> {
    match ty {
        "object" => Some(json!("not-an-object")),
        "array" => Some(json!("not-an-array")),
        "integer" => Some(json!("not-an-int")),
        "number" => Some(json!("not-a-number")),
        "boolean" => Some(json!("not-a-bool")),
        "string" => Some(json!(123)),
        _ => None,
    }
}

fn valid_args_for(cmd: &Command, session: Option<&str>, base: Option<&str>) -> Map<String, Value> {
    let spec = cmd.input();
    let props = spec["properties"].as_object().unwrap();
    let mut map = Map::new();
    for key in spec["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
    {
        let value = match key {
            "session" => json!(session.unwrap_or("s_contract")),
            "base" => json!(base.unwrap_or("r_contract")),
            "requestKey" => json!("rk-contract"),
            _ => value_for_type(props[key].get("type").and_then(Value::as_str)),
        };
        map.insert(key.to_string(), value);
    }
    if matches!(cmd.effect, "edit" | "checkout") {
        if props.contains_key("dryRun") {
            map.insert("dryRun".into(), json!(true));
        } else {
            map.entry("requestKey")
                .or_insert_with(|| json!("rk-contract"));
        }
    }
    map
}

fn assert_structured_error(op: &str, err: &anyhow::Error) -> Value {
    let msg = error::message(op, err);
    assert_eq!(msg["ok"], json!(false), "{op}: error ok must be false: {msg}");
    assert_eq!(msg["operation"], json!(op), "{op}: operation mismatch: {msg}");
    let code = msg["code"].as_str().unwrap_or("");
    let text = msg["message"].as_str().unwrap_or("");
    assert!(!code.is_empty(), "{op}: empty error code: {msg}");
    assert!(!text.is_empty(), "{op}: empty error message: {msg}");
    msg
}

#[test]
fn registry_metadata_hygiene_and_uniqueness() {
    assert!(
        registry::COMMANDS.len() > 100,
        "expected full core command registry, got {}",
        registry::COMMANDS.len()
    );

    let mut names = BTreeSet::new();
    let mut mcp_names = BTreeSet::new();
    let declarations = registry::types();

    for cmd in registry::COMMANDS {
        assert!(!cmd.name.is_empty(), "empty command name");
        assert!(
            cmd.name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_')),
            "invalid command name characters: {}",
            cmd.name
        );
        assert!(
            !cmd.name.starts_with('.') && !cmd.name.ends_with('.') && !cmd.name.contains(".."),
            "malformed dot-namespace: {}",
            cmd.name
        );
        assert!(names.insert(cmd.name), "duplicate command name: {}", cmd.name);

        let mcp_name = cmd.name.replace('.', "_");
        assert!(
            mcp_names.insert(mcp_name.clone()),
            "colliding MCP tool name {mcp_name} for {}",
            cmd.name
        );

        assert!(
            cmd.grant.is_empty() || GRANTS.contains(&cmd.grant),
            "{}: unknown grant {:?}",
            cmd.name,
            cmd.grant
        );
        assert!(!cmd.effect.is_empty(), "{}: empty effect", cmd.name);
        assert!(
            !cmd.summary.trim().is_empty(),
            "{}: empty summary",
            cmd.name
        );

        let input = cmd.input();
        assert_eq!(input["type"], json!("object"), "{}: input schema type", cmd.name);
        let props = input["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{}: input properties missing", cmd.name));
        let required = input["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{}: input required missing", cmd.name));
        for key in required.iter().filter_map(Value::as_str) {
            assert!(
                props.contains_key(key),
                "{}: required key {key} absent from properties",
                cmd.name
            );
        }

        let output = cmd.output();
        assert_eq!(output["type"], json!("object"), "{}: output schema type", cmd.name);
        assert!(
            output["properties"].is_object(),
            "{}: output properties missing",
            cmd.name
        );

        let described = cmd.describe();
        assert_eq!(described["name"], json!(cmd.name));
        assert!(
            described["examples"]
                .as_array()
                .is_some_and(|ex| !ex.is_empty()),
            "{}: describe missing examples",
            cmd.name
        );

        let topic = topics::describe(cmd.name)
            .unwrap_or_else(|e| panic!("{}: topics::describe failed: {e}", cmd.name));
        assert_eq!(topic["name"], json!(cmd.name));

        let found = registry::search(&json!({
            "query": cmd.name,
            "kind": "operation",
            "limit": 50
        }))
        .unwrap();
        let hit_names: Vec<&str> = found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(
            hit_names.contains(&cmd.name),
            "{}: search(name) did not surface command; got {hit_names:?}",
            cmd.name
        );

        if registry::script_allowed(cmd.name) {
            let needle = format!("declare function call(name: {:?},", cmd.name);
            assert!(
                declarations.contains(&needle),
                "{}: missing from sdk.types declarations",
                cmd.name
            );
        }
    }
}

#[test]
fn registry_schema_mutation_and_structured_errors() {
    for cmd in registry::COMMANDS {
        let base = valid_args_for(cmd, None, None);
        cmd.validate(&Value::Object(base.clone()))
            .unwrap_or_else(|e| panic!("{}: synthesized valid args rejected: {e}", cmd.name));

        // Non-object roots must fail with bad_arguments.
        for non_obj in [json!(null), json!([]), json!("str"), json!(42), json!(true)] {
            let err = cmd
                .validate(&non_obj)
                .expect_err(&format!("{}: accepted non-object {non_obj}", cmd.name));
            let msg = assert_structured_error(cmd.name, &err);
            assert_eq!(msg["code"], json!("bad_arguments"), "{}: {msg}", cmd.name);
        }

        // Unknown fields must fail with unknown_argument naming the field.
        let mut with_extra = base.clone();
        with_extra.insert("__unexpected_contract_field__".into(), json!(1));
        let err = cmd
            .validate(&Value::Object(with_extra))
            .expect_err(&format!("{}: accepted unknown field", cmd.name));
        let msg = assert_structured_error(cmd.name, &err);
        assert_eq!(msg["code"], json!("unknown_argument"), "{}: {msg}", cmd.name);
        assert_eq!(
            msg["field"],
            json!("__unexpected_contract_field__"),
            "{}: {msg}",
            cmd.name
        );

        let spec = cmd.input();
        let props = spec["properties"].as_object().unwrap();

        // Dropping any single required key must fail with missing_argument naming it.
        for req in spec["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
        {
            let mut missing = base.clone();
            missing.remove(req);
            let err = cmd
                .validate(&Value::Object(missing))
                .expect_err(&format!("{}: accepted missing required {req}", cmd.name));
            let msg = assert_structured_error(cmd.name, &err);
            assert_eq!(msg["code"], json!("missing_argument"), "{}: {msg}", cmd.name);
            assert_eq!(msg["field"], json!(req), "{}: {msg}", cmd.name);
        }

        // Mutating any typed field to a wrong JSON type must fail with bad_type naming it.
        for (field, schema) in props {
            let Some(ty) = schema.get("type").and_then(Value::as_str) else {
                continue;
            };
            if let Some(bad) = wrong_value_for_type(ty) {
                let mut mutated = base.clone();
                mutated.insert(field.clone(), bad);
                let err = cmd
                    .validate(&Value::Object(mutated))
                    .expect_err(&format!("{}: accepted wrong type for {field}", cmd.name));
                let msg = assert_structured_error(cmd.name, &err);
                assert_eq!(msg["code"], json!("bad_type"), "{}: {msg}", cmd.name);
                assert_eq!(msg["field"], json!(field), "{}: {msg}", cmd.name);
            }
            if ty == "integer" {
                let mut neg = base.clone();
                neg.insert(field.clone(), json!(-1));
                let err = cmd
                    .validate(&Value::Object(neg))
                    .expect_err(&format!("{}: accepted negative integer for {field}", cmd.name));
                let msg = assert_structured_error(cmd.name, &err);
                assert_eq!(msg["code"], json!("bad_type"), "{}: {msg}", cmd.name);
            }
        }
    }
}

#[test]
fn registry_handler_dispatch_parity_without_external_side_effects() {
    let lab = TempLab::new();

    // Commands that require external network, browser launches, or real media tools if called
    // with synthesized args are verified with deliberately missing target references or skipped
    // only where their handler would attempt outbound network/process execution.
    let skip_external: BTreeSet<&str> = [
        "fab.search",
        "fab.inspect",
        "fab.sellers",
        "fab.files",
        "fab.acquire",
        "runtime.open",
        "render.capture",
        "render.sweep",
        "film.render",
        "film.resume",
        "film.preview",
        "film.direct",
        "build.create",
        "script.submit",
        "project.create",
        "session.open",
        "session.close",
        "network.listen",
        "network.standby",
    ]
    .into_iter()
    .collect();

    // Confirm core read/public commands succeed cleanly end-to-end.
    let smoke_ok: &[(&str, Value)] = &[
        ("guide", json!({})),
        ("describe", json!({"name": "guide"})),
        ("search", json!({"query": "guide"})),
        ("capabilities", json!({})),
        ("sdk.types", json!({})),
        ("schema.list", json!({})),
        ("session.list", json!({})),
        ("session.attach", json!({"session": lab.session})),
        ("project.inspect", json!({"session": lab.session})),
        ("project.validate", json!({"session": lab.session})),
        ("branch.list", json!({"session": lab.session})),
        ("revision.list", json!({"session": lab.session})),
        ("scene.query", json!({"session": lab.session})),
        ("prefab.list", json!({"session": lab.session})),
        ("route.list", json!({"session": lab.session})),
        ("kit.list", json!({"session": lab.session})),
        ("asset.list", json!({"session": lab.session})),
        ("gpu.inspect", json!({"session": lab.session})),
        ("toolset.list", json!({"session": lab.session})),
        ("sdk.libraries", json!({"session": lab.session})),
        ("workspace.status", json!({"session": lab.session})),
    ];
    for (op, args) in smoke_ok {
        lab.service
            .call(op, args.clone())
            .unwrap_or_else(|e| panic!("smoke op {op} failed: {e}"));
    }

    // Sweep every non-external command and prove no registered operation falls through to
    // unknown_operation ("Operation has no project handler").
    let mut unwired = Vec::new();
    for cmd in registry::COMMANDS {
        if skip_external.contains(cmd.name) {
            continue;
        }
        let mut args = valid_args_for(cmd, Some(&lab.session), Some(&lab.head));
        // Keep edits strictly dry-run so the blank fixture stays unmodified across the sweep.
        if cmd.effect == "edit" {
            args.insert("dryRun".into(), json!(true));
        }
        // Avoid writing files outside temp root.
        if args.contains_key("path") {
            args.insert(
                "path".into(),
                json!(lab.root.join("nonexistent-probe").to_string_lossy().to_string()),
            );
        }
        if args.contains_key("output") {
            args.insert(
                "output".into(),
                json!(lab.root.join("probe-out").to_string_lossy().to_string()),
            );
        }
        if cmd.name == "describe" {
            args.insert("name".into(), json!("guide"));
        }
        if let Err(err) = lab.service.call(cmd.name, Value::Object(args)) {
            let msg = assert_structured_error(cmd.name, &err);
            if msg["code"] == json!("unknown_operation")
                && msg["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("no project handler"))
            {
                unwired.push(cmd.name);
            }
        }
    }
    assert!(
        unwired.is_empty(),
        "registered commands without handlers: {unwired:?}"
    );

    // Verify head revision was never mutated during the dry-run sweep.
    let after = lab
        .service
        .call("session.attach", json!({"session": lab.session}))
        .unwrap();
    assert_eq!(after["revision"], json!(lab.head));
}

#[test]
fn only_a_guide_is_asked_for_as_plain_text() {
    let parse = |raw: &[&str]| {
        let mut op = String::new();
        let raw = raw.iter().map(|s| (*s).to_string()).collect();
        match registry::parse_cli(raw, &mut op, &mut false) {
            Ok(CliAction::Run(run)) => (run.text, run.data),
            _ => panic!("the words of the command were not understood"),
        }
    };
    for raw in [["guide", "ui", "--text"], ["guide", "--text", "ui"]] {
        assert_eq!(parse(&raw), (true, json!({"topic":"ui"})));
    }
    assert_eq!(parse(&["guide", "ui"]), (false, json!({"topic":"ui"})));
    // Elsewhere it stays an option of the command.
    assert_eq!(parse(&["search", "--text", "ui"]), (false, json!({"text":"ui"})));
}

#[test]
fn cli_parse_equivalence_and_malformed_argv_resilience() {
    let lab = TempLab::new();
    let args_file = lab.root.join("args.json");
    fs::write(
        &args_file,
        r#"{"session":"s_1","component":"Light","limit":5,"world":true}"#,
    )
    .unwrap();

    let parse = |raw: &[&str]| -> (String, Value) {
        let mut op = String::new();
        let mut pretty = false;
        let vec = raw.iter().map(|s| (*s).to_string()).collect();
        let CliAction::Run(run) = registry::parse_cli(vec, &mut op, &mut pretty).unwrap() else {
            panic!("expected CliAction::Run for {raw:?}");
        };
        (op, run.data)
    };

    let (op1, d1) = parse(&[
        "scene.query",
        "--session",
        "s_1",
        "--component",
        "Light",
        "--limit",
        "5",
        "--world",
    ]);
    let (op2, d2) = parse(&[
        "scene.query",
        "--session=s_1",
        "--component=Light",
        "--limit=5",
        "--world=true",
    ]);
    let (op3, d3) = parse(&[
        "scene.query",
        r#"{"session":"s_1","component":"Light","limit":5,"world":true}"#,
    ]);
    let (op4, d4) = parse(&[
        "scene.query",
        "--args",
        args_file.to_str().unwrap(),
    ]);

    assert_eq!(op1, "scene.query");
    assert_eq!(op1, op2);
    assert_eq!(op1, op3);
    assert_eq!(op1, op4);
    assert_eq!(d1, d2);
    assert_eq!(d1, d3);
    assert_eq!(d1, d4);

    // Kebab-case to camelCase normalization.
    let (_, camel) = parse(&["session.open", "--request-key", "rk1", "--project", "/tmp/p"]);
    assert_eq!(camel["requestKey"], json!("rk1"));

    // Arbitrary / malformed argv slices must never panic.
    let hostile: &[&[&str]] = &[
        &[],
        &[""],
        &["--"],
        &["--session"],
        &["scene.query", "--limit", "not-a-number"],
        &["scene.query", "{broken json"],
        &["scene.query", "--grants", "nonexistent"],
        &["scene.query", "--grants", "stage"],
        &["scene.query", "--actor", "../evil"],
        &["scene.query", "--a", "1", "--a", "2"],
        &["plugin"],
        &["registry"],
        &["fork"],
        &["--args", "/nonexistent/path/for/contract/test.json"],
    ];
    for argv in hostile {
        let mut op = String::new();
        let mut pretty = false;
        let vec = argv.iter().map(|s| (*s).to_string()).collect();
        let _ = registry::parse_cli(vec, &mut op, &mut pretty);
    }
}

#[test]
fn mcp_surface_and_jsonrpc_error_invariants() {
    let lab = TempLab::new();

    let make_bridge = |domains: Vec<String>, output: bool| {
        Bridge::new(
            Client {
                service: lab.service.clone(),
                socket: None,
            },
            domains,
            output,
            None,
        )
    };

    // Default compact catalog vs --no-output-schema vs --direct.
    let mut default_bridge = make_bridge(vec![], true);
    let default_list = default_bridge
        .reply(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .unwrap();
    let default_tools = default_list["result"]["tools"].as_array().unwrap();
    assert_eq!(default_tools.len(), 8);
    assert!(default_tools.iter().all(|t| t.get("outputSchema").is_some()));

    let mut slim_bridge = make_bridge(vec![], false);
    let slim_list = slim_bridge
        .reply(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .unwrap();
    let slim_tools = slim_list["result"]["tools"].as_array().unwrap();
    assert_eq!(slim_tools.len(), 8);
    assert!(slim_tools.iter().all(|t| t.get("outputSchema").is_none()));

    let mut direct_bridge = make_bridge(vec!["*".into()], true);
    let direct_list = direct_bridge
        .reply(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
        .unwrap();
    let direct_tools = direct_list["result"]["tools"].as_array().unwrap();
    let mut seen = BTreeSet::new();
    for t in direct_tools {
        let name = t["name"].as_str().unwrap();
        assert!(seen.insert(name.to_string()), "duplicate MCP tool {name}");
    }
    assert!(direct_tools.len() >= registry::COMMANDS.len());

    // Malformed / unknown JSON-RPC calls return structured JSON-RPC errors without panicking.
    let bad_method = default_bridge
        .reply(&json!({"jsonrpc":"2.0","id":2,"method":"nonexistent/method","params":{}}))
        .unwrap();
    assert!(bad_method["error"]["code"].is_i64());

    let bad_tool = default_bridge
        .reply(&json!({
            "jsonrpc":"2.0",
            "id":3,
            "method":"tools/call",
            "params":{"name":"call","arguments":{"name":"no.such.op","args":{}}}
        }))
        .unwrap();
    assert_eq!(bad_tool["result"]["isError"], json!(true));
    assert!(bad_tool["result"].get("structuredContent").is_none());
    let payload: Value =
        serde_json::from_str(bad_tool["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["ok"], json!(false));
    assert!(payload["code"].as_str().is_some_and(|s| !s.is_empty()));

    // Verify temp project folder path stays inside lab.root.
    assert!(lab.project.starts_with(&lab.root));
}
