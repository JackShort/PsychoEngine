//! Unified schema for `pe-animation` (`id = "character-animation"`):
//! `AnimationConfig` (`game.pluginConfigs["character-animation"]`) and all 25
//! `#[derive(PluginComponent)]` entity components attached via
//! `PluginData["character-animation.<Name>"]` (with legacy
//! `Extensions["character-animation"]["<Name>"]` fallback).

use crate::impl_bin_struct;
use crate::math::{IDENTITY, V2, V3, V4};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use world::{Issue, Project, Result, valid_id};

pub const PLUGIN_ID: &str = "character-animation";

pub const MAX_RIG_JOINTS: usize = 1024;
pub const MAX_RIG_CHAINS: usize = 128;
pub const MAX_RIG_DIGITS: usize = 128;
pub const MAX_RIG_SPRINGS: usize = 256;
pub const MAX_RIG_COLLIDERS: usize = 256;
pub const MAX_LIBRARY_PAGES: usize = 8192;
pub const MAX_LIBRARY_POINTS: usize = 64;
pub const MAX_MOTION_PAGE_VECS: usize = 8192;
pub const MAX_SPEECH_PAGE_VECS: usize = 8192;
pub const MAX_UTTERANCE_FRAMES: usize = 262_144;
pub const MAX_UTTERANCE_PAGES: usize = 8192;
pub const MAX_ATTENTION_SLOTS: usize = 512;
pub const MAX_ATTENTION_CHANGES: usize = 128;
pub const MAX_ATTENTION_KEEP: usize = 128;
pub const MAX_ENSEMBLE_PARTICIPANTS: usize = 64;
pub const MAX_ENSEMBLE_MARKERS: usize = 512;
pub const MAX_PUPPET_BODIES: usize = 256;
pub const MAX_BANK_SAMPLES: usize = 4096;

pub const ALL_COMPONENT_NAMES: [&str; 25] = [
    "MotionBank",
    "Performer",
    "Rig",
    "Posture",
    "ContactIndex",
    "MotionPage",
    "Library",
    "Mover",
    "MotionDetails",
    "Warp",
    "AttentionPlan",
    "Attention",
    "AttentionStyle",
    "AttentionMember",
    "Follower",
    "Ensemble",
    "Role",
    "Puppet",
    "Drive",
    "SpeechPage",
    "Utterance",
    "Dialogue",
    "PoseInput",
    "Attachments",
    "Adaptation",
];

/// Project-level configuration stored under `game.pluginConfigs["character-animation"]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AnimationConfig {
    /// Whether the character animation plugin is active for this project.
    pub enabled: bool,
    /// Publish solved world-space joint matrices via `world::plugin::services::PoseProvider`.
    pub publish_poses: bool,
    /// Optionally project solved animation cues (look/IK/morphs) onto entity `Presentation`s.
    pub write_presentation: bool,
    /// Optional soft cap on active animated actors per subsystem (`0` = unbounded).
    pub max_actors: u32,
    /// Fixed simulation sample rate in Hz (`60` default, validated within `[10, 240]`).
    pub sample_rate_hz: u32,
    /// Optional named profile metadata stored alongside config.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, Value>,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            publish_poses: true,
            write_presentation: false,
            max_actors: 0,
            sample_rate_hz: world::HZ,
            profiles: BTreeMap::new(),
        }
    }
}

impl AnimationConfig {
    /// Parse `game.pluginConfigs["character-animation"]`, tolerating `null`/`true` as default.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Ok(Self {
                enabled: false,
                ..Self::default()
            }),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid character-animation plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get(PLUGIN_ID) else {
            return Ok(None);
        };
        let cfg = Self::from_value(raw)?;
        if !cfg.enabled {
            return Ok(None);
        }
        Ok(Some(cfg))
    }

    pub fn validate(&self) -> Result<()> {
        if !(10..=240).contains(&self.sample_rate_hz) {
            return Err("character-animation.sampleRateHz must be within [10, 240]".into());
        }
        if self.max_actors > world::budgets::SAFE_MAX_U32 {
            return Err(format!(
                "character-animation.maxActors must be within [0, {}]",
                world::budgets::SAFE_MAX_U32
            ));
        }
        for key in self.profiles.keys() {
            if !valid_id(key) {
                return Err(format!("character-animation.profiles.{key}: invalid profile ID"));
            }
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation.
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        if let Some(raw) = project.game.plugin_configs.get(PLUGIN_ID) {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "animation.config".into(),
                            path: format!("game.pluginConfigs.{PLUGIN_ID}"),
                            message: msg,
                        });
                    }
                }
                Err(msg) => {
                    issues.push(Issue {
                        rule: "animation.config".into(),
                        path: format!("game.pluginConfigs.{PLUGIN_ID}"),
                        message: msg,
                    });
                }
            }
        }

        let mut attention_plans = 0usize;
        for entity in &project.scene.entities {
            macro_rules! check_comp {
                ($short:literal, $ty:ty, $rule:literal) => {
                    if let Some(val) = read_entity_component_raw(entity, $short) {
                        match world::parse_json_value::<$ty>(val) {
                            Ok(c) => {
                                if let Err(msg) = c.validate() {
                                    issues.push(Issue {
                                        rule: $rule.into(),
                                        path: format!(
                                            "scene.entities.{}.components.PluginData.{PLUGIN_ID}.{}",
                                            entity.id, $short
                                        ),
                                        message: msg,
                                    });
                                }
                            }
                            Err(e) => issues.push(Issue {
                                rule: $rule.into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.{PLUGIN_ID}.{}",
                                    entity.id, $short
                                ),
                                message: format!("invalid {PLUGIN_ID}.{}: {e}", $short),
                            }),
                        }
                    }
                };
            }
            check_comp!("MotionBank", MotionBankComponent, "animation.motion_bank");
            check_comp!("Performer", PerformerComponent, "animation.performer");
            check_comp!("Rig", RigComponent, "animation.rig");
            check_comp!("Posture", PostureComponent, "animation.posture");
            check_comp!("ContactIndex", ContactIndexComponent, "animation.contact_index");
            check_comp!("MotionPage", MotionPageComponent, "animation.motion_page");
            check_comp!("Library", LibraryComponent, "animation.library");
            check_comp!("Mover", MoverComponent, "animation.mover");
            check_comp!("MotionDetails", MotionDetailsComponent, "animation.motion_details");
            check_comp!("Warp", WarpComponent, "animation.warp");
            if read_entity_component_raw(entity, "AttentionPlan").is_some() {
                attention_plans += 1;
            }
            check_comp!("AttentionPlan", AttentionPlanComponent, "animation.attention_plan");
            check_comp!("Attention", AttentionComponent, "animation.attention");
            check_comp!("AttentionStyle", AttentionStyleComponent, "animation.attention_style");
            check_comp!("AttentionMember", AttentionMemberComponent, "animation.attention_member");
            check_comp!("Follower", FollowerComponent, "animation.follower");
            check_comp!("Ensemble", EnsembleComponent, "animation.ensemble");
            check_comp!("Role", RoleComponent, "animation.role");
            check_comp!("Puppet", PuppetComponent, "animation.puppet");
            check_comp!("Drive", DriveComponent, "animation.drive");
            check_comp!("SpeechPage", SpeechPageComponent, "animation.speech_page");
            check_comp!("Utterance", UtteranceComponent, "animation.utterance");
            check_comp!("Dialogue", DialogueComponent, "animation.dialogue");
            check_comp!("PoseInput", PoseInputComponent, "animation.pose_input");
            check_comp!("Attachments", AttachmentsComponent, "animation.attachments");
            check_comp!("Adaptation", AdaptationComponent, "animation.adaptation");
        }
        if attention_plans > 1 {
            issues.push(Issue {
                rule: "animation.attention_plan".into(),
                path: "scene.entities".into(),
                message: format!(
                    "character-animation supports at most 1 AttentionPlan entity (found {attention_plans})"
                ),
            });
        }
        issues
    }
}

/// Read a character-animation component from `plugin_data["character-animation.<Name>"]`.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("{PLUGIN_ID}.{short_name}");
    entity.components.plugin_data.get(&key)
}

// ============================================================================
// Validation Helpers
// ============================================================================

fn check_f32(v: f32, lo: f32, hi: f32, name: &str) -> Result<()> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!("{name} must be finite within [{lo}, {hi}]"))
    }
}

fn check_slice_f32(vals: &[f32], lo: f32, hi: f32, name: &str) -> Result<()> {
    for &v in vals {
        check_f32(v, lo, hi, name)?;
    }
    Ok(())
}

fn check_vec4_slice(vals: &[V4], lo: f32, hi: f32, name: &str) -> Result<()> {
    for row in vals {
        check_slice_f32(row, lo, hi, name)?;
    }
    Ok(())
}

fn check_opt_id(id: &Option<String>, name: &str) -> Result<()> {
    if let Some(s) = id
        && !s.is_empty()
        && !valid_id(s)
    {
        return Err(format!("{name}: invalid entity ID {s:?}"));
    }
    Ok(())
}

fn check_quat(q: V4, name: &str) -> Result<()> {
    let n2 = q.iter().map(|v| v * v).sum::<f32>();
    if q.iter().all(|v| v.is_finite()) && (n2 == 0.0 || (0.95..=1.05).contains(&n2)) {
        Ok(())
    } else {
        Err(format!("{name} must be a unit quaternion (or zeroed default)"))
    }
}

// ============================================================================
// 1. MotionBank & Performer (Legacy 96-sample performer runtime)
// ============================================================================

/// Looping motion bank for `Performer` actors (up to 4,096 samples).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.MotionBank",
    summary = "Shared looping motion bank storing trajectory and limb landmarks."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MotionBankComponent {
    #[pe(min = 0, max = 4096)]
    pub count: u32,
    pub first: Vec<V4>,
    pub middle: Vec<V4>,
    pub last: Vec<V4>,
}

impl MotionBankComponent {
    pub fn validate(&self) -> Result<()> {
        if self.count as usize > MAX_BANK_SAMPLES {
            return Err(format!("MotionBank.count must be <= {MAX_BANK_SAMPLES}"));
        }
        let max_slice = MAX_BANK_SAMPLES * 8;
        for (name, slice) in [
            ("MotionBank.first", &self.first),
            ("MotionBank.middle", &self.middle),
            ("MotionBank.last", &self.last),
        ] {
            if slice.len() > max_slice {
                return Err(format!("{name} exceeds {max_slice} vec4 entries"));
            }
            check_vec4_slice(slice, -512.0, 512.0, name)?;
        }
        Ok(())
    }
}

impl_bin_struct!(MotionBankComponent {
    count,
    first,
    middle,
    last
});

/// Legacy motion-matched performer with wrist inertialization, gaze, and phonetic speech.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Performer",
    summary = "Motion-matched character performer with reach targets, face expression, and speech."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PerformerComponent {
    pub bank: Option<String>,
    #[pe(min = -48.0, max = 48.0)]
    pub velocity: V2,
    #[pe(min = -1.0, max = 1.0)]
    pub facing: V2,
    #[pe(min = 0.0, max = 1.0)]
    pub style: f32,
    #[pe(min = 0, max = 3)]
    pub hold_feet: u32,
    pub manual_path: bool,
    pub path: [V2; 3],
    #[pe(min = 0.0, max = 20.0)]
    pub weights: V4,
    #[pe(min = 1, max = 24)]
    pub interval: u32,
    pub grounded: bool,
    #[pe(min = -100.0, max = 100.0)]
    pub gaze: V3,
    #[pe(min = -32.0, max = 32.0)]
    pub reach_l: V4,
    #[pe(min = -32.0, max = 32.0)]
    pub reach_r: V4,
    #[pe(min = -1.0, max = 1.0)]
    pub mood: V4,
    #[pe(min = 0.0, max = 1.0)]
    pub blink: f32,
    pub auto_blink: bool,
    pub speech: [V4; 8],
    pub speech_tick: u32,
    #[pe(min = 0.1, max = 4.0)]
    pub speech_rate: f32,
    // Runtime outputs
    pub status: u32,
    pub solved_tick: u32,
    pub clip: u32,
    pub seconds: f32,
    pub period: f32,
    pub phase: f32,
    pub rate: f32,
    pub contacts: u32,
    pub sample: u32,
    pub searched: u32,
    pub costs: V4,
    pub switches: u32,
    pub transition: bool,
    pub hand_l: V4,
    pub hand_r: V4,
    pub torso: V3,
    pub focus: V3,
    pub mouth: V4,
    pub expression: V4,
    pub eyes: V4,
    pub inertia: V4,
}

impl Default for PerformerComponent {
    fn default() -> Self {
        Self {
            bank: None,
            velocity: [0.0, 0.0],
            facing: [0.0, 1.0],
            style: 0.0,
            hold_feet: 0,
            manual_path: false,
            path: [[0.0, 0.0]; 3],
            weights: [1.0, 1.0, 1.0, 1.0],
            interval: 4,
            grounded: true,
            gaze: [0.0, 0.0, 1.0],
            reach_l: [0.0; 4],
            reach_r: [0.0; 4],
            mood: [0.0; 4],
            blink: 0.0,
            auto_blink: true,
            speech: [[0.0; 4]; 8],
            speech_tick: 0,
            speech_rate: 1.0,
            status: 0,
            solved_tick: 0,
            clip: 0,
            seconds: 0.0,
            period: 0.0,
            phase: 0.0,
            rate: 0.0,
            contacts: 0,
            sample: 0,
            searched: 0,
            costs: [0.0; 4],
            switches: 0,
            transition: false,
            hand_l: [0.0; 4],
            hand_r: [0.0; 4],
            torso: [0.0; 3],
            focus: [0.0; 3],
            mouth: [0.0; 4],
            expression: [0.0; 4],
            eyes: [0.0; 4],
            inertia: [0.0; 4],
        }
    }
}

impl PerformerComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.bank, "Performer.bank")?;
        check_slice_f32(&self.velocity, -48.0, 48.0, "Performer.velocity")?;
        check_slice_f32(&self.facing, -1.0, 1.0, "Performer.facing")?;
        check_f32(self.style, 0.0, 1.0, "Performer.style")?;
        if self.hold_feet > 3 {
            return Err("Performer.holdFeet must be within [0, 3]".into());
        }
        for p in &self.path {
            check_slice_f32(p, -64.0, 64.0, "Performer.path")?;
        }
        check_slice_f32(&self.weights, 0.0, 20.0, "Performer.weights")?;
        if !(1..=24).contains(&self.interval) {
            return Err("Performer.interval must be within [1, 24]".into());
        }
        check_slice_f32(&self.gaze, -100.0, 100.0, "Performer.gaze")?;
        check_slice_f32(&self.reach_l, -32.0, 32.0, "Performer.reachL")?;
        check_slice_f32(&self.reach_r, -32.0, 32.0, "Performer.reachR")?;
        check_slice_f32(&self.mood, -1.0, 1.0, "Performer.mood")?;
        check_f32(self.blink, 0.0, 1.0, "Performer.blink")?;
        check_vec4_slice(&self.speech, 0.0, 86_400.0, "Performer.speech")?;
        check_f32(self.speech_rate, 0.1, 4.0, "Performer.speechRate")?;
        Ok(())
    }
}

impl_bin_struct!(PerformerComponent {
    bank,
    velocity,
    facing,
    style,
    hold_feet,
    manual_path,
    path,
    weights,
    interval,
    grounded,
    gaze,
    reach_l,
    reach_r,
    mood,
    blink,
    auto_blink,
    speech,
    speech_tick,
    speech_rate,
    status,
    solved_tick,
    clip,
    seconds,
    period,
    phase,
    rate,
    contacts,
    sample,
    searched,
    costs,
    switches,
    transition,
    hand_l,
    hand_r,
    torso,
    focus,
    mouth,
    expression,
    eyes,
    inertia
});

// ============================================================================
// 2. Rig & Posture (Multi-effector analytic IK, contacts, digits, springs)
// ============================================================================

/// Shared fitted character skeleton, chains, limits, digits, springs, and colliders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Rig",
    summary = "Fitted character solve skeleton with 2-link IK chains, limits, digits, springs, and colliders."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RigComponent {
    #[pe(min = 1, max = 1)]
    pub version: u32,
    #[pe(min = 1, max = 1024)]
    pub joints: u32,
    #[pe(min = 0, max = 128)]
    pub count: u32,
    #[pe(min = 0, max = 1023)]
    pub spine: u32,
    pub bind: Vec<V4>,
    pub frame: Vec<V4>,
    pub limits: Vec<V4>,
    pub chains: Vec<V4>,
    pub tips: Vec<V4>,
    pub digits: Vec<V4>,
    pub poles: Vec<V4>,
    pub springs: Vec<V4>,
    pub colliders: Vec<V4>,
    pub axis: Vec<V4>,
    #[pe(min = 0, max = 1023)]
    pub mirror: Vec<u32>,
    #[pe(min = 0.0, max = 10.0)]
    pub control: V4,
}

impl Default for RigComponent {
    fn default() -> Self {
        Self {
            version: 1,
            joints: 1,
            count: 0,
            spine: 0,
            bind: Vec::new(),
            frame: Vec::new(),
            limits: Vec::new(),
            chains: Vec::new(),
            tips: Vec::new(),
            digits: Vec::new(),
            poles: Vec::new(),
            springs: Vec::new(),
            colliders: Vec::new(),
            axis: Vec::new(),
            mirror: Vec::new(),
            control: [0.18, 0.31, 0.2, 0.84],
        }
    }
}

impl RigComponent {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err("Rig.version must be 1".into());
        }
        if !(1..=MAX_RIG_JOINTS as u32).contains(&self.joints) {
            return Err(format!("Rig.joints must be within [1, {MAX_RIG_JOINTS}]"));
        }
        if self.count as usize > MAX_RIG_CHAINS {
            return Err(format!("Rig.count must be within [0, {MAX_RIG_CHAINS}]"));
        }
        if self.spine >= self.joints {
            return Err("Rig.spine must be < Rig.joints".into());
        }
        if self.bind.len() > MAX_RIG_JOINTS
            || self.frame.len() > MAX_RIG_JOINTS
            || self.limits.len() > MAX_RIG_JOINTS
            || self.axis.len() > MAX_RIG_JOINTS
            || self.mirror.len() > MAX_RIG_JOINTS
        {
            return Err(format!("Rig joint arrays exceed {MAX_RIG_JOINTS} entries"));
        }
        if self.chains.len() > MAX_RIG_CHAINS
            || self.tips.len() > MAX_RIG_CHAINS
            || self.poles.len() > MAX_RIG_CHAINS
        {
            return Err(format!("Rig chain arrays exceed {MAX_RIG_CHAINS} entries"));
        }
        if self.digits.len() > MAX_RIG_DIGITS {
            return Err(format!("Rig.digits exceeds {MAX_RIG_DIGITS} entries"));
        }
        if self.springs.len() > MAX_RIG_SPRINGS || self.colliders.len() > MAX_RIG_COLLIDERS {
            return Err(format!(
                "Rig springs/colliders exceed {MAX_RIG_SPRINGS}/{MAX_RIG_COLLIDERS} entries"
            ));
        }
        check_vec4_slice(&self.bind, -10_000.0, 10_000.0, "Rig.bind")?;
        for q in &self.frame {
            check_quat(*q, "Rig.frame")?;
        }
        check_vec4_slice(&self.limits, -10_000.0, 10_000.0, "Rig.limits")?;
        check_vec4_slice(&self.chains, -10_000.0, 10_000.0, "Rig.chains")?;
        check_vec4_slice(&self.tips, -10_000.0, 10_000.0, "Rig.tips")?;
        check_vec4_slice(&self.digits, -10_000.0, 10_000.0, "Rig.digits")?;
        check_vec4_slice(&self.poles, -10_000.0, 10_000.0, "Rig.poles")?;
        check_vec4_slice(&self.springs, -10_000.0, 10_000.0, "Rig.springs")?;
        check_vec4_slice(&self.colliders, -10_000.0, 10_000.0, "Rig.colliders")?;
        check_vec4_slice(&self.axis, -10_000.0, 10_000.0, "Rig.axis")?;
        if self.mirror.iter().any(|&m| m >= MAX_RIG_JOINTS as u32) {
            return Err(format!("Rig.mirror index must be < {MAX_RIG_JOINTS}"));
        }
        check_slice_f32(&self.control, 0.0, 10.0, "Rig.control")?;
        Ok(())
    }

    pub fn bind_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.bind, (self.joints as usize).min(MAX_RIG_JOINTS), [0.0; 4])
    }
    pub fn frame_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.frame, (self.joints as usize).min(MAX_RIG_JOINTS), IDENTITY)
    }
    pub fn limits_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.limits, (self.joints as usize).min(MAX_RIG_JOINTS), [0.0; 4])
    }
    pub fn chains_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.chains, (self.count as usize).min(MAX_RIG_CHAINS), [0.0; 4])
    }
    pub fn tips_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.tips, (self.count as usize).min(MAX_RIG_CHAINS), [0.0; 4])
    }
    pub fn poles_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.poles, (self.count as usize).min(MAX_RIG_CHAINS), [0.0; 4])
    }
    pub fn digits_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.digits, self.digits.len().min(MAX_RIG_DIGITS), [0.0; 4])
    }
    pub fn springs_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.springs, self.springs.len().min(MAX_RIG_SPRINGS), [0.0; 4])
    }
    pub fn colliders_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.colliders, self.colliders.len().min(MAX_RIG_COLLIDERS), [0.0; 4])
    }
    pub fn axis_vec(&self) -> Vec<V4> {
        pad_v4_vec(&self.axis, (self.joints as usize).min(MAX_RIG_JOINTS), [0.0; 4])
    }
}

impl_bin_struct!(RigComponent {
    version,
    joints,
    count,
    spine,
    bind,
    frame,
    limits,
    chains,
    tips,
    digits,
    poles,
    springs,
    colliders,
    axis,
    mirror,
    control
});

/// Per-actor IK posture, foot planting, socket attachments, and solved joint outputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Posture",
    summary = "Per-character full-body IK, foot contact planting, digit curl, and secondary spring posture."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PostureComponent {
    pub rig: Option<String>,
    #[pe(min = 1, max = 10)]
    pub iterations: u32,
    pub manual_base: bool,
    pub base: Vec<V4>,
    pub basis: Vec<V4>,
    pub plant_mask: u32,
    pub ground_mask: u32,
    pub reset: bool,
    #[pe(min = -100.0, max = 100.0)]
    pub acceleration: V3,
    #[pe(min = -100.0, max = 100.0)]
    pub attention: V3,
    pub offsets: Vec<V4>,
    pub socket: Vec<V4>,
    pub socket_rotation: Vec<V4>,
    // Outputs
    pub solved_tick: u32,
    pub status: u32,
    pub used: u32,
    pub active: u32,
    pub worst: f32,
    pub pelvis: V3,
    pub lean: V3,
    pub achieved: Vec<V4>,
    pub orientation: Vec<V4>,
    pub targets: Vec<V4>,
    pub residuals: Vec<V4>,
    pub rotation: Vec<V4>,
    pub grips: Vec<V4>,
    pub thumb: Vec<f32>,
    pub owners: Vec<Option<String>>,
}

impl Default for PostureComponent {
    fn default() -> Self {
        Self {
            rig: None,
            iterations: 6,
            manual_base: false,
            base: Vec::new(),
            basis: Vec::new(),
            plant_mask: 0,
            ground_mask: 1,
            reset: false,
            acceleration: [0.0; 3],
            attention: [0.0, 0.0, 1.0],
            offsets: Vec::new(),
            socket: Vec::new(),
            socket_rotation: Vec::new(),
            solved_tick: 0,
            status: 0,
            used: 0,
            active: 0,
            worst: 0.0,
            pelvis: [0.0; 3],
            lean: [0.0; 3],
            achieved: Vec::new(),
            orientation: Vec::new(),
            targets: Vec::new(),
            residuals: Vec::new(),
            rotation: Vec::new(),
            grips: Vec::new(),
            thumb: Vec::new(),
            owners: Vec::new(),
        }
    }
}

impl PostureComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.rig, "Posture.rig")?;
        if !(1..=10).contains(&self.iterations) {
            return Err("Posture.iterations must be within [1, 10]".into());
        }
        if self.base.len() > MAX_RIG_JOINTS || self.basis.len() > MAX_RIG_JOINTS {
            return Err(format!("Posture base/basis arrays exceed {MAX_RIG_JOINTS} entries"));
        }
        if self.offsets.len() > MAX_RIG_CHAINS
            || self.socket.len() > MAX_RIG_CHAINS
            || self.socket_rotation.len() > MAX_RIG_CHAINS
        {
            return Err(format!("Posture effector arrays exceed {MAX_RIG_CHAINS} entries"));
        }
        check_vec4_slice(&self.base, -10_000.0, 10_000.0, "Posture.base")?;
        for q in &self.basis {
            check_quat(*q, "Posture.basis")?;
        }
        check_slice_f32(&self.acceleration, -100.0, 100.0, "Posture.acceleration")?;
        check_slice_f32(&self.attention, -100.0, 100.0, "Posture.attention")?;
        check_vec4_slice(&self.offsets, -10_000.0, 10_000.0, "Posture.offsets")?;
        check_vec4_slice(&self.socket, -10_000.0, 10_000.0, "Posture.socket")?;
        for q in &self.socket_rotation {
            check_quat(*q, "Posture.socketRotation")?;
        }
        Ok(())
    }
}

impl_bin_struct!(PostureComponent {
    rig,
    iterations,
    manual_base,
    base,
    basis,
    plant_mask,
    ground_mask,
    reset,
    acceleration,
    attention,
    offsets,
    socket,
    socket_rotation,
    solved_tick,
    status,
    used,
    active,
    worst,
    pelvis,
    lean,
    achieved,
    orientation,
    targets,
    residuals,
    rotation,
    grips,
    thumb,
    owners
});

// ============================================================================
// 3. Motion Matching (ContactIndex, MotionPage, Library, Mover, MotionDetails, Follower, Warp)
// ============================================================================

/// Optional per-page intersection of planted contact masks for clip-switch shortlisting.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.ContactIndex",
    summary = "Per-page common contact mask lower bound for coarse motion-matching page shortlisting."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ContactIndexComponent {
    pub common: Vec<u32>,
}

impl ContactIndexComponent {
    pub fn validate(&self) -> Result<()> {
        if self.common.len() > MAX_LIBRARY_PAGES {
            return Err(format!("ContactIndex.common exceeds {MAX_LIBRARY_PAGES} entries"));
        }
        Ok(())
    }
}

impl_bin_struct!(ContactIndexComponent { common });

/// One page of packed motion-matching trajectory and landmark features.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.MotionPage",
    summary = "Page of fitted trajectory and landmark pose features."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MotionPageComponent {
    pub samples: Vec<V4>,
}

impl MotionPageComponent {
    pub fn validate(&self) -> Result<()> {
        if self.samples.len() > MAX_MOTION_PAGE_VECS {
            return Err(format!("MotionPage.samples exceeds {MAX_MOTION_PAGE_VECS} vec4 rows"));
        }
        check_vec4_slice(&self.samples, -10_000.0, 10_000.0, "MotionPage.samples")
    }
}

impl_bin_struct!(MotionPageComponent { samples });

/// Shared searchable motion library directory referencing up to 8,192 `MotionPage` entities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Library",
    summary = "Shared motion-matching directory indexing MotionPage entities."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LibraryComponent {
    #[pe(min = 1, max = 8192)]
    pub count: u32,
    #[pe(min = 1, max = 64)]
    pub points: u32,
    pub pages: Vec<Option<String>>,
    pub tags: Vec<V4>,
    pub format: Vec<V4>,
    pub centroid: Vec<V4>,
    pub span: Vec<V4>,
    #[pe(min = 1, max = 8192)]
    pub fallback: u32,
    #[pe(min = 0.001, max = 100.0)]
    pub normalization: V4,
}

impl Default for LibraryComponent {
    fn default() -> Self {
        Self {
            count: 1,
            points: 1,
            pages: Vec::new(),
            tags: Vec::new(),
            format: Vec::new(),
            centroid: Vec::new(),
            span: Vec::new(),
            fallback: 1,
            normalization: [0.26, 2.8, 0.7, 0.65],
        }
    }
}

impl LibraryComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_LIBRARY_PAGES as u32).contains(&self.count) {
            return Err(format!("Library.count must be within [1, {MAX_LIBRARY_PAGES}]"));
        }
        if !(1..=MAX_LIBRARY_POINTS as u32).contains(&self.points) {
            return Err(format!("Library.points must be within [1, {MAX_LIBRARY_POINTS}]"));
        }
        if !(1..=MAX_LIBRARY_PAGES as u32).contains(&self.fallback) {
            return Err(format!("Library.fallback must be within [1, {MAX_LIBRARY_PAGES}]"));
        }
        if self.pages.len() > MAX_LIBRARY_PAGES
            || self.tags.len() > MAX_LIBRARY_PAGES
            || self.format.len() > MAX_LIBRARY_PAGES
            || self.centroid.len() > MAX_LIBRARY_PAGES
            || self.span.len() > MAX_LIBRARY_PAGES
        {
            return Err(format!("Library page arrays exceed {MAX_LIBRARY_PAGES} entries"));
        }
        for p in &self.pages {
            check_opt_id(p, "Library.pages")?;
        }
        check_vec4_slice(&self.tags, -32_767.0, 32_767.0, "Library.tags")?;
        check_vec4_slice(&self.format, -10_000.0, 10_000.0, "Library.format")?;
        check_vec4_slice(&self.centroid, -10_000.0, 10_000.0, "Library.centroid")?;
        check_vec4_slice(&self.span, -10_000.0, 10_000.0, "Library.span")?;
        check_slice_f32(&self.normalization, 0.001, 100.0, "Library.normalization")?;
        Ok(())
    }
}

impl_bin_struct!(LibraryComponent {
    count,
    points,
    pages,
    tags,
    format,
    centroid,
    span,
    fallback,
    normalization
});

/// Per-actor motion matching selector state and intent input.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Mover",
    summary = "Motion-matching actor binding a Library, search intent, cost weights, and active clip clock."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MoverComponent {
    pub library: Option<String>,
    pub source_tick: u32,
    pub input: [V4; 6],
    pub weight: [V4; 2],
    pub state: [V4; 6],
}

impl MoverComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.library, "Mover.library")?;
        check_vec4_slice(&self.input, -10_000.0, 10_000.0, "Mover.input")?;
        check_vec4_slice(&self.weight, 0.0, 100.0, "Mover.weight")?;
        check_vec4_slice(&self.state, -16_777_215.0, 16_777_215.0, "Mover.state")?;
        Ok(())
    }
}

impl_bin_struct!(MoverComponent {
    library,
    source_tick,
    input,
    weight,
    state
});

/// Optional per-actor inertialization history, landmark pose offsets, and match diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.MotionDetails",
    summary = "C1 landmark inertialization history, offsets, alternatives, and cost diagnostics for a Mover."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MotionDetailsComponent {
    pub identity: u32,
    pub history: Vec<V4>,
    pub offsets: Vec<V4>,
    pub pose: Vec<V4>,
    pub costs: [V4; 2],
    pub alternatives: [V4; 3],
    pub rejected: [V4; 2],
    pub correction: [V4; 2],
    pub source_tick: u32,
}

impl MotionDetailsComponent {
    pub fn validate(&self) -> Result<()> {
        if self.history.len() > MAX_LIBRARY_POINTS * 2 {
            return Err(format!(
                "MotionDetails.history exceeds {} entries",
                MAX_LIBRARY_POINTS * 2
            ));
        }
        if self.offsets.len() > MAX_LIBRARY_POINTS * 2 {
            return Err(format!(
                "MotionDetails.offsets exceeds {} entries",
                MAX_LIBRARY_POINTS * 2
            ));
        }
        if self.pose.len() > MAX_LIBRARY_POINTS {
            return Err(format!(
                "MotionDetails.pose exceeds {MAX_LIBRARY_POINTS} entries"
            ));
        }
        check_vec4_slice(&self.history, -10_000.0, 10_000.0, "MotionDetails.history")?;
        check_vec4_slice(&self.offsets, -10_000.0, 10_000.0, "MotionDetails.offsets")?;
        check_vec4_slice(&self.pose, -10_000.0, 10_000.0, "MotionDetails.pose")?;
        check_vec4_slice(&self.costs, -1.0e12, 1.0e12, "MotionDetails.costs")?;
        check_vec4_slice(&self.alternatives, -1.0e12, 1.0e12, "MotionDetails.alternatives")?;
        check_vec4_slice(&self.rejected, -10_000.0, 10_000.0, "MotionDetails.rejected")?;
        check_vec4_slice(&self.correction, -10_000.0, 10_000.0, "MotionDetails.correction")?;
        Ok(())
    }
}

impl_bin_struct!(MotionDetailsComponent {
    identity,
    history,
    offsets,
    pose,
    costs,
    alternatives,
    rejected,
    correction,
    source_tick
});

/// Bounded root motion warping toward a world or target-relative marker over a tick window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Warp",
    summary = "Bounded displacement and heading warp over an explicit tick window without teleporting."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WarpComponent {
    pub target: Option<String>,
    #[pe(min = -10000.0, max = 10000.0)]
    pub point: V3,
    #[pe(min = -1.0, max = 1.0)]
    pub heading: V2,
    #[pe(min = 0.0, max = 3600.0)]
    pub window: V4,
    #[pe(min = 0.0, max = 100.0)]
    pub bounds: V4,
    pub origin: V3,
    pub requested: V3,
    pub accepted: V3,
    pub desired: V3,
    pub facing: V2,
    pub adjustments: V4,
    pub active: bool,
    pub blocked: bool,
    pub remaining: f32,
    pub age: u32,
}

impl Default for WarpComponent {
    fn default() -> Self {
        Self {
            target: None,
            point: [0.0; 3],
            heading: [0.0, 1.0],
            window: [0.0; 4],
            bounds: [1.5, 2.0, 1.35, 0.025],
            origin: [0.0; 3],
            requested: [0.0; 3],
            accepted: [0.0; 3],
            desired: [0.0; 3],
            facing: [0.0, 1.0],
            adjustments: [0.0; 4],
            active: false,
            blocked: false,
            remaining: 0.0,
            age: 0,
        }
    }
}

impl WarpComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.target, "Warp.target")?;
        check_slice_f32(&self.point, -10_000.0, 10_000.0, "Warp.point")?;
        check_slice_f32(&self.heading, -1.0, 1.0, "Warp.heading")?;
        check_slice_f32(&self.window, 0.0, 3600.0, "Warp.window")?;
        check_slice_f32(&self.bounds, 0.0, 100.0, "Warp.bounds")?;
        Ok(())
    }
}

impl_bin_struct!(WarpComponent {
    target,
    point,
    heading,
    window,
    bounds,
    origin,
    requested,
    accepted,
    desired,
    facing,
    adjustments,
    active,
    blocked,
    remaining,
    age
});

/// Crowd follower sharing a leader `Mover` trajectory with an optional normalized phase offset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Follower",
    summary = "Lightweight crowd avatar sharing a leader Mover trajectory with phase offset."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FollowerComponent {
    pub leader: Option<String>,
    #[pe(min = 0.0, max = 1.0)]
    pub phase: f32,
    #[pe(min = 1, max = 4)]
    pub detail: u32,
    pub clock: V4,
    pub support: u32,
    pub source_tick: u32,
}

impl Default for FollowerComponent {
    fn default() -> Self {
        Self {
            leader: None,
            phase: 0.0,
            detail: 2,
            clock: [0.0; 4],
            support: 0,
            source_tick: 0,
        }
    }
}

impl FollowerComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.leader, "Follower.leader")?;
        check_f32(self.phase, 0.0, 1.0, "Follower.phase")?;
        if !(1..=4).contains(&self.detail) {
            return Err("Follower.detail must be within [1, 4]".into());
        }
        Ok(())
    }
}

impl_bin_struct!(FollowerComponent {
    leader,
    phase,
    detail,
    clock,
    support,
    source_tick
});

// ============================================================================
// 4. Spatial Attention Scheduler & Gaze (AttentionPlan, Attention, AttentionStyle, AttentionMember)
// ============================================================================

/// Deterministic spatial budget scheduler for gaze layers across a moving cast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.AttentionPlan",
    summary = "Spatial attention budget scheduler with hysteresis, radius, reserved slots, and linked pairs."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AttentionPlanComponent {
    pub anchor: Option<String>,
    #[pe(min = -100000.0, max = 100000.0)]
    pub point: V3,
    pub keep: Vec<Option<String>>,
    #[pe(min = 1, max = 512)]
    pub slots: u32,
    #[pe(min = 1, max = 128)]
    pub changes: u32,
    #[pe(min = 1, max = 240)]
    pub interval: u32,
    #[pe(min = 1, max = 120)]
    pub fade: u32,
    #[pe(min = 0.0, max = 100.0)]
    pub margin: f32,
    pub active: Vec<Option<String>>,
    pub entering: Vec<Option<String>>,
    pub leaving: Vec<Option<String>>,
    pub epoch: u32,
    pub sample_tick: u32,
    pub blend_ticks: u32,
    pub focus: V3,
    pub population: u32,
    #[pe(min = 0.0, max = 100000.0)]
    pub radius: f32,
    pub pairs: Vec<Option<String>>,
    pub eligible: u32,
    pub watchers: u32,
    pub heading_history: bool,
}

impl Default for AttentionPlanComponent {
    fn default() -> Self {
        Self {
            anchor: None,
            point: [0.0; 3],
            keep: Vec::new(),
            slots: 12,
            changes: 3,
            interval: 12,
            fade: 8,
            margin: 1.25,
            active: Vec::new(),
            entering: Vec::new(),
            leaving: Vec::new(),
            epoch: 0,
            sample_tick: 0,
            blend_ticks: 0,
            focus: [0.0; 3],
            population: 0,
            radius: 0.0,
            pairs: Vec::new(),
            eligible: 0,
            watchers: 0,
            heading_history: false,
        }
    }
}

impl AttentionPlanComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.anchor, "AttentionPlan.anchor")?;
        check_slice_f32(&self.point, -100_000.0, 100_000.0, "AttentionPlan.point")?;
        if self.keep.len() > MAX_ATTENTION_KEEP {
            return Err(format!("AttentionPlan.keep exceeds {MAX_ATTENTION_KEEP} entries"));
        }
        for k in &self.keep {
            check_opt_id(k, "AttentionPlan.keep")?;
        }
        if !(1..=MAX_ATTENTION_SLOTS as u32).contains(&self.slots) {
            return Err(format!("AttentionPlan.slots must be within [1, {MAX_ATTENTION_SLOTS}]"));
        }
        if !(1..=MAX_ATTENTION_CHANGES as u32).contains(&self.changes) {
            return Err(format!(
                "AttentionPlan.changes must be within [1, {MAX_ATTENTION_CHANGES}]"
            ));
        }
        if !(1..=240).contains(&self.interval) {
            return Err("AttentionPlan.interval must be within [1, 240]".into());
        }
        if !(1..=120).contains(&self.fade) {
            return Err("AttentionPlan.fade must be within [1, 120]".into());
        }
        check_f32(self.margin, 0.0, 100.0, "AttentionPlan.margin")?;
        check_f32(self.radius, 0.0, 100_000.0, "AttentionPlan.radius")?;
        if self.pairs.len() % 2 != 0 {
            return Err("AttentionPlan.pairs must contain an even number of entries".into());
        }
        for p in &self.pairs {
            check_opt_id(p, "AttentionPlan.pairs")?;
        }
        Ok(())
    }
}

impl_bin_struct!(AttentionPlanComponent {
    anchor,
    point,
    keep,
    slots,
    changes,
    interval,
    fade,
    margin,
    active,
    entering,
    leaving,
    epoch,
    sample_tick,
    blend_ticks,
    focus,
    population,
    radius,
    pairs,
    eligible,
    watchers,
    heading_history
});

/// Individual rate-limited, critically damped gaze control on one joint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Attention",
    summary = "Individual damped yaw/pitch gaze layer with angular limits, cadence, and marker capture."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AttentionComponent {
    pub placement: [u32; 4],
    pub mesh: [u32; 8],
    pub basis: V4,
    #[pe(min = -100000.0, max = 100000.0)]
    pub point: V3,
    pub target: Option<String>,
    #[pe(min = 0.0, max = 1.5)]
    pub limits: V2,
    #[pe(min = 0.05, max = 35.0)]
    pub response: V2,
    #[pe(min = 0.0, max = 0.25)]
    pub noise: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub weight: f32,
    #[pe(min = 1, max = 12)]
    pub cadence: u32,
    pub capture: bool,
    // Runtime outputs
    pub sample_tick: u32,
    pub source_tick: u32,
    pub observed_tick: u32,
    pub motion: V4,
    pub requested: V2,
    pub incoming: V3,
    pub prior: V3,
    pub solved: V3,
    pub history_tick: u32,
    pub history: V2,
}

impl Default for AttentionComponent {
    fn default() -> Self {
        Self {
            placement: [0; 4],
            mesh: [0; 8],
            basis: IDENTITY,
            point: [0.0; 3],
            target: None,
            limits: [0.52, 0.29],
            response: [12.0, 2.7],
            noise: 0.016,
            weight: 1.0,
            cadence: 1,
            capture: false,
            sample_tick: 0,
            source_tick: 0,
            observed_tick: 0,
            motion: [0.0; 4],
            requested: [0.0; 2],
            incoming: [0.0; 3],
            prior: [0.0; 3],
            solved: [0.0; 3],
            history_tick: 0,
            history: [0.0; 2],
        }
    }
}

impl AttentionComponent {
    pub fn validate(&self) -> Result<()> {
        check_quat(self.basis, "Attention.basis")?;
        check_slice_f32(&self.point, -100_000.0, 100_000.0, "Attention.point")?;
        check_opt_id(&self.target, "Attention.target")?;
        check_slice_f32(&self.limits, 0.0, 1.5, "Attention.limits")?;
        check_slice_f32(&self.response, 0.05, 35.0, "Attention.response")?;
        check_f32(self.noise, 0.0, 0.25, "Attention.noise")?;
        check_f32(self.weight, 0.0, 1.0, "Attention.weight")?;
        if !(1..=12).contains(&self.cadence) {
            return Err("Attention.cadence must be within [1, 12]".into());
        }
        Ok(())
    }
}

impl_bin_struct!(AttentionComponent {
    placement,
    mesh,
    basis,
    point,
    target,
    limits,
    response,
    noise,
    weight,
    cadence,
    capture,
    sample_tick,
    source_tick,
    observed_tick,
    motion,
    requested,
    incoming,
    prior,
    solved,
    history_tick,
    history
});

/// Shared gaze settings referenced by multiple `AttentionMember` actors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.AttentionStyle",
    summary = "Shared gaze joint placement, limits, response, and target referenced by AttentionMembers."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AttentionStyleComponent {
    pub placement: [u32; 4],
    pub mesh: [u32; 8],
    pub basis: V4,
    #[pe(min = -100000.0, max = 100000.0)]
    pub point: V3,
    pub target: Option<String>,
    #[pe(min = 0.0, max = 1.5)]
    pub limits: V2,
    #[pe(min = 0.05, max = 35.0)]
    pub response: V2,
    #[pe(min = 0.0, max = 0.25)]
    pub noise: f32,
    #[pe(min = 0.0, max = 1.0)]
    pub weight: f32,
}

impl Default for AttentionStyleComponent {
    fn default() -> Self {
        Self {
            placement: [0; 4],
            mesh: [0; 8],
            basis: IDENTITY,
            point: [0.0; 3],
            target: None,
            limits: [0.52, 0.29],
            response: [12.0, 2.7],
            noise: 0.016,
            weight: 1.0,
        }
    }
}

impl AttentionStyleComponent {
    pub fn validate(&self) -> Result<()> {
        check_quat(self.basis, "AttentionStyle.basis")?;
        check_slice_f32(&self.point, -100_000.0, 100_000.0, "AttentionStyle.point")?;
        check_opt_id(&self.target, "AttentionStyle.target")?;
        check_slice_f32(&self.limits, 0.0, 1.5, "AttentionStyle.limits")?;
        check_slice_f32(&self.response, 0.05, 35.0, "AttentionStyle.response")?;
        check_f32(self.noise, 0.0, 0.25, "AttentionStyle.noise")?;
        check_f32(self.weight, 0.0, 1.0, "AttentionStyle.weight")?;
        Ok(())
    }
}

impl_bin_struct!(AttentionStyleComponent {
    placement,
    mesh,
    basis,
    point,
    target,
    limits,
    response,
    noise,
    weight
});

/// Lightweight member referencing an `AttentionStyle` with individual cadence and capture flags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.AttentionMember",
    summary = "Shared-style gaze participant referencing an AttentionStyle with per-actor cadence."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AttentionMemberComponent {
    pub style: Option<String>,
    #[pe(min = 1, max = 12)]
    pub cadence: u32,
    pub capture: bool,
}

impl Default for AttentionMemberComponent {
    fn default() -> Self {
        Self {
            style: None,
            cadence: 1,
            capture: false,
        }
    }
}

impl AttentionMemberComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.style, "AttentionMember.style")?;
        if !(1..=12).contains(&self.cadence) {
            return Err("AttentionMember.cadence must be within [1, 12]".into());
        }
        Ok(())
    }
}

impl_bin_struct!(AttentionMemberComponent {
    style,
    cadence,
    capture
});

// ============================================================================
// 5. Ensemble Choreography (Ensemble & Role)
// ============================================================================

/// Shared normalized timeline and marker coordinator for 2–64 participating `Role` actors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Ensemble",
    summary = "Synchronized multi-participant choreography timeline with locks, offsets, and markers."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct EnsembleComponent {
    #[pe(min = 2, max = 64)]
    pub count: u32,
    pub people: Vec<Option<String>>,
    pub anchors: Vec<Option<String>>,
    #[pe(min = 0, max = 65535)]
    pub clips: Vec<u32>,
    #[pe(min = 0.0, max = 3600.0)]
    pub seconds: Vec<f32>,
    #[pe(min = 1, max = 86400)]
    pub duration: u32,
    pub windows: Vec<V4>,
    pub offsets: Vec<V4>,
    pub rotations: Vec<V4>,
    pub markers: Vec<V4>,
    #[pe(min = 0.0, max = 1000.0)]
    pub limits: V4,
    #[pe(min = 0.0, max = 4.0)]
    pub speed: f32,
    pub cursor: f32,
    pub phase: f32,
    pub seed: u32,
    pub epoch: u32,
    pub status: u32,
    pub seen: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_words: Vec<u64>,
    pub interrupt_tick: u32,
    pub held: Vec<f32>,
    pub events: u32,
}

impl Default for EnsembleComponent {
    fn default() -> Self {
        Self {
            count: 2,
            people: Vec::new(),
            anchors: Vec::new(),
            clips: Vec::new(),
            seconds: Vec::new(),
            duration: 60,
            windows: Vec::new(),
            offsets: Vec::new(),
            rotations: Vec::new(),
            markers: Vec::new(),
            limits: [4.0, 3.1416, 0.2, 1.0],
            speed: 1.0,
            cursor: 0.0,
            phase: 0.0,
            seed: 0,
            epoch: 0,
            status: 0,
            seen: Vec::new(),
            seen_words: Vec::new(),
            interrupt_tick: 0,
            held: Vec::new(),
            events: 0,
        }
    }
}

impl EnsembleComponent {
    pub fn validate(&self) -> Result<()> {
        if !(2..=MAX_ENSEMBLE_PARTICIPANTS as u32).contains(&self.count) {
            return Err(format!(
                "Ensemble.count must be within [2, {MAX_ENSEMBLE_PARTICIPANTS}]"
            ));
        }
        if self.people.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.anchors.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.clips.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.seconds.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.windows.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.offsets.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.rotations.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.seen.len() > MAX_ENSEMBLE_PARTICIPANTS
            || self.held.len() > MAX_ENSEMBLE_PARTICIPANTS
        {
            return Err(format!(
                "Ensemble participant arrays exceed {MAX_ENSEMBLE_PARTICIPANTS} entries"
            ));
        }
        for p in &self.people {
            check_opt_id(p, "Ensemble.people")?;
        }
        for a in &self.anchors {
            check_opt_id(a, "Ensemble.anchors")?;
        }
        if self.clips.iter().any(|&c| c > 65_535) {
            return Err("Ensemble.clips must be <= 65535".into());
        }
        check_slice_f32(&self.seconds, 0.0, 3600.0, "Ensemble.seconds")?;
        if !(1..=86_400).contains(&self.duration) {
            return Err("Ensemble.duration must be within [1, 86400]".into());
        }
        check_vec4_slice(&self.windows, -86_400.0, 86_400.0, "Ensemble.windows")?;
        check_vec4_slice(&self.offsets, -10_000.0, 10_000.0, "Ensemble.offsets")?;
        for q in &self.rotations {
            check_quat(*q, "Ensemble.rotations")?;
        }
        if self.markers.len() > MAX_ENSEMBLE_MARKERS {
            return Err(format!("Ensemble.markers exceeds {MAX_ENSEMBLE_MARKERS} entries"));
        }
        check_vec4_slice(&self.markers, -16_777_215.0, 16_777_215.0, "Ensemble.markers")?;
        check_slice_f32(&self.limits, 0.0, 1000.0, "Ensemble.limits")?;
        check_f32(self.speed, 0.0, 4.0, "Ensemble.speed")?;
        Ok(())
    }
}

impl_bin_struct!(EnsembleComponent {
    count,
    people,
    anchors,
    clips,
    seconds,
    duration,
    windows,
    offsets,
    rotations,
    markers,
    limits,
    speed,
    cursor,
    phase,
    seed,
    epoch,
    status,
    seen,
    seen_words,
    interrupt_tick,
    held,
    events
});

/// Participant role attached to an actor inside an `Ensemble`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Role",
    summary = "Synchronized ensemble participant storing anchor goal, lock weight, markers, and contacts."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RoleComponent {
    pub group: Option<String>,
    pub index: u32,
    pub owner: Option<String>,
    pub goal: V3,
    pub orientation: V4,
    pub clip: u32,
    pub seconds: f32,
    pub lock: f32,
    pub driver: bool,
    pub active: bool,
    pub started: u32,
    pub released: u32,
    pub raised: u32,
    pub source_tick: u32,
    pub socket: V3,
    pub socket_orientation: V4,
    pub contact: [V4; 4],
    pub reached: [V4; 4],
}

impl Default for RoleComponent {
    fn default() -> Self {
        Self {
            group: None,
            index: 0,
            owner: None,
            goal: [0.0; 3],
            orientation: IDENTITY,
            clip: 0,
            seconds: 0.0,
            lock: 0.0,
            driver: false,
            active: false,
            started: 0,
            released: 0,
            raised: 0,
            source_tick: 0,
            socket: [0.0; 3],
            socket_orientation: IDENTITY,
            contact: [[0.0; 4]; 4],
            reached: [[0.0; 4]; 4],
        }
    }
}

impl RoleComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.group, "Role.group")?;
        check_opt_id(&self.owner, "Role.owner")?;
        check_quat(self.orientation, "Role.orientation")?;
        check_quat(self.socket_orientation, "Role.socketOrientation")?;
        check_vec4_slice(&self.contact, -10_000.0, 10_000.0, "Role.contact")?;
        check_vec4_slice(&self.reached, -10_000.0, 10_000.0, "Role.reached")?;
        Ok(())
    }
}

impl_bin_struct!(RoleComponent {
    group,
    index,
    owner,
    goal,
    orientation,
    clip,
    seconds,
    lock,
    driver,
    active,
    started,
    released,
    raised,
    source_tick,
    socket,
    socket_orientation,
    contact,
    reached
});

// ============================================================================
// 6. Physical Reactions (Puppet & Drive)
// ============================================================================

/// Physical animation puppet coordinating up to 256 dynamic `Drive` bodies and recovery.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Puppet",
    summary = "Active ragdoll/physical-reaction controller coordinating dynamic Drive bodies and get-up recovery."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PuppetComponent {
    #[pe(min = 1, max = 256)]
    pub count: u32,
    pub bodies: Vec<Option<String>>,
    #[pe(min = 0, max = 255)]
    pub root: u32,
    pub mask: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_words: Vec<u64>,
    #[pe(min = 0.01, max = 20.0)]
    pub clearance: V3,
    #[pe(min = 1)]
    pub world_mask: u32,
    #[pe(min = 0, max = 65535)]
    pub recovery_clips: [u32; 2],
    #[pe(min = -1.0, max = 1.0)]
    pub axis: V3,
    #[pe(min = 0.0, max = 1.0)]
    pub strength: f32,
    pub mode: u32,
    pub owner: u32,
    pub start: u32,
    pub span: u32,
    pub prior: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_words: Vec<u64>,
    pub transition: f32,
    pub clip: u32,
    pub face_up: bool,
    pub blocked: u32,
    pub align: V3,
    pub heading: V4,
    pub support: Option<String>,
    pub sample_tick: u32,
    #[pe(min = -200.0, max = 200.0)]
    pub linear: V3,
    #[pe(min = -200.0, max = 200.0)]
    pub angular: V3,
}

impl Default for PuppetComponent {
    fn default() -> Self {
        Self {
            count: 1,
            bodies: Vec::new(),
            root: 0,
            mask: 0,
            mask_words: Vec::new(),
            clearance: [0.26, 0.62, 0.9],
            world_mask: 1,
            recovery_clips: [0, 0],
            axis: [0.0, 0.0, 1.0],
            strength: 1.0,
            mode: 0,
            owner: 0,
            start: 0,
            span: 0,
            prior: 0,
            prior_words: Vec::new(),
            transition: 0.0,
            clip: 0,
            face_up: false,
            blocked: 0,
            align: [0.0; 3],
            heading: IDENTITY,
            support: None,
            sample_tick: 0,
            linear: [0.0; 3],
            angular: [0.0; 3],
        }
    }
}

impl PuppetComponent {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_PUPPET_BODIES as u32).contains(&self.count) {
            return Err(format!("Puppet.count must be within [1, {MAX_PUPPET_BODIES}]"));
        }
        if self.root >= self.count {
            return Err("Puppet.root must be < Puppet.count".into());
        }
        if self.bodies.len() > MAX_PUPPET_BODIES {
            return Err(format!("Puppet.bodies exceeds {MAX_PUPPET_BODIES} entries"));
        }
        for b in &self.bodies {
            check_opt_id(b, "Puppet.bodies")?;
        }
        check_slice_f32(&self.clearance, 0.01, 20.0, "Puppet.clearance")?;
        if self.world_mask == 0 {
            return Err("Puppet.worldMask must be >= 1".into());
        }
        if self.recovery_clips.iter().any(|&c| c > 65_535) {
            return Err("Puppet.recoveryClips must be <= 65535".into());
        }
        check_slice_f32(&self.axis, -1.0, 1.0, "Puppet.axis")?;
        check_f32(self.strength, 0.0, 1.0, "Puppet.strength")?;
        check_slice_f32(&self.linear, -200.0, 200.0, "Puppet.linear")?;
        check_slice_f32(&self.angular, -200.0, 200.0, "Puppet.angular")?;
        Ok(())
    }

    pub fn body_active(&self, index: usize) -> bool {
        if !self.mask_words.is_empty() {
            let word = self.mask_words.get(index / 64).copied().unwrap_or(0);
            (word & (1u64 << (index % 64))) != 0
        } else {
            index < 32 && (self.mask & (1u32 << index)) != 0
        }
    }

    pub fn body_prior(&self, index: usize) -> bool {
        if !self.prior_words.is_empty() {
            let word = self.prior_words.get(index / 64).copied().unwrap_or(0);
            (word & (1u64 << (index % 64))) != 0
        } else {
            index < 32 && (self.prior & (1u32 << index)) != 0
        }
    }

    pub fn any_active(&self) -> bool {
        self.mask != 0 || self.mask_words.iter().any(|&w| w != 0)
    }

    pub fn set_mask_u32(&mut self, mask: u32) {
        self.mask = mask;
        self.mask_words.clear();
    }

    pub fn set_mask_words(&mut self, words: Vec<u64>) {
        self.mask = (words.first().copied().unwrap_or(0) & (u32::MAX as u64)) as u32;
        self.mask_words = words;
    }

    pub fn snapshot_prior(&mut self) {
        self.prior = self.mask;
        self.prior_words = self.mask_words.clone();
    }

    pub fn clear_mask(&mut self) {
        self.mask = 0;
        self.mask_words.clear();
    }
}

impl_bin_struct!(PuppetComponent {
    count,
    bodies,
    root,
    mask,
    mask_words,
    clearance,
    world_mask,
    recovery_clips,
    axis,
    strength,
    mode,
    owner,
    start,
    span,
    prior,
    prior_words,
    transition,
    clip,
    face_up,
    blocked,
    align,
    heading,
    support,
    sample_tick,
    linear,
    angular
});

/// Per-body PD motor, momentum handoff, and parent-relative angular cone stopper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Drive",
    summary = "Dynamic rigid-body PD drive, velocity handoff, and angular cone reaction for a Puppet."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DriveComponent {
    pub puppet: Option<String>,
    #[pe(min = 0, max = 1023)]
    pub joint: u32,
    #[pe(min = -50.0, max = 50.0)]
    pub point: V3,
    pub orientation: V4,
    #[pe(min = 0.0, max = 2000.0)]
    pub stiffness: V4,
    #[pe(min = 0.0, max = 5000.0)]
    pub clamp: V4,
    #[pe(min = -50.0, max = 50.0)]
    pub offset: V3,
    pub joint_rotation: V4,
    pub follow_base: bool,
    pub relative_to: Option<String>,
    pub rest: V4,
    #[pe(min = 0.0, max = 1000.0)]
    pub cone: V4,
    // Outputs
    pub violation: f32,
    pub reaction: V3,
    pub projected: bool,
    pub animated: V3,
    pub previous: V4,
    pub ready: bool,
    pub weight: f32,
    pub initial: f32,
    pub solved: V3,
    pub rotation: V4,
    pub frozen: V3,
    pub held: V4,
    pub force: V3,
    pub torque: V3,
    pub source_tick: u32,
    pub handoff: V3,
    pub spin: V3,
}

impl Default for DriveComponent {
    fn default() -> Self {
        Self {
            puppet: None,
            joint: 0,
            point: [0.0; 3],
            orientation: IDENTITY,
            stiffness: [175.0, 24.0, 160.0, 22.0],
            clamp: [140.0, 100.0, 15.0, 18.0],
            offset: [0.0; 3],
            joint_rotation: IDENTITY,
            follow_base: false,
            relative_to: None,
            rest: IDENTITY,
            cone: [0.0; 4],
            violation: 0.0,
            reaction: [0.0; 3],
            projected: false,
            animated: [0.0; 3],
            previous: IDENTITY,
            ready: false,
            weight: 0.0,
            initial: 0.0,
            solved: [0.0; 3],
            rotation: IDENTITY,
            frozen: [0.0; 3],
            held: IDENTITY,
            force: [0.0; 3],
            torque: [0.0; 3],
            source_tick: 0,
            handoff: [0.0; 3],
            spin: [0.0; 3],
        }
    }
}

impl DriveComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.puppet, "Drive.puppet")?;
        if self.joint >= MAX_RIG_JOINTS as u32 {
            return Err(format!("Drive.joint must be within [0, {}]", MAX_RIG_JOINTS - 1));
        }
        check_slice_f32(&self.point, -50.0, 50.0, "Drive.point")?;
        check_quat(self.orientation, "Drive.orientation")?;
        check_slice_f32(&self.stiffness, 0.0, 2000.0, "Drive.stiffness")?;
        check_slice_f32(&self.clamp, 0.0, 5000.0, "Drive.clamp")?;
        check_slice_f32(&self.offset, -50.0, 50.0, "Drive.offset")?;
        check_quat(self.joint_rotation, "Drive.jointRotation")?;
        check_opt_id(&self.relative_to, "Drive.relativeTo")?;
        check_quat(self.rest, "Drive.rest")?;
        check_slice_f32(&self.cone, 0.0, 1000.0, "Drive.cone")?;
        Ok(())
    }
}

impl_bin_struct!(DriveComponent {
    puppet,
    joint,
    point,
    orientation,
    stiffness,
    clamp,
    offset,
    joint_rotation,
    follow_base,
    relative_to,
    rest,
    cone,
    violation,
    reaction,
    projected,
    animated,
    previous,
    ready,
    weight,
    initial,
    solved,
    rotation,
    frozen,
    held,
    force,
    torque,
    source_tick,
    handoff,
    spin
});

// ============================================================================
// 7. Speech & Dialogue (SpeechPage, Utterance, Dialogue)
// ============================================================================

/// Page of pre-baked mouth, metadata, and gesture curves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.SpeechPage",
    summary = "Page of mouth visemes, cues, confidence, and brow/head gestures."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SpeechPageComponent {
    pub frames: Vec<V4>,
}

impl SpeechPageComponent {
    pub fn validate(&self) -> Result<()> {
        if self.frames.len() > MAX_SPEECH_PAGE_VECS {
            return Err(format!("SpeechPage.frames exceeds {MAX_SPEECH_PAGE_VECS} vec4 rows"));
        }
        check_vec4_slice(&self.frames, -16_777_215.0, 16_777_215.0, "SpeechPage.frames")
    }
}

impl_bin_struct!(SpeechPageComponent { frames });

/// Directory entity indexing up to 8,192 `SpeechPage` entities (up to 262,144 frames).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Utterance",
    summary = "Paged speech track directory indexing SpeechPage entities."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct UtteranceComponent {
    pub pages: Vec<Option<String>>,
    #[pe(min = 1, max = 262144)]
    pub size: u32,
    #[pe(min = 10, max = 120)]
    pub fps: u32,
    #[pe(min = 1, max = 7)]
    pub quality: u32,
    pub track: u32,
}

impl Default for UtteranceComponent {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            size: 1,
            fps: 60,
            quality: 7,
            track: 0,
        }
    }
}

impl UtteranceComponent {
    pub fn validate(&self) -> Result<()> {
        if self.pages.len() > MAX_UTTERANCE_PAGES {
            return Err(format!("Utterance.pages exceeds {MAX_UTTERANCE_PAGES} entries"));
        }
        for p in &self.pages {
            check_opt_id(p, "Utterance.pages")?;
        }
        if !(1..=MAX_UTTERANCE_FRAMES as u32).contains(&self.size) {
            return Err(format!("Utterance.size must be within [1, {MAX_UTTERANCE_FRAMES}]"));
        }
        if !(10..=120).contains(&self.fps) {
            return Err("Utterance.fps must be within [10, 120]".into());
        }
        if !(1..=7).contains(&self.quality) {
            return Err("Utterance.quality must be within [1, 7]".into());
        }
        Ok(())
    }
}

impl_bin_struct!(UtteranceComponent {
    pages,
    size,
    fps,
    quality,
    track
});

/// Per-actor speech playback, quality negotiation, facial expression, gaze, and timed overrides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Dialogue",
    summary = "Source-time speech playback, gaze, blinks, expression, and 4-channel direct facial overrides."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DialogueComponent {
    pub line: Option<String>,
    #[pe(min = 1, max = 3)]
    pub requested: u32,
    #[pe(min = 0, max = 7)]
    pub allowed: u32,
    #[pe(min = 0, max = 65535)]
    pub channels: u32,
    pub instance: u32,
    pub generation: u32,
    pub revision: u32,
    pub source_rate: u32,
    pub frames: u32,
    pub audio_flags: u32,
    pub sample_remainder: u32,
    #[pe(min = 0.0, max = 86400.0)]
    pub source: f32,
    pub sample: u32,
    pub source_tick: u32,
    #[pe(min = 0.0, max = 4.0)]
    pub speed: f32,
    pub manual: bool,
    pub start: u32,
    pub pause: bool,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub delivered: u32,
    pub reason: u32,
    pub confidence: f32,
    pub cue: u32,
    pub active: bool,
    pub frame: u32,
    #[pe(min = -1.0, max = 1.0)]
    pub mood: V4,
    #[pe(min = -10000.0, max = 10000.0)]
    pub aim: V3,
    #[pe(min = 0.0, max = 1.0)]
    pub head_weight: f32,
    pub auto_blink: bool,
    #[pe(min = 0.0, max = 1.0)]
    pub blink: f32,
    pub mouth: V4,
    pub expression: V4,
    pub eyes: V4,
    pub focus: V3,
    pub gesture: V4,
    pub overrides: [V4; 4],
    pub values: [V4; 4],
    pub on: u32,
}

impl Default for DialogueComponent {
    fn default() -> Self {
        Self {
            line: None,
            requested: 3,
            allowed: 7,
            channels: 65_535,
            instance: 0,
            generation: 0,
            revision: 0,
            source_rate: 0,
            frames: 0,
            audio_flags: 0,
            sample_remainder: 0,
            source: 0.0,
            sample: 0,
            source_tick: 0,
            speed: 1.0,
            manual: false,
            start: 0,
            pause: false,
            looping: false,
            delivered: 0,
            reason: 0,
            confidence: 0.0,
            cue: 0,
            active: false,
            frame: 0,
            mood: [0.0; 4],
            aim: [0.0, 0.0, 1.0],
            head_weight: 0.44,
            auto_blink: true,
            blink: 0.0,
            mouth: [0.0; 4],
            expression: [0.0; 4],
            eyes: [0.0; 4],
            focus: [0.0, 0.0, 1.0],
            gesture: [0.0; 4],
            overrides: [[0.0; 4]; 4],
            values: [[0.0; 4]; 4],
            on: 0,
        }
    }
}

impl DialogueComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.line, "Dialogue.line")?;
        if !(1..=3).contains(&self.requested) {
            return Err("Dialogue.requested must be within [1, 3]".into());
        }
        if self.allowed > 7 {
            return Err("Dialogue.allowed must be within [0, 7]".into());
        }
        if self.channels > 65_535 {
            return Err("Dialogue.channels must be within [0, 65535]".into());
        }
        check_f32(self.source, 0.0, 86_400.0, "Dialogue.source")?;
        check_f32(self.speed, 0.0, 4.0, "Dialogue.speed")?;
        check_slice_f32(&self.mood, -1.0, 1.0, "Dialogue.mood")?;
        check_slice_f32(&self.aim, -10_000.0, 10_000.0, "Dialogue.aim")?;
        check_f32(self.head_weight, 0.0, 1.0, "Dialogue.headWeight")?;
        check_f32(self.blink, 0.0, 1.0, "Dialogue.blink")?;
        check_vec4_slice(&self.overrides, -16_777_215.0, 16_777_215.0, "Dialogue.overrides")?;
        check_vec4_slice(&self.values, -1.0, 1.0, "Dialogue.values")?;
        Ok(())
    }
}

impl_bin_struct!(DialogueComponent {
    line,
    requested,
    allowed,
    channels,
    instance,
    generation,
    revision,
    source_rate,
    frames,
    audio_flags,
    sample_remainder,
    source,
    sample,
    source_tick,
    speed,
    manual,
    start,
    pause,
    looping,
    delivered,
    reason,
    confidence,
    cue,
    active,
    frame,
    mood,
    aim,
    head_weight,
    auto_blink,
    blink,
    mouth,
    expression,
    eyes,
    focus,
    gesture,
    overrides,
    values,
    on
});

// ============================================================================
// 8. Bindings & Adaptation (PoseInput, Attachments, Adaptation)
// ============================================================================

/// Pinned skeleton pose sampling, base feeding, joint control weights, and final capture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.PoseInput",
    summary = "Pinned bone pose sampling, Posture base feed, joint control weights, and post-solve capture."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PoseInputComponent {
    pub source: Option<String>,
    pub part: u32,
    pub asset: u32,
    pub mesh: [u32; 8],
    pub nodes: Vec<u32>,
    pub strict: bool,
    pub feed: bool,
    #[pe(min = 0, max = 2)]
    pub stage: u32,
    #[pe(min = 0.0, max = 1.0)]
    pub weights: Vec<f32>,
    pub capture: bool,
    pub final_pose: Vec<V4>,
    pub final_orientation: Vec<V4>,
    pub final_tick: u32,
    pub written: u32,
    pub controlled: u32,
    pub status: u32,
    pub observed: u32,
    pub previous_tick: u32,
    pub current: Vec<V4>,
    pub prior: Vec<V4>,
    pub rotations: Vec<V4>,
}

impl Default for PoseInputComponent {
    fn default() -> Self {
        Self {
            source: None,
            part: 0,
            asset: 0,
            mesh: [0; 8],
            nodes: Vec::new(),
            strict: true,
            feed: false,
            stage: 0,
            weights: Vec::new(),
            capture: false,
            final_pose: Vec::new(),
            final_orientation: Vec::new(),
            final_tick: 0,
            written: 0,
            controlled: 0,
            status: 0,
            observed: 0,
            previous_tick: 0,
            current: Vec::new(),
            prior: Vec::new(),
            rotations: Vec::new(),
        }
    }
}

impl PoseInputComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.source, "PoseInput.source")?;
        if self.stage > 2 {
            return Err("PoseInput.stage must be within [0, 2]".into());
        }
        if self.nodes.len() > MAX_RIG_JOINTS || self.weights.len() > MAX_RIG_JOINTS {
            return Err(format!("PoseInput nodes/weights exceed {MAX_RIG_JOINTS} entries"));
        }
        check_slice_f32(&self.weights, 0.0, 1.0, "PoseInput.weights")?;
        Ok(())
    }
}

impl_bin_struct!(PoseInputComponent {
    source,
    part,
    asset,
    mesh,
    nodes,
    strict,
    feed,
    stage,
    weights,
    capture,
    final_pose,
    final_orientation,
    final_tick,
    written,
    controlled,
    status,
    observed,
    previous_tick,
    current,
    prior,
    rotations
});

/// Moving bone/socket attachment propagation into `Posture.socket` or `Role.socket`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Attachments",
    summary = "Moving socket bone propagation into Posture effector sockets or Role mount anchors."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AttachmentsComponent {
    pub source: Option<String>,
    pub part: u32,
    pub asset: u32,
    pub mesh: [u32; 8],
    pub nodes: Vec<u32>,
    pub mask: u32,
    pub role: bool,
    pub status: u32,
    pub observed: u32,
}

impl AttachmentsComponent {
    pub fn validate(&self) -> Result<()> {
        check_opt_id(&self.source, "Attachments.source")?;
        if self.nodes.len() > MAX_RIG_CHAINS {
            return Err(format!("Attachments.nodes exceeds {MAX_RIG_CHAINS} entries"));
        }
        Ok(())
    }
}

impl_bin_struct!(AttachmentsComponent {
    source,
    part,
    asset,
    mesh,
    nodes,
    mask,
    role,
    status,
    observed
});

/// Landmark-to-effector stride, heading, slope, and automatic contact adaptation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "character-animation.Adaptation",
    summary = "Bounded stride, heading, and slope adaptation mapping Mover landmarks to Posture effectors."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AdaptationComponent {
    #[pe(min = 0, max = 64)]
    pub landmarks: Vec<u32>,
    pub shift: Vec<V4>,
    pub owned: u32,
    pub apply_contacts: bool,
    #[pe(min = 0.0, max = 2.0)]
    pub limits: V4,
    #[pe(min = 0.0, max = 1.0)]
    pub mix: f32,
    pub corrected: Vec<V4>,
    pub requested: V4,
    pub applied: V4,
    pub clipped: u32,
    pub plant_mask: u32,
    pub source_tick: u32,
}

impl Default for AdaptationComponent {
    fn default() -> Self {
        Self {
            landmarks: Vec::new(),
            shift: Vec::new(),
            owned: 0,
            apply_contacts: false,
            limits: [0.2, 0.52, 0.48, 0.14],
            mix: 1.0,
            corrected: Vec::new(),
            requested: [0.0; 4],
            applied: [0.0; 4],
            clipped: 0,
            plant_mask: 0,
            source_tick: 0,
        }
    }
}

impl AdaptationComponent {
    pub fn validate(&self) -> Result<()> {
        if self.landmarks.len() > MAX_RIG_CHAINS
            || self.shift.len() > MAX_RIG_CHAINS
            || self.corrected.len() > MAX_RIG_CHAINS
        {
            return Err(format!("Adaptation arrays exceed {MAX_RIG_CHAINS} entries"));
        }
        if self.landmarks.iter().any(|&l| l > MAX_LIBRARY_POINTS as u32) {
            return Err(format!(
                "Adaptation.landmarks entries must be within [0, {MAX_LIBRARY_POINTS}]"
            ));
        }
        check_vec4_slice(&self.shift, -10_000.0, 10_000.0, "Adaptation.shift")?;
        check_slice_f32(&self.limits, 0.0, 2.0, "Adaptation.limits")?;
        check_f32(self.mix, 0.0, 1.0, "Adaptation.mix")?;
        Ok(())
    }
}

impl_bin_struct!(AdaptationComponent {
    landmarks,
    shift,
    owned,
    apply_contacts,
    limits,
    mix,
    corrected,
    requested,
    applied,
    clipped,
    plant_mask,
    source_tick
});

// ============================================================================
// Padding Helper
// ============================================================================

pub fn pad_v4_vec(src: &[V4], len: usize, default: V4) -> Vec<V4> {
    let mut out = vec![default; len];
    let n = src.len().min(len);
    out[..n].copy_from_slice(&src[..n]);
    out
}
