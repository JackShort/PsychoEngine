//! Rendering decisions for a network spectator or player. Browser handles
//! remain outside this API. Packaged assets use the same names as the host.
use super::session::{list, number, or, text};
use serde_json::{Value, json};
use std::collections::BTreeSet;
fn fault(message: &str) -> Value {
    json!({"error":message})
}
fn size(v: &Value) -> Value {
    if v["unavailable"] == true {
        return fault("Wait until the view is ready before resizing.");
    }
    let mut out = json!({});
    for key in ["width", "height", "resolveWidth", "resolveHeight"] {
        if key.starts_with("resolve") && v.get(key).is_none() {
            continue;
        }
        let fallback = match key {
            "width" => &v["canvasWidth"],
            "height" => &v["canvasHeight"],
            "resolveWidth" => &v["width"],
            _ => &v["height"],
        };
        let n = v[key]
            .as_u64()
            .or_else(|| v[key].is_null().then(|| fallback.as_u64()).flatten());
        let Some(n) = n.filter(|n| (64..=16384).contains(n)) else {
            return fault("Choose a canvas dimension from 64 through 16384 pixels");
        };
        out[key] = json!(n);
    }
    if !v["scale"].as_f64().is_some_and(|n| (0.5..=2.).contains(&n)) {
        return fault("Choose a rendering scale from 0.5 through 2");
    }
    out["scale"] = v["scale"].clone();
    out
}
fn index(v: &Value) -> Value {
    let bad = || fault("The level index is invalid.");
    let Some(scenes) = v["scenes"].as_object() else {
        return bad();
    };
    let Some(first) = v["initial"].as_str() else {
        return bad();
    };
    if v["version"] != 1
        || scenes.is_empty()
        || scenes.len() > 4096
        || scenes.get(first).is_none_or(|p| p != "")
    {
        return bad();
    }
    let mut seen = BTreeSet::new();
    for path in scenes.values() {
        let Some(p) = path.as_str() else { return bad() };
        if !p.is_empty()
            && !p
                .strip_prefix("levels/")
                .and_then(|s| s.strip_suffix('/'))
                .is_some_and(|id| super::link::hex(id, 20))
        {
            return bad();
        }
        if !seen.insert(p) {
            return bad();
        }
    }
    json!({"scenes":scenes})
}
fn foundation(page: &Value) -> Value {
    let parts = list(&page["parts"]);
    if parts.is_empty() {
        return json!({"direct":"scenery/foundation.mesh"});
    }
    let mut files = Vec::new();
    let mut offset = 0;
    for (i, item) in std::iter::once(page).chain(parts.iter()).enumerate() {
        let name = if i == 0 {
            "foundation"
        } else {
            text(item, "name")
        };
        let Some(size) = item["bytes"]
            .as_u64()
            .filter(|n| *n <= (u32::MAX as u64) - offset)
        else {
            return fault("Invalid foundation size");
        };
        let path = format!("scenery/{name}.mesh");
        if !super::link::allowed_media(&path) {
            return fault("Unknown renderer asset");
        }
        files.push(json!({"name":name,"path":path,"offset":offset,"bytes":size}));
        offset += size;
    }
    json!({"files":files,"bytes":offset})
}
fn bundle(v: &Value) -> Value {
    let graph = &v["graph"];
    let pages = list(&graph["pages"]);
    let layers = list(&graph["materials"]);
    let compact = v["compact"] == true;
    let sky = v["sky"] == true;
    let edge = if compact { 256 } else { 512 };
    let folder = text(v, "folder");
    let mut fine = Vec::new();
    let mut chunks = Vec::new();
    let mut detail = Vec::new();
    for item in layers {
        let slot = number(item, "slot");
        fine.push(format!("materials/{slot}-{edge}.mat"));
        let high = number(item, "detailEdge");
        if !compact && high != 0 {
            detail.push(json!({"slot":slot,"edge":high,"path":format!("{folder}materials/{slot}-{high}.mat")}));
        }
    }
    for page in pages.iter().filter(|p| p["id"] != 0) {
        chunks.push(json!({"id":page["id"],"path":format!("scenery/{}.mesh",text(page,"name"))}));
    }
    if !compact && sky && number(graph, "backgroundWidth") != 0 {
        detail.push(json!({"background":true,"path":format!("{folder}background.sky")}));
    }
    let page = pages.first().unwrap_or(&Value::Null);
    let base = foundation(page);
    if base.get("error").is_some() {
        return base;
    }
    json!({"base":base,"coarse":(!layers.is_empty()).then_some("materials/coarse.mat"),"dome":sky.then_some("world.sky"),
        "fine":fine,"chunks":chunks,"detail":detail})
}
fn setup(v: &Value) -> Value {
    let header = &v["header"];
    let levels = &v["levels"];
    let id = text(header, "scene");
    if !levels.is_null() && levels.get(id).is_none() {
        return fault("The active level was not packaged.");
    }
    let visible = list(&header["ids"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    let mut camera = Value::Null;
    for actor in list(&v["entities"]) {
        let comp = &actor["components"];
        if comp["Camera"].is_null() || !actor["parent"].is_null() && actor["parent"] != "" {
            continue;
        }
        if !header.is_null() && !visible.contains(text(actor, "id")) {
            continue;
        }
        camera = comp["Camera"].clone();
        camera["eye"] = or(&comp["Transform"]["translation"], json!([0, 10, 15]));
        break;
    }
    let environment = or(&header["environment"], v["environment"].clone());
    let folder = levels.get(id).cloned().unwrap_or(json!(""));
    json!({"camera":camera,"folder":folder,"resident":header["scene"],"sky":!text(&environment["sky"],"asset").is_empty(),
        "ui":(v["portable"]==true).then_some("interface.pui"),"planar":v["planar"]==true})
}
fn draw(v: &Value) -> Value {
    let Some(alpha) = v["alpha"].as_f64().filter(|n| (0.0..=1.0).contains(n)) else {
        return fault("Interpolation must be within [0, 1]");
    };
    let tick = number(v, "tick") as i64;
    let last = v["last"].as_i64().unwrap_or(-1);
    let clear = v["cut"] == true || tick < last || v["revision"] != v["previous"];
    let mut lens = or(
        &v["camera"],
        or(&v["scripted"], or(&v["fallback"], json!({}))),
    );
    let change = clear
        || v["requested"] == true
        || lens["cut"] == true && tick != last
        || v["camera"].is_null() && v["missed"] == true;
    lens["alpha"] = json!(alpha);
    lens["seconds"] = json!((tick as f64 - 1. + alpha).max(0.) / 60.);
    lens["scale"] = v["scale"].clone();
    lens["cut"] = json!(change);
    lens["clearGi"] = json!(clear);
    lens["live"] = json!(true);
    json!({"options":lens})
}
fn detail(v: &Value) -> Value {
    let item = &v["item"];
    if item["background"] == true {
        return json!({"action":"background","missing":{"background":true}});
    }
    if v["tracked"] == true && v["wanted"] != true {
        return json!({"action":"defer"});
    }
    if number(v, "resident") >= number(item, "edge") {
        return json!({"action":"skip"});
    }
    json!({"action":"material","repeat":v["tracked"]==true,"missing":{"slot":item["slot"],"edge":item["edge"]}})
}
pub(super) fn query(v: &Value) -> Value {
    match text(v, "op") {
        "size" => size(v),
        "index" => index(&v["index"]),
        "foundation" => foundation(&v["page"]),
        "bundle" => bundle(v),
        "setup" => setup(v),
        "draw" => draw(v),
        "detail" => detail(v),
        "ready" => {
            if v["closed"] == true {
                return fault("The network view has been detached");
            }
            if v["levels"] != true {
                return json!("ready");
            }
            if v["loading"] == true {
                return json!("wait");
            }
            if v["fault"] == true {
                return json!("fault");
            }
            if v["resident"] == v["desired"] {
                return json!("ready");
            }
            if v["included"] != true {
                return fault("The destination is missing from this package.");
            }
            json!("load")
        }
        _ => fault("Unknown network presentation operation"),
    }
}
