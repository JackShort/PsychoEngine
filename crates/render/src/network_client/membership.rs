//! Lobby operations, renewed seats and shard handoffs. Browser code owns
//! socket handles and credentials, never their acceptance criteria.
use super::session::{list, number, or, text};
use serde_json::{Value, json};
fn keep(row: &mut Value, source: &Value, keys: &[&str]) {
    for k in keys {
        if let Some(value) = source.get(*k) {
            row[*k] = value.clone();
        }
    }
}
fn nonempty(v: &Value, key: &str, fallback: Value) -> Value {
    if text(v, key).is_empty() {
        fallback
    } else {
        v[key].clone()
    }
}
fn error(message: &str) -> Value {
    json!({"error":message})
}
fn controls(v: &Value) -> bool {
    v["controller"] == true || v["mode"] == "projected"
}
fn name_and_seat(request: &mut Value, v: &Value) {
    if !v["seat"].is_null() {
        request["seat"] = v["seat"].clone();
    }
    if !text(v, "name").is_empty() {
        request["name"] = v["name"].clone();
    }
}
fn lobby(v: &Value) -> Value {
    let method = text(v, "method");
    let code = text(v, "code").trim();
    if code.is_empty() {
        return error("Enter the room join code from your host.");
    }
    let mut request = json!({"op":format!("lobby_{method}"),"code":code});
    if method != "info" {
        request["handshake"] = or(&v["handshake"], v["current"].clone());
        name_and_seat(&mut request, v);
    }
    request
}
fn roster(v: &Value) -> Value {
    let s = &v["info"];
    let c = &v["context"];
    let mut changes = json!({});
    keep(&mut changes, s, &["clock"]);
    if s["tick"].is_number() {
        if v["lobby"] == true {
            changes["tick"] = s["tick"].clone();
        } else {
            changes["serverTick"] = json!(number(s, "tick").max(number(c, "serverTick")));
        }
    }
    if v["lobby"] == true {
        if !text(s, "network").is_empty() {
            changes["network"] = s["network"].clone();
        }
        if !s["handshake"].is_null() {
            changes["handshake"] = s["handshake"].clone();
        }
        if s["ended"].is_boolean() {
            changes["ended"] = s["ended"].clone();
        }
    }
    if let Some(r) = s.get("roster").filter(|r| r.is_object()) {
        changes["roster"] = r.clone();
        if v["lobby"] != true {
            if c["spectator"] == true || !r["seats"].is_array() {
                changes["ready"] = json!(false)
            } else if let Some(me) = list(&r["seats"])
                .iter()
                .find(|x| x["client"] == c["client"])
            {
                changes["ready"] = json!(me["ready"] == true)
            }
        }
        keep(&mut changes, r, &["successor"]);
    }
    changes
}
fn initial(v: &Value) -> Value {
    let s = &v["initial"];
    if s["protocol"] != "engine-local-v1" || s["handshake"]["tickRate"] != 60 {
        return error("Unsupported peer protocol");
    }
    let projected = s["mode"] == "projected" || s["handshake"]["mode"] == "projected";
    let binary = v["binary"].as_bool().unwrap_or(projected);
    let role = nonempty(
        s,
        "role",
        json!(if s["seat"].is_null() {
            "spectator"
        } else {
            "player"
        }),
    );
    let mut fields = json!({"mode":if projected{"projected"}else{"lockstep"},"role":role,"spectator":role=="spectator",
        "name":nonempty(s,"name",s["client"].clone()),"seat":s["seat"],"sequence":s["next"],"shard":s["shard"]});
    keep(
        &mut fields,
        s,
        &[
            "handshake",
            "client",
            "slot",
            "generation",
            "network",
            "maxPrediction",
        ],
    );
    json!({"binary":binary,"fields":fields,"local":or(&s["next"],json!(1)),"predict":projected&&role!="spectator",
        "owned":or(&v["owner"],s["slot"]["entities"][0].clone()),"again":binary&&v["requested"]!=true})
}
fn intent(v: &Value) -> Value {
    let c = &v["context"];
    let observer = c["spectator"] == true;
    let reserved = c["disconnected"] == true;
    let authorize = c["authorize"] == true;
    let action = text(v, "method");
    match action {
        "disconnect" if observer => return error("Spectators cannot reserve a player seat."),
        "disconnect" if reserved => return error("The seat is already reserved."),
        "rejoin" if observer => return error("Spectators cannot renew a player seat."),
        "rejoin" if !reserved => return error("The seat is still connected."),
        "rejoin" if !authorize => return error("This transport cannot renew a seat."),
        "ready" if observer => return error("Spectators cannot mark ready."),
        "ready" | "sync" if reserved => return error("Reconnect this seat first."),
        "leave_spectator" if !observer => {
            return error("Only spectators can leave spectator mode.");
        }
        "lobby_claim" if !observer => return error("Already seated as a player."),
        "lobby_claim" if !authorize => return error("This transport cannot promote a spectator."),
        _ => {}
    }
    let mut request = json!({"op":action});
    match action {
        "rejoin" => {
            request["handshake"] = c["handshake"].clone();
            keep(&mut request, v, &["attempt"]);
        }
        "lobby_claim" => {
            request["handshake"] = c["handshake"].clone();
            if !text(c, "name").is_empty() {
                request["name"] = c["name"].clone();
            }
            name_and_seat(&mut request, v);
        }
        "ready" => keep(&mut request, v, &["ready"]),
        _ => {}
    }
    request
}
fn moved(v: &Value) -> Value {
    let a = &v["accepted"];
    let target = &v["target"];
    let c = &v["context"];
    if a["accepted"] != true || text(a, "invitation").is_empty() {
        return error("Destination shard rejected handoff");
    }
    let base = number(target, "nextSeq").max(number(a, "nextSeq"));
    let mut fields = json!({"shard":or(&a["shard"],target["shard"].clone()),"sequence":base});
    keep(&mut fields, a, &["seat", "generation"]);
    if !text(a, "network").is_empty() {
        fields["network"] = a["network"].clone();
    }
    if let Some(n) = a["ackSeq"].as_u64().filter(|n| *n <= 9007199254740991) {
        fields["ack"] = json!(n.max(number(c, "ack")));
    }
    json!({"fields":fields,"local":base.max(number(c,"local")),"invitation":a["invitation"]})
}
fn pending(v: &Value) -> Value {
    let from = number(v, "next");
    let rows = list(&v["pending"])
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let seq = p["sequence"].as_u64()?;
            (seq >= from).then_some(i)
        })
        .collect::<Vec<_>>();
    json!(rows)
}
fn handoff(v: &Value) -> Value {
    let context = &v["context"];
    let target = &v["target"];
    let next = number(target, "nextSeq");
    let mut replay = list(&v["pending"])
        .iter()
        .filter(|p| p["sequence"].as_u64().is_some_and(|n| n >= next))
        .cloned()
        .collect::<Vec<_>>();
    if replay.is_empty() {
        replay = list(&v["predicted"]).to_vec();
    }
    let action = if controls(context) {
        "input"
    } else {
        "command"
    };
    for p in &mut replay {
        let mut out = json!({"op":"input"});
        keep(&mut out, p, &["condition", action]);
        if action == "input" && out[action].is_null() {
            out[action] = json!({});
        }
        *p = out;
    }
    let request = json!({"op":"handoff_accept","handoffToken":target["handoffToken"],"handshake":context["handshake"],"attempt":v["attempt"]});
    json!({"request":request,"replay":replay})
}
fn cursor(v: &Value) -> Value {
    let mut msg = json!({"op":"sync","handshake":v["handshake"]});
    if v["binary"] == true {
        msg["binaryDelta"] = json!(true);
    }
    if v["full"] != true {
        msg["after"] = v["tick"].clone();
        msg["digest"] = v["digest"].clone();
    }
    msg
}
fn describe(v: &Value) -> Value {
    let mut fields = json!({});
    keep(&mut fields, &v["game"], &["name", "description", "id"]);
    keep(&mut fields, &v["game"]["play"], &["audio", "controls"]);
    let mut cameras = Vec::new();
    for actor in list(&v["entities"]) {
        let id = text(actor, "id");
        if v["ids"].is_array() && !list(&v["ids"]).iter().any(|x| x == id) {
            continue;
        }
        let comp = &actor["components"];
        if comp["Camera"].is_null() {
            continue;
        }
        let mut row = json!({"eye":comp["Transform"]["translation"]});
        keep(&mut row, &comp["Camera"], &["target", "fov"]);
        cameras.push(json!([id, row]));
    }
    fields["cameras"] = Value::Array(cameras);
    fields
}

pub(super) fn query(v: &Value) -> Value {
    let c = &v["context"];
    let s = &v["info"];
    match text(v, "op") {
        "lobby" => lobby(v),
        "roster" => roster(v),
        "intent" => intent(v),
        "initial" => initial(v),
        "cursor" => cursor(v),
        "moved" => moved(v),
        "handoff" => handoff(v),
        "pending" => pending(v),
        "description" => describe(v),
        "connect" => {
            let binary = v["binary"] == true || v["handshake"]["mode"] == "projected";
            let timeout = v["timeout"]
                .as_f64()
                .filter(|n| *n > 0.)
                .unwrap_or(150000.)
                .min(600000.);
            let mut hello = json!({"op":"sync","handshake":v["handshake"]});
            if binary {
                hello["binaryDelta"] = json!(true);
            }
            json!({"request":hello,"binary":binary,"timeout":timeout,"socket":v["transport"]=="ws"||!text(v,"url").is_empty()})
        }
        "push" => {
            let action = match text(s, "kind") {
                "migrate" if s["network"] == c["network"] && c["redirect"] == true => "migrate",
                "handoff" if c["redirect"] == true && c["handoff"] != true => "handoff",
                "migrate" | "handoff" => "ignore",
                "hotpatch" => "patch",
                "hotpatch_rollback" => "rollback",
                _ if c["disconnected"] == true => "ignore",
                _ => "apply",
            };
            json!(action)
        }
        "renew" => {
            if s["client"] != c["client"]
                || s["seat"] != c["seat"]
                || number(s, "generation") != number(c, "generation") + 1
            {
                error("The host did not restore the original seat.")
            } else {
                json!({"generation":s["generation"],"invitation":s["invitation"]})
            }
        }
        "claim" => {
            let mut fields = json!({"role":"player","spectator":false,"ready":false,"name":nonempty(s,"name",s["client"].clone())});
            keep(&mut fields, s, &["client", "seat", "generation"]);
            fields
        }
        "seat" => {
            let mut fields = json!({"sequence":s["next"]});
            keep(
                &mut fields,
                s,
                &["slot", "ownership", "status", "maxPrediction", "ack"],
            );
            fields
        }
        "retry" => {
            let movable = v["successor"] == true && v["redirect"] == true && v["migrating"] != true;
            let action = if v["closed"] == true || v["retryable"] != true {
                "fail"
            } else if number(v, "turn") == 0 {
                "retry"
            } else if movable {
                "migrate"
            } else {
                "fail"
            };
            json!(action)
        }
        "down" => json!(
            v["closed"] != true
                && v["reserved"] != true
                && v["migrating"] != true
                && v["successor"] == true
        ),
        "migrated" => {
            let action = if c["disconnected"] == true {
                "reserved"
            } else {
                match text(&v["message"], "op") {
                    "sync" => "sync",
                    "input" => "input",
                    "" => "empty",
                    _ => "resend",
                }
            };
            json!({"action":action,"retry":c["disconnected"]==true&&!v["message"].is_null()})
        }
        "resent" => {
            let a = &v["accepted"];
            let attempt = number(v, "sequence");
            if v["strict"] == true
                && (a["sequence"] != attempt
                    || a["requestedTick"]
                        .as_u64()
                        .is_none_or(|n| n > 9007199254740991))
            {
                return error("Invalid proposal receipt");
            }
            let seq = a["sequence"].as_u64().unwrap_or(attempt).max(attempt) + 1;
            let requested = a["requestedTick"]
                .as_u64()
                .filter(|n| *n <= 9007199254740991)
                .unwrap_or(0);
            json!({"sequence":seq,"local":number(c,"local").max(seq),"requested":number(c,"requested").max(requested)})
        }
        "resend" => {
            let mut row = json!({"op":"input","sequence":c["sequence"]});
            keep(
                &mut row,
                &v["proposal"],
                &["condition", if controls(c) { "input" } else { "command" }],
            );
            keep(&mut row, v, &["tick"]);
            row
        }
        _ => error("Unknown multiplayer room operation"),
    }
}
