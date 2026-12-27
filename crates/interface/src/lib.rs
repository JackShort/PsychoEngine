//! Portable layout, shaping, input and rendering data for authored interfaces.
//! The compiler is excluded from the player.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::rc::Rc;
use world::caption::Caption;
pub type Result<T> = std::result::Result<T, String>;
pub type Fields = Map<String, String>;
pub type Color = [f32; 4];
mod accessibility;
mod choice;
pub use accessibility::{Element, Elements};
pub use world::controls;
pub mod css;
mod editing;
#[cfg(feature = "compiler")]
pub mod jsx;
pub mod layout;
mod opening;
pub mod panel;
pub mod pick;
pub mod plane;
pub use draw::DrawFilter;
pub use panel::{DIEGETIC_ID, Diegetic, RaySurfaceHit};
pub use pick::{RayPickOutcome, RayTarget};
pub const MAX_EDIT_BYTES: usize = editing::MAX_BYTES;
pub const UI_VM_STEP_LIMIT: u32 = 64_000_000;
const MAX_SELECTIONS: usize = 4096;
const MAX_COMMANDS: usize = 16_384;
const MAX_OVERLAYS: usize = 1024;
const MAX_VIEWPORT_VARS: usize = 1024;
mod drag;
mod spans;
mod tabs;
fn one() -> f32 {
    1.
}
fn language() -> String {
    "en".into()
}
fn dims() -> [f32; 2] {
    [1280., 720.]
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Viewport {
    pub size: [f32; 2],
    pub safe_area: [f32; 4],
    pub scale: f32,
    pub text_scale: f32,
    pub pixel_ratio: f32,
    pub locale: String,
    pub theme: String,
    pub reduced_motion: bool,
    pub contrast: bool,
    /// A program that reads the screen aloud asks for this interface. Its rows then say more.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub screen_reader: bool,
    pub variables: Fields,
}
impl Default for Viewport {
    fn default() -> Self {
        Self {
            size: dims(),
            safe_area: [0.; 4],
            scale: one(),
            text_scale: one(),
            pixel_ratio: one(),
            // A missing locale follows the packaged default just as an
            // unset browser preference does. update() resolves it to "en"
            // when the project itself has no locale.
            locale: String::new(),
            theme: String::new(),
            reduced_motion: false,
            contrast: false,
            screen_reader: false,
            variables: Fields::new(),
        }
    }
}
impl Viewport {
    fn validate(&self) -> Result<()> {
        if !self.size.iter().all(|v| (16.0..=16384.0).contains(v))
            || ![self.scale, self.pixel_ratio, self.text_scale]
                .iter()
                .all(|v| (0.25..=8.).contains(v))
            || !self.safe_area.iter().all(|v| (0.0..=4096.0).contains(v))
        {
            return Err("viewport size, safe area or scale outside limits".into());
        }
        Ok(())
    }
    pub fn logical(&self) -> [f32; 2] {
        self.size.map(|v| v / self.scale)
    }
    pub fn rtl(&self) -> bool {
        matches!(
            self.locale.split('-').next(),
            Some("he" | "ar" | "fa" | "ur" | "yi")
        )
    }
}
pub mod input;
pub mod package;
pub mod text;
pub mod tree;
mod widgets;
mod window;
#[derive(Clone, PartialEq)]
struct VmInputKey {
    scroll: Map<String, f32>,
    focus: String,
    hover: String,
    drag: String,
    over: String,
    pointer: [f32; 2],
}
impl VmInputKey {
    fn of(input: &tree::Interaction) -> Self {
        Self {
            scroll: input.scroll.clone(),
            focus: input.focus.clone(),
            hover: input.hover.clone(),
            drag: input.drag.clone(),
            over: input.over.clone(),
            pointer: input.pointer,
        }
    }
    /// Whether the view would read the same, by what it read of its record.
    fn reads_like(&self, last: &Self, read: &Set<String>) -> bool {
        read.iter().all(|key| match key.as_str() {
            "scroll" => self.scroll == last.scroll,
            "focus" => self.focus == last.focus,
            "hover" => self.hover == last.hover,
            "drag" => self.drag == last.drag,
            "over" => self.over == last.over,
            "pointer" => self.pointer == last.pointer,
            _ => true,
        })
    }
}
#[derive(Clone, PartialEq)]
struct ResolveInputKey {
    focus: String,
    hover: String,
    active: String,
    contacts: Map<String, tree::Contact>,
    text: Fields,
    selections: Map<String, editing::Selection>,
    scroll: Map<String, f32>,
    composing: String,
    pinned: bool,
    popup: String,
    highlight: usize,
    carry: String,
    over: String,
}
impl ResolveInputKey {
    fn of(input: &tree::Interaction) -> Self {
        Self {
            focus: input.focus.clone(),
            hover: input.hover.clone(),
            active: input.active.clone(),
            contacts: input.contacts.clone(),
            text: input.text.clone(),
            selections: input.selections.clone(),
            scroll: input.scroll.clone(),
            composing: input.composing.clone(),
            pinned: input.pinned,
            popup: input.popup.clone(),
            highlight: input.highlight,
            carry: input.carry.clone(),
            over: input.over.clone(),
        }
    }
}
/// One isolated interface per view. No render callback holds a game reference.
pub struct Surface {
    pub package: package::Package,
    pub tree: tree::Tree,
    pub router: input::Router,
    vm: world::Rules,
    state: Value,
    local: Value,
    windows: Value,
    root: Vec<Rc<world::Piece>>,
    model: Value,
    // An immutable snapshot for the state slot of a live model. Only
    // inspection, serialization and explicit rebinding need an owned tree.
    live_state: Option<world::Lent<Value>>,
    view: Viewport,
    requested_view: Viewport,
    pub(crate) revision: u32,
    state_version: u64,
    // Populated only by a live edit, with a hard maximum of one rollback.
    backup: Option<Box<Surface>>,
    rejection: Option<Value>,
    commands: Vec<Value>,
    overlays: Vec<Value>,
    needs_view: bool,
    view_cache_valid: bool,
    last_model_keys: Set<String>,
    /// What it read of `game`, and of its own record.
    last_read_keys: Set<String>,
    /// The fields of `game.state` among them, if that is a record.
    last_state_reads: Set<String>,
    last_ui_reads: Set<String>,
    last_vm_input: Option<VmInputKey>,
    last_resolve_input: Option<ResolveInputKey>,
    last_matrix: Option<[f32; 16]>,
    diegetic: Option<Diegetic>,
    last_diegetic: Option<Diegetic>,
    last_ms: f32,
    /// The strings of a locale, and which.
    strings: Rc<Fields>,
    locale: Option<String>,
    /// How many of the last elements of `root` are overlays.
    shown_overlays: usize,
    /// Whether the interface has the name `opening` anywhere.
    names_opening: bool,
    /// The engine's own panel, which is the last of them.
    shown_opening: Option<opening::Opening>,
    /// When the save that opens began to, in the time of the view.
    opens_since: Option<f32>,
}
impl Surface {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let package = package::Package::open(bytes)?;
        let vm = world::Rules::new(&package.code)?;
        let state = package.config.initial.clone();
        let names_opening = package.code.windows(7).any(|w| w == b"opening");
        Ok(Self {
            package,
            tree: Default::default(),
            router: Default::default(),
            vm,
            state,
            local: json!({}),
            windows: json!({}),
            root: vec![],
            model: Value::Null,
            live_state: None,
            view: Viewport::default(),
            requested_view: Viewport::default(),
            revision: 1,
            state_version: 1,
            backup: None,
            rejection: None,
            commands: vec![],
            overlays: vec![],
            needs_view: true,
            view_cache_valid: false,
            last_model_keys: Set::new(),
            last_read_keys: Set::new(),
            last_state_reads: Set::new(),
            last_ui_reads: Set::new(),
            last_vm_input: None,
            last_resolve_input: None,
            last_matrix: None,
            diegetic: None,
            last_diegetic: None,
            last_ms: 0.,
            strings: Default::default(),
            locale: None,
            shown_overlays: 0,
            names_opening,
            shown_opening: None,
            opens_since: None,
        })
    }
    pub fn revision(&self) -> u32 {
        self.revision
    }
    pub fn state_version(&self) -> u64 {
        self.state_version
    }
    pub fn has_commands(&self) -> bool {
        !self.commands.is_empty()
    }
    fn invalidate_cache(&mut self) {
        self.needs_view = true;
        self.view_cache_valid = false;
        self.last_resolve_input = None;
        self.state_version = self.state_version.wrapping_add(1);
    }
    /// Configure an optional diegetic 3D curved/planar headset panel onto which
    /// screen-space UI is projected in WebXR stereo sessions.
    pub fn set_diegetic(&mut self, diegetic: Option<Diegetic>) -> Result<()> {
        if let Some(d) = &diegetic {
            d.validate()?;
        }
        if self.diegetic != diegetic {
            self.diegetic = diegetic;
        }
        Ok(())
    }
    pub fn diegetic(&self) -> Option<&Diegetic> {
        self.diegetic.as_ref()
    }
    pub fn snapshot(&self) -> Value {
        json!({"version":self.package.config.version,"state":self.state,"local":self.local,"interaction":self.router.input,"focusStack":self.router.saved_focus,"scope":self.router.scope,
       "overlays":self.overlays,"serial":self.router.serial,"model":self.bound_model(),"view":self.view,"timeMs":self.last_ms,"projection":self.last_matrix})
    }
    pub fn restore(&mut self, save: &Value) -> Result<()> {
        if save["version"] != self.package.config.version {
            return Err("incompatible UI state version".into());
        }
        if !save["state"].is_object() || !save["local"].is_object() {
            return Err("invalid UI snapshot".into());
        }
        let interaction: tree::Interaction =
            serde_json::from_value(save["interaction"].clone()).map_err(|e| e.to_string())?;
        if interaction.selections.len() > MAX_SELECTIONS
            || interaction.selections.iter().any(|(id, selection)| {
                id.is_empty()
                    || id.len() > tree::MAX_ID_LEN
                    || selection.anchor > editing::MAX_BYTES
                    || selection.caret > editing::MAX_BYTES
            })
            || interaction.composing.len() > editing::MAX_BYTES
            || interaction.popup.len() > tree::MAX_ID_LEN
            || interaction.carry.len() > tree::MAX_ID_LEN
            || interaction.over.len() > tree::MAX_ID_LEN
            || interaction
                .contacts
                .values()
                .any(|c| c.origin.iter().any(|v| !v.is_finite()))
            || interaction.highlight > choice::MAX_CHOICES
            || interaction.typed.len() > 1024
            || !interaction.typed_at.is_finite()
            || interaction.column.is_some_and(|x| !x.is_finite())
            || interaction
                .text
                .values()
                .any(|v| v.len() > editing::MAX_BYTES)
        {
            return Err("invalid UI text field snapshot".into());
        }
        self.state = save["state"].clone();
        self.local = save["local"].clone();
        self.router.input = interaction;
        self.router.scope = save["scope"].as_str().unwrap_or("").to_string();
        self.router.saved_focus =
            serde_json::from_value(save["focusStack"].clone()).map_err(|e| e.to_string())?;
        self.router.serial = save["serial"].as_u64().unwrap_or(0);
        self.overlays =
            serde_json::from_value(save["overlays"].clone()).map_err(|e| e.to_string())?;
        let view: Viewport =
            serde_json::from_value(save["view"].clone()).map_err(|e| e.to_string())?;
        let matrix =
            serde_json::from_value(save["projection"].clone()).map_err(|e| e.to_string())?;
        self.invalidate_cache();
        self.commands.clear();
        self.router.events.clear();
        self.update(
            &save["model"],
            view,
            save["timeMs"].as_f64().unwrap_or(0.) as f32,
            matrix,
        )
    }
    /// Validate the full candidate, including activation of the current screen,
    /// before swapping resources. Even syntax-valid broken views leave no trace.
    pub fn replace(&mut self, data: &[u8]) -> Result<Value> {
        let mut candidate = Self::load(data)?;
        if candidate.package.config.plane.is_some() != self.package.config.plane.is_some() {
            return Err(
                "switching between spatial and planar rendering requires a new player".into(),
            );
        }
        let before = self.package.digest.clone();
        candidate.router = self.router.clone();
        // Validate the replacement against the original platform overrides.
        // The resolved view contains values inherited from the old theme.
        let mut saved = self.snapshot();
        saved["view"] = json!(self.requested_view);
        candidate.restore(&saved)?;
        candidate.revision = self.revision + 1;
        if !candidate.commands.is_empty() {
            return Err("UI replacements cannot emit commands during mounting".into());
        }
        let mut atlas = draw::Atlas::default();
        atlas.prepare(&candidate)?;
        if atlas.dropped != 0 {
            return Err("replacement exceeds the UI atlas or draw budget".into());
        }
        self.backup = None;
        let installed = std::mem::replace(self, candidate);
        self.backup = Some(Box::new(installed));
        Ok(
            json!({"before":before,"after":self.package.digest,"revision":self.revision,"focus":self.router.input.focus,"stateRetained":true}),
        )
    }
    /// If a late-bound handler or resource fails, discard the whole proposed
    /// interface and the commands from this failed frame. The caller retries
    /// layout at its current committed game tick without replaying input.
    pub fn rollback(&mut self, error: String) -> Option<Value> {
        let mut previous = *self.backup.take()?;
        let event = self
            .router
            .events
            .iter()
            .rev()
            .find(|e| !e["action"].is_null())
            .or_else(|| self.router.events.last());
        let trigger = event.map(|e| {
            let target = e["current"]
                .as_str()
                .or_else(|| e["id"].as_str())
                .unwrap_or_default();
            json!({"kind":e["kind"],"action":e["action"],"node":target,
                "source":self.tree.get(target).map(|n|n.path.as_str())})
        });
        let report = json!({"rejected":self.package.digest,"restored":previous.package.digest,
            "revision":self.revision,"reason":error.chars().take(2048).collect::<String>(),"trigger":trigger,
            "scope":"UI state at the last swap. Gameplay remains at its committed tick."});
        previous.router.input.contacts.clear();
        previous.router.input.capture.clear();
        previous.router.input.active.clear();
        previous.router.input.drag.clear();
        previous.router.input.composing.clear();
        previous.router.events.clear();
        previous.commands.clear();
        previous.rejection = Some(report.clone());
        previous.invalidate_cache();
        *self = previous;
        Some(report)
    }
    pub fn can_rollback(&self) -> bool {
        self.backup.is_some()
    }
    pub fn event(&mut self, e: &Value) -> Result<bool> {
        self.event_with_point(e, None)
    }
    pub(crate) fn event_with_point(
        &mut self,
        e: &Value,
        point: Option<input::RoutePoint>,
    ) -> Result<bool> {
        self.needs_view = true;
        self.state_version = self.state_version.wrapping_add(1);
        match e["type"].as_str() {
            Some("reveal") => self.reveal(e),
            Some("key" | "keydown" | "gamepad" | "tab") if self.traverse_window(e)? => Ok(true),
            Some("push") => {
                if self.overlays.len() >= MAX_OVERLAYS {
                    return Err("too many test screens".into());
                }
                let overlay = &e["screen"];
                if !overlay.is_object() || overlay["tag"] != "dialog" {
                    return Err("push requires a dialog descriptor".into());
                }
                self.overlays.push(overlay.clone());
                Ok(true)
            }
            Some("pop") => {
                self.overlays.pop().ok_or("no test screen")?;
                Ok(true)
            }
            _ => {
                let routed = self.router.route_point(
                    &self.tree,
                    e,
                    &self.package.config.hot_keys,
                    point,
                );
                let raised = std::mem::take(&mut self.router.outbox);
                if self.commands.len() + raised.len() <= MAX_COMMANDS {
                    self.commands.extend(raised)
                }
                self.hear_panel();
                // Focus went to something out of sight. Lay it out where it
                // scrolls to, because the next key may already press it.
                if self.tree.get(&self.router.input.focus).is_some_and(|n| !n.visible) {
                    let model = self.bound_model();
                    self.update(&model, self.requested_view.clone(), self.last_ms, self.last_matrix)?;
                    self.needs_view = true;
                }
                routed
            }
        }
    }
    pub fn take_commands(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.commands)
    }
    pub fn digest(&self) -> String {
        world::fingerprint(&(
            &self.state,
            &self.local,
            &self.router.input,
            &self.router.saved_focus,
            &self.router.scope,
            &self.overlays,
        ))
    }
    pub fn inspect(&self, start: usize, limit: usize, hidden: bool) -> Value {
        let mut report = self.tree.inspect(
            &self.router.input,
            start.min(tree::MAX_NODES),
            limit.clamp(1, 4096),
            hidden,
        );
        report["state"] = self.state.clone();
        report["windows"] = self.window_report();
        report["bindings"] = self.bound_model();
        report["trace"] = json!(self.router.trace);
        report["digest"] = json!(self.digest());
        report["package"] = json!(self.package.digest);
        report["revision"] = json!(self.revision);
        if let Some(error) = &self.rejection {
            report["rejectedEdit"] = error.clone()
        }
        report["heapBytes"] = json!(self.vm.heap_bytes());
        report["views"] = json!(self.vm.invocations);
        report
    }
    fn resolve_viewport(&self, mut view: Viewport) -> Result<Viewport> {
        view.validate()?;
        let config = &self.package.config;
        if view.theme.is_empty() {
            view.theme = config.theme.clone()
        }
        if view.locale.is_empty() {
            view.locale = if config.locale.is_empty() {
                language()
            } else {
                config.locale.clone()
            }
        }
        if let Some(theme) = config.themes.get(&view.theme) {
            for (k, v) in theme {
                view.variables.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if view.variables.len() > MAX_VIEWPORT_VARS
            || view.variables.keys().any(|k| !k.starts_with("--"))
        {
            return Err("viewport overrides must be CSS variables".into());
        }
        Ok(view)
    }
    fn bound_model(&self) -> Value {
        let mut model = self.model.clone();
        if let Some(state) = &self.live_state {
            model["state"] = Value::clone(state);
        }
        model
    }
    fn reads_input_like(&self, now: &VmInputKey) -> bool {
        self.last_vm_input.as_ref().is_some_and(|last| now.reads_like(last, &self.last_ui_reads))
    }
    /// Whether all that the last view read of `game` is still the same.
    fn reads_game_like(&self, game: &serde_json::Map<String, Value>, live: Option<&Value>) -> bool {
        game.len() == self.last_model_keys.len()
            && game.keys().all(|k| self.last_model_keys.contains(k))
            && self.last_read_keys.iter().all(|k| match (k.as_str(), game.get(k)) {
                ("state", Some(state)) => self.reads_state_like(live.unwrap_or(state)),
                (_, v) => v == self.model.get(k),
            })
    }
    /// Whether all that the last view read of `game.state` is still the same. It can tell which
    /// fields there are, too.
    fn reads_state_like(&self, state: &Value) -> bool {
        // JS observes key order (Object.keys, JSON.stringify). Value's
        // equality ignores insertion order, even inside an array.
        fn same(a: &Value, b: &Value) -> bool {
            if std::ptr::eq(a, b) {
                return true;
            }
            match (a, b) {
                (Value::Object(a), Value::Object(b)) => a.len() == b.len()
                    && a.iter().zip(b).all(|((k, v), (l, w))| k == l && same(v, w)),
                (Value::Array(a), Value::Array(b)) => a.len() == b.len()
                    && a.iter().zip(b).all(|(v, w)| same(v, w)),
                _ => a == b,
            }
        }
        match (self.live_state.as_deref().or_else(|| self.model.get("state")), state) {
            (Some(Value::Object(old)), Value::Object(now)) if !self.vm.takes_state_whole() => {
                old.len() == now.len()
                    && old.keys().eq(now.keys())
                    && self.last_state_reads.iter().all(|k| match (old.get(k), now.get(k)) {
                        (Some(v), Some(w)) => same(v, w),
                        (None, None) => true,
                        _ => false,
                    })
            }
            (old, now) => old.is_some_and(|v| same(v, now)),
        }
    }
    fn can_skip_vm_model(&self, model: &Value, view: &Viewport, vm_input: &VmInputKey) -> bool {
        if !self.view_cache_valid
            || self.needs_view
            || !self.router.events.is_empty()
            || view != &self.view
            || view != &self.tree.viewport
            || !self.reads_input_like(vm_input)
            || self.untold(model.get("opening"), &self.last_read_keys) != self.shown_opening
        {
            return false;
        }
        model.as_object().is_some_and(|game| self.reads_game_like(game, None))
    }
    fn can_skip_vm_world(
        &self,
        platform: &Value,
        run: &world::Run,
        view: &Viewport,
        vm_input: &VmInputKey,
    ) -> bool {
        if !self.view_cache_valid
            || self.needs_view
            || !self.router.events.is_empty()
            || view != &self.view
            || view != &self.tree.viewport
            || !self.reads_input_like(vm_input)
            || self.untold(platform.get("opening"), &self.last_read_keys) != self.shown_opening
        {
            return false;
        }
        let Some(plat) = platform.as_object() else {
            return false;
        };
        let Some(game) = &run.state.play else {
            return false;
        };
        let world_keys: &[&str] = if game.level.is_some() {
            &["tick", "outcome", "state", "hud", "camera", "level"]
        } else {
            &["tick", "outcome", "state", "hud", "camera"]
        };
        // Exact key-set match ensures no previously missing key (e.g. `g.network`)
        // appeared and no previously present key disappeared.
        if !plat.keys().all(|k| self.last_model_keys.contains(k))
            || !world_keys.iter().all(|k| self.last_model_keys.contains(*k))
            || !self
                .last_model_keys
                .iter()
                .all(|k| plat.contains_key(k) || world_keys.contains(&k.as_str()))
        {
            return false;
        }
        // What the last view read is still in the model that it was given.
        for k in &self.last_read_keys {
            let same = match k.as_str() {
                "tick" => {
                    self.model.get("tick").and_then(Value::as_u64)
                        == Some(u64::from(run.state.tick))
                }
                "outcome" => {
                    self.model.get("outcome") == Some(&json!(run.state.result))
                }
                "state" => self.reads_state_like(&game.state),
                "hud" => self.model.get("hud") == Some(&game.ui),
                "camera" => {
                    self.model.get("camera") == Some(&json!(game.camera))
                }
                "level" if game.level.is_some() => {
                    game.level.as_ref().map(|l| l.summary()).as_ref()
                        == self.model.get("level")
                }
                _ => plat.get(k) == self.model.get(k),
            };
            if !same {
                return false;
            }
        }
        true
    }
    fn finish_update(
        &mut self,
        time: f32,
        matrix: Option<[f32; 16]>,
        ran_resolve: bool,
    ) -> Result<()> {
        if !ran_resolve {
            let resolve_input = ResolveInputKey::of(&self.router.input);
            let need_resolve = self.tree.version == 0
                || self.view != self.tree.viewport
                || self.last_resolve_input.as_ref() != Some(&resolve_input)
                || self.diegetic != self.last_diegetic
                || (self.last_ms != time && self.tree.has_active_motion(time))
                || (matrix != self.last_matrix
                    && (self.diegetic.is_some() || self.tree.has_spatial()));
            if need_resolve {
                self.tree.resolve_with_diegetic(
                    &mut self.package,
                    &self.root,
                    &self.router.input,
                    &self.strings,
                    self.view.clone(),
                    time,
                    matrix,
                    self.diegetic.as_ref(),
                )?;
                self.last_resolve_input = Some(resolve_input);
            }
        }
        let prior = ResolveInputKey::of(&self.router.input);
        self.router.reconcile(&self.tree);
        let reconciled = ResolveInputKey::of(&self.router.input);
        if prior != reconciled {
            self.state_version = self.state_version.wrapping_add(1);
            self.tree.resolve_with_diegetic(
                &mut self.package,
                &self.root,
                &self.router.input,
                &self.strings,
                self.view.clone(),
                time,
                matrix,
                self.diegetic.as_ref(),
            )?;
            self.last_resolve_input = Some(reconciled);
        }
        self.tree.time = time;
        self.last_ms = time;
        self.last_matrix = matrix;
        self.last_diegetic = self.diegetic.clone();
        Ok(())
    }
    /// What handlers and the view are given, but for `game`.
    fn view_input(&self, strings: &Fields, view: &Viewport) -> serde_json::Map<String, Value> {
        let input = &self.router.input;
        let Value::Object(ui) = json!({"state":self.state,"local":self.local,"events":self.router.events,
            "scroll":input.scroll,"focus":input.focus,"hover":input.hover,
            "drag":input.drag,"over":input.over,"pointer":input.pointer,
            "strings":strings,"viewport":view,"rtl":view.rtl(),"reducedMotion":view.reduced_motion})
        else {
            unreachable!()
        };
        ui
    }
    /// Run handlers and view with nothing known from before, and compare.
    #[cfg(test)]
    fn compare_with_a_full_run(
        &mut self,
        reply: &world::ViewReply,
        ui: serde_json::Map<String, Value>,
        game: Option<serde_json::Map<String, Value>>,
    ) {
        let counts = (self.vm.invocations, self.vm.evaluated);
        let (full, _) = self.vm.show(ui, game, &[], false, UI_VM_STEP_LIMIT).unwrap();
        (self.vm.invocations, self.vm.evaluated) = counts;
        let own = &self.root[..self.root.len() - self.shown_overlays];
        assert_eq!(reply.commands, full.commands);
        if let Some(tree) = &reply.tree {
            assert_eq!(tree, full.tree.as_ref().unwrap());
            assert_eq!([&reply.state, &reply.local, &reply.windows], [&full.state, &full.local, &full.windows]);
        } else {
            assert_eq!(own, full.tree.unwrap());
            assert_eq!([&self.state, &self.local, &self.windows], [&full.state, &full.local, &full.windows]);
        }
    }
    fn eval_and_commit(
        &mut self,
        model_val: Value,
        live: Option<world::Lent<Value>>,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
    ) -> Result<()> {
        let vm_input = VmInputKey::of(&self.router.input);
        let config = &self.package.config;
        let strings = if self.locale.as_ref() == Some(&view.locale) {
            self.strings.clone()
        } else {
            let mut strings = config.strings.get("en").cloned().unwrap_or_default();
            if let Some(regional) = config
                .strings
                .get(view.locale.split('-').next().unwrap_or(""))
            {
                strings.extend(regional.clone())
            }
            if let Some(local) = config.strings.get(&view.locale) {
                strings.extend(local.clone())
            }
            Rc::new(strings)
        };
        let had_events = !self.router.events.is_empty();
        let mut ui = self.view_input(&strings, &view);
        let mut plain = Value::Null;
        let game = match model_val {
            Value::Object(map) => Some(map),
            other => {
                ui.insert("game".into(), other.clone());
                plain = other;
                None
            }
        };
        // The view would return the same again, unless a handler changes something.
        let known = self.view_cache_valid
            && view == self.view
            && Rc::ptr_eq(&strings, &self.strings)
            && !self.last_ui_reads.contains("events")
            && self.reads_input_like(&vm_input)
            && game.as_ref().is_some_and(|game| self.reads_game_like(game, live.as_deref()));
        #[cfg(test)]
        let anew = {
            let mut copy = game.clone();
            if let (Some(model), Some(state)) = (&mut copy, &live) {
                model.insert("state".into(), Value::clone(state));
            }
            (ui.clone(), copy)
        };
        let own = &self.root[..self.root.len() - self.shown_overlays];
        let (reply, game) = if known && !had_events {
            (world::ViewReply { commands: json!([]), settled: true, ..Default::default() }, game)
        } else {
            self.vm.show_lent(ui, game, live.as_ref(), own, known, UI_VM_STEP_LIMIT)?
        };
        #[cfg(test)]
        self.compare_with_a_full_run(&reply, anew.0, anew.1);
        let tracked = game.is_some();
        let model_out = game.map_or(plain, Value::Object);
        let shown = reply.tree.is_some();
        if shown {
            window::validate(&reply.windows)?;
            if !reply.state.is_object() || !reply.local.is_object() {
                return Err("UI state must be a record".into());
            }
        }
        let Value::Array(mut commands) = reply.commands else {
            return Err("expected a command array".into());
        };
        if self.slip(&self.router.events, time) {
            commands.retain(|c| c["kind"] != "platform" || c["name"] != "cancelLoad");
        }
        if commands.len() + self.commands.len() > MAX_COMMANDS {
            return Err("too many UI actions".into());
        }
        for cmd in &commands {
            match cmd["kind"].as_str() {
                Some("input") => {
                    if !cmd["name"].as_str().is_some_and(world::valid_id)
                        || !cmd["value"].as_f64().is_some_and(|v| v.abs() <= 1.)
                    {
                        return Err("emit requires an action ID with value from -1 to 1".into());
                    }
                }
                Some("platform") => {
                    if !cmd["name"].as_str().is_some_and(world::valid_id) {
                        return Err("command expects a platform action ID".into());
                    }
                    if cmd["name"] == "camera" {
                        let lens = &cmd["data"]["lens"];
                        if !lens["grade"].is_null()
                            || !lens["optics"].is_null()
                            || !lens["arm"].is_null()
                        {
                            let checked: world::Lens = serde_json::from_value(lens.clone())
                                .map_err(|e| format!("invalid camera lens: {e}"))?;
                            checked.validate()?;
                        }
                    }
                }
                Some("event") => {
                    if !cmd["event"].is_object() {
                        return Err("send expects an event record".into());
                    }
                }
                _ => return Err("invalid interface command".into()),
            }
        }
        let own = &self.root[..self.root.len() - self.shown_overlays];
        let mut root = reply.tree.unwrap_or_else(|| own.to_vec());
        for overlay in &self.overlays {
            let old = self.root.get(root.len());
            root.push(world::Piece::of(overlay).kept(old));
        }
        let opening = self.untold(model_out.get("opening"), if shown { &reply.read[1] } else { &self.last_read_keys });
        if let Some(panel) = opening {
            let old = self.root.get(root.len());
            root.push(world::Piece::of(&panel.piece(&view.locale)).kept(old));
        }
        let state_mutated = shown && (reply.state != self.state || reply.local != self.local);
        let resolve_input = ResolveInputKey::of(&self.router.input);
        let need_resolve = self.tree.version == 0
            || root.len() != self.root.len()
            || root.iter().zip(&self.root).any(|(a, b)| !Rc::ptr_eq(a, b))
            || view != self.view
            || view != self.tree.viewport
            || !Rc::ptr_eq(&strings, &self.strings)
            || self.diegetic != self.last_diegetic
            || self.last_resolve_input.as_ref() != Some(&resolve_input)
            || (self.last_ms != time && self.tree.has_active_motion(time))
            || (matrix != self.last_matrix
                && (self.diegetic.is_some() || self.tree.has_spatial()));
        if need_resolve {
            self.tree.resolve_with_diegetic(
                &mut self.package,
                &root,
                &self.router.input,
                &strings,
                view.clone(),
                time,
                matrix,
                self.diegetic.as_ref(),
            )?;
            self.last_resolve_input = Some(resolve_input);
        }
        self.commands.extend(commands);
        if state_mutated || had_events {
            self.state_version = self.state_version.wrapping_add(1);
        }
        if shown {
            (self.state, self.local, self.windows) = (reply.state, reply.local, reply.windows);
        }
        self.shown_overlays = self.overlays.len() + usize::from(opening.is_some());
        self.shown_opening = opening;
        self.opens(model_out.get("opening").is_some_and(Value::is_object), time);
        self.strings = strings;
        self.locale = Some(view.locale.clone());
        self.view = view;
        self.root = root;
        self.router.events.clear();
        self.needs_view = false;
        self.view_cache_valid = reply.settled && tracked && !state_mutated;
        self.last_vm_input = Some(vm_input);
        if shown {
            [self.last_ui_reads, self.last_read_keys, self.last_state_reads] = reply.read;
            self.last_model_keys = model_out.as_object().into_iter().flat_map(|m| m.keys().cloned()).collect();
        }
        self.model = model_out;
        self.live_state = live;
        self.finish_update(time, matrix, need_resolve)
    }
    pub fn update(
        &mut self,
        model: &Value,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
    ) -> Result<()> {
        if !time.is_finite() || time < 0. {
            return Err("invalid presentation time".into());
        }
        let view = if self.view_cache_valid && view == self.requested_view {
            self.view.clone()
        } else {
            let resolved = self.resolve_viewport(view.clone())?;
            self.requested_view = view;
            resolved
        };
        let model = &*translated(model, &view.locale);
        let vm_input = VmInputKey::of(&self.router.input);
        if self.can_skip_vm_model(model, &view, &vm_input) {
            #[cfg(test)]
            {
                let reply = world::ViewReply { commands: json!([]), ..Default::default() };
                let ui = self.view_input(&self.strings, &self.view);
                self.compare_with_a_full_run(&reply, ui, model.as_object().cloned());
            }
            self.model = model.clone();
            self.live_state = None;
            return self.finish_update(time, matrix, false);
        }
        self.eval_and_commit(model.clone(), None, view, time, matrix)
    }
    /// Update the interface directly against the live simulation without cloning
    /// unread world fields (such as `game.state`) when all read dependencies are
    /// unchanged.
    pub fn update_with_world(
        &mut self,
        platform_model: &Value,
        run: &world::Run,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
    ) -> Result<()> {
        if !time.is_finite() || time < 0. {
            return Err("invalid presentation time".into());
        }
        let view = if self.view_cache_valid && view == self.requested_view {
            self.view.clone()
        } else {
            let resolved = self.resolve_viewport(view.clone())?;
            self.requested_view = view;
            resolved
        };
        let subtitled = subtitled(platform_model, run);
        let platform_model = &*translated(&subtitled, &view.locale);
        let vm_input = VmInputKey::of(&self.router.input);
        if self.can_skip_vm_world(platform_model, run, &view, &vm_input) {
            if let Some(obj) = self.model.as_object_mut() {
                if let Some(plat) = platform_model.as_object() {
                    for (k, v) in plat {
                        if !matches!(
                            k.as_str(),
                            "tick" | "outcome" | "state" | "hud" | "camera" | "level"
                        ) && obj.get(k) != Some(v)
                        {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                }
                obj.insert("tick".into(), json!(run.state.tick));
                obj.insert("state".into(), Value::Null);
                self.live_state = run.state.play.as_ref().map(|game| game.state.clone());
            }
            return self.finish_update(time, matrix, false);
        }
        let mut bound = platform_model.clone();
        let live = run.state.play.as_ref().map(|game| game.state.clone());
        bind_state(&mut bound, run, live.is_some());
        self.eval_and_commit(bound, live, view, time, matrix)
    }
}
pub mod draw;
#[cfg(all(test, feature = "compiler"))]
mod tests;
/// The model with its caption in the language of the reader, if that comes in several.
fn translated<'a>(model: &'a Value, locale: &str) -> Cow<'a, Value> {
    let Some(caption) = model.get("caption").filter(|v| v.is_object()) else { return Cow::Borrowed(model) };
    let text = Caption::deserialize(caption).map_or_else(|_| String::new(), |c| c.read(locale).to_owned());
    let mut model = model.clone();
    model["caption"] = json!(text);
    Cow::Owned(model)
}
/// The model with the line of the sequence that the game plays, which goes before the caption of a sound.
fn subtitled<'a>(model: &'a Value, run: &world::Run) -> Cow<'a, Value> {
    let Some(line) = run.subtitle() else { return Cow::Borrowed(model) };
    let mut model = model.clone();
    model["caption"] = json!(line);
    Cow::Owned(model)
}
/// Write the committed portion of the view model. This intentionally
/// leaves local platform settings, selection, phase and input intact.
pub fn bind_world(model: &mut Value, run: &world::Run) {
    bind_state(model, run, false);
    if let Some(line) = run.subtitle() {
        model["caption"] = json!(line)
    }
}
fn bind_state(model: &mut Value, run: &world::Run, lent: bool) {
    let state = &run.state;
    model["tick"] = json!(state.tick);
    model["outcome"] = json!(state.result);
    if let Some(game) = &state.play {
        model["state"] = if lent { Value::Null } else { Value::clone(&game.state) };
        model["hud"] = game.ui.clone();
        model["camera"] = json!(game.camera);
        if let Some(level) = &game.level {
            model["level"] = level.summary()
        }
    } else {
        model["hud"] = run.hud();
    }
}
