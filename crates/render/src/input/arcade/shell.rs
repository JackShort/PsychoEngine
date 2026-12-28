//! Menu, camera and frame decisions for a single-seat game. Browser events
//! carry platform measurements. The game and this controller own all timing.
use super::{array, key_name, number, pointer_name, text};
use serde_json::{Value, json};
const SLOTS: [(&str, &str); 5] = [
    ("manual", "Saved game"),
    ("auto", "Autosave"),
    ("last", "Last run"),
    ("recovery", "Recovery"),
    ("imported", "Imported file"),
];
fn title<'a>(v: &'a Value, other: &'a str) -> &'a str {
    v.as_str().filter(|s| !s.is_empty()).unwrap_or(other)
}
fn quality(env: &Value, saved: &Value) -> &'static str {
    match text(saved) {
        "mobile" => "mobile",
        "compact" => "compact",
        "standard" => "standard",
        "high" => "high",
        "ultra" => "ultra",
        _ if env["phone"] == true => "mobile",
        _ if number(&env["width"]) < 740.
            || env["cores"].as_f64().is_some_and(|n| n <= 4.)
            || (number(&env["touch"]) > 0. && number(&env["height"]) < 680.) =>
        {
            "compact"
        }
        _ => "standard",
    }
}
fn viewport(env: &Value, saved: &Value) -> Value {
    let quality = quality(env, saved);
    let compact = matches!(quality, "mobile" | "compact");
    let (w, h) = (
        number(&env["width"]).max(1.),
        number(&env["height"]).max(1.),
    );
    let (long, short): (f64, f64) = if compact {
        (1280., 720.)
    } else {
        (16384., 16384.)
    };
    let ratio = env["dpr"]
        .as_f64()
        .unwrap_or(1.)
        .min(long / w.max(h))
        .min(short / w.min(h));
    let scale = if quality == "mobile" {
        0.7
    } else if compact {
        0.74
    } else {
        0.84
    };
    json!({"quality":quality,"compact":compact,"width":(w*ratio).round().max(1.),"height":(h*ratio).round().max(1.),"scale":scale,"w":w,"h":h})
}
fn boot(q: &Value) -> Value {
    let env = &q["env"];
    let defaults = json!({
        "quality":"auto","fovScale":1,"textSize":1,"contrast":false,"motion":env["motion"]==true,
        "sound":true,"captions":true,"volume":0.75,"ambient":0.74,"music":0.52,"effects":0.91,"dialogue":1,"ui":0.65,
        "deadzone":0.18,"sensitivity":1,"invertY":false,"pointerLock":false
    });
    let mut prefs = defaults.clone();
    if let Some(saved) = q["saved"].as_object() {
        for (key, value) in saved {
            let d = &defaults[key];
            if (value.is_number() && d.is_number())
                || (value.is_string() && d.is_string())
                || (value.is_boolean() && d.is_boolean())
            {
                prefs[key] = value.clone()
            }
        }
    }
    prefs["keys"] = json!({});
    let slots: Vec<_> = SLOTS
        .iter()
        .map(|(id, label)| json!({"id":id,"label":label,"stored":*id!="imported"}))
        .collect();
    json!({"defaults":defaults,"prefs":prefs,"slots":slots,"display":viewport(env,&prefs["quality"]),
        "levels":[["volume","Master"],["music","Music"],["ambient","Ambience"],["effects","Effects"],["dialogue","Dialogue"],["ui","Interface"]]})
}
fn menu_camera(q: &Value) -> Value {
    let id = text(&q["id"]);
    if id.is_empty() && q["camera"].is_object() {
        return q["camera"].clone();
    }
    let mut all = array(&q["landmarks"])
        .iter()
        .filter(|l| l["components"]["Camera"].is_object());
    let Some(cam) = all.clone().find(|l| l["id"] == id).or_else(|| all.next()) else {
        return Value::Null;
    };
    let c = &cam["components"];
    json!({"eye":c["Transform"]["translation"],"target":c["Camera"]["target"],"fov":c["Camera"]["fov"]})
}
fn frame(q: &Value) -> Value {
    let phase = text(&q["phase"]);
    let active = phase == "playing" || (phase == "replay" && q["paused"] != true);
    let menu = matches!(phase, "menu" | "loading");
    let fps = if active {
        if q["compact"] == true { 30. } else { 60. }
    } else if menu {
        30.
    } else {
        12.
    };
    let t = number(&q["now"]);
    let deadline = number(&q["deadline"]);
    let stamp = number(&q["stamp"]);
    if deadline != 0. && t < deadline - 0.65 {
        return Value::Null;
    }
    let interval = 1000. / fps;
    let next = if deadline == 0. || t - deadline > interval {
        t + interval
    } else {
        deadline + interval
    };
    let delta = if stamp == 0. { 0. } else { t - stamp };
    let until = if q["end"].is_number() {
        (number(&q["end"]) - number(&q["tick"])) / 60.
    } else {
        1.
    };
    let elapsed = if active {
        (delta * 0.001).min(0.2).min(until)
    } else {
        0.
    };
    let seconds = t * 0.001;
    let mut out = json!({"stamp":t,"deadline":next,"delta":if active&&delta>0.{delta}else{0.},"elapsed":elapsed,"speed":if active{1}else{0},"menu":menu,"time":seconds});
    let camera = &q["camera"];
    if menu && camera.is_object() {
        let eye = &camera["eye"];
        let drift = if q["motion"] == true {
            0.
        } else {
            number(&q["drift"]).clamp(0., 10.)
        };
        let x = number(&eye[0]) + (seconds * 0.21).sin() * drift;
        let mut fov = number(&camera["fov"]);
        if q["portrait"] == true {
            fov = (fov
                * q["portraitScale"]
                    .as_f64()
                    .filter(|s| *s != 0.)
                    .unwrap_or(1.25))
            .min(105.);
        }
        out["camera"] = json!({"eye":[x,eye[1],eye[2]],"target":camera["target"],"fov":fov})
    }
    out
}
fn keys(q: &Value) -> Value {
    let mut controls = vec![];
    for row in array(&q["bindings"]) {
        let names = array(&row["keys"]);
        let name = names
            .first()
            .map(|k| key_name(text(k)))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Assign".into());
        let mut other: Vec<_> = names
            .iter()
            .skip(1)
            .map(|k| key_name(text(k)))
            .filter(|s| !s.is_empty())
            .collect();
        let pointer = pointer_name(&row["mouse"]);
        if !pointer.is_empty() {
            other.push(pointer.to_string())
        }
        let pad = if let Some(axis) = row["axis"].as_f64() {
            if axis < 2. {
                "Left stick"
            } else {
                "Right stick"
            }
        } else {
            row["button"]
                .as_u64()
                .map(|i| text(&q["names"][i as usize]))
                .unwrap_or_default()
        };
        if !pad.is_empty() {
            other.push(pad.to_string())
        }
        let label = text(&row["label"]);
        controls.push(json!({"ref":row["ref"],"label":label,"name":name,"other":other.join(" · "),"access":format!("{label} · {name}"),
            "instruction":format!("Press a key, tap a modifier or hold it with a key or click for {label}.")}))
    }
    let mut lines = vec![];
    if let Some(tips) = q["tips"].as_str().filter(|s| !s.is_empty()) {
        lines.push(tips.to_string())
    }
    if q["look"] == true {
        lines.push("Drag to look around.".into())
    }
    lines.push(format!(
        "Escape or {} pauses the game.",
        text(&q["names"][9])
    ));
    json!({"controls":controls,"help":lines.join(" ")})
}

fn keyboard(q: &Value) -> Value {
    let system = q["ctrl"] == true || q["alt"] == true || q["meta"] == true;
    let repeat = q["repeat"] == true;
    if q["capture"] == true {
        return json!({"handled":true,"prevent":!system,"capture":!repeat});
    }
    if system {
        return json!({});
    }
    let key = text(&q["key"]);
    if key == "Escape" {
        return json!({"handled":true,"prevent":true,"back":!repeat});
    }
    if q["panel"] == true {
        return json!({"handled":true});
    }
    if q["editing"] != true
        && ((key == "Enter" && q["phase"] != "playing")
            || (key == "Space" && q["phase"] == "replay"))
    {
        return json!({"handled":true,"prevent":true,"accept":!repeat});
    }
    json!({})
}
fn navigate(q: &Value) -> Value {
    let phase = text(&q["phase"]);
    let saved = q["saved"] == true;
    let command = match text(&q["input"]) {
        "back" if q["capture"] == true => "cancel",
        "back" if q["panel"] == true => "close",
        "back" if q["opening"] == true => "leave",
        "back" if phase == "replay" => "menu",
        "back" if phase == "paused" => "resume",
        "back" if phase == "playing" => "pause",
        "accept" if q["panel"] == true => "",
        "accept" if phase == "paused" || (phase == "menu" && saved) => "resume",
        "accept" if matches!(phase, "menu" | "result") => "begin",
        "accept" if phase == "replay" => "playback",
        "recover" if matches!(phase, "playing" | "paused") => "paused",
        "recover" if phase == "replay" && q["replay"] == true => "replay",
        "recover" if phase == "result" => "result",
        "recover" => "menu",
        "pause" if phase == "replay" => "replayPause",
        "pause" if phase == "playing" => "pause",
        "resume" if phase == "paused" => "enter",
        "resume" if saved => "restore",
        "enter" if q["outcome"] == true => "result",
        "enter" if q["hidden"] == true => "pause",
        "enter" => "enter",
        _ => "",
    };
    json!(command)
}
fn phase(q: &Value) -> Value {
    let phase = text(&q["phase"]);
    let world = matches!(phase, "playing" | "replay");
    json!({"world":world,"tools":matches!(phase,"menu"|"paused"|"result"),"transport":phase=="replay",
        "playing":phase=="playing","close":phase!="recovering","clearStatus":q["previous"]!=phase})
}
fn cover(q: &Value) -> Value {
    let ui = &q["ui"];
    let labels = &ui["strings"];
    let localized = |k: &str, default: &str| labels[k].as_str().unwrap_or(default).to_string();
    let saved = q["saved"] == true;
    match text(&q["screen"]) {
        "menu" => {
            json!({"eyebrow":ui["eyebrow"],"heading":ui["title"],"body":if ui["description"].is_null(){&q["description"]}else{&ui["description"]},
            "actions":if saved{json!(["resume","begin"])}else{json!(["begin"])},
            "begin":title(&ui["start"],&localized("play","Play")),"resume":localized("continue","Continue"),"primary":!saved,
            "restart":super::flow::restart(text(&q["phase"]))})
        }
        "pause" => {
            json!({"eyebrow":q["name"],"heading":localized("paused","Paused"),"body":title(&ui["tips"],text(&q["description"])),
            "resume":localized("resume","Resume"),"actions":["resume","save","restart","home"],"focus":"resume","save":number(&q["tick"])>0.})
        }
        "result" => {
            let won = q["outcome"]["winner"] == 0;
            let heading = if won {
                title(&ui["win"], &localized("won", "Complete")).to_string()
            } else {
                title(&ui["lose"], &localized("lost", "Game over")).to_string()
            };
            let reason = text(&q["outcome"]["reason"]).replace('_', " ");
            json!({"eyebrow":q["name"],"heading":heading,"body":title(&q["result"],&reason),"begin":localized("again","Play again"),
                "primary":true,"actions":["begin","home"],"focus":"begin"})
        }
        _ => Value::Null,
    }
}
fn records(q: &Value) -> Value {
    let items = array(&q["items"]);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| number(&items[b]["date"]).total_cmp(&number(&items[a]["date"])));
    let foreign = array(&q["foreign"]);
    let mut earlier: Vec<usize> = (0..foreign.len()).collect();
    earlier.sort_by(|&a, &b| number(&foreign[b]["date"]).total_cmp(&number(&foreign[a]["date"])));
    let can_resume = |row: &Value| {
        !matches!(text(&row["slot"]), "last" | "imported")
            && row["ended"] != true
            && row["invalid"] != true
    };
    let mut found = Value::Null;
    let mut rows = vec![];
    for (index, item, other) in order
        .iter()
        .map(|&i| (i, &items[i], false))
        .chain(earlier.into_iter().map(|i| (i, &foreign[i], true)))
    {
        let slot = text(&item["slot"]);
        if found.is_null() && can_resume(item) {
            found = json!({"index":index,"foreign":other})
        }
        let label = SLOTS
            .iter()
            .find(|(k, _)| *k == slot)
            .map(|(_, l)| *l)
            .unwrap_or(slot);
        let invalid = item["invalid"] == true;
        let explanation = if invalid && (other || item["other"] == true) {
            "From another version of this game. It does not fit this one."
        } else if invalid {
            "Cannot restore this recording."
        } else if other {
            "From another version of this game."
        } else {
            ""
        };
        rows.push(json!({"index":index,"foreign":other,"slot":if other{"other"}else{slot},"label":label,"description":explanation,
            "resume":item["ended"]!=true&&!invalid,"replay":!other&&number(&item["ticks"])>0.&&!invalid}))
    }
    json!({"latest":order.first(),"resume":found,"rows":rows,"tell":q["told"]!=true&&!foreign.is_empty()&&q["phase"]=="menu"&&found.is_null()})
}
fn foreign(q: &Value) -> Value {
    let mut bits = text(&q["key"]).split('.');
    let (Some(from), Some(slot), None) = (bits.next(), bits.next(), bits.next()) else {
        return Value::Null;
    };
    if q["simulation"] == from
        || !SLOTS.iter().any(|(key, _)| *key == slot)
        || q["record"] != true
        || q["validDate"] != true
        || q["previous"]
            .as_f64()
            .is_some_and(|at| at >= number(&q["date"]))
    {
        return Value::Null;
    }
    json!({"from":from,"slot":slot})
}
// Mark precisely one recording for this build. Replacing the slot or
// opening it in a newer build gives it a fresh compatibility check.
const MAX_REFUSALS: usize = 64;
fn save_keys(q: &Value) -> Value {
    let family = format!("arcade.{}.", text(&q["game"]));
    json!({"family": family, "prefix":format!("{family}{}.",text(&q["simulation"])),
        "refused":format!("{family}refused"),
        "notice":"A saved game from another version is still here. See Saves & replays.","duration":8000})
}
fn refusal_history(q: &Value) -> &[Value] {
    if !q["build"].is_string() || q["history"]["build"] != q["build"] {
        return &[];
    }
    let all = array(&q["history"]["saves"]);
    &all[all.len().saturating_sub(MAX_REFUSALS)..]
}
fn refusal(q: &Value, simulation: &str, slot: &str) -> String {
    format!("{simulation}.{slot}.{}", text(&q["dateKey"]))
}
fn remember(q: &Value) -> Value {
    let from = q["from"].as_str().unwrap_or_else(|| text(&q["simulation"]));
    let mark = refusal(q, from, text(&q["slot"]));
    let prior = refusal_history(q);
    let mut kept: Vec<_> = prior[prior.len().saturating_sub(MAX_REFUSALS - 1)..]
        .iter()
        .filter_map(Value::as_str)
        .collect();
    kept.push(&mark);
    json!({"build":q["build"],"saves":kept})
}
fn catalog(q: &Value) -> Value {
    if q["record"] != true || q["validDate"] != true || q["known"] == true {
        return Value::Null;
    }
    let mut item = if q["foreign"] == true {
        let candidate = foreign(q);
        if candidate.is_null() {
            return Value::Null;
        }
        candidate
    } else {
        json!({"slot":q["slot"]})
    };
    let from = item["from"]
        .as_str()
        .unwrap_or_else(|| text(&q["simulation"]));
    let key = refusal(q, from, text(&item["slot"]));
    let blocked = refusal_history(q)
        .iter()
        .any(|v| v.as_str() == Some(key.as_str()));
    item["other"] = json!(blocked);
    item["invalid"] = json!(blocked);
    item
}

fn status(q: &Value) -> Value {
    let playing = q["phase"] == "playing";
    let active = playing || (q["phase"] == "replay" && q["paused"] != true);
    let sync = q["all"] == true;
    let update = q["busy"] != true && (playing || q["phase"] == "replay");
    let ended = playing && q["ended"] == true;
    json!({"jump":sync,"update":update,"sound":!sync&&active,"haptics":playing&&q["hidden"]!=true,"result":ended,
        "autosave":playing&&!ended&&number(&q["tick"])-number(&q["last"])>=1800.})
}
// Ignore unrelated replies and retire an input edge only when its own
// simulation step committed. Late frames still finish their host work.
fn receipt(q: &Value) -> Value {
    if q["sequence"] != q["expected"] {
        return Value::Null;
    }
    let current = q["run"] == q["owner"] && q["busy"] != true;
    let playing = q["phase"] == "playing";
    let commit = current
        && playing
        && q["input"] == true
        && number(&q["elapsed"]) > 0.
        && number(&q["tick"]) > number(&q["last"]);
    json!({"current":current,"release":commit&&q["neutral"]==true,"commit":commit&&q["neutral"]!=true,
           "trace":commit&&(q["changed"]==true||q["held"]==true),"first":current&&q["phase"]=="loading",
           "draw":current&&(playing||q["phase"]=="replay")})
}
fn controller(q: &Value) -> Value {
    let command = text(&q["menu"]);
    let cycle = number(&q["cycle"]);
    let adjust = number(&q["adjust"]);
    let action = if command == "activate" {
        if q["interactive"] == true {
            "click"
        } else {
            "accept"
        }
    } else if !command.is_empty() {
        command
    } else if cycle != 0. {
        "cycle"
    } else if adjust == 0. {
        ""
    } else if q["range"] == true {
        if adjust < 0. { "lower" } else { "raise" }
    } else if q["select"] == true {
        "select"
    } else {
        "cycle"
    };
    json!({"action":action,"direction":if cycle!=0.{cycle}else{adjust}})
}

pub(super) fn request(q: &Value) -> Value {
    match text(&q["request"]) {
        "boot" => boot(q),
        "viewport" => viewport(&q["env"], &q["quality"]),
        "camera" => menu_camera(q),
        "frame" => frame(q),
        "keys" => keys(q),
        "keyboard" => keyboard(q),
        "navigate" => navigate(q),
        "phase" => phase(q),
        "screen" => cover(q),
        "records" => records(q),
        "foreign" => foreign(q),
        "saveKeys" => save_keys(q),
        "remember" => remember(q),
        "catalog" => catalog(q),
        "status" => status(q),
        "receipt" => receipt(q),
        "controller" => controller(q),
        "seeked" => json!(if q["id"] != q["pending"] {
            ""
        } else if q["desired"] != q["tick"] {
            "again"
        } else {
            "play"
        }),
        "return" => json!(if q["phase"] == "paused" {
            "paused"
        } else {
            "menu"
        }),
        "record" => json!(
            q["simulation"] == q["expected"]
                && q["ticks"]
                    .as_f64()
                    .is_some_and(|n| n >= 0. && n.fract() == 0.)
        ),
        "saved" => {
            json!({"removeAuto":q["slot"]=="last" && q["saved"]==true && number(&q["auto"])<=number(&q["date"]),
            "notice":if q["slot"]!="manual"{""}else if q["saved"]==true{"Game saved"}else{"Storage unavailable. Download the save before leaving."}})
        }
        "readSlot" => json!(
            q["fallback"] == true
                && (q["persistent"] != true || number(&q["date"]) > number(&q["previous"]))
        ),
        "file" => json!(number(&q["size"]) <= 128. * 1024. * 1024.),
        "turnBack" => {
            json!(
                q["opening"] == true
                    && super::flow::can_leave(q["pointer"] == true, number(&q["since"]))
            )
        }
        "start" => {
            if q["ready"] != true || q["busy"] == true {
                Value::Null
            } else {
                let saved = q["item"] == true;
                let watch = q["watch"] == true;
                json!({"heading":super::flow::heading(saved,watch),"lock":!watch,"restore":saved})
            }
        }
        "seek" => json!(super::flow::target(number(&q["tick"]), number(&q["end"]))),
        "time" => super::flow::time(number(&q["tick"]), number(&q["end"])),
        "playback" => super::flow::playback(q["paused"] == true),
        "settings" => {
            json!({"font":16.*number(&q["size"]),"motion":if q["motion"]==true{"reduced"}else{"normal"},
            "icon":if q["sound"]==true{"audio"}else{"muted"},"label":if q["sound"]==true{"Mute sound"}else{"Enable sound"}})
        }
        "title" => {
            let width = number(&q["width"]) * if q["bold"] == true { 0.94 } else { 0.985 };
            let longest = number(&q["longest"]);
            if longest > width && longest > 0. {
                json!((number(&q["base"]) * width / longest).floor().max(26.))
            } else {
                Value::Null
            }
        }
        "load" => json!(if q["slow"] == true {
            text(&q["caption"])
        } else if number(&q["amount"]) < 0.4 {
            "Loading assets"
        } else if number(&q["amount"]) < 0.6 {
            "Preparing the simulation"
        } else {
            "Preparing lighting"
        }),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn refusal_is_scoped_to_a_build_slot_and_recording() {
        let mut history = json!({"build":"one","saves":[]});
        for i in 0..66 {
            history = remember(
                &json!({"history":history,"build":"one","from":"past","slot":"manual","dateKey":i.to_string()}),
            );
        }
        assert_eq!(history["saves"].as_array().unwrap().len(), 64);
        assert_eq!(history["saves"][0], "past.manual.2");
        let mut q = json!({"simulation":"here","key":"past.manual","record":true,"validDate":true,"dateKey":"65","date":65,"foreign":true,"build":"one","history":history});
        assert_eq!(catalog(&q)["invalid"], true);
        q["build"] = json!("two");
        assert_eq!(catalog(&q)["invalid"], false);
        q["previous"] = json!(65);
        assert!(catalog(&q).is_null());
    }

    use super::*;
    #[test]
    fn arcade_shell_holds_late_frames_and_chooses_recent_resume() {
        let boot = boot(
            &json!({"env":{"motion":true,"width":1430,"height":880,"dpr":2,"cores":4},"saved":{"volume":0.35,"motion":12}}),
        );
        assert_eq!(boot["prefs"]["motion"], true);
        assert_eq!(boot["prefs"]["volume"], 0.35);
        assert_eq!(boot["display"]["quality"], "compact");
        assert!(frame(&json!({"phase":"menu","deadline":100.,"now":99.})).is_null());
        let one = frame(
            &json!({"phase":"menu","deadline":100.,"now":100.,"camera":{"eye":[1,2,3],"target":[0,0,0],"fov":90},"portrait":true}),
        );
        assert_eq!(one["camera"]["fov"], 105.);
        let rec = records(
            &json!({"items":[{"slot":"last","date":9},{"slot":"auto","date":1},{"slot":"manual","date":8}]}),
        );
        assert_eq!(rec["resume"]["index"], 2);
        assert_eq!(rec["rows"][0]["slot"], "last");
        assert!(navigate(&json!({"input":"back","opening":true,"phase":"starting"})) == "leave");
    }
}
