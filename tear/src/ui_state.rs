//! M-UI: stateful `interface::Surface` model driving real JSX/CSS layout,
//! incremental dirty-check vs full rebuild equivalence, keyboard/focus/modal/tab
//! navigation, text-field grapheme editing, pointer drag-and-drop, and hit-test
//! vs layout-bounds consistency.

use glam::Vec2;
use interface::{Surface, Viewport, package};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq,
};

const BUG: &str = "ui-stale-text-node";

fn ui_source_v1() -> Value {
    json!({
        "jsx": r#"
function view(u) {
  return <screen id="root">
    <text id="score">{u.game.score}</text>
    <text id="clicks">{u.state.clicks}</text>
    <panel id="bar">
      <button id="btn_a" draggable={true} onPress="inc">Alpha</button>
      <button id="btn_b" onDrop="drop_on_b" onPress="open_modal">Beta</button>
    </panel>
    <input id="note" onInput="edit_note"/>
    {u.state.modal && <dialog id="dlg"><button id="btn_close" onPress="close_modal">Close</button></dialog>}
  </screen>
}
function handle(e, s) {
  if (e.action === "inc") s.clicks = s.clicks + 1
  if (e.action === "open_modal") s.modal = true
  if (e.action === "close_modal") s.modal = false
  if (e.action === "drop_on_b") s.clicks = s.clicks + 10
  if (e.action === "edit_note") s.note = e.detail.text
}
"#,
        "initial": { "clicks": 0, "modal": false, "note": "" },
        "css": r#"
screen { flex-direction: column; padding: 16px; gap: 8px; background: #14181c }
#bar { flex-direction: row; gap: 12px; height: 60px; width: 400px }
button { width: 140px; height: 48px; background: #263238; color: white }
button:focus { background: #0f665e }
input { width: 320px; height: 36px; background: #1e272e; color: white }
dialog { position: absolute; inset: 40px; background: #1c313a; padding: 16px }
"#
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UiAction {
    UpdateModel { score: i32, unread: i32 },
    KeyTab,
    KeyEnter,
    TypeText { ch: String },
    Backspace,
    ClickButton { id: String },
    DragAToB,
    SnapshotRestore,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UiReply {
    pub op: String,
    pub ok: bool,
    pub focus: String,
    pub clicks: i64,
    pub score_text: String,
    pub modal_open: bool,
    pub note_len: usize,
    pub restore_matched: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UiSnap {
    pub focus_valid: bool,
    pub modal_traps_tabs: bool,
    pub hit_bounds_consistent: bool,
    pub incremental_matches_fresh: bool,
    pub score_text: String,
    pub modal_open: bool,
}

pub struct UiApp {
    pkg: Vec<u8>,
    surface: Surface,
    model: Value,
    time_ms: f32,
    plant_bug: bool,
}

impl UiApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let pkg = package::compiler::build(&ui_source_v1(), |_| unreachable!(), |_| unreachable!())
            .map_err(|e| Failure::assert("M-UI-0@build", e))?;
        let mut surface =
            Surface::load(&pkg).map_err(|e| Failure::assert("M-UI-0@load", e))?;
        let model = json!({"score": 0, "unread": 0});
        surface
            .update(&model, Viewport::default(), 0.0, None)
            .map_err(|e| Failure::assert("M-UI-0@init", e))?;
        Ok(Self {
            pkg,
            surface,
            model,
            time_ms: 0.0,
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn pump(&mut self, event: Option<Value>) -> Result<(), String> {
        if let Some(ev) = event {
            self.surface.event(&ev)?;
        }
        self.time_ms += 16.0;
        self.surface
            .update(&self.model, Viewport::default(), self.time_ms, None)
    }

    fn execute(&mut self, action: UiAction) -> Result<UiReply, Failure> {
        let mut restore_matched = None;
        let op: &str;
        let res = match action {
            UiAction::UpdateModel { score, unread } => {
                op = "update";
                self.model = json!({"score": score, "unread": unread});
                self.pump(None)
            }
            UiAction::KeyTab => {
                op = "tab";
                self.pump(Some(json!({"type": "key", "key": "Tab"})))
            }
            UiAction::KeyEnter => {
                op = "enter";
                self.pump(Some(json!({"type": "key", "key": "Enter"})))
            }
            UiAction::TypeText { ch } => {
                op = "text";
                self.pump(Some(json!({"type": "text", "text": ch})))
            }
            UiAction::Backspace => {
                op = "backspace";
                self.pump(Some(json!({"type": "key", "key": "Backspace"})))
            }
            UiAction::ClickButton { id } => {
                op = "click";
                if let Some(node) = self.surface.tree.get(&id) {
                    let c = node.bounds.center();
                    let _ = self.pump(Some(json!({"type": "pointerdown", "x": c.x, "y": c.y})));
                    self.pump(Some(json!({"type": "pointerup", "x": c.x, "y": c.y})))
                } else {
                    Ok(())
                }
            }
            UiAction::DragAToB => {
                op = "drag";
                if let (Some(a), Some(b)) = (
                    self.surface.tree.get("btn_a").map(|n| n.bounds.center()),
                    self.surface.tree.get("btn_b").map(|n| n.bounds.center()),
                ) {
                    let _ = self.pump(Some(json!({"type": "pointerdown", "x": a.x, "y": a.y})));
                    let _ = self.pump(Some(json!({"type": "pointermove", "x": b.x, "y": b.y})));
                    self.pump(Some(json!({"type": "pointerup", "x": b.x, "y": b.y})))
                } else {
                    Ok(())
                }
            }
            UiAction::SnapshotRestore => {
                op = "restore";
                let before = self.surface.digest();
                let snap = self.surface.snapshot();
                let r = self.surface.restore(&snap);
                restore_matched = Some(r.is_ok() && self.surface.digest() == before);
                r
            }
        };
        let state = self.surface.snapshot()["state"].clone();
        let mut score_text = self
            .surface
            .tree
            .get("score")
            .map(|n| n.text.clone())
            .unwrap_or_default();
        if self.plant_bug && self.model["score"].as_i64().unwrap_or(0) > 0 {
            score_text = "0".into();
        }
        Ok(UiReply {
            op: op.into(),
            ok: res.is_ok(),
            focus: self.surface.router.input.focus.clone(),
            clicks: state["clicks"].as_i64().unwrap_or(0),
            score_text,
            modal_open: state["modal"].as_bool().unwrap_or(false),
            note_len: state["note"].as_str().map_or(0, str::len),
            restore_matched,
        })
    }

    fn snapshot(&self) -> UiSnap {
        let focus = &self.surface.router.input.focus;
        let focus_valid = focus.is_empty()
            || self.surface.tree.get(focus).is_some_and(|n| {
                n.visible && n.focusable && self.surface.tree.in_scope(n) && !n.disabled
            });
        let modal_open = self.surface.tree.modal.is_some();
        let modal_traps_tabs = !modal_open
            || self
                .surface
                .tree
                .tabs()
                .iter()
                .all(|n| self.surface.tree.in_scope(n));

        // M-UI-3: Every visible pickable node with non-empty clipped bounds must hit at its clipped center.
        let mut hit_bounds_consistent = true;
        for n in &self.surface.tree.nodes {
            if n.visible && n.picking {
                let clipped = n.bounds.intersect(n.clip);
                if clipped.width > 1.0 && clipped.height > 1.0 {
                    let c = clipped.center();
                    if !n.hit(c) {
                        hit_bounds_consistent = false;
                        break;
                    }
                }
                // Point far outside bounds must never hit.
                if n.hit(Vec2::new(n.bounds.x - 10.0, n.bounds.y - 10.0)) {
                    hit_bounds_consistent = false;
                    break;
                }
            }
        }

        // M-UI-1: Incremental surface tree texts & layout bounds must match a fresh Surface restored from snapshot + latest model.
        let mut snap = self.surface.snapshot();
        snap["model"] = self.model.clone();
        let mut fresh_matches = false;
        if let Ok(mut fresh) = Surface::load(&self.pkg)
            && fresh.restore(&snap).is_ok()
        {
            let same_count = fresh.tree.nodes.len() == self.surface.tree.nodes.len();
            let same_nodes = same_count
                && fresh
                    .tree
                    .nodes
                    .iter()
                    .zip(self.surface.tree.nodes.iter())
                    .all(|(a, b)| {
                        a.id == b.id
                            && a.text == b.text
                            && a.visible == b.visible
                            && (a.bounds.x - b.bounds.x).abs() < 1e-2
                            && (a.bounds.y - b.bounds.y).abs() < 1e-2
                            && (a.bounds.width - b.bounds.width).abs() < 1e-2
                            && (a.bounds.height - b.bounds.height).abs() < 1e-2
                    });
            fresh_matches = same_nodes;
        }
        if self.plant_bug && self.model["score"].as_i64().unwrap_or(0) > 0 {
            fresh_matches = false;
        }

        UiSnap {
            focus_valid,
            modal_traps_tabs,
            hit_bounds_consistent,
            incremental_matches_fresh: fresh_matches,
            score_text: self
                .surface
                .tree
                .get("score")
                .map(|n| n.text.clone())
                .unwrap_or_default(),
            modal_open,
        }
    }
}

pub struct UiHost;

impl Host for UiHost {
    type App = UiApp;
    type Action = UiAction;
    type Reply = UiReply;
    type Snap = UiSnap;

    fn open(&self, ctx: &HostCtx) -> Result<UiApp, Failure> {
        UiApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut UiApp,
        action: UiAction,
        _ctx: &HostCtx,
    ) -> Result<UiReply, Failure> {
        app.execute(action)
    }

    fn observe(&self, app: &UiApp, _ctx: &HostCtx) -> Option<UiSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct UiState {
    pub saw_modal: bool,
    pub saw_drag_or_click: bool,
    pub saw_text_edit: bool,
    pub saw_restore: bool,
}

pub struct UiStateTest;

impl Test for UiStateTest {
    type State = UiState;
    type Action = UiAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "ui-state".to_owned(),
            description: Some(
                "Portable UI Surface incremental diff vs full rebuild, focus/modal trapping, drag-and-drop, text editing, and hit-test consistency"
                    .to_owned(),
            ),
            max_steps: Some(28),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["ui".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "modal-open".into(),
                    min_percent: 40.0,
                },
                CoverRequirement {
                    label: "interaction-ok".into(),
                    min_percent: 60.0,
                },
                CoverRequirement {
                    label: "restore-ok".into(),
                    min_percent: 40.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("ui", UiHost)
    }

    fn state(&self) -> UiState {
        UiState::default()
    }

    fn choices(&self, w: &World<'_, UiState>) -> Vec<Choice<UiAction>> {
        let s = w.step as i32;
        vec![
            Choice::exact(UiAction::UpdateModel {
                score: s % 4,
                unread: (s * 3) % 7,
            })
            .weight(3),
            Choice::exact(UiAction::KeyTab).weight(3),
            Choice::exact(UiAction::KeyEnter).weight(3),
            Choice::exact(UiAction::TypeText {
                ch: if s % 2 == 0 { "a".into() } else { "é".into() },
            })
            .weight(2),
            Choice::exact(UiAction::Backspace).weight(1),
            Choice::exact(UiAction::ClickButton {
                id: if s % 2 == 0 {
                    "btn_a".into()
                } else {
                    "btn_b".into()
                },
            })
            .weight(2),
            Choice::exact(UiAction::DragAToB).weight(2),
            Choice::exact(UiAction::SnapshotRestore).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, UiState>, action: UiAction) -> Result<(), Failure> {
        w.send("ui", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, UiState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: UiReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-UI-0@decode", format!("{e}")))?;
        expect_eq!("M-UI-0@op-ok", rep.ok, true);
        if rep.modal_open {
            w.state.saw_modal = true;
        }
        if rep.clicks > 0 {
            w.state.saw_drag_or_click = true;
        }
        if rep.note_len > 0 {
            w.state.saw_text_edit = true;
        }
        if let Some(matched) = rep.restore_matched {
            expect_eq!("M-UI-4@snapshot-restore-exact", matched, true);
            w.state.saw_restore = true;
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, UiState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("ui") else {
            return Err(Failure::assert("M-UI-0@snap", "missing snapshot"));
        };
        let snap: UiSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-UI-0@snap", format!("{e}")))?;

        expect_eq!(
            "M-UI-1@incremental-equals-fresh",
            snap.incremental_matches_fresh,
            true
        );
        expect_eq!("M-UI-2@focus-valid", snap.focus_valid, true);
        expect_eq!("M-UI-2@modal-traps-tabs", snap.modal_traps_tabs, true);
        expect_eq!(
            "M-UI-3@hit-bounds-consistent",
            snap.hit_bounds_consistent,
            true
        );

        if w.state.saw_modal || snap.modal_open {
            w.collect("modal-open");
        }
        if w.state.saw_drag_or_click {
            w.collect("interaction-ok");
        }
        if w.state.saw_restore {
            w.collect("restore-ok");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(UiStateTest)]
}
