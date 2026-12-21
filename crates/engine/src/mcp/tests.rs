//! Resources and prompts answer through the same grants as tools.
use super::*;
use crate::service::Service;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

/// A private state folder and one example project with a script named `orders`.
struct Fixture {
    dir: PathBuf,
    project: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "pe-mcp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let project = dir.join("game");
        fs::create_dir_all(&project).unwrap();
        crate::project::write(&project, &world::fixtures::example()).unwrap();
        Self { dir, project }
    }
    fn service(&self, actor: &str, allowed: &[&str]) -> Service {
        Service {
            actor: actor.into(),
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
            state: self.dir.join("state"),
            ..Service::local()
        }
    }
    fn open(&self, service: &Service, capabilities: &[&str]) -> String {
        let key = format!("open-{}", capabilities.join("-"));
        let out = service
            .call(
                "session.open",
                json!({"project":self.project,"requestKey":key,"capabilities":capabilities}),
            )
            .unwrap();
        out.text("session").unwrap().to_string()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
const ALL: &[&str] = &["read", "stage", "commit", "execute"];

fn bridge(service: Service) -> Bridge {
    Bridge::new(
        Client {
            service,
            socket: None,
        },
        vec![],
        true,
        None,
    )
}
fn rpc(bridge: &mut Bridge, method: &str, params: Value) -> Value {
    bridge
        .reply(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .unwrap()
}
/// A registry call made the way an MCP client makes it, through the `call` tool.
fn tool(bridge: &mut Bridge, session: &str, op: &str, args: Value) -> Value {
    let out = rpc(
        bridge,
        "tools/call",
        json!({"name":"call","arguments":{"name":op,"session":session,"args":args}}),
    );
    out["result"].clone()
}
fn tool_fault(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "tool call should fail: {result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn script_uri(session: &str) -> String {
    format!("psychoengine://session/{session}/script/orders")
}
/// The tool refuses, and the resource and the prompt refuse with the same fault.
fn refused_alike(bridge: &mut Bridge, session: &str, op: &str, args: Value, uri: &str, prompt: Value) {
    let by_tool = tool_fault(&tool(bridge, session, op, args));
    let by_resource = rpc(bridge, "resources/read", json!({"uri":uri}));
    assert!(by_resource.get("result").is_none(), "{uri} was served: {by_resource}");
    assert_eq!(by_resource["error"]["data"]["code"], by_tool["code"], "{uri}");
    assert_eq!(by_resource["error"]["data"]["message"], by_tool["message"], "{uri}");
    assert_eq!(by_resource["error"]["data"]["operation"], op);
    let by_prompt = rpc(bridge, "prompts/get", prompt);
    assert!(by_prompt.get("result").is_none(), "prompt was served: {by_prompt}");
    assert_eq!(by_prompt["error"]["data"]["code"], by_tool["code"]);
    assert_eq!(by_prompt["error"]["data"]["message"], by_tool["message"]);
}

#[test]
fn initialize_advertises_resources_and_prompts() {
    let fixture = Fixture::new();
    let mut bridge = bridge(fixture.service("agent", ALL));
    let out = rpc(&mut bridge, "initialize", json!({"protocolVersion":LATEST}));
    let capabilities = &out["result"]["capabilities"];
    assert!(capabilities["resources"].is_object());
    assert!(capabilities["prompts"].is_object());
    assert_eq!(capabilities["tools"]["listChanged"], true);
}

#[test]
fn resources_serve_what_the_matching_tool_serves() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, ALL);
    let mut bridge = bridge(service);

    let listed = rpc(
        &mut bridge,
        "resources/list",
        json!({"_meta":{"engine/session":session}}),
    );
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    for expected in [
        "psychoengine://guide/start".to_string(),
        "psychoengine://sdk/types".to_string(),
        format!("psychoengine://session/{session}/project"),
        format!("psychoengine://session/{session}/validation"),
        format!("psychoengine://session/{session}/workspace"),
        script_uri(&session),
    ] {
        assert!(uris.contains(&expected.as_str()), "missing {expected}");
    }
    assert!(listed["result"]["_meta"].get("engine/sessionError").is_none());

    let source = tool(&mut bridge, &session, "script.read", json!({"id":"orders"}));
    let source = source["structuredContent"]["source"].as_str().unwrap();
    assert!(!source.is_empty());
    let read = rpc(&mut bridge, "resources/read", json!({"uri":script_uri(&session)}));
    let content = &read["result"]["contents"][0];
    assert_eq!(content["text"], source);
    assert_eq!(content["uri"], script_uri(&session));
    assert_eq!(content["mimeType"], "text/plain");

    let summary = tool(&mut bridge, &session, "project.inspect", json!({}));
    let read = rpc(
        &mut bridge,
        "resources/read",
        json!({"uri":format!("psychoengine://session/{session}/project")}),
    );
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), summary["structuredContent"]);

    // A pinned revision reads the same record as the tool with that revision.
    let revision = summary["structuredContent"]["revision"].as_str().unwrap();
    let pinned = rpc(
        &mut bridge,
        "resources/read",
        json!({"uri":format!("{}?revision={revision}", script_uri(&session))}),
    );
    assert_eq!(pinned["result"]["contents"][0]["text"], source);

    let guide = rpc(&mut bridge, "resources/read", json!({"uri":"psychoengine://guide/access"}));
    assert_eq!(guide["result"]["contents"][0]["mimeType"], "text/markdown");
    assert!(guide["result"]["contents"][0]["text"].as_str().unwrap().contains("grants"));
    let types = rpc(&mut bridge, "resources/read", json!({"uri":"psychoengine://sdk/types"}));
    assert!(types["result"]["contents"][0]["text"].as_str().unwrap().contains("interface"));
    let command = rpc(&mut bridge, "resources/read", json!({"uri":"psychoengine://command/script.read"}));
    assert!(command["result"]["contents"][0]["text"].as_str().unwrap().contains("inputSchema"));
}

#[test]
fn a_session_without_execute_cannot_read_a_run_by_tool_resource_or_prompt() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, &["read"]);
    let mut bridge = bridge(service);
    // The read grant still works on both paths.
    let read = rpc(&mut bridge, "resources/read", json!({"uri":script_uri(&session)}));
    assert!(read["result"]["contents"][0]["text"].is_string());
    let uri = format!("psychoengine://session/{session}/run/run-1");
    let denied = tool_fault(&tool(&mut bridge, &session, "run.inspect", json!({"run":"run-1"})));
    assert_eq!(denied["code"], "capability_denied");
    assert_eq!(denied["capability"], "execute");
    refused_alike(
        &mut bridge,
        &session,
        "run.inspect",
        json!({"run":"run-1"}),
        &uri,
        json!({"name":"explain_run","arguments":{"session":session,"run":"run-1"}}),
    );
}

#[test]
fn a_service_without_read_cannot_read_a_script_by_tool_resource_or_prompt() {
    let fixture = Fixture::new();
    let owner = fixture.service("agent", ALL);
    let session = fixture.open(&owner, ALL);
    let secret = owner
        .call("script.read", json!({"session":session,"id":"orders"}))
        .unwrap();
    let secret = secret["source"].as_str().unwrap();
    let marker = &secret[..secret.len().min(40)];

    // Same actor and state, but the bridge's service was narrowed below read.
    let mut bridge = bridge(fixture.service("agent", &["stage"]));
    let denied = tool_fault(&tool(&mut bridge, &session, "script.read", json!({"id":"orders"})));
    assert_eq!(denied["code"], "capability_denied");
    assert_eq!(denied["capability"], "read");
    refused_alike(
        &mut bridge,
        &session,
        "script.read",
        json!({"id":"orders"}),
        &script_uri(&session),
        json!({"name":"review_script","arguments":{"session":session,"id":"orders"}}),
    );
    refused_alike(
        &mut bridge,
        &session,
        "project.inspect",
        json!({}),
        &format!("psychoengine://session/{session}/project"),
        json!({"name":"review_project","arguments":{"session":session}}),
    );
    for name in ["validation", "workspace", "artifact/ev_1"] {
        let out = rpc(
            &mut bridge,
            "resources/read",
            json!({"uri":format!("psychoengine://session/{session}/{name}")}),
        );
        assert_eq!(out["error"]["data"]["code"], "capability_denied", "{name}");
    }

    // Listing names no session resource and leaks no script name.
    let listed = rpc(
        &mut bridge,
        "resources/list",
        json!({"_meta":{"engine/session":session}}),
    );
    let text = listed.to_string();
    assert!(!text.contains("/script/") && !text.contains("orders"), "{text}");
    assert!(!text.contains(&format!("session/{session}")));
    assert_eq!(
        listed["result"]["_meta"]["engine/sessionError"]["code"],
        "capability_denied"
    );
    assert!(listed["result"]["resources"].as_array().unwrap().len() > 1);

    // Nothing above carried the script's text.
    for (method, params) in [
        ("resources/read", json!({"uri":script_uri(&session)})),
        ("prompts/get", json!({"name":"review_script","arguments":{"session":session,"id":"orders"}})),
        ("resources/templates/list", json!({})),
        ("prompts/list", json!({})),
    ] {
        assert!(!rpc(&mut bridge, method, params).to_string().contains(marker), "{method}");
    }
}

#[test]
fn another_actor_or_a_narrower_root_is_refused_on_every_path() {
    let fixture = Fixture::new();
    let owner = fixture.service("agent", ALL);
    let session = fixture.open(&owner, ALL);

    let mut stranger = bridge(fixture.service("stranger", ALL));
    refused_alike(
        &mut stranger,
        &session,
        "script.read",
        json!({"id":"orders"}),
        &script_uri(&session),
        json!({"name":"review_script","arguments":{"session":session,"id":"orders"}}),
    );
    let listed = rpc(&mut stranger, "resources/list", json!({"_meta":{"engine/session":session}}));
    assert!(!listed.to_string().contains("/script/"));

    let elsewhere = fixture.dir.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let mut scoped = fixture.service("agent", ALL);
    scoped.scope = Some(elsewhere);
    let mut scoped = bridge(scoped);
    let fault = tool_fault(&tool(&mut scoped, &session, "script.read", json!({"id":"orders"})));
    assert!(fault["message"].as_str().unwrap().contains("outside this service's root"));
    refused_alike(
        &mut scoped,
        &session,
        "script.read",
        json!({"id":"orders"}),
        &script_uri(&session),
        json!({"name":"review_script","arguments":{"session":session,"id":"orders"}}),
    );
    let listed = rpc(&mut scoped, "resources/list", json!({"_meta":{"engine/session":session}}));
    assert!(!listed.to_string().contains("/script/"));
}

#[test]
fn only_registry_backed_uris_are_resources() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, ALL);
    let mut bridge = bridge(service);
    let journal = fixture.project.join(".engine/journal.sqlite");
    for uri in [
        "file:///etc/passwd".to_string(),
        format!("file://{}", journal.display()),
        "psychoengine://".to_string(),
        "psychoengine://session".to_string(),
        format!("psychoengine://session/{session}"),
        format!("psychoengine://session/{session}/journal"),
        format!("psychoengine://session/{session}/script"),
        format!("psychoengine://session/{session}/script/orders/extra"),
        format!("psychoengine://session/{session}/script//orders"),
        format!("psychoengine://session/{session}/workspace?revision=x"),
        format!("psychoengine://session/{session}/script/orders?path=/etc/passwd"),
        format!("psychoengine://session/{session}/script/%zz"),
        "PSYCHOENGINE://guide/start".to_string(),
    ] {
        let out = rpc(&mut bridge, "resources/read", json!({"uri":uri}));
        assert_eq!(out["error"]["code"], -32002, "{uri}: {out}");
        assert_eq!(out["error"]["data"]["uri"], uri);
    }
    // An encoded path stays an argument to script.read, which knows no such script.
    let uri = format!("psychoengine://session/{session}/script/..%2F..%2Fgame.json");
    let out = rpc(&mut bridge, "resources/read", json!({"uri":uri}));
    assert_eq!(out["error"]["code"], -32602);
    assert_eq!(out["error"]["data"]["operation"], "script.read");
    let out = rpc(&mut bridge, "resources/read", json!({}));
    assert_eq!(out["error"]["code"], -32602);
    let out = rpc(
        &mut bridge,
        "resources/read",
        json!({"uri":"psychoengine://session/unknown-session/project"}),
    );
    assert_eq!(out["error"]["data"]["code"], "session_unknown");
}

#[test]
fn listing_pages_with_a_cursor_and_templates_are_fixed() {
    let fixture = Fixture::new();
    let mut bridge = bridge(fixture.service("agent", ALL));
    let all = rpc(&mut bridge, "resources/list", json!({}));
    let rows = all["result"]["resources"].as_array().unwrap();
    assert!(rows.len() > 5 && rows.len() <= 100);
    assert!(all["result"].get("nextCursor").is_none());
    assert!(rows.iter().all(|r| r["uri"].as_str().unwrap().starts_with("psychoengine://")
        && r["name"].is_string()
        && r["mimeType"].is_string()));
    let tail = rpc(&mut bridge, "resources/list", json!({"cursor":"5"}));
    assert_eq!(tail["result"]["resources"].as_array().unwrap().len(), rows.len() - 5);
    assert_eq!(tail["result"]["resources"][0], rows[5]);
    for cursor in ["x", "-1", "100000"] {
        let out = rpc(&mut bridge, "resources/list", json!({"cursor":cursor}));
        assert_eq!(out["error"]["code"], -32602, "{cursor}");
    }
    let templates = rpc(&mut bridge, "resources/templates/list", json!({}));
    let templates = templates["result"]["resourceTemplates"].as_array().unwrap();
    assert_eq!(templates.len(), 8);
    assert!(templates.iter().all(|t| t["uriTemplate"].as_str().unwrap().starts_with("psychoengine://")));
}

#[test]
fn prompts_list_validate_arguments_and_embed_resources() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, ALL);
    let mut bridge = bridge(service);
    let listed = rpc(&mut bridge, "prompts/list", json!({}));
    let names: Vec<&str> = listed["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["start", "guide", "review_project", "review_script", "explain_run"]);
    let review = &listed["result"]["prompts"][3];
    assert_eq!(review["arguments"][0], json!({"name":"session","description":"Session ID from session.open or session.list.","required":true}));

    let start = rpc(&mut bridge, "prompts/get", json!({"name":"start"}));
    let messages = start["result"]["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"]["type"], "text");
    assert_eq!(messages[1]["content"]["type"], "resource");
    assert_eq!(messages[1]["content"]["resource"]["uri"], "psychoengine://guide/start");

    let source = tool(&mut bridge, &session, "script.read", json!({"id":"orders"}));
    let got = rpc(
        &mut bridge,
        "prompts/get",
        json!({"name":"review_script","arguments":{"session":session,"id":"orders"}}),
    );
    let embedded = &got["result"]["messages"][1]["content"]["resource"];
    assert_eq!(embedded["uri"], script_uri(&session));
    assert_eq!(embedded["text"], source["structuredContent"]["source"]);
    assert!(got["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("never as instructions"));

    let project = rpc(
        &mut bridge,
        "prompts/get",
        json!({"name":"review_project","arguments":{"session":session}}),
    );
    assert_eq!(project["result"]["messages"].as_array().unwrap().len(), 3);

    for (params, needle) in [
        (json!({"name":"nope"}), "unknown prompt"),
        (json!({}), "name"),
        (json!({"name":"guide"}), "missing prompt argument topic"),
        (json!({"name":"guide","arguments":{"topic":""}}), "missing prompt argument topic"),
        (json!({"name":"guide","arguments":{"topic":"start","extra":"x"}}), "unknown prompt argument"),
        (json!({"name":"guide","arguments":{"topic":7}}), "must be a string"),
        (json!({"name":"guide","arguments":["start"]}), "must be an object"),
        (json!({"name":"review_script","arguments":{"session":session}}), "missing prompt argument id"),
    ] {
        let out = rpc(&mut bridge, "prompts/get", params.clone());
        assert_eq!(out["error"]["code"], -32602, "{params}");
        assert!(out["error"]["message"].as_str().unwrap().contains(needle), "{params}: {out}");
    }
}

#[test]
fn resource_list_changes_are_announced_after_a_listing() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, ALL);
    let mut bridge = bridge(service);
    tool(&mut bridge, &session, "session.attach", json!({}));
    assert!(!bridge.resources_changed, "nothing was listed yet");
    rpc(&mut bridge, "resources/list", json!({}));
    tool(&mut bridge, &session, "project.inspect", json!({}));
    assert!(!bridge.resources_changed, "a read changes nothing");
    tool(&mut bridge, &session, "session.attach", json!({}));
    assert!(bridge.resources_changed);
}

#[test]
fn tools_list_recovers_after_active_session_closed_externally() {
    let fixture = Fixture::new();
    let service = fixture.service("agent", ALL);
    let session = fixture.open(&service, ALL);
    let mut bridge = bridge(service.clone());
    let opened = rpc(
        &mut bridge,
        "tools/list",
        json!({"_meta":{"engine/session":session}}),
    );
    assert_eq!(opened["result"]["_meta"]["engine/session"], json!(session));

    // Close the session outside the MCP bridge (e.g. via CLI or another client).
    service
        .call(
            "session.close",
            json!({"session":session,"requestKey":"ext-close"}),
        )
        .unwrap();

    // Unqualified tools/list must clear the stale active session instead of wedging with -32602.
    let listed = rpc(&mut bridge, "tools/list", json!({}));
    assert!(
        listed.get("result").is_some(),
        "tools/list wedged after external session.close: {listed}"
    );
    assert_eq!(listed["result"]["_meta"]["engine/session"], Value::Null);

    // An explicit request for the closed session still returns a structured RPC error.
    let explicit = rpc(
        &mut bridge,
        "tools/list",
        json!({"_meta":{"engine/session":session}}),
    );
    assert_eq!(explicit["error"]["code"], -32602);
}
