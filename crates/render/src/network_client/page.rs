//! Multiplayer screen state, cadence and session action filtering. Browser
//! code applies the returned changes to DOM nodes, physical devices and IO.
use super::session::{list, number, or, text};
use serde_json::{Value, json};
fn error(msg: &str) -> Value {
    json!({"error":msg})
}
fn n(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_default()
}
fn running(v: &Value) -> bool {
    matches!(text(v, "clock"), "queued" | "running")
}
fn screen(v: &Value) -> Value {
    let w = n(v, "width").max(64.);
    let h = n(v, "height").max(64.);
    let ratio = n(v, "ratio");
    let ratio = if ratio > 0. { ratio } else { 1. }
        .min(2.)
        .min(16384. / w)
        .min(16384. / h);
    let width = (w * ratio).round().max(64.) as u64;
    let height = (h * ratio).round().max(64.) as u64;
    json!({"size":{"width":width,"height":height,"resolveWidth":width,"resolveHeight":height,"scale":1},
        "viewport":{"size":[w,h],"pixelRatio":ratio.max(0.25),"safeArea":v["safeArea"]}})
}
fn clock(c: &Value) -> String {
    if c["loading"] == true {
        return "Loading scene".into();
    }
    if c["status"] == "degraded" {
        return "Catching up".into();
    }
    if c["ended"] == true {
        return "Game complete".into();
    }
    let base = match text(c, "clock") {
        "queued" | "running" => "Playing",
        "expired" => "Clock expired",
        "paused" => "Host paused",
        _ if number(c, "tick") == 0 => {
            if c["dedicated"] == true {
                "Waiting for players"
            } else {
                "Waiting for host"
            }
        }
        _ => "Connected",
    };
    if c["spectator"] == true {
        format!("Spectating · {base}")
    } else {
        base.into()
    }
}
fn cadence(c: &Value, v: &Value) -> Value {
    let live = running(c) || number(c, "pending") > 0;
    let push = c["push"] == true;
    let active = c["phase"] == "playing";
    let now = n(v, "now");
    let old = n(v, "last");
    let dt = if old > 0. {
        ((now - old) / 1000.).min(0.1)
    } else {
        1. / 60.
    };
    let mut out = json!({"frame":active,"sample":active&&c["spectator"]!=true,"sync":active&&v["syncing"]!=true,
        "ping":push&&now-n(v,"ping")>=2000.,"initial":if push{300}else{0},
        "interval":if push{300}else if live{28}else{76},"result":c["ended"]==true});
    if c["mode"] == "projected" {
        out["smoothing"] = json!(dt);
    }
    if c["spectator"] != true {
        if live {
            out["predict"] = json!(number(c, "serverTick") + 2);
        } else if c["tick"] == c["serverTick"] {
            out["align"] = json!(true);
        }
    }
    out
}
fn page_status(v: &Value, c: &Value) -> Value {
    let roster = &v["roster"];
    let has = roster["seats"].is_array();

    let observer = c["spectator"] == true;
    let ready = c["ended"] != true && !observer;
    let names = list(&v["ids"]);
    let spectators = list(&roster["spectators"]).len() as u64;
    let max = number(roster, "maxSpectators");
    let label = if observer {
        "Spectator".into()
    } else {
        let seat = number(c, "seat");
        let explicit = text(&roster["seats"][seat as usize], "label");
        if explicit.is_empty() {
            format!("Seat {}", seat + 1)
        } else {
            explicit.to_owned()
        }
    };
    let mut lobby = if c["ended"] == true {
        "Game complete".into()
    } else if running(c) {
        format!("In progress · Tick {}", number(c, "tick"))
    } else if number(c, "tick") > 0 {
        format!("Tick {}", number(c, "tick"))
    } else {
        "Waiting in lobby".into()
    };
    if let Some(code) = v["code"].as_str() {
        lobby.push_str(" · ");
        lobby.push_str(code)
    }
    if roster["dedicated"] == true {
        lobby.push_str(" · Dedicated server")
    }
    json!({"label":label,"clock":clock(c),"lag":c["status"]=="degraded","roster":has,
        "ready":ready,"quick":ready&&!running(c),"showCameras":names.len()>1,"camera":observer&&names.len()>1,
        "spectators":spectators,"watch":max>0,"full":spectators>=max,"lobby":lobby,
        "claim":observer,"poll":c["phase"]=="lobby"&&c["push"]!=true,"interval":1200})
}
fn phase(v: &Value, c: &Value) -> Value {
    let phase = text(c, "phase");
    let mode = if v["mode"] == "lobby" {
        "lobby"
    } else {
        "invite"
    };
    let join = phase == "join";
    let session = phase == "playing";
    let present = v["peer"] == true;
    let reserved = phase == "reserved";
    let error = phase == "error";
    let retry = if !reserved && !error {
        "ignore"
    } else if !present || v["view"] != true {
        "reload"
    } else if v["failed"] == "leaving" {
        "leave"
    } else if c["disconnected"] == true {
        "reconnect"
    } else {
        "sync"
    };
    json!({"mode":mode,"show":session,"tabs":join&&v["available"]==true,"invite":join&&mode=="invite","lobby":join&&mode=="lobby",
        "panel":phase=="lobby","join":join&&v["manifest"]==true,"reconnect":reserved,"retry":error,
        "another":present&&(reserved||error),"recover":retry,"role":if c["spectator"]==true{"spectator"}else{"player"},
        "fail":!matches!(phase,"error"|"reserved"|"leaving"|"closed"),
        "ready":session&&present&&c["spectator"]!=true,"claim":session&&c["spectator"]==true,
        "clear":c["spectator"]!=true&&c["controller"]==true&&c["ended"]!=true})
}
fn sanitize(message: &str) -> Value {
    let mut chars = message.chars().peekable();
    let mut out = String::new();
    let mut units = 0;
    while let Some(c) = chars.next() {
        if units == 360 {
            break;
        }
        if c == 'p' || c == 's' {
            let start = chars.clone().take(36).collect::<String>();
            if start.len() == 36
                && start.is_ascii()
                && ((c == 'p' && start.starts_with("eer_"))
                    || (c == 's' && start.starts_with("pec_")))
                && super::link::hex(&start[4..], 32)
            {
                let _ = chars.nth(35);
                let taken = (360 - units).min(12);
                out.push_str(&"[invitation]"[..taken]);
                units += taken;
                continue;
            }
        }
        units += c.len_utf16();
        if units > 360 {
            out.push('�');
            break;
        }
        out.push(c);
    }
    json!(out)
}
fn camera(v: &Value) -> Value {
    let ids = list(&v["ids"]);
    let selected = match text(v, "method") {
        "cycle" => {
            if ids.len() < 2 {
                return Value::Null;
            }
            let i = ids
                .iter()
                .position(|id| id == &v["current"])
                .map_or(0, |n| (n + 1) % ids.len());
            ids[i].clone()
        }
        "select" => {
            if !ids.contains(&v["id"]) {
                return Value::Null;
            }
            v["id"].clone()
        }
        _ => {
            if text(v, "default").is_empty() {
                ids.first().cloned().unwrap_or(json!(""))
            } else {
                v["default"].clone()
            }
        }
    };
    json!({"id":selected,"cut":true})
}
fn vector(v: &Value) -> Option<[f64; 3]> {
    if list(v).len() != 3 {
        return None;
    }
    Some([v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?])
}
fn valid_lens(v: &Value) -> bool {
    let (Some(a), Some(b)) = (vector(&v["eye"]), vector(&v["target"])) else {
        return false;
    };
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>() >= 1e-8
        && (5.0..=155.0).contains(&n(v, "fov"))
}
fn command(v: &Value) -> Value {
    let cmd = text(v, "name");
    let d = &v["data"];
    match cmd {
        "resume" => json!({"action":"resume"}),
        "pause" | "menu" | "start" | "restart" => json!({"action":"menu"}),
        "axis" => json!({"action":"ignore"}),
        "sound" => json!({"action":"sound"}),
        "camera" => {
            let id = text(d, "id");
            let fallback = text(v, "default");
            let lens = if id.is_empty() {
                &d["lens"]
            } else {
                &v["cameras"][id]
            };
            if !lens.is_null() && !valid_lens(lens) {
                return json!({"action":"invalid","reason":"The camera definition is incomplete."});
            }
            json!({"action":"camera","id":if id.is_empty(){fallback}else{id},"lens":or(lens,v["cameras"][fallback].clone()),"cut":d["cut"]==true})
        }
        "audio" | "settings" => {
            let mut fields = json!({});
            let current = &v[cmd];
            if let Some(data) = d.as_object() {
                for (k, value) in data {
                    if cmd == "settings"
                        && !matches!(
                            k.as_str(),
                            "scale" | "textScale" | "reducedMotion" | "theme" | "locale"
                        )
                    {
                        continue;
                    }
                    let old = &current[k];
                    if old.is_number() && value.is_number()
                        || old.is_boolean() && value.is_boolean()
                        || old.is_string() && value.is_string()
                    {
                        fields[k] = value.clone()
                    }
                }
            }
            json!({"action":cmd,"fields":fields})
        }
        _ => json!({"action":"unavailable","reason":"The host manages this action."}),
    }
}
fn menu(v: &Value, c: &Value) -> Value {
    if let Some(node) = v["node"].as_str() {
        if v["item"]["interactive"] == true && v["item"]["disabled"] != true {
            return json!({"events":[{"type":"activate","node":node,"source":"accessibility"}]});
        }
        if n(v, "now") >= n(v, "until") {
            return error(&format!("The game menu could not activate {node}."));
        }
        return json!({"wait":true});
    }
    if let Some(packet) = v.get("packet") {
        if let Some(failure) = list(&packet["errors"]).first() {
            return json!({"error":failure});
        }
        let calls = list(&packet["commands"])
            .iter()
            .filter(|x| x["kind"] == "platform" && x["name"] == "camera")
            .collect::<Vec<_>>();
        return json!({"cameras":calls});
    }
    let nodes = if c["spectator"] == true {
        &[][..]
    } else {
        list(&v["nodes"])
    };
    json!({"nodes":nodes,"timeout":1800})
}
fn transport(v: &Value) -> Value {
    let info = &v["info"];
    for k in ["override", "active", "address", "lobby"] {
        let raw = text(v, k);
        if !raw.is_empty() {
            let url = raw.trim();
            if !url.is_empty() {
                return json!({"transport":"ws","wsUrl":url});
            }
            break;
        }
    }
    if info["transport"] == "ws" {
        let path = text(info, "wsPath");
        let mut out = json!({"transport":"ws","wsUrl":if path.is_empty(){"./ws"}else{path}});
        if let Some(d) = info.get("datagram") {
            out["datagram"] = d.clone();
        }
        return out;
    }
    json!({})
}
fn boot(v: &Value) -> Value {
    if v["supported"] != true {
        return error("Use a browser with WebGPU in a secure context (localhost or HTTPS).");
    }
    if v["kind"] != "local-network-game" || v["schema"] != 1 {
        return error("Unsupported local game package.");
    }
    let address = if text(v, "ws").is_empty() {
        text(v, "relay")
    } else {
        text(v, "ws")
    };
    let name = if text(v, "name").is_empty() {
        text(v, "saved")
    } else {
        text(v, "name")
    };
    let code = text(v, "code").trim();
    let open = if !code.is_empty() {
        "join"
    } else if v["lobby"] == true {
        "lobby"
    } else {
        "invite"
    };
    json!({"address":address,"code":code,"name":name.trim(),"remote":!address.is_empty()||v["transport"]=="ws","open":open})
}
fn keyboard(v: &Value, c: &Value) -> Value {
    if c["phase"] != "playing" {
        return Value::Null;
    }
    let action = match text(v, "code") {
        "F2" => {
            if v["dialog"] == true {
                "resume"
            } else {
                "menu"
            }
        }
        "BracketLeft" | "BracketRight" if c["spectator"] == true && v["dialog"] != true => "cycle",
        _ => return Value::Null,
    };
    json!(if v["repeat"] == true {
        "ignore"
    } else {
        action
    })
}
pub(super) fn query(v: &Value) -> Value {
    let c = &v["context"];
    match text(v, "op") {
        "size" => screen(v),
        "clock" => json!(clock(c)),
        "status" => page_status(v, c),
        "phase" => phase(v, c),
        "message" => sanitize(text(v, "text")),
        "cadence" => cadence(c, v),
        "camera" => camera(v),
        "command" => command(v),
        "menu" => menu(v, c),
        "transport" => transport(v),
        "boot" => boot(v),
        "keyboard" => keyboard(v, c),
        "settings" => {
            json!({"locale":"","theme":"","scale":1,"textScale":1,"variables":{},"reducedMotion":v["reduced"]==true})
        }
        "model" => {
            json!({"display":{"profile":"compact","scale":1,"frameLimit":"auto","targetHz":60},"hasSave":false,
            "otherSaves":[],"persistence":{"mode":"network"},"caption":""})
        }
        "limits" => json!({"errors":24,"share":1600,"storage":"pe_player_name"}),
        _ => error("Unknown multiplayer screen operation"),
    }
}
