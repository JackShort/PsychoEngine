//! Deterministic simulation runtime for `pe-ui` (`UiPluginState` + `SimPlugin`).
//!
//! Stays dormant on blank projects unless `"ui"` is explicitly enabled in
//! `project.game.plugin_configs`, avoiding any overhead or state-digest impact
//! on worlds that do not opt into runtime UI plugin state.

use crate::UiPlugin;
use serde_json::Value;
use std::any::Any;
use world::plugin::{InitCtx, PluginId, PluginState, SimPlugin, TickCtx};
use world::{Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEUI";
const SNAPSHOT_VERSION: u32 = 1;
const MAX_SCREEN_LEN: usize = 2048;
const MAX_DIGEST_LEN: usize = 256;

/// Returns `true` when `"ui"` is enabled in `project.game.plugin_configs`.
pub fn is_project_active(project: &Project) -> bool {
    match project.game.plugin_configs.get("ui") {
        None => false,
        Some(Value::Bool(false)) => false,
        Some(Value::Object(map)) if map.get("enabled") == Some(&Value::Bool(false)) => false,
        Some(_) => true,
    }
}

/// Deterministic per-world runtime state for `pe-ui`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UiPluginState {
    pub tick: u32,
    pub seed: u32,
    pub revision: u64,
    pub has_ui: bool,
    pub active_screen: String,
    pub source_digest: String,
    pub update_count: u64,
}

impl UiPluginState {
    /// Build initial deterministic state from a project and plugin config value.
    pub fn from_init(project: &Project, config: &Value, seed: u32) -> Result<Self> {
        let has_ui = !project.ui.is_null();
        let revision = config
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(has_ui));
        let active_screen = config
            .get("initialScreen")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if active_screen.len() > MAX_SCREEN_LEN {
            return Err(format!(
                "ui.initialScreen exceeds {MAX_SCREEN_LEN} bytes"
            ));
        }
        let source_digest = if has_ui {
            world::fingerprint(&project.ui)
        } else {
            String::new()
        };
        Ok(Self {
            tick: 0,
            seed,
            revision,
            has_ui,
            active_screen,
            source_digest,
            update_count: 0,
        })
    }

    /// Increment the monotonic UI revision counter.
    pub fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    /// Update the active screen identifier and bump the revision counter if changed.
    pub fn set_active_screen(&mut self, screen: impl Into<String>) -> Result<()> {
        let screen = screen.into();
        if screen.len() > MAX_SCREEN_LEN {
            return Err(format!("ui active screen exceeds {MAX_SCREEN_LEN} bytes"));
        }
        if self.active_screen != screen {
            self.active_screen = screen;
            self.bump_revision();
        }
        Ok(())
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Self {
        Self(Vec::with_capacity(128))
    }

    fn bytes(&mut self, data: &[u8]) {
        self.0.extend_from_slice(data);
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "ui snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated ui snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte {other} in ui snapshot")),
        }
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64> {
        let bytes: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(bytes))
    }

    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in ui snapshot".into());
        }
        let raw = self.take(len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in ui snapshot: {e}"))
    }

    fn finish(self) -> Result<()> {
        if self.pos != self.data.len() {
            return Err("unexpected trailing bytes in ui snapshot".into());
        }
        Ok(())
    }
}

impl PluginState for UiPluginState {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);
        w.u32(self.tick);
        w.u32(self.seed);
        w.u64(self.revision);
        w.bool(self.has_ui);
        w.str(&self.active_screen);
        w.str(&self.source_digest);
        w.u64(self.update_count);
        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        let magic = r.take(4)?;
        if magic != SNAPSHOT_MAGIC {
            return Err("invalid ui snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported ui snapshot version {version}"));
        }
        let tick = r.u32()?;
        let seed = r.u32()?;
        let revision = r.u64()?;
        let has_ui = r.bool()?;
        let active_screen = r.string(MAX_SCREEN_LEN)?;
        let source_digest = r.string(MAX_DIGEST_LEN)?;
        let update_count = r.u64()?;
        r.finish()?;

        *self = Self {
            tick,
            seed,
            revision,
            has_ui,
            active_screen,
            source_digest,
            update_count,
        };
        Ok(())
    }
}

impl SimPlugin for UiPlugin {
    fn id(&self) -> PluginId {
        "ui"
    }

    fn is_active(&self, project: &Project) -> bool {
        is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        self.is_active(project) || !project.ui.is_null()
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let state = UiPluginState::from_init(ctx.project, ctx.config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let ui = state
            .as_any_mut()
            .downcast_mut::<UiPluginState>()
            .ok_or_else(|| "ui plugin state type mismatch".to_string())?;
        ui.tick = ctx.tick;
        ui.update_count = ui.update_count.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use world::plugin::PluginRegistry;

    #[test]
    fn ui_plugin_is_dormant_on_blank_and_disabled_projects() {
        let mut project = world::fixtures::example();
        assert!(!UiPlugin.is_active(&project));

        // Even when a project has portable UI authored in `project.ui`,
        // the runtime SimPlugin stays dormant unless `plugin_configs["ui"]` enables it.
        project.ui = json!({"jsx": "function view(){return <screen/>}"});
        assert!(!UiPlugin.is_active(&project));

        project
            .game
            .plugin_configs
            .insert("ui".into(), json!(false));
        assert!(!UiPlugin.is_active(&project));

        project
            .game
            .plugin_configs
            .insert("ui".into(), json!({"enabled": false}));
        assert!(!UiPlugin.is_active(&project));

        project.game.plugin_configs.insert("ui".into(), json!(true));
        assert!(UiPlugin.is_active(&project));

        project
            .game
            .plugin_configs
            .insert("ui".into(), json!({"enabled": true, "initialScreen": "hud"}));
        assert!(UiPlugin.is_active(&project));
    }

    #[test]
    fn ui_plugin_init_post_physics_and_deterministic_snapshot_restore() {
        let mut project = world::fixtures::example();
        project.ui = json!({"jsx": "function view(){return <screen id='hud'/>}"});
        let config = json!({"enabled": true, "initialScreen": "menu", "revision": 3});
        let init_ctx = InitCtx {
            project: &project,
            config: &config,
            seed: 42,
        };

        let mut boxed = UiPlugin.init(&init_ctx).expect("init ui state");
        {
            let st = boxed
                .as_any()
                .downcast_ref::<UiPluginState>()
                .expect("UiPluginState");
            assert_eq!(st.tick, 0);
            assert_eq!(st.seed, 42);
            assert_eq!(st.revision, 3);
            assert!(st.has_ui);
            assert_eq!(st.active_screen, "menu");
            assert_eq!(st.source_digest, world::fingerprint(&project.ui));
            assert_eq!(st.update_count, 0);
        }

        // Advance two post_physics ticks and mutate screen/revision.
        let stage = world::Stage::from_project(&project);
        let mut physics = world::Physics::new(Default::default()).unwrap();
        let mut poses = BTreeMap::new();
        let other_states = BTreeMap::new();
        let registry = PluginRegistry::new();
        for tick in 1..=2u32 {
            let mut tick_ctx = TickCtx {
                tick,
                dt: 1.0 / world::HZ as f32,
                seed: 42,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other_states,
                registry: &registry,
            };
            UiPlugin
                .post_physics(boxed.as_mut(), &mut tick_ctx)
                .expect("post_physics");
        }
        boxed
            .as_any_mut()
            .downcast_mut::<UiPluginState>()
            .unwrap()
            .set_active_screen("playing")
            .unwrap();

        let bytes_a = boxed.snapshot();
        let digest_a = boxed.digest();
        assert_eq!(&bytes_a[..4], b"PEUI");

        // Clone and restore into a fresh state: bytes and digest must match bit-for-bit.
        let mut restored = UiPluginState::default();
        restored.restore(&bytes_a).expect("restore snapshot");
        assert_eq!(restored.tick, 2);
        assert_eq!(restored.seed, 42);
        assert_eq!(restored.revision, 4);
        assert!(restored.has_ui);
        assert_eq!(restored.active_screen, "playing");
        assert_eq!(restored.update_count, 2);
        assert_eq!(restored.snapshot(), bytes_a);
        assert_eq!(restored.digest(), digest_a);

        // Corrupt snapshots must be rejected atomically without mutating state.
        let before = restored.clone();
        assert!(restored.restore(b"BAD!").is_err());
        assert!(restored.restore(&bytes_a[..bytes_a.len() - 1]).is_err());
        let mut with_trailing = bytes_a.clone();
        with_trailing.push(0xAA);
        assert!(restored.restore(&with_trailing).is_err());
        let mut bad_version = bytes_a.clone();
        bad_version[4..8].copy_from_slice(&99u32.to_le_bytes());
        assert!(restored.restore(&bad_version).is_err());
        assert_eq!(restored, before);
    }

    #[test]
    fn ui_plugin_registers_in_sim_registry() {
        let mut reg = PluginRegistry::new();
        reg.register(UiPlugin).expect("register UiPlugin");
        assert_eq!(reg.ids(), vec!["ui"]);
    }

    #[test]
    fn ui_plugin_state_accepts_long_screen_ids_over_256_bytes() {
        let mut state = UiPluginState::default();
        let long_screen = "nested/".repeat(60); // 420 bytes > old 256 byte cap
        assert!(long_screen.len() > 256);
        state.set_active_screen(long_screen.clone()).unwrap();
        let bytes = state.snapshot();
        let mut restored = UiPluginState::default();
        restored.restore(&bytes).unwrap();
        assert_eq!(restored.active_screen, long_screen);
    }
}
