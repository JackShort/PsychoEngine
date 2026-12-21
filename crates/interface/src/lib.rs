//! Portable layout, shaping, input and rendering data for authored interfaces.
//! The compiler is excluded from the player.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
pub type Result<T> = std::result::Result<T, String>;
pub type Fields = Map<String, String>;
pub type Color = [f32; 4];
mod accessibility;
mod choice;
pub mod controls;
pub mod css;
mod editing;
#[cfg(feature = "compiler")]
pub mod jsx;
pub mod layout;
pub mod panel;
pub mod pick;
pub mod plane;
pub use draw::DrawFilter;
pub use panel::{DIEGETIC_ID, Diegetic, RaySurfaceHit};
pub use pick::{RayPickOutcome, RayTarget};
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
            variables: Fields::new(),
        }
    }
}
impl Viewport {
    fn validate(&self) -> Result<()> {
        if !self.size.iter().all(|v| (16.0..=8192.0).contains(v))
            || ![self.scale, self.pixel_ratio, self.text_scale]
                .iter()
                .all(|v| (0.25..=4.).contains(v))
            || !self.safe_area.iter().all(|v| (0.0..=1024.0).contains(v))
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
use world::OrderPolicy;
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
    root: Value,
    model: Value,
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
    last_read_keys: Set<String>,
    last_read_values: Map<String, Value>,
    last_vm_input: Option<VmInputKey>,
    last_resolve_input: Option<ResolveInputKey>,
    last_matrix: Option<[f32; 16]>,
    diegetic: Option<Diegetic>,
    last_diegetic: Option<Diegetic>,
    last_ms: f32,
    strings: Fields,
}
impl Surface {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let package = package::Package::open(bytes)?;
        let vm = world::Rules::new(&package.code)?;
        let state = package.config.initial.clone();
        Ok(Self {
            package,
            tree: Default::default(),
            router: Default::default(),
            vm,
            state,
            local: json!({}),
            windows: json!({}),
            root: json!([]),
            model: Value::Null,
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
            last_read_values: Map::new(),
            last_vm_input: None,
            last_resolve_input: None,
            last_matrix: None,
            diegetic: None,
            last_diegetic: None,
            last_ms: 0.,
            strings: Fields::new(),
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
       "overlays":self.overlays,"serial":self.router.serial,"model":self.model,"view":self.view,"timeMs":self.last_ms,"projection":self.last_matrix})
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
        if interaction.selections.len() > 1024
            || interaction.selections.iter().any(|(id, selection)| {
                id.is_empty()
                    || id.len() > 192
                    || selection.anchor > editing::MAX_BYTES
                    || selection.caret > editing::MAX_BYTES
            })
            || interaction.composing.len() > editing::MAX_BYTES
            || interaction.popup.len() > 192
            || interaction.carry.len() > 192
            || interaction.over.len() > 192
            || interaction
                .contacts
                .values()
                .any(|c| c.origin.iter().any(|v| !v.is_finite()))
            || interaction.highlight > 256
            || interaction.typed.len() > 256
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
                if self.overlays.len() >= 8 {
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
                if self.commands.len() + raised.len() <= 128 {
                    self.commands.extend(raised)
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
            start.min(1024),
            limit.clamp(1, 128),
            hidden,
        );
        report["state"] = self.state.clone();
        report["windows"] = self.window_report();
        report["bindings"] = self.model.clone();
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
        if view.variables.len() > 128 || view.variables.keys().any(|k| !k.starts_with("--")) {
            return Err("viewport overrides must be CSS variables".into());
        }
        Ok(view)
    }
    fn can_skip_vm_model(&self, model: &Value, view: &Viewport, vm_input: &VmInputKey) -> bool {
        if !self.view_cache_valid
            || self.needs_view
            || !self.router.events.is_empty()
            || view != &self.view
            || view != &self.tree.viewport
            || self.last_vm_input.as_ref() != Some(vm_input)
        {
            return false;
        }
        let Some(obj) = model.as_object() else {
            return false;
        };
        if obj.len() != self.last_model_keys.len()
            || !obj.keys().all(|k| self.last_model_keys.contains(k))
        {
            return false;
        }
        self.last_read_keys
            .iter()
            .all(|k| obj.get(k) == self.last_read_values.get(k))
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
            || self.last_vm_input.as_ref() != Some(vm_input)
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
        for k in &self.last_read_keys {
            let same = match k.as_str() {
                "tick" => {
                    self.last_read_values.get("tick").and_then(Value::as_u64)
                        == Some(u64::from(run.state.tick))
                }
                "outcome" => {
                    self.last_read_values.get("outcome") == Some(&json!(run.state.result))
                }
                "state" => self.last_read_values.get("state") == Some(&game.state),
                "hud" => self.last_read_values.get("hud") == Some(&game.ui),
                "camera" => {
                    self.last_read_values.get("camera") == Some(&json!(game.camera))
                }
                "level" if game.level.is_some() => {
                    game.level.as_ref().map(|l| l.summary()).as_ref()
                        == self.last_read_values.get("level")
                }
                _ => plat.get(k) == self.last_read_values.get(k),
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
        let prior = self.router.input.focus.clone();
        self.router.reconcile(&self.tree);
        if prior != self.router.input.focus {
            self.state_version = self.state_version.wrapping_add(1);
            let resolve_input = ResolveInputKey::of(&self.router.input);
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
        self.tree.time = time;
        self.last_ms = time;
        self.last_matrix = matrix;
        self.last_diegetic = self.diegetic.clone();
        Ok(())
    }
    fn eval_and_commit(
        &mut self,
        model_val: Value,
        view: Viewport,
        time: f32,
        matrix: Option<[f32; 16]>,
    ) -> Result<()> {
        let vm_input = VmInputKey::of(&self.router.input);
        let config = &self.package.config;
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
        let had_events = !self.router.events.is_empty();
        let rest = json!({"state":self.state,"local":self.local,"events":self.router.events,
            "scroll":self.router.input.scroll,"focus":self.router.input.focus,"hover":self.router.input.hover,
            "drag":self.router.input.drag,"over":self.router.input.over,"pointer":self.router.input.pointer,
            "strings":strings,"viewport":view,"rtl":view.rtl(),"reducedMotion":view.reduced_motion});
        let (mut result, model_out, read_keys) = match model_val {
            Value::Object(map) => {
                let (res, map, keys) = self.vm.eval_tracked_ui_frame(map, &rest, 500000)?;
                (res, Value::Object(map), Some(keys))
            }
            other => {
                let mut frame = rest;
                frame["game"] = other.clone();
                let res = self.vm.bounded(&frame, 500000)?;
                (res, other, None)
            }
        };
        window::validate(&result["windows"])?;
        if !result["state"].is_object() || !result["local"].is_object() {
            return Err("UI state must be a record".into());
        }
        let commands = match result["commands"].take() {
            Value::Array(v) => v,
            _ => return Err("expected a command array".into()),
        };
        if commands.len() + self.commands.len() > 128 {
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
        let mut root = result["tree"].take();
        root.as_array_mut()
            .ok_or("expected JSX tree")?
            .extend(self.overlays.clone());
        let new_state = result["state"].take();
        let new_local = result["local"].take();
        let new_windows = result["windows"].take();
        let state_mutated = new_state != self.state || new_local != self.local;
        let resolve_input = ResolveInputKey::of(&self.router.input);
        let need_resolve = self.tree.version == 0
            || root != self.root
            || view != self.view
            || view != self.tree.viewport
            || strings != self.strings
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
        let emitted = !commands.is_empty();
        self.commands.extend(commands);
        if state_mutated || had_events {
            self.state_version = self.state_version.wrapping_add(1);
        }
        self.state = new_state;
        self.local = new_local;
        self.windows = new_windows;
        self.strings = strings;
        self.view = view;
        self.root = root;
        self.router.events.clear();
        self.needs_view = false;
        if let Some(read_keys) = read_keys
            && !had_events
            && !emitted
            && !state_mutated
            && let Some(obj) = model_out.as_object()
        {
            self.last_model_keys = obj.keys().cloned().collect();
            self.last_read_values.clear();
            for k in &read_keys {
                if let Some(v) = obj.get(k) {
                    self.last_read_values.insert(k.clone(), v.clone());
                }
            }
            self.last_read_keys = read_keys;
            self.last_vm_input = Some(vm_input);
            self.view_cache_valid = true;
        } else {
            self.view_cache_valid = false;
            self.last_read_keys.clear();
            self.last_read_values.clear();
            self.last_vm_input = None;
        }
        self.model = model_out;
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
        let vm_input = VmInputKey::of(&self.router.input);
        if self.can_skip_vm_model(model, &view, &vm_input) {
            self.model = model.clone();
            return self.finish_update(time, matrix, false);
        }
        self.eval_and_commit(model.clone(), view, time, matrix)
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
            }
            return self.finish_update(time, matrix, false);
        }
        let mut bound = platform_model.clone();
        bind_world(&mut bound, run);
        self.eval_and_commit(bound, view, time, matrix)
    }
}
pub mod draw;
#[cfg(all(test, feature = "compiler"))]
mod tests;
/// Write the committed portion of the view model. This intentionally
/// leaves local platform settings, selection, phase and input intact.
pub fn bind_world(model: &mut Value, run: &world::Run) {
    let state = &run.state;
    model["tick"] = json!(state.tick);
    model["outcome"] = json!(state.result);
    if let Some(game) = &state.play {
        model["state"] = game.state.clone();
        model["hud"] = game.ui.clone();
        model["camera"] = json!(game.camera);
        if let Some(level) = &game.level {
            model["level"] = level.summary()
        }
    } else {
        let mut hud = run.hud();
        bind_network_seat(model, &mut hud, state.sides);
        model["hud"] = hud;
    }
}

// Each peer sees its own team in the HUD. A seat here is local presentation
// data only. The room still determines ownership for every submitted order.
fn bind_network_seat(model: &Value, hud: &mut Value, sides: usize) {
    if let Some(seat) = model["network"]["seat"].as_u64()
        && seat < sides as u64
        && hud.get("seat").is_some()
    {
        hud["seat"] = json!(seat);
    }
}

#[cfg(test)]
#[test]
fn network_seat_is_display_only() {
    let original = json!({"seat":0,"tick":80,"armies":[{"active":2},{"active":3}]});
    for model in [
        json!({}),
        json!({"network":{"seat":3}}),
        json!({"network":{"seat":-1}}),
    ] {
        let mut hud = original.clone();
        bind_network_seat(&model, &mut hud, 2);
        assert_eq!(hud, original);
    }
    let mut hud = original.clone();
    bind_network_seat(&json!({"network":{"seat":1}}), &mut hud, 2);
    assert_eq!(hud["seat"], 1);
    assert_eq!(original["seat"], 0);
    assert_eq!(hud["armies"], original["armies"]);
}
