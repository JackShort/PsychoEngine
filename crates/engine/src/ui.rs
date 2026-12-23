//! Agent-visible authoring, deterministic input replay and live UI replacement.
use crate::{
    assets,
    error::Args,
    pack, project,
    store::{Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use interface::{
    Surface, Viewport,
    package::{Image, compiler},
};
use serde_json::{Value, json};
use std::{fs, path::Path};
use world::Project;
pub(crate) mod density;
fn convert<T>(r: interface::Result<T>) -> Result<T> {
    r.map_err(anyhow::Error::msg)
}
fn picture(format: &str, raw: &[u8]) -> Result<Image> {
    match format {
        "png" => {
            let img = crate::image::Image::decode(raw)?;
            ensure!(
                img.w <= 2046 && img.h <= 2046,
                "interface image cannot exceed 2046 pixels on an edge"
            );
            Ok(Image {
                size: [img.w, img.h],
                pixels: img.pixels.into_flattened(),
            })
        }
        "svg" => convert(compiler::svg(raw)),
        _ => bail!("UI images require an SVG or PNG"),
    }
}
pub fn describe_asset(format: &str, raw: &[u8]) -> Result<Value> {
    if matches!(format, "ttf" | "otf" | "glyphs") {
        let mut fonts = interface::text::Fonts::default();
        convert(fonts.add("face", raw.to_vec()))?;
        Ok(json!({"kind":"font","glyphs":fonts.faces[0].raster.glyph_count(),"bytes":raw.len()}))
    } else {
        let img = picture(format, raw)?;
        Ok(json!({"kind":"image","size":img.size,"bytes":raw.len()}))
    }
}
fn validate_startup(options: &Value) -> Result<()> {
    let settings = options.as_object().context("presentation.startup must be an object")?;
    ensure!(
        settings.keys().all(|k| matches!(k.as_str(), "waitForEarlyMaterials" | "timeoutMs")),
        "presentation.startup accepts waitForEarlyMaterials and timeoutMs"
    );
    ensure!(
        settings.get("waitForEarlyMaterials").is_none_or(Value::is_boolean),
        "presentation.startup.waitForEarlyMaterials must be a boolean"
    );
    ensure!(
        settings.get("timeoutMs").is_none_or(|v| v.as_u64().is_some_and(|ms| (100..=60_000).contains(&ms))),
        "presentation.startup.timeoutMs must be an integer from 100 to 60000"
    );
    Ok(())
}

#[test]
fn startup_requires_a_bounded_wait() {
    for valid in [
        json!({}),
        json!({"waitForEarlyMaterials":false}),
        json!({"waitForEarlyMaterials":true,"timeoutMs":100}),
        json!({"timeoutMs":60000}),
    ] {
        validate_startup(&valid).unwrap();
    }
    for invalid in [
        Value::Null,
        json!(true),
        json!({"waitForEarlyMaterials":"true"}),
        json!({"waitForEarlyMaterial":true}),
        json!({"timeoutMs":99}),
        json!({"timeoutMs":60001}),
        json!({"timeoutMs":200.5}),
        json!({"timeoutMs":"12000"}),
    ] {
        assert!(validate_startup(&invalid).is_err(), "{invalid}");
    }
}

pub fn validate(p: &Project) -> Result<Value> {
    let (config, sheet, code) = convert(compiler::compile(&p.ui))?;
    convert(interface::controls::resolve(interface::controls::source(p),&Value::Null))?;
    if let Some(plane)=&config.plane{convert(plane.check_project(p))?;}
    if !config.presentation.is_null(){
        let settings=config.presentation.as_object().context("presentation must be an object")?;
        ensure!(settings.keys().all(|k|matches!(k.as_str(),"openingCamera"|"camera"|"audio"|"controls"|"workload"|"startup"))&&config.presentation.to_string().len()<32768,
            "presentation accepts openingCamera, camera, audio, controls, workload, startup and up to 32 KiB");
        if let Some(options) = settings.get("startup") {
            validate_startup(options)?;
        }
        for name in ["openingCamera","camera"]{
            if let Some(value)=settings.get(name){
                ensure!(p.scene.entities.iter().any(|e|value==&e.id&&e.components.camera.is_some()),"no {name} entity named {value}");
            }
        }
        if let Some(plan)=settings.get("workload"){
            let members=plan.as_object().context("presentation.workload needs a profile schedule")?;
            ensure!(members.keys().all(|k|matches!(k.as_str(),"name"|"expect"|"start"|"actions")),"expected name, expect, start or actions");
            ensure!(members.get("expect").is_none_or(Value::is_object),"workload.expect needs count expectations");
            crate::evidence::validate_workload(plan)?;
        }
        for name in ["audio","controls"]{
            ensure!(settings.get(name).is_none_or(Value::is_object),"presentation.{name} must be an object");
        }
    }
    for key in config.fonts.values().filter(|x| *x != "builtin:mono") {
        ensure!(
            p.assets
                .get(key)
                .is_some_and(|asset| matches!(asset.format.as_str(), "ttf" | "otf" | "glyphs")),
            "missing UI font {key}"
        );
    }
    for key in config.images.values() {
        ensure!(
            p.assets
                .get(key)
                .is_some_and(|asset| matches!(asset.format.as_str(), "png" | "svg")),
            "missing UI image {key}"
        );
    }
    Ok(
        json!({"styles":sheet.len(),"fonts":config.fonts.len()+usize::from(!config.fonts.contains_key("system")),"images":config.images.len(),"version":config.version,"module":world::digest(&code),"bytecode":code.len()}),
    )
}
pub fn set(p: &mut Project, a: &Value) -> Result<Value> {
    let source = a["source"].as_object().context("UI needs source")?;
    if source.is_empty() {
        p.ui = Value::Null;
        return Ok(json!({"cleared":true}));
    }
    p.ui = a["source"].clone();
    validate(p)
}
/// The view model of a phase before any play, for checks without a player.
pub(crate) fn model(p: &Project, phase: &str) -> Value {
    let controls = interface::controls::resolve(interface::controls::source(p), &Value::Null)
        .unwrap_or_else(|_| json!({}));
    let mut model = json!({
        "phase": phase,
        "tick": 0,
        "state": p.game.play.as_ref().map(|v| &v.state).unwrap_or(&Value::Null),
        "hud": p.game.play.as_ref().map(|v| &v.ui).unwrap_or(&Value::Null),
        "title": p.game.name,
        "description": p.game.description,
        "input": controls,
        "settings": {"sound": true},
    });
    if phase == "loading" {
        model["loading"] = json!({"ready": 0, "total": 1});
    }
    model
}
pub fn cook(p: &Project, root: &Path) -> Result<Vec<u8>> {
    ensure!(
        !p.ui.is_null(),
        "No portable UI in this revision. Author one with ui.set"
    );
    validate(p)?;
    convert(compiler::build_for(
        &p.ui,
        p.budgets().is_native(),
        |key| assets::bytes(root, &p.assets[key]).map_err(|e| e.to_string()),
        |key| {
            let asset = &p.assets[key];
            let bytes = assets::bytes(root, asset).map_err(|e| e.to_string())?;
            picture(&asset.format, &bytes).map_err(|e| e.to_string())
        },
    ))
}
fn schema() -> Value {
    json!({"properties":interface::css::PROPERTIES.split_whitespace().collect::<Vec<_>>(),"lengths":["px","em","rem","vw","vh","%","auto"],
    "startup":{"field":"presentation.startup","waitForEarlyMaterials":false,"timeoutMs":12000,
        "rangeMs":[100,60000],"model":"When enabled, handle phase loading with loading.ready and loading.total before the menu. Mark materials with loadEarly."},
    "plane":{"axis":"xy or xz","height":18,"center":[0,0],"follow":"optional root id","clear":"#10141c","snap":true,"sortY":true,"nearest":true,"sprites":{"entityId":{"image":"alias in images","layer":1,"anchor":[0.5,1],"size":[2,2],"region":[0,0,16,16],"frames":2,"fps":8}},"tiles":[{"image":"sheet","origin":[-2,0],"cell":[16,16],"size":[1,1],"columns":4,"cells":[1,0,1,2]}]},
    "selectors":["element","#id",".class","descendant",":root",":selected",":hover",":focus",":active",":disabled",":dragging",":dragover"],
    "media":["min-width","max-width","min-height","max-height","prefers-contrast: more | no-preference","prefers-reduced-motion: reduce | no-preference"],
    "cursor":{"field":"controls.cursor","default":"visible","modes":["visible","hidden","captured"],
        "command":"command('cursor',{mode:'captured',persist:false})","reset":"default",
        "observe":"ui.game.cursor or runtime.query input.cursor",
        "capture":"Uses a player gesture for relative look. A denied request hides the cursor in play. Pause and modal screens restore it."},
    "modifiers":{"keys":["Control","Shift","Alt","Meta"],"aliases":{"Ctrl":"Control","Option":"Alt","Command":"Meta","Cmd":"Meta"},
        "sides":"Append Left or Right for a physical key, or omit the side to accept either.",
        "bindings":["AltRight","Control+Shift+KeyK","Option+Mouse0","MetaLeft+Mouse2"],
        "trigger":"In a key or keys alias, prefix a physical key or Mouse0 through Mouse4 with modifiers joined by +. The most specific match wins on press. System shortcuts may take precedence.",
        "detail":["ctrl","shift","alt","meta","control"],
        "pointer":"Use detail.ctrl for Control alone. For compatibility detail.control includes Command."},
    "types":interface::jsx::TYPES,"transform":"ui.transform",
    "helpers":["view(ui)","handle(event,state,ui)","t(key, fallback)","local(key, initial)","emit(action, value)","send(event)","command(name, data)","virtualize(id, items, rowHeight, visibleCount, renderItem, overscan, keyOf)"],
    "events":["key","keydown","pointerdown","pointermove","pointerup","pointercancel","touchstart","touchmove","touchend","touchcancel","gamepad","wheel","text","paste","copy","cut","selection","composition","compositionend","tab","focus","activate","scroll","reveal","push","pop","cancel"],
    "routing":["onPress","onDrag","onDrop","onDragStart","onDragEnd","onDragEnter","onDragLeave","onDismiss","onInput","onSelect","onChange","onFocus","onBlur","onKey","onSubmit","onScroll","onWheel","onComposition","onCancel","onPointerDown","onPointerUp","onHover"],
    "controls":{
        "textarea":{"props":["value","placeholder","submit"],"events":["onInput","onSelect","onSubmit"],
            "keys":"Arrows by character and visual line, Control+Arrow by word, Home/End per line, Control+Home/End whole text, PageUp/PageDown, Shift extends. Enter breaks the line and Control+Enter submits; submit=\"enter\" swaps them with Shift+Enter.",
            "pointer":"Press places the caret, drag or Shift+press extends, a second press selects the word and a third the line. Send clicks:2 or 3 on pointerdown.",
            "inspect":"row.selection adds line, lines and upstream"},
        "select":{"children":"option elements with value","events":["onChange"],"detail":["value","previous","index","label"],
            "keys":"Enter, Space or Accept opens. Arrows or D-pad move, Home/End jump, letters find by name, Enter or Accept chooses, Escape or Back closes. Closed, ArrowUp/Down change the value.",
            "nodes":"id/value, id/list and id/option0.. while open"},
        "tabs":{"children":"tab elements with value; tabpanel tabs=\"id\" value=...","events":["onChange"],"detail":["value","previous","index","tab"],
            "keys":"Left/Right or D-pad along the list, Home/End, TabPrevious/TabNext from anywhere on the screen. activation=\"manual\" selects on Enter."},
        "dialog":{"events":["onDismiss"],"reasons":["escape","back","backdrop"],
            "focus":"Trapped inside while open and restored to the opener on close. Nested dialogs each restore their own."},
        "dragAndDrop":{"source":["draggable","dragKind","dragData"],"target":["dropTarget","accepts","onDrop"],
            "events":["onDragStart","onDragEnter","onDragLeave","onDrop","onDragEnd"],"detail":["from","to","kind","data","fraction","input","dropped"],
            "pointer":"A drag starts after 4 px of travel, 10 px for touch.",
            "keys":"Enter, Space, Accept or Grab lifts the focused item, focus carries it, the same keys drop it, Escape or Back puts it back. Shift+Enter or Grab lifts an item that has its own onPress."},
        "richText":{"parents":["text","heading","label","status"],"inline":["span","icon","br"],
            "style":"color, font-size, font-weight, font-family, letter-spacing, text-transform, opacity","icon":["src","alt","tint"],
            "inspect":"row.runs and row.lines"},
        "spatial":"A container with spatial moves focus by position with arrows and the D-pad, for grids."},
    "textField":{"unit":"extended grapheme clusters","limitBytes":4096,
        "replace":[{"type":"focus","node":"visitor"},{"type":"selection","anchor":0,"caret":2},{"type":"text","text":"Hi"}],
        "selection":"Directed anchor/caret offsets in the committed value. Inspect row.selection, caretBounds and highlights.",
        "keys":"ArrowLeft/Right, Home/End, Shift extends, Control+ArrowLeft/Right by word, Control+KeyA selects all, Backspace/Delete remove whole graphemes and whole words with Control.",
        "clipboard":"paste inserts text at the selection. Control+KeyC and Control+KeyX raise a clipboard platform command with the selected text."},
    "item":{"query":{"list":"books","key":"atlas"},"reveal":{"type":"reveal","node":"books","key":"atlas"}},
    "surface":{"origin":[-1,1,-3],"right":[2,0,0],"down":[0,-1,0],"twoSided":false},
    "source":{"jsx":"function view(u){return <screen><button id='begin' onPress='start'>Play</button></screen>} function handle(e){if(e.action==='start')command('start')}","css":"screen { align-items:center; justify-content:center } button { background:#e5cd97; padding:20px; color:#12161c }"},
    "files":["ui/game.jsx","ui/game.css","ui/config.json"],"renderer":"wgpu","layout":"Taffy","shaping":"rustybuzz"})
}
pub fn inspect(db: &Db, p: &Project, rev: &str, op: &str, a: &Value, mut run:Option<world::Run>) -> Result<Value> {
    if op == "ui.schema" {
        return Ok(schema());
    }
    if op == "ui.transform" {
        let jsx=a.opt("jsx").or_else(||p.ui["jsx"].as_str()).context("supply jsx or author a portable interface")?;
        return Ok(json!({"revision":rev,"transformed":convert(interface::jsx::transform(jsx))?.to_string(),"types":interface::jsx::TYPES}));
    }
    if op == "ui.bindings" {
        let controls=a.get("controls").unwrap_or_else(||interface::controls::source(p));
        return convert(interface::controls::resolve(controls,&a["remap"]));
    }
    if op == "ui.read" {
        return Ok(json!({"revision":rev,"source":if p.ui.is_null(){json!({})}else{p.ui.clone()}}));
    }
    ensure!(op == "ui.test", "unknown UI operation");
    let mut trial = p.clone();
    if a.get("source").is_some() {
        set(&mut trial, a)?;
    }
    let packed = cook(&trial, &db.root)?;
    let mut surface = convert(Surface::load(&packed))?;
    let mut view: Viewport =
        serde_json::from_value(a.get("viewport").cloned().unwrap_or(json!({})))?;
    let mut model=a.get("model").cloned().unwrap_or_else(||json!({"phase":"menu","tick":0,"state":p.game.play.as_ref().map(|v|&v.state),"title":p.game.name}));
    if let Some(obj)=model.as_object_mut(){
        obj.entry("input").or_insert(convert(interface::controls::resolve(interface::controls::source(&trial),&Value::Null))?);
    }
    let mut projection = serde_json::from_value(a["projection"].clone())?;
    let alpha=a["alpha"].as_f64().unwrap_or(1.) as f32;
    ensure!((0.0..=1.).contains(&alpha),"alpha must be in [0,1]");
    let plane=surface.package.config.plane.clone();
    if plane.is_some(){
        ensure!(a.get("projection").is_none(),"plane already provides a projection");
        if run.is_none(){
            run=Some(project::run(&trial,&project::compile(&trial)?,p.game.seed,0)?);
        }
    }
    let mut ms = a["timeMs"].as_f64().unwrap_or(0.) as f32;
    if let Some(save) = a.get("snapshot") {
        convert(surface.restore(save))?;
        if !a["model"].is_object() {
            model = save["model"].clone()
        }
        if !a["viewport"].is_object() {
            view = serde_json::from_value(save["view"].clone())?
        }
        if a.get("projection").is_none() {
            projection = serde_json::from_value(save["projection"].clone())?
        }
        if a.get("timeMs").is_none() {
            ms = save["timeMs"].as_f64().unwrap_or(0.) as f32
        }
    }
    if let Some(active)=&run{
        ensure!(model.is_object(),"UI model needs to be an object");
        interface::bind_world(&mut model,active);
    }
    if let Some(obj)=model.as_object_mut(){
        obj.entry("settings").or_insert(json!({"sound":true}));
        obj.entry("description").or_insert(json!(p.game.description));
        obj.entry("title").or_insert(json!(p.game.name));
    }
    let sample=|surface:&Surface,view:&Viewport|->Result<_>{
        plane.as_ref().zip(run.as_ref()).map(|(q,r)|convert(q.sample(&trial,&r.state,alpha,view,&surface.package.images))).transpose()
    };
    let mut batch=sample(&surface,&view)?;
    if let Some(layer)=&batch{projection=Some(layer.clip)}
    convert(surface.update(&model, view.clone(), ms, projection))?;
    let mut timeline = vec![];
    let mut commands = surface.take_commands();
    if let Some(inputs) = a["inputs"].as_array() {
        ensure!(inputs.len() <= 512, "ui.test exceeds 512 input frames");
        for (i, e) in inputs.iter().enumerate() {
            let at = e["atMs"].as_f64().unwrap_or(ms as f64 + 1000. / 60.) as f32;
            ensure!(at >= ms && at < 1e8, "input times must be ordered");
            ms = at;
            let mut event = e.clone();
            event["source"] = json!(match e.opt("type") {
                Some("focus" | "activate" | "push" | "pop" | "model" | "viewport" | "reveal") => "direct experiment",
                _ => "recorded device",
            });
            let consumed = match e.text("type")? {
                "wait" => false,
                "model" => {
                    model = e["model"].clone();
                    ensure!(model.is_object(),"UI model needs to be an object");
                    if let Some(active)=&run{interface::bind_world(&mut model,active)}
                    false
                }
                "viewport" => {
                    view = serde_json::from_value(e["viewport"].clone())?;
                    batch=sample(&surface,&view)?;
                    if let Some(layer)=&batch{projection=Some(layer.clip)}
                    false
                }
                _ => convert(surface.event_in_scene(&event,p.game.terrain(),
                    run.as_ref().and_then(|r|r.state.play.as_ref().map(|play|&play.physics))))
                    .with_context(|| format!("input {i}"))?,
            };
            convert(surface.update(&model, view.clone(), ms, projection))
                .with_context(|| format!("UI frame {i}"))?;
            let emitted = surface.take_commands();
            commands.extend(emitted.clone());
            timeline.push(json!({"index":i,"timeMs":ms,"source":event["source"],"type":event["type"],"digest":surface.digest(),"focus":surface.router.input.focus,"consumed":consumed,"commands":emitted}));
        }
    }
    let mut atlas = interface::draw::Atlas::default();
    convert(atlas.prepare(&surface))?;
    if let Some(layer)=&batch{convert(atlas.composite_plane(layer))?}
    let mut ui = surface.inspect(
        a.int("start", 0)? as usize,
        a.int("limit", 64)? as usize,
        a.flag("hidden"),
    );
    if let Some(query)=a.get("item"){ui["item"]=convert(surface.item(query))?}
    Ok(
        json!({"revision":rev,"ui":ui,"timeline":timeline,"commands":commands,"snapshot":surface.snapshot(),
    "plane":batch.as_ref().map(|b|b.report()),"sample":run.as_ref().map(|r|json!({"tick":r.state.tick,"digest":r.state.digest(),"alpha":alpha,"run":a["run"]})),"draw":atlas.report(),"semantics":surface.tree.semantics(),"source":"engine layout and draw commands","gpu":{"unavailable":"Headless UI run"}}),
    )
}
pub fn reload(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let build = a.text("build")?;
    let root = crate::jobs::locate(db, build)?;
    let manifest: Value = project::json_file(root.join("manifest.json"))?;
    let asset = &manifest["files"]["interface.pui"];
    let path = project::local(&root, asset.text("path")?)?;
    ensure!(
        pack::sha(&fs::read(&path)?) == asset["sha256"],
        "replacement UI differs from build manifest"
    );
    crate::live::intervene(
        db,
        s,
        "uiSwap",
        a,
        &json!({"path":path,"digest":asset["sha256"],"sourceBuild":build}),
    )
}
