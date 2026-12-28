//! Packet routing, transport eligibility and retry windows. Targets return
//! ordinary values so the adapter only needs URL, socket and timer bindings.
use super::session::{number, text};
use serde_json::{Value, json};
use world::network_view::envelope;

pub(super) fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
pub(super) fn allowed_media(name: &str) -> bool {
    if matches!(name, "interface.pui" | "levels.json") {
        return true;
    }
    let path = if let Some(rest) = name.strip_prefix("levels/") {
        let Some((id, path)) = rest.split_once('/') else {
            return false;
        };
        if !hex(id, 20) {
            return false;
        }
        path
    } else {
        name
    };
    if matches!(path, "world.sky" | "background.sky" | "scenery.json") {
        return true;
    }
    let Some((dir, file)) = path.split_once('/') else {
        return false;
    };
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    matches!(dir, "scenery" | "materials" | "actors")
        && matches!(ext, "mesh" | "mat" | "act")
        && !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}
fn bytes(v: &Value) -> Option<Vec<u8>> {
    v.as_array()?
        .iter()
        .map(|n| u8::try_from(n.as_u64()?).ok())
        .collect()
}
fn pins(v: &Value) -> Option<Value> {
    let url = text(v, "url");
    if !url.starts_with("https://") || url.encode_utf16().count() > 512 {
        return None;
    }
    if let Some(h) = v["pins"].as_array().filter(|p| (1..=4).contains(&p.len())) {
        let valid = h.iter().all(|p| {
            p["algorithm"] == "sha-256" && bytes(&p["value"]).is_some_and(|b| b.len() == 32)
        });
        if valid {
            return Some(json!(h));
        }
    }
    let hashes = v["certificateHashes"]
        .as_array()
        .filter(|p| (1..=4).contains(&p.len()))?;
    let mut pins = Vec::new();
    for row in hashes {
        pins.push(json!({"algorithm":"sha-256","value":envelope::certificate(row.as_str()?)?}));
    }
    Some(Value::Array(pins))
}
fn target(v: &Value) -> Value {
    let Some(url) = v["wsUrl"]
        .as_str()
        .filter(|s| s.encode_utf16().count() <= 512)
    else {
        return Value::Null;
    };
    let mut row = json!({"url":text(v,"url"),"wsUrl":url});
    if v["handoff"] == true {
        if text(v, "shard").is_empty() || !text(v, "handoffToken").starts_with("shd1_") {
            return Value::Null;
        }
        for k in ["shard", "handoffToken", "sourceShard", "entity"] {
            row[k] = json!(v[k].as_str());
        }
        for (k, min) in [("handoffTick", i64::MIN), ("nextSeq", 1), ("ackSeq", 0)] {
            let n = v[k]
                .as_i64()
                .filter(|n| n.unsigned_abs() <= 9007199254740991 && *n >= min);
            row[k] = json!(n.unwrap_or(min.max(0)));
        }
        row["digest"] = json!(text(v, "digest"));
    }
    row
}
fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_default()
}
fn rtt(v: &Value, base: f64) -> f64 {
    ((num(v, "now") - base) * 10.).round().max(0.) / 10.
}
fn wait(ms: f64) -> f64 {
    (ms * 3.).clamp(80., 400.)
}
fn retry(message: &str) -> Value {
    json!({"error":message,"retryable":true})
}
fn failure(status: u64, body: &Value, busy: &str) -> Value {
    if status == 503 {
        return retry(busy);
    }
    let msg = text(body, "message");
    let mut err = json!({"status":status,"error":if msg.is_empty(){"Peer disconnected or invitation expired"}else{msg}});
    if !body["roster"].is_null() {
        err["roster"] = body["roster"].clone();
    }
    err
}
fn incoming(v: &Value) -> Value {
    let frame = &v["frame"];
    let dg = v["datagram"] == true;
    match text(frame, "type") {
        "hello" if dg => json!({"action":"hello","bound":frame["ok"]==true}),
        "push" if !frame["body"].is_null() => {
            let roster = frame["body"]["kind"] == "roster";
            json!({"action":if roster{"roster"}else{"push"}})
        }
        "pong" if dg => json!({"action":"rtt","ms":frame["t"].as_f64().map(|t|rtt(v,t))}),
        "pong" => json!({"action":"pong","token":frame["t"]}),
        "res" => {
            let status = number(frame, "status");
            let mut result = if (200..300).contains(&status) {
                json!({"accepted":true})
            } else {
                failure(status, &frame["body"], "Host reply queue busy")
            };
            result["action"] = json!("reply");
            result["id"] = frame["id"].clone();
            result
        }
        _ => json!({"action":"ignore"}),
    }
}
fn frame(v: &Value) -> Value {
    let size = number(v, "size") as usize;
    let Some(prefix) = bytes(&v["prefix"]) else {
        return Value::Null;
    };
    if prefix
        .first()
        .is_some_and(|b| super::pe_net_binary((*b).into(), size as u32))
    {
        return json!({"action":"binary"});
    }
    if v["datagram"] == true {
        return json!({"action":"message"});
    }
    let Some((id, status, offset)) = envelope::media_header(&prefix, size) else {
        return Value::Null;
    };
    let mut out = match status {
        200 => json!({"offset":offset}),
        503 => retry("Host media queue busy"),
        _ => json!({"error":"Presentation unavailable for this invitation"}),
    };
    out["action"] = json!("media");
    out["id"] = json!(id);
    out
}
fn reach(v: &Value) -> Value {
    let active = v["stopped"] != true && num(v, "now") < num(v, "until") && v["retryable"] != false;
    let pinned = v["pinned"] == true;
    let next = pinned || number(v, "turn").is_multiple_of(2);
    if !active {
        return json!({"stop":true,"restore":!pinned&&v["stopped"]!=true&&v["url"]!=v["home"]});
    }
    let url = &v[if next { "target" } else { "home" }];
    let dg = &v[if next { "alternate" } else { "primary" }];
    json!({"next":next,"redirect":url!=&v["url"]||dg!=&v["datagram"],"moved":url!=&v["home"],"delay":400})
}
fn packet(v: &Value) -> Value {
    let id = &v["id"];
    let key = &v["invitation"];
    let m = &v["message"];
    let mut packet = json!({});
    let wire = match text(v, "kind") {
        "media" => json!({"type":"media","id":id,"invitation":key,"path":v["path"]}),
        "ping" => json!({"type":"ping","t":id}),
        "hello" => json!({"type":"hello","invitation":key}),
        "disable" => json!({"type":"datagrams","on":false,"invitation":key}),
        "heartbeat" => {
            if num(v, "now") - num(v, "heard") > 3500. {
                return json!({"drop":true});
            }
            json!({"type":"ping","t":(num(v,"now")*10.).round()/10.})
        }
        _ => {
            if v["ready"] == true && m["op"] == "input" {
                let ms = v["fast"]
                    .as_f64()
                    .or_else(|| v["rtt"].as_f64())
                    .unwrap_or(40.);
                packet["fallback"] = json!(wait(ms));
            }
            json!({"type":"req","id":id,"invitation":key,"message":m})
        }
    };
    packet["wire"] = json!(wire.to_string());
    packet
}
pub(super) fn query(v: &Value) -> Value {
    match text(v, "op") {
        "timers" => {
            json!({"connect":10000,"load":20000,"media":25000,"ping":5000,"bind":5000,"hello":300,"attempts":6,
            "pause":150,"heartbeat":1000,"cooldown":15000,"migration":150000,"prefix":envelope::HEADER_BYTES})
        }
        "invitation" => {
            let key = text(v, "key");
            if !key
                .split_once('_')
                .is_some_and(|(kind, hash)| matches!(kind, "peer" | "spec") && hex(hash, 32))
            {
                return json!({"error":"Enter the private invitation from your host."});
            }
            json!({"key":key,"rebind":v["ready"]==true&&!text(v,"last").is_empty()&&v["last"]!=key})
        }
        "path" => {
            let name = text(v, "name");
            if v["media"] == true {
                if allowed_media(name) {
                    json!({"path":format!("media/{name}")})
                } else {
                    json!({"error":"Unknown renderer asset"})
                }
            } else if matches!(
                name,
                "world.json" | "orders.psbc" | "navigation.tiles" | "player_bg.wasm"
            ) {
                json!({"path":name})
            } else {
                json!({"error":format!("Unknown sealed simulation file {name}")})
            }
        }
        "socket" => {
            let proto = match text(v, "protocol") {
                "ws:" | "http:" => "ws:",
                "https:" | "wss:" => "wss:",
                _ => "",
            };
            if proto.is_empty() || v["credentials"] == true {
                json!({"error":"Enter a valid ws:// or wss:// host URL."})
            } else {
                json!({"protocol":proto})
            }
        }
        "target" => target(v),
        "pins" => pins(v).unwrap_or(Value::Null),
        "reach" => reach(v),
        "packet" => packet(v),
        "rtt" => json!(rtt(v, num(v, "start"))),
        "reply" => {
            let mut plan = incoming(v);
            let kind = text(&v["frame"], "type");
            if matches!(kind, "res" | "push") {
                plan["account"] = json!(true);
            }
            if kind == "push" {
                plan["push"] = json!(true);
            }
            plan
        }
        "frame" => frame(v),
        "http" => failure(number(v, "status"), &v["body"], "Local reply queue busy"),
        "start" => json!(
            v["supported"] == true
                && v["closed"] != true
                && v["offered"] == true
                && v["authorized"] == true
                && v["active"] != true
                && num(v, "now") >= num(v, "retry")
        ),
        _ => json!({"error":"Unknown multiplayer transport operation"}),
    }
}
