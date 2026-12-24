//! Authoring plugin (`UiPlugin: AuthorPlugin`) registering all 7 `ui.*` commands
//! (`ui.set`, `ui.read`, `ui.bindings`, `ui.schema`, `ui.transform`, `ui.test`,
//! `ui.reload`) and `scene.patch` handling for `ui.set`.
//!
//! Reuses `engine::ui::{validate, cook, describe_asset}` so compilation,
//! validation, and asset inspection have zero duplication with `pack`,
//! `project`, and `qa_check`.

use crate::UiPlugin;
use anyhow::{Context, Result, ensure};
use engine::{
    error::Args,
    jobs, live, pack,
    plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry},
    project,
    store::{self, Db, Session},
};
use interface::{Surface, Viewport};
use serde_json::{Value, json};
use std::{fs, sync::Arc};
use world::Project;

pub use engine::ui::{cook, describe_asset, validate};

fn convert<T>(r: interface::Result<T>) -> Result<T> {
    r.map_err(anyhow::Error::msg)
}

/// Compile and stage portable UI source into `project.ui`, or clear it when `source` is empty.
pub fn set(p: &mut Project, a: &Value) -> Result<Value> {
    let source = a["source"].as_object().context("UI needs source")?;
    if source.is_empty() {
        p.ui = Value::Null;
        return Ok(json!({"cleared": true}));
    }
    let before = interface::controls::source(p).clone();
    p.ui = a["source"].clone();
    engine::author::check_controls(p, &before)?;
    engine::ui::validate(p)
}

/// Return the portable UI CSS, JSX, helper, control, and input schema contract.
pub fn schema() -> Value {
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
    "textField":{"unit":"extended grapheme clusters","limitBytes":interface::MAX_EDIT_BYTES,
        "replace":[{"type":"focus","node":"visitor"},{"type":"selection","anchor":0,"caret":2},{"type":"text","text":"Hi"}],
        "selection":"Directed anchor/caret offsets in the committed value. Inspect row.selection, caretBounds and highlights.",
        "keys":"ArrowLeft/Right, Home/End, Shift extends, Control+ArrowLeft/Right by word, Control+KeyA selects all, Backspace/Delete remove whole graphemes and whole words with Control.",
        "clipboard":"paste inserts text at the selection. Control+KeyC and Control+KeyX raise a clipboard platform command with the selected text."},
    "item":{"query":{"list":"books","key":"atlas"},"reveal":{"type":"reveal","node":"books","key":"atlas"}},
    "surface":{"origin":[-1,1,-3],"right":[2,0,0],"down":[0,-1,0],"twoSided":false},
    "source":{"jsx":"function view(u){return <screen><button id='begin' onPress='start'>Play</button></screen>} function handle(e){if(e.action==='start')command('start')}","css":"screen { align-items:center; justify-content:center } button { background:#e5cd97; padding:20px; color:#12161c }"},
    "files":["ui/game.jsx","ui/game.css","ui/config.json"],"renderer":"wgpu","layout":"Taffy","shaping":"rustybuzz"})
}

/// Inspect, transform, resolve bindings, or replay inputs for a portable UI revision.
pub fn inspect(
    db: &Db,
    p: &Project,
    rev: &str,
    op: &str,
    a: &Value,
    mut run: Option<world::Run>,
) -> Result<Value> {
    if op == "ui.schema" {
        return Ok(schema());
    }
    if op == "ui.transform" {
        let jsx = a
            .opt("jsx")
            .or_else(|| p.ui["jsx"].as_str())
            .context("supply jsx or author a portable interface")?;
        return Ok(json!({
            "revision": rev,
            "transformed": convert(interface::jsx::transform(jsx))?.to_string(),
            "types": interface::jsx::TYPES
        }));
    }
    if op == "ui.bindings" {
        let controls = a
            .get("controls")
            .unwrap_or_else(|| interface::controls::source(p));
        return convert(interface::controls::resolve(controls, &a["remap"]));
    }
    if op == "ui.read" {
        return Ok(json!({
            "revision": rev,
            "source": if p.ui.is_null() { json!({}) } else { p.ui.clone() }
        }));
    }
    ensure!(op == "ui.test", "unknown UI operation");
    let mut trial = p.clone();
    if a.get("source").is_some() {
        set(&mut trial, a)?;
    }
    let packed = engine::ui::cook(&trial, &db.root)?;
    let mut surface = convert(Surface::load(&packed))?;
    let mut view: Viewport =
        serde_json::from_value(a.get("viewport").cloned().unwrap_or(json!({})))?;
    let mut model = a.get("model").cloned().unwrap_or_else(|| {
        json!({
            "phase": "menu",
            "tick": 0,
            "state": p.game.play.as_ref().map(|v| &v.state),
            "title": p.game.name
        })
    });
    if let Some(obj) = model.as_object_mut() {
        obj.entry("input").or_insert(convert(interface::controls::resolve(
            interface::controls::source(&trial),
            &Value::Null,
        ))?);
    }
    let mut projection = serde_json::from_value(a["projection"].clone())?;
    let alpha = a["alpha"].as_f64().unwrap_or(1.) as f32;
    ensure!((0.0..=1.).contains(&alpha), "alpha must be in [0,1]");
    let plane = surface.package.config.plane.clone();
    if plane.is_some() {
        ensure!(
            a.get("projection").is_none(),
            "plane already provides a projection"
        );
        if run.is_none() {
            run = Some(project::run(
                &trial,
                &project::compile(&trial)?,
                p.game.seed,
                0,
            )?);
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
    if let Some(active) = &run {
        ensure!(model.is_object(), "UI model needs to be an object");
        interface::bind_world(&mut model, active);
    }
    if let Some(obj) = model.as_object_mut() {
        obj.entry("settings").or_insert(json!({"sound": true}));
        obj.entry("description")
            .or_insert(json!(p.game.description));
        obj.entry("title").or_insert(json!(p.game.name));
    }
    let sample = |surface: &Surface, view: &Viewport| -> Result<_> {
        plane
            .as_ref()
            .zip(run.as_ref())
            .map(|(q, r)| {
                convert(q.sample(&trial, &r.state, alpha, view, &surface.package.images))
            })
            .transpose()
    };
    let mut batch = sample(&surface, &view)?;
    if let Some(layer) = &batch {
        projection = Some(layer.clip);
    }
    convert(surface.update(&model, view.clone(), ms, projection))?;
    let mut timeline = vec![];
    let mut commands = surface.take_commands();
    if let Some(inputs) = a["inputs"].as_array() {
        ensure!(inputs.len() <= 4096, "ui.test exceeds 4096 input frames");
        for (i, e) in inputs.iter().enumerate() {
            let at = e["atMs"].as_f64().unwrap_or(ms as f64 + 1000. / 60.) as f32;
            ensure!(at >= ms && at < 1e8, "input times must be ordered");
            ms = at;
            let mut event = e.clone();
            event["source"] = json!(match e.opt("type") {
                Some("focus" | "activate" | "push" | "pop" | "model" | "viewport" | "reveal") => {
                    "direct experiment"
                }
                _ => "recorded device",
            });
            let consumed = match e.text("type")? {
                "wait" => false,
                "model" => {
                    model = e["model"].clone();
                    ensure!(model.is_object(), "UI model needs to be an object");
                    if let Some(active) = &run {
                        interface::bind_world(&mut model, active);
                    }
                    false
                }
                "viewport" => {
                    view = serde_json::from_value(e["viewport"].clone())?;
                    batch = sample(&surface, &view)?;
                    if let Some(layer) = &batch {
                        projection = Some(layer.clip);
                    }
                    false
                }
                _ => convert(surface.event_in_scene(
                    &event,
                    p.game.terrain(),
                    run.as_ref()
                        .and_then(|r| r.state.play.as_ref().map(|play| &play.physics)),
                ))
                .with_context(|| format!("input {i}"))?,
            };
            convert(surface.update(&model, view.clone(), ms, projection))
                .with_context(|| format!("UI frame {i}"))?;
            let emitted = surface.take_commands();
            commands.extend(emitted.clone());
            timeline.push(json!({
                "index": i,
                "timeMs": ms,
                "source": event["source"],
                "type": event["type"],
                "digest": surface.digest(),
                "focus": surface.router.input.focus,
                "consumed": consumed,
                "commands": emitted
            }));
        }
    }
    let mut atlas = interface::draw::Atlas::default();
    convert(atlas.prepare(&surface))?;
    if let Some(layer) = &batch {
        convert(atlas.composite_plane(layer))?;
    }
    let mut ui = surface.inspect(
        a.int("start", 0)? as usize,
        a.int("limit", 64)? as usize,
        a.flag("hidden"),
    );
    if let Some(query) = a.get("item") {
        ui["item"] = convert(surface.item(query))?;
    }
    Ok(json!({
        "revision": rev,
        "ui": ui,
        "timeline": timeline,
        "commands": commands,
        "snapshot": surface.snapshot(),
        "plane": batch.as_ref().map(|b| b.report()),
        "sample": run.as_ref().map(|r| json!({
            "tick": r.state.tick,
            "digest": r.state.digest(),
            "alpha": alpha,
            "run": a["run"]
        })),
        "draw": atlas.report(),
        "semantics": surface.tree.semantics(),
        "source": "engine layout and draw commands",
        "gpu": {"unavailable": "Headless UI run"}
    }))
}

/// Replace the portable UI on a live control attachment from a sealed build.
pub fn reload(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let build = a.text("build")?;
    let root = jobs::locate(db, build)?;
    let manifest: Value = project::json_file(root.join("manifest.json"))?;
    let asset = &manifest["files"]["interface.pui"];
    let path = project::local(&root, asset.text("path")?)?;
    ensure!(
        pack::sha(&fs::read(&path)?) == asset["sha256"],
        "replacement UI differs from build manifest"
    );
    live::intervene(
        db,
        s,
        "uiSwap",
        a,
        &json!({"path": path, "digest": asset["sha256"], "sourceBuild": build}),
    )
}

fn read_inspect_handler(op: &'static str) -> engine::plugin::CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        let (rev, p) = ctx.read_project(args.opt("revision"))?;
        inspect(ctx.db()?, &p, &rev, op, args, None)
    })
}

/// Build all 7 dynamic [`CommandDef`] entries owned by [`UiPlugin`].
pub fn command_defs() -> Vec<CommandDef> {
    vec![
        CommandDef {
            name: "ui.set",
            domain: "ui",
            grant: "stage",
            effect: "edit",
            signature: "base source:object",
            result: "revision details:object",
            summary: "Compile and stage portable Psychoscript JSX, CSS and a UI configuration. Use an empty source object to clear the interface.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                ctx.edit("ui.set", args, |p| set(p, args))
            }),
        },
        CommandDef {
            name: "ui.read",
            domain: "ui",
            grant: "read",
            effect: "read",
            signature: "revision?",
            result: "revision source:object",
            summary: "Read versioned interface configuration, CSS and JSX. Missing interfaces have an empty source.",
            handler: read_inspect_handler("ui.read"),
        },
        CommandDef {
            name: "ui.bindings",
            domain: "ui",
            grant: "read",
            effect: "read",
            signature: "revision? controls?:object remap?:object",
            result: "bindings:array move:boolean look:boolean lookDelta?:boolean moveDeadzone:number lookDeadzone:number cursor:string",
            summary: "Resolve the portable action map. Bind Control, Shift, Alt/Option or Meta/Command alone or in combinations like Control+Shift+KeyK and Alt+Mouse0. See ui.schema modifiers. Set controls.cursor to visible, hidden or captured. With look:true set lookDelta:true for captured mouse displacement on lookDX and lookDY in thousands of counts per tick. Use remap with moveY+ or another binding reference and a key name or object with keys, mouse and button. Reject conflicts before applying.",
            handler: read_inspect_handler("ui.bindings"),
        },
        CommandDef {
            name: "ui.schema",
            domain: "ui",
            grant: "read",
            effect: "read",
            signature: "",
            result: "properties:array events:array helpers:array types:string cursor:object modifiers:object",
            summary: "Discover CSS, JSX, portable interface declarations, helper signatures and the input contract.",
            handler: read_inspect_handler("ui.schema"),
        },
        CommandDef {
            name: "ui.transform",
            domain: "ui",
            grant: "read",
            effect: "read",
            signature: "revision? jsx?",
            result: "revision transformed types",
            summary: "Inspect the actual JSX lowering, with embedded source positions and type declarations. Pass JSX or use the selected project revision.",
            handler: read_inspect_handler("ui.transform"),
        },
        CommandDef {
            name: "ui.test",
            domain: "ui",
            grant: "execute",
            effect: "read",
            signature: "revision? run? alpha?:number source?:object model?:object viewport?:object inputs?:array snapshot?:object projection?:array timeMs?:number start?:integer limit?:integer hidden?:boolean item?:object",
            result: "revision ui:object timeline:array commands:array snapshot:object semantics:array",
            summary: "Replay portable UI input. Supply run for committed gameplay, alpha for interpolation and item:{list,key} for virtual rows. Inspect measured boxes, roles, key, pointer, drag, reveal, scroll, text and gamepad routes.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                if args.opt("run").is_some() {
                    let (rev, run) = ctx.inspect_run(args.text("run")?)?;
                    ensure!(
                        args.opt("revision").is_none_or(|r| r == rev),
                        "requested revision does not match run"
                    );
                    let db = ctx.db()?;
                    let p = store::read(&db.sql, &rev)?;
                    inspect(db, &p, &rev, "ui.test", args, Some(run))
                } else {
                    let (rev, p) = ctx.read_project(args.opt("revision"))?;
                    inspect(ctx.db()?, &p, &rev, "ui.test", args, None)
                }
            }),
        },
        CommandDef {
            name: "ui.reload",
            domain: "ui",
            grant: "execute",
            effect: "live",
            signature: "attachment build requestKey",
            result: "instance build revision audit:integer",
            summary: "Replace the interface from a sealed build on a control attachment. State, focus, scroll and selections survive compatible changes.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                reload(ctx.db()?, ctx.session()?, args)
            }),
        },
    ]
}

/// Register all 7 `ui.*` commands into a [`CommandRegistry`].
pub fn register_ui_commands(reg: &mut CommandRegistry) -> Result<()> {
    for def in command_defs() {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for UiPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "ui"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_ui_commands(reg)?;
        reg.in_patch(&["ui.set"])
    }

    fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
        match op {
            "ui.set" => Some(set(project, step).map(|_| ())),
            _ => None,
        }
    }

    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        match op {
            "ui.set" => Some(set(project, step).map(|_| json!({"op": "ui.set"}))),
            _ => None,
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name == "ui.set" {
            example["source"] = json!({"version":1,
                "jsx":"function view(u){return <screen><button id='begin' onPress='start'>Play</button></screen>} function handle(e){if(e.action==='start')command('start')}",
                "css":"screen { align-items: center; justify-content: center }"});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::service::{GRANTS, Service};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn a_control_field_that_nothing_reads_is_named() {
        let mut p = engine::project::template("blank").unwrap();
        let mut source = p.ui.clone();
        source["presentation"] = json!({"controls":{"move":false,"actions":[{"id":"jump","label":"Jump","binding":"Space"}]}});
        let e = set(&mut p, &json!({ "source": source })).unwrap_err();
        assert!(format!("{e:#}").contains("controls.actions[0].binding is not read"), "{e:#}");
        source["presentation"]["controls"]["actions"][0] = json!({"id":"jump","label":"Jump","key":"Space"});
        set(&mut p, &json!({ "source": source })).unwrap();
    }

    fn sample_source() -> Value {
        json!({
            "jsx": "function view(u){return <screen id='menu'><button id='begin' onPress='start'>Play</button></screen>} function handle(e){if(e.action==='start')command('start')}",
            "css": "screen { align-items:center; justify-content:center } button { background:#e5cd97; padding:20px; color:#12161c }",
            "config": {"version": 1}
        })
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "pe-ui-test-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_service_and_session(label: &str) -> (TempDir, Service, String, String) {
        let tmp = TempDir::new(label);
        let proj_dir = tmp.0.join("proj");
        let state_dir = tmp.0.join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let mut svc = Service::local();
        svc.state = state_dir;
        let created = svc
            .call(
                "project.create",
                json!({
                    "path": proj_dir,
                    "requestKey": format!("create-{label}")
                }),
            )
            .expect("project.create");
        let opened = svc
            .call(
                "session.open",
                json!({
                    "project": proj_dir,
                    "branch": "main",
                    "requestKey": format!("open-{label}")
                }),
            )
            .expect("session.open");
        let sid = opened["session"].as_str().unwrap().to_string();
        let rev = created["revision"].as_str().unwrap().to_string();
        (tmp, svc, sid, rev)
    }

    #[test]
    fn ui_plugin_exposes_all_7_commands_with_valid_metadata_and_parity() {
        assert_eq!(AuthorPlugin::id(&UiPlugin), "ui");
        let defs = command_defs();
        assert_eq!(defs.len(), 7);

        let expected_names = [
            "ui.set",
            "ui.read",
            "ui.bindings",
            "ui.schema",
            "ui.transform",
            "ui.test",
            "ui.reload",
        ];
        let actual_names: Vec<_> = defs.iter().map(|d| d.name).collect();
        assert_eq!(actual_names, expected_names);

        let mut names = BTreeSet::new();
        let mut mcp_names = BTreeSet::new();
        for def in &defs {
            assert!(def.name.starts_with("ui."), "unexpected command {}", def.name);
            assert_eq!(def.domain, "ui");
            assert!(
                GRANTS.contains(&def.grant),
                "unknown grant {} on {}",
                def.grant,
                def.name
            );
            assert!(!def.effect.is_empty());
            assert!(!def.summary.trim().is_empty());
            assert!(names.insert(def.name), "duplicate command {}", def.name);
            assert!(
                mcp_names.insert(def.name.replace('.', "_")),
                "duplicate MCP tool name for {}",
                def.name
            );
        }

        // Pre-wiring: engine::registry::COMMANDS still has static ui.* rows; verify exact parity.
        // Post-wiring: static ui.* rows are removed; verify CommandRegistry::register succeeds cleanly.
        let static_ui: Vec<_> = engine::registry::COMMANDS
            .iter()
            .filter(|c| c.name.starts_with("ui."))
            .collect();
        if static_ui.is_empty() {
            let mut reg = CommandRegistry::new();
            UiPlugin
                .register_commands(&mut reg)
                .expect("UiPlugin commands should register cleanly");
            assert_eq!(reg.len(), 7);
        } else {
            assert_eq!(static_ui.len(), defs.len());
            for (builtin, def) in static_ui.iter().zip(defs.iter()) {
                assert_eq!(def.name, builtin.name);
                assert_eq!(def.grant, builtin.grant);
                assert_eq!(def.effect, builtin.effect);
                assert_eq!(def.signature, builtin.signature);
                assert_eq!(def.result, builtin.result);
                assert_eq!(def.summary, builtin.summary);
            }
        }
    }

    #[test]
    fn ui_schema_returns_expected_contract() {
        let s = schema();
        assert!(s["properties"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(s["events"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(s["helpers"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(s["types"], interface::jsx::TYPES);
        assert_eq!(s["transform"], "ui.transform");
        assert_eq!(s["renderer"], "wgpu");
        assert_eq!(s["layout"], "Taffy");
        assert_eq!(s["shaping"], "rustybuzz");
        assert_eq!(s["files"], json!(["ui/game.jsx", "ui/game.css", "ui/config.json"]));
        assert!(s["cursor"].is_object());
        assert!(s["modifiers"].is_object());
        assert!(s["controls"]["textarea"].is_object());
        assert!(s["controls"]["dragAndDrop"].is_object());
    }

    #[test]
    fn ui_set_and_patch_op_value_compile_and_clear() {
        let mut p = world::fixtures::example();
        assert!(p.ui.is_null());

        let src = sample_source();
        let report = set(&mut p, &json!({"source": src})).expect("set valid UI");
        assert_eq!(report["version"], 1);
        assert!(report["styles"].as_u64().unwrap_or(0) >= 2);
        assert!(report["bytecode"].as_u64().unwrap_or(0) > 0);
        assert!(!p.ui.is_null());

        // Missing source errors cleanly.
        assert!(set(&mut p, &json!({})).is_err());

        // Clearing via empty source object resets p.ui to Null.
        let cleared = set(&mut p, &json!({"source": {}})).expect("clear UI");
        assert_eq!(cleared, json!({"cleared": true}));
        assert!(p.ui.is_null());

        // patch_op_value handles ui.set and ignores unrelated ops.
        let patch_res = UiPlugin
            .patch_op_value("ui.set", &json!({"op": "ui.set", "source": sample_source()}), &mut p)
            .expect("ui.set is owned")
            .expect("ui.set patch succeeds");
        assert_eq!(patch_res, json!({"op": "ui.set"}));
        assert!(!p.ui.is_null());

        let clear_patch = UiPlugin
            .patch_op("ui.set", &json!({"op": "ui.set", "source": {}}), &mut p)
            .expect("ui.set is owned by patch_op");
        assert!(clear_patch.is_ok());
        assert!(p.ui.is_null());

        assert!(
            UiPlugin
                .patch_op_value("scene.query", &json!({}), &mut p)
                .is_none()
        );
        assert!(UiPlugin.patch_op("audio.set", &json!({}), &mut p).is_none());
    }

    #[test]
    fn ui_handlers_require_active_session() {
        let svc = Service::local();
        let ctx = AuthorCtx::new(&svc, None);
        for def in command_defs() {
            let err = (def.handler)(&ctx, &json!({}))
                .expect_err(&format!("sessionless {} must fail", def.name));
            let msg = engine::error::message(def.name, &err);
            assert_eq!(msg["code"], "session_required", "command {}", def.name);
        }
    }

    #[test]
    fn ui_inspect_and_command_handlers_cover_read_transform_bindings_schema_and_test() {
        let (_tmp, svc, sid, rev0) = test_service_and_session("handlers");
        let defs = command_defs();
        let find = |name: &str| {
            defs.iter()
                .find(|d| d.name == name)
                .unwrap_or_else(|| panic!("missing command {name}"))
        };

        // 1. ui.set via handler
        let (db, s) = svc.connect(&sid).unwrap();
        let set_res = {
            let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
            (find("ui.set").handler)(
                &ctx,
                &json!({
                    "base": rev0,
                    "source": sample_source(),
                    "requestKey": "ui-set-1"
                }),
            )
            .expect("ui.set handler")
        };
        let rev1 = set_res["revision"].as_str().unwrap().to_string();
        assert_ne!(rev1, rev0);

        // Reconnect so session head points at rev1.
        let (db, s) = svc.connect(&sid).unwrap();
        let ctx = AuthorCtx::new(&svc, Some((&db, &s)));

        // 2. ui.read via handler
        let read_res = (find("ui.read").handler)(&ctx, &json!({})).expect("ui.read");
        assert_eq!(read_res["revision"], rev1);
        assert_eq!(read_res["source"], sample_source());

        // 3. ui.schema via handler
        let schema_res = (find("ui.schema").handler)(&ctx, &json!({})).expect("ui.schema");
        assert_eq!(schema_res, schema());

        // 4. ui.transform via handler (both project JSX and inline JSX)
        let tf_proj = (find("ui.transform").handler)(&ctx, &json!({})).expect("ui.transform project");
        assert_eq!(tf_proj["revision"], rev1);
        assert_eq!(tf_proj["types"], interface::jsx::TYPES);
        assert!(tf_proj["transformed"].as_str().is_some_and(|t| t.contains("begin")));

        let tf_inline = (find("ui.transform").handler)(
            &ctx,
            &json!({"jsx": "function view(){return <screen id='inline'><text>Hi</text></screen>}"}),
        )
        .expect("ui.transform inline");
        assert!(tf_inline["transformed"].as_str().is_some_and(|t| t.contains("inline")));

        // 5. ui.bindings via handler (default and remapped)
        let bind_default = (find("ui.bindings").handler)(&ctx, &json!({})).expect("ui.bindings");
        assert!(bind_default["bindings"].is_array());
        assert!(bind_default["cursor"].is_string());

        let bind_custom = (find("ui.bindings").handler)(
            &ctx,
            &json!({
                "controls": {
                    "cursor": "captured",
                    "actions": [
                        {"id": "jump", "key": "Space"},
                        {"id": "dash", "key": "ShiftLeft"}
                    ]
                },
                "remap": {
                    "jump+": "KeyF"
                }
            }),
        )
        .expect("ui.bindings remap");
        assert_eq!(bind_custom["cursor"], "captured");
        let bindings = bind_custom["bindings"].as_array().unwrap();
        assert!(
            bindings
                .iter()
                .any(|b| b["id"] == "jump" && b["ref"] == "jump+" && b["keys"] == json!(["KeyF"])),
            "unexpected bindings: {bindings:?}"
        );

        // 6. ui.test without run (replay button activate -> emits 'start' command)
        let test_res = (find("ui.test").handler)(
            &ctx,
            &json!({
                "inputs": [
                    {"type": "activate", "node": "begin", "atMs": 16}
                ]
            }),
        )
        .expect("ui.test");
        assert_eq!(test_res["revision"], rev1);
        assert_eq!(test_res["timeline"].as_array().unwrap().len(), 1);
        let cmds = test_res["commands"].as_array().unwrap();
        assert!(cmds.iter().any(|c| c["name"] == "start"));
        assert!(test_res["snapshot"].is_object());
        assert!(test_res["semantics"].is_array());

        // 7. ui.test with a committed run and revision mismatch validation
        let started = svc
            .call(
                "run.start",
                json!({
                    "session": sid,
                    "requestKey": "run-start-1"
                }),
            )
            .expect("run.start");
        let run_id = started["run"].as_str().unwrap().to_string();

        let (db, s) = svc.connect(&sid).unwrap();
        let ctx = AuthorCtx::new(&svc, Some((&db, &s)));
        let test_run = (find("ui.test").handler)(
            &ctx,
            &json!({
                "run": run_id,
                "revision": rev1
            }),
        )
        .expect("ui.test with run");
        assert_eq!(test_run["revision"], rev1);
        assert_eq!(test_run["sample"]["run"], run_id);
        assert_eq!(test_run["sample"]["tick"], 0);

        let mismatch = (find("ui.test").handler)(
            &ctx,
            &json!({
                "run": run_id,
                "revision": rev0
            }),
        )
        .expect_err("mismatched revision must fail");
        assert!(
            format!("{mismatch:#}").contains("requested revision does not match run"),
            "unexpected error: {mismatch:#}"
        );
    }
}
