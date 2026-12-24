//! Unified simulation runtime (`AnimationState` + `SimPlugin` + `PoseProvider` + Psychoscript API).
//!
//! Unifies all 25 character-animation components and 6 simulation subsystems (legacy
//! `MotionBank`/`Performer`, multi-effector `Rig`/`Posture` IK + foot planting + springs,
//! paged `Library`/`Mover`/`Warp`/`Follower` motion matching, budgeted `AttentionPlan` gaze,
//! active physical `Puppet`/`Drive` actuation, paired `Ensemble`/`Role` choreography, and
//! `Utterance`/`Dialogue` speech expression) inside one deterministic `PluginState`.

use crate::AnimationPlugin;
use crate::attention::{self, GazeRoster};
use crate::bindings::{self, ActorJointCache};
use crate::body::ControlRoom;
use crate::codec::{BinDecode, BinEncode, BinReader, BinWriter, normalize_json_floats};
use crate::dialogue;
use crate::ensemble;
use crate::matcher;
use crate::math::{ActorPose, IDENTITY, V2, V3, V4, xyz};
use crate::motion::{self, PerformerTrack};
use crate::physical;
use crate::schedule::HeadingHistory;
use crate::schema::{
    AdaptationComponent, AnimationConfig, AttachmentsComponent, AttentionComponent,
    AttentionMemberComponent, AttentionPlanComponent, AttentionStyleComponent,
    ContactIndexComponent, DialogueComponent, DriveComponent, EnsembleComponent, FollowerComponent,
    LibraryComponent, MAX_RIG_JOINTS, MotionBankComponent, MotionDetailsComponent,
    MotionPageComponent, MoverComponent, PLUGIN_ID, PerformerComponent, PoseInputComponent,
    PostureComponent, PuppetComponent, RigComponent, RoleComponent, SpeechPageComponent,
    UtteranceComponent, WarpComponent, read_entity_component_raw,
};
use crate::speech;
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, services::PoseProvider, shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEAN";
const SNAPSHOT_VERSION: u32 = 1;

/// Complete deterministic runtime state for `pe-animation` (`id = "character-animation"`).
#[derive(Clone, Debug, Default)]
pub struct AnimationState {
    // --- Authoritative header ---
    pub tick: u32,
    pub world_seed: u32,
    pub config: AnimationConfig,

    // --- All 25 entity component maps (BTreeMap -> deterministic iteration & unbounded actors) ---
    pub motion_banks: BTreeMap<String, MotionBankComponent>,
    pub performers: BTreeMap<String, PerformerComponent>,
    pub rigs: BTreeMap<String, RigComponent>,
    pub postures: BTreeMap<String, PostureComponent>,
    pub contact_indices: BTreeMap<String, ContactIndexComponent>,
    pub motion_pages: BTreeMap<String, MotionPageComponent>,
    pub libraries: BTreeMap<String, LibraryComponent>,
    pub movers: BTreeMap<String, MoverComponent>,
    pub motion_details: BTreeMap<String, MotionDetailsComponent>,
    pub warps: BTreeMap<String, WarpComponent>,
    pub followers: BTreeMap<String, FollowerComponent>,
    pub attention_plans: BTreeMap<String, AttentionPlanComponent>,
    pub attentions: BTreeMap<String, AttentionComponent>,
    pub attention_styles: BTreeMap<String, AttentionStyleComponent>,
    pub attention_members: BTreeMap<String, AttentionMemberComponent>,
    pub ensembles: BTreeMap<String, EnsembleComponent>,
    pub roles: BTreeMap<String, RoleComponent>,
    pub puppets: BTreeMap<String, PuppetComponent>,
    pub drives: BTreeMap<String, DriveComponent>,
    pub speech_pages: BTreeMap<String, SpeechPageComponent>,
    pub utterances: BTreeMap<String, UtteranceComponent>,
    pub dialogues: BTreeMap<String, DialogueComponent>,
    pub pose_inputs: BTreeMap<String, PoseInputComponent>,
    pub attachments: BTreeMap<String, AttachmentsComponent>,
    pub adaptations: BTreeMap<String, AdaptationComponent>,

    // --- Runtime solver state & PoseProvider cache ---
    pub legacy_tracks: BTreeMap<String, PerformerTrack>,
    pub body_room: ControlRoom,
    pub attention_history: HeadingHistory,
    pub attention_roster: GazeRoster,
    pub pose_cache: BTreeMap<String, ActorJointCache>,
}

impl AnimationState {
    /// Load all `character-animation.*` components from a `Project` (with legacy
    /// `Extensions["character-animation"]` fallback), validate them, and seed initial bind
    /// joint matrices for `PoseProvider`.
    pub fn from_project(project: &Project, config: AnimationConfig, seed: u32) -> Result<Self> {
        config.validate()?;
        let mut state = Self {
            tick: 0,
            world_seed: seed,
            config,
            ..Self::default()
        };

        macro_rules! load_comp {
            ($entity:expr, $short:literal, $ty:ty, $map:expr) => {
                if let Some(raw) = read_entity_component_raw($entity, $short) {
                    let comp: $ty = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} {PLUGIN_ID}.{}: {e}", $entity.id, $short))?;
                    comp.validate()
                        .map_err(|e| format!("entity {} {PLUGIN_ID}.{}: {e}", $entity.id, $short))?;
                    $map.insert($entity.id.clone(), comp);
                }
            };
        }

        for entity in &project.scene.entities {
            load_comp!(entity, "MotionBank", MotionBankComponent, state.motion_banks);
            load_comp!(entity, "Performer", PerformerComponent, state.performers);
            load_comp!(entity, "Rig", RigComponent, state.rigs);
            load_comp!(entity, "Posture", PostureComponent, state.postures);
            load_comp!(entity, "ContactIndex", ContactIndexComponent, state.contact_indices);
            load_comp!(entity, "MotionPage", MotionPageComponent, state.motion_pages);
            load_comp!(entity, "Library", LibraryComponent, state.libraries);
            load_comp!(entity, "Mover", MoverComponent, state.movers);
            load_comp!(entity, "MotionDetails", MotionDetailsComponent, state.motion_details);
            load_comp!(entity, "Warp", WarpComponent, state.warps);
            load_comp!(entity, "Follower", FollowerComponent, state.followers);
            load_comp!(entity, "AttentionPlan", AttentionPlanComponent, state.attention_plans);
            load_comp!(entity, "Attention", AttentionComponent, state.attentions);
            load_comp!(entity, "AttentionStyle", AttentionStyleComponent, state.attention_styles);
            load_comp!(entity, "AttentionMember", AttentionMemberComponent, state.attention_members);
            load_comp!(entity, "Ensemble", EnsembleComponent, state.ensembles);
            load_comp!(entity, "Role", RoleComponent, state.roles);
            load_comp!(entity, "Puppet", PuppetComponent, state.puppets);
            load_comp!(entity, "Drive", DriveComponent, state.drives);
            load_comp!(entity, "SpeechPage", SpeechPageComponent, state.speech_pages);
            load_comp!(entity, "Utterance", UtteranceComponent, state.utterances);
            load_comp!(entity, "Dialogue", DialogueComponent, state.dialogues);
            load_comp!(entity, "PoseInput", PoseInputComponent, state.pose_inputs);
            load_comp!(entity, "Attachments", AttachmentsComponent, state.attachments);
            load_comp!(entity, "Adaptation", AdaptationComponent, state.adaptations);
        }

        if state.attention_plans.len() > 1 {
            return Err("character-animation allows at most one AttentionPlan per scene".into());
        }

        state.seed_bind_poses(project);
        Ok(state)
    }

    /// Populate initial bind-pose world matrices from authored transforms so `PoseProvider`
    /// is available immediately after `init` (tick 0) prior to the first `animation` tick.
    fn seed_bind_poses(&mut self, project: &Project) {
        let mut authored_poses: BTreeMap<&str, ActorPose> = BTreeMap::new();
        for entity in &project.scene.entities {
            let pos = project.position_on_ground(entity);
            let rot = entity.components.transform.rotation;
            let scl = entity.components.transform.scale;
            authored_poses.insert(&entity.id, ActorPose::from_arrays(pos, rot, scl));
        }

        for (actor_id, posture) in &self.postures {
            let Some(rig_id) = posture.rig.as_deref() else {
                continue;
            };
            let Some(rig) = self.rigs.get(rig_id) else {
                continue;
            };
            let n = (rig.joints as usize).min(MAX_RIG_JOINTS);
            if n == 0 {
                continue;
            }
            let root = authored_poses
                .get(actor_id.as_str())
                .copied()
                .unwrap_or(ActorPose::IDENTITY);
            let mut mats = Vec::with_capacity(n);
            for j in 0..n {
                let local_pos = if posture.manual_base {
                    posture.base.get(j).copied()
                } else {
                    rig.bind.get(j).copied()
                }
                .map(xyz)
                .unwrap_or([0.0; 3]);
                let local_rot = if posture.manual_base {
                    posture.basis.get(j).copied()
                } else {
                    rig.frame.get(j).copied()
                }
                .unwrap_or(IDENTITY);
                mats.push(root.joint_world_matrix(local_pos, local_rot));
            }
            self.pose_cache
                .entry(actor_id.clone())
                .or_default()
                .publish(0, mats);
        }
    }

    /// Total number of tracked actors with cached skeletal/gaze poses.
    pub fn pose_actor_count(&self) -> usize {
        self.pose_cache.len()
    }

    /// Total number of cached world-space joint matrices across all animated actors.
    pub fn total_cached_joints(&self) -> usize {
        self.pose_cache.values().map(|c| c.current.len()).sum()
    }

    /// Read any of the 25 component types on `entity` as JSON (`Value::Null` if absent).
    pub fn read_component_json(&self, entity: &str, component: &str) -> Result<Value> {
        let short = component
            .strip_prefix("character-animation.")
            .unwrap_or(component);
        let serialize_opt = |opt: Option<Value>| Ok(opt.unwrap_or(Value::Null));
        match short {
            "MotionBank" => serialize_opt(self.motion_banks.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Performer" => serialize_opt(self.performers.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Rig" => serialize_opt(self.rigs.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Posture" => serialize_opt(self.postures.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "ContactIndex" => serialize_opt(self.contact_indices.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "MotionPage" => serialize_opt(self.motion_pages.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Library" => serialize_opt(self.libraries.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Mover" => serialize_opt(self.movers.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "MotionDetails" => serialize_opt(self.motion_details.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Warp" => serialize_opt(self.warps.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Follower" => serialize_opt(self.followers.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "AttentionPlan" => serialize_opt(self.attention_plans.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Attention" => serialize_opt(self.attentions.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "AttentionStyle" => serialize_opt(self.attention_styles.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "AttentionMember" => serialize_opt(self.attention_members.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Ensemble" => serialize_opt(self.ensembles.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Role" => serialize_opt(self.roles.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Puppet" => serialize_opt(self.puppets.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Drive" => serialize_opt(self.drives.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "SpeechPage" => serialize_opt(self.speech_pages.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Utterance" => serialize_opt(self.utterances.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Dialogue" => serialize_opt(self.dialogues.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "PoseInput" => serialize_opt(self.pose_inputs.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Attachments" => serialize_opt(self.attachments.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            "Adaptation" => serialize_opt(self.adaptations.get(entity).and_then(|c| serde_json::to_value(c).ok())),
            _ => Err(format!("unknown character-animation component {component}")),
        }
    }

    /// List sorted entity IDs that own `component`.
    pub fn component_members(&self, component: &str) -> Result<Vec<String>> {
        let short = component
            .strip_prefix("character-animation.")
            .unwrap_or(component);
        let keys: Vec<String> = match short {
            "MotionBank" => self.motion_banks.keys().cloned().collect(),
            "Performer" => self.performers.keys().cloned().collect(),
            "Rig" => self.rigs.keys().cloned().collect(),
            "Posture" => self.postures.keys().cloned().collect(),
            "ContactIndex" => self.contact_indices.keys().cloned().collect(),
            "MotionPage" => self.motion_pages.keys().cloned().collect(),
            "Library" => self.libraries.keys().cloned().collect(),
            "Mover" => self.movers.keys().cloned().collect(),
            "MotionDetails" => self.motion_details.keys().cloned().collect(),
            "Warp" => self.warps.keys().cloned().collect(),
            "Follower" => self.followers.keys().cloned().collect(),
            "AttentionPlan" => self.attention_plans.keys().cloned().collect(),
            "Attention" => self.attentions.keys().cloned().collect(),
            "AttentionStyle" => self.attention_styles.keys().cloned().collect(),
            "AttentionMember" => self.attention_members.keys().cloned().collect(),
            "Ensemble" => self.ensembles.keys().cloned().collect(),
            "Role" => self.roles.keys().cloned().collect(),
            "Puppet" => self.puppets.keys().cloned().collect(),
            "Drive" => self.drives.keys().cloned().collect(),
            "SpeechPage" => self.speech_pages.keys().cloned().collect(),
            "Utterance" => self.utterances.keys().cloned().collect(),
            "Dialogue" => self.dialogues.keys().cloned().collect(),
            "PoseInput" => self.pose_inputs.keys().cloned().collect(),
            "Attachments" => self.attachments.keys().cloned().collect(),
            "Adaptation" => self.adaptations.keys().cloned().collect(),
            _ => return Err(format!("unknown character-animation component {component}")),
        };
        Ok(keys)
    }

    /// Merge a JSON object `patch` into a component on `entity` (creating default if missing),
    /// validating before committing.
    pub fn patch_component_json(
        &mut self,
        entity: &str,
        component: &str,
        patch: &Value,
    ) -> Result<()> {
        if !world::valid_id(entity) {
            return Err(format!("invalid entity id {entity}"));
        }
        let patch_obj = patch
            .as_object()
            .ok_or("writeComponent patch must be a JSON object")?;
        let short = component
            .strip_prefix("character-animation.")
            .unwrap_or(component);

        fn apply_patch<T>(
            map: &mut BTreeMap<String, T>,
            entity: &str,
            patch_obj: &serde_json::Map<String, Value>,
            validate: impl FnOnce(&T) -> Result<()>,
        ) -> Result<()>
        where
            T: Default + Serialize + for<'de> Deserialize<'de>,
        {
            let mut base = match map.get(entity) {
                Some(existing) => serde_json::to_value(existing)
                    .map_err(|e| format!("failed to serialize component: {e}"))?,
                None => serde_json::to_value(T::default())
                    .map_err(|e| format!("failed to serialize default component: {e}"))?,
            };
            if let Some(obj) = base.as_object_mut() {
                for (k, v) in patch_obj {
                    obj.insert(k.clone(), v.clone());
                }
            }
            let updated: T = world::parse_json_value(&base)
                .map_err(|e| format!("failed to parse patched component: {e}"))?;
            validate(&updated)?;
            map.insert(entity.to_owned(), updated);
            Ok(())
        }

        match short {
            "MotionBank" => apply_patch(&mut self.motion_banks, entity, patch_obj, MotionBankComponent::validate),
            "Performer" => apply_patch(&mut self.performers, entity, patch_obj, PerformerComponent::validate),
            "Rig" => apply_patch(&mut self.rigs, entity, patch_obj, RigComponent::validate),
            "Posture" => apply_patch(&mut self.postures, entity, patch_obj, PostureComponent::validate),
            "ContactIndex" => apply_patch(&mut self.contact_indices, entity, patch_obj, ContactIndexComponent::validate),
            "MotionPage" => apply_patch(&mut self.motion_pages, entity, patch_obj, MotionPageComponent::validate),
            "Library" => apply_patch(&mut self.libraries, entity, patch_obj, LibraryComponent::validate),
            "Mover" => apply_patch(&mut self.movers, entity, patch_obj, MoverComponent::validate),
            "MotionDetails" => apply_patch(&mut self.motion_details, entity, patch_obj, MotionDetailsComponent::validate),
            "Warp" => apply_patch(&mut self.warps, entity, patch_obj, WarpComponent::validate),
            "Follower" => apply_patch(&mut self.followers, entity, patch_obj, FollowerComponent::validate),
            "AttentionPlan" => {
                if !self.attention_plans.contains_key(entity) && !self.attention_plans.is_empty() {
                    return Err("character-animation allows at most one AttentionPlan".into());
                }
                apply_patch(&mut self.attention_plans, entity, patch_obj, AttentionPlanComponent::validate)
            }
            "Attention" => apply_patch(&mut self.attentions, entity, patch_obj, AttentionComponent::validate),
            "AttentionStyle" => apply_patch(&mut self.attention_styles, entity, patch_obj, AttentionStyleComponent::validate),
            "AttentionMember" => apply_patch(&mut self.attention_members, entity, patch_obj, AttentionMemberComponent::validate),
            "Ensemble" => apply_patch(&mut self.ensembles, entity, patch_obj, EnsembleComponent::validate),
            "Role" => apply_patch(&mut self.roles, entity, patch_obj, RoleComponent::validate),
            "Puppet" => apply_patch(&mut self.puppets, entity, patch_obj, PuppetComponent::validate),
            "Drive" => apply_patch(&mut self.drives, entity, patch_obj, DriveComponent::validate),
            "SpeechPage" => apply_patch(&mut self.speech_pages, entity, patch_obj, SpeechPageComponent::validate),
            "Utterance" => apply_patch(&mut self.utterances, entity, patch_obj, UtteranceComponent::validate),
            "Dialogue" => apply_patch(&mut self.dialogues, entity, patch_obj, DialogueComponent::validate),
            "PoseInput" => apply_patch(&mut self.pose_inputs, entity, patch_obj, PoseInputComponent::validate),
            "Attachments" => apply_patch(&mut self.attachments, entity, patch_obj, AttachmentsComponent::validate),
            "Adaptation" => apply_patch(&mut self.adaptations, entity, patch_obj, AdaptationComponent::validate),
            _ => Err(format!("unknown character-animation component {component}")),
        }
    }
}

impl AnimationState {
    /// Move every place in the world. Rigs, motion and grips are relative to an actor.
    fn shift(&mut self, delta: [f32; 3]) {
        let shift_all = |places: &mut [&mut V3]| {
            for place in places {
                shift_place(&mut place[..], delta);
            }
        };
        let world = |target: &Option<String>| target.as_deref().is_none_or(str::is_empty);
        for warp in self.warps.values_mut() {
            shift_all(&mut [&mut warp.origin]);
            if world(&warp.target) {
                shift_all(&mut [&mut warp.point]);
            }
        }
        for plan in self.attention_plans.values_mut() {
            shift_all(&mut [&mut plan.focus]);
            if world(&plan.anchor) {
                shift_all(&mut [&mut plan.point]);
            }
        }
        for gaze in self.attentions.values_mut() {
            shift_all(&mut [&mut gaze.incoming, &mut gaze.prior, &mut gaze.solved]);
            if world(&gaze.target) {
                shift_all(&mut [&mut gaze.point]);
            }
        }
        for style in self.attention_styles.values_mut().filter(|s| world(&s.target)) {
            shift_all(&mut [&mut style.point]);
        }
        for gaze in self.attention_roster.rows.values_mut() {
            shift_all(&mut [&mut gaze.incoming, &mut gaze.prior, &mut gaze.solved]);
        }
        for record in &mut self.attention_history.records {
            for root in record.roots.values_mut() {
                shift_all(&mut [&mut root.position]);
            }
        }
        for role in self.roles.values_mut() {
            shift_all(&mut [&mut role.goal]);
            for contact in role.reached.iter_mut().filter(|c| c[3] > 0.0) {
                shift_place(contact, delta);
            }
        }
        for puppet in self.puppets.values_mut() {
            shift_all(&mut [&mut puppet.align]);
        }
        for drive in self.drives.values_mut() {
            shift_all(&mut [&mut drive.animated, &mut drive.solved, &mut drive.frozen]);
        }
        for body in self.body_room.actors.values_mut() {
            shift_all(&mut [&mut body.root]);
            for prev in &mut body.prev {
                shift_all(&mut [prev]);
            }
            for goal in body.goals.iter_mut().filter(|g| g.id != 0) {
                shift_all(&mut [&mut goal.endpoint, &mut goal.achieved]);
                if goal.space == 0 {
                    shift_all(&mut [&mut goal.point]);
                }
            }
        }
        for input in self.pose_inputs.values_mut() {
            for joint in input.current.iter_mut().chain(&mut input.prior) {
                shift_place(joint, delta);
            }
        }
        for joints in self.pose_cache.values_mut() {
            for joint in joints.current.iter_mut().chain(&mut joints.previous) {
                joint.w_axis += Vec3::from_array(delta).extend(0.0);
            }
        }
    }
}

// ============================================================================
// PoseProvider Cross-Plugin Service (`pe-cloth`, `pe-vfx`, `pe-crowds`)
// ============================================================================

impl PoseProvider for AnimationState {
    fn joint_world_matrix(&self, entity: &str, joint: u32) -> Option<Mat4> {
        if !self.config.publish_poses {
            return None;
        }
        self.pose_cache.get(entity)?.matrix(joint)
    }
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (`PEAN` v1)
// ============================================================================

impl PluginState for AnimationState {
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
        let mut w = BinWriter::new();
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);
        w.u32(self.tick);
        w.u32(self.world_seed);

        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        normalize_json_floats(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        self.motion_banks.encode(&mut w);
        self.performers.encode(&mut w);
        self.rigs.encode(&mut w);
        self.postures.encode(&mut w);
        self.contact_indices.encode(&mut w);
        self.motion_pages.encode(&mut w);
        self.libraries.encode(&mut w);
        self.movers.encode(&mut w);
        self.motion_details.encode(&mut w);
        self.warps.encode(&mut w);
        self.followers.encode(&mut w);
        self.attention_plans.encode(&mut w);
        self.attentions.encode(&mut w);
        self.attention_styles.encode(&mut w);
        self.attention_members.encode(&mut w);
        self.ensembles.encode(&mut w);
        self.roles.encode(&mut w);
        self.puppets.encode(&mut w);
        self.drives.encode(&mut w);
        self.speech_pages.encode(&mut w);
        self.utterances.encode(&mut w);
        self.dialogues.encode(&mut w);
        self.pose_inputs.encode(&mut w);
        self.attachments.encode(&mut w);
        self.adaptations.encode(&mut w);

        self.legacy_tracks.encode(&mut w);
        self.body_room.encode(&mut w);
        self.attention_history.encode(&mut w);
        self.attention_roster.encode(&mut w);
        self.pose_cache.encode(&mut w);

        w.into_vec()
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = BinReader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-animation snapshot magic".into());
        }
        let ver = r.u32()?;
        if ver != SNAPSHOT_VERSION {
            return Err(format!("unsupported pe-animation snapshot version {ver}"));
        }
        let tick = r.u32()?;
        let world_seed = r.u32()?;

        let cfg_len = r.u32()? as usize;
        if cfg_len > 16 * 1024 * 1024 {
            return Err("pe-animation snapshot config exceeds 16 MiB".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: AnimationConfig = world::parse_json_slice(cfg_bytes)?;
        config.validate()?;

        let motion_banks = BTreeMap::decode(&mut r)?;
        let performers = BTreeMap::decode(&mut r)?;
        let rigs = BTreeMap::decode(&mut r)?;
        let postures = BTreeMap::decode(&mut r)?;
        let contact_indices = BTreeMap::decode(&mut r)?;
        let motion_pages = BTreeMap::decode(&mut r)?;
        let libraries = BTreeMap::decode(&mut r)?;
        let movers = BTreeMap::decode(&mut r)?;
        let motion_details = BTreeMap::decode(&mut r)?;
        let warps = BTreeMap::decode(&mut r)?;
        let followers = BTreeMap::decode(&mut r)?;
        let attention_plans = BTreeMap::decode(&mut r)?;
        let attentions = BTreeMap::decode(&mut r)?;
        let attention_styles = BTreeMap::decode(&mut r)?;
        let attention_members = BTreeMap::decode(&mut r)?;
        let ensembles = BTreeMap::decode(&mut r)?;
        let roles = BTreeMap::decode(&mut r)?;
        let puppets = BTreeMap::decode(&mut r)?;
        let drives = BTreeMap::decode(&mut r)?;
        let speech_pages = BTreeMap::decode(&mut r)?;
        let utterances = BTreeMap::decode(&mut r)?;
        let dialogues = BTreeMap::decode(&mut r)?;
        let pose_inputs = BTreeMap::decode(&mut r)?;
        let attachments = BTreeMap::decode(&mut r)?;
        let adaptations = BTreeMap::decode(&mut r)?;

        let legacy_tracks = BTreeMap::decode(&mut r)?;
        let body_room = ControlRoom::decode(&mut r)?;
        let attention_history = HeadingHistory::decode(&mut r)?;
        let attention_roster = GazeRoster::decode(&mut r)?;
        let pose_cache = BTreeMap::decode(&mut r)?;

        if r.remaining() != 0 {
            return Err("trailing bytes in pe-animation snapshot".into());
        }

        self.tick = tick;
        self.world_seed = world_seed;
        self.config = config;
        self.motion_banks = motion_banks;
        self.performers = performers;
        self.rigs = rigs;
        self.postures = postures;
        self.contact_indices = contact_indices;
        self.motion_pages = motion_pages;
        self.libraries = libraries;
        self.movers = movers;
        self.motion_details = motion_details;
        self.warps = warps;
        self.followers = followers;
        self.attention_plans = attention_plans;
        self.attentions = attentions;
        self.attention_styles = attention_styles;
        self.attention_members = attention_members;
        self.ensembles = ensembles;
        self.roles = roles;
        self.puppets = puppets;
        self.drives = drives;
        self.speech_pages = speech_pages;
        self.utterances = utterances;
        self.dialogues = dialogues;
        self.pose_inputs = pose_inputs;
        self.attachments = attachments;
        self.adaptations = adaptations;
        self.legacy_tracks = legacy_tracks;
        self.body_room = body_room;
        self.attention_history = attention_history;
        self.attention_roster = attention_roster;
        self.pose_cache = pose_cache;
        Ok(())
    }
}

// ============================================================================
// SimPlugin Implementation for AnimationPlugin
// ============================================================================

/// Shared activation rule used by both `SimPlugin` and `RenderPlugin`.
pub fn is_plugin_active(project: &Project) -> bool {
    project.game.plugin_configs.get(PLUGIN_ID).is_some_and(|v| {
        !matches!(v, Value::Bool(false))
            && v.get("enabled").and_then(Value::as_bool) != Some(false)
    })
}

impl SimPlugin for AnimationPlugin {
    fn id(&self) -> PluginId {
        PLUGIN_ID
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn is_active(&self, project: &Project) -> bool {
        is_plugin_active(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        AnimationConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            AnimationConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            AnimationConfig::from_value(ctx.config)?
        };
        let state = AnimationState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let anim = state
            .as_any_mut()
            .downcast_mut::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        anim.tick = ctx.tick;

        dialogue::update(
            ctx.tick,
            ctx.seed,
            &anim.utterances,
            &anim.speech_pages,
            &mut anim.dialogues,
        )?;
        physical::update_pre_physics(
            ctx.tick,
            ctx.dt,
            &mut anim.puppets,
            &mut anim.drives,
            &anim.rigs,
            &anim.postures,
            &anim.pose_cache,
            ctx.physics,
            ctx.poses,
        )?;
        matcher::update(
            ctx.tick,
            &anim.libraries,
            &anim.contact_indices,
            &anim.motion_pages,
            &mut anim.movers,
            &mut anim.motion_details,
            &mut anim.followers,
            &anim.adaptations,
            &anim.postures,
            &anim.rigs,
        )?;
        motion::update_performers(
            ctx.tick,
            ctx.dt,
            ctx.seed,
            &anim.motion_banks,
            &mut anim.performers,
            &mut anim.legacy_tracks,
        );
        Ok(())
    }

    fn animation(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let anim = state
            .as_any_mut()
            .downcast_mut::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        anim.tick = ctx.tick;

        bindings::update_inputs(
            ctx.tick,
            &anim.rigs,
            &mut anim.postures,
            &mut anim.roles,
            &mut anim.pose_inputs,
            &mut anim.attachments,
            &anim.pose_cache,
            ctx.physics,
            ctx.poses,
        )?;
        let gravity = ctx.physics.config().gravity;
        anim.body_room.update(
            ctx.tick,
            ctx.dt,
            gravity,
            &anim.rigs,
            &mut anim.postures,
            ctx.physics,
            &ctx.stage.terrain,
            ctx.poses,
            &mut anim.adaptations,
            &anim.movers,
            &anim.motion_details,
        )?;
        let driven_counts = physical::project_all(
            &anim.puppets,
            &mut anim.drives,
            &anim.rigs,
            &mut anim.postures,
            ctx.physics,
            ctx.poses,
        )?;
        bindings::publish_posture_poses(
            ctx.tick,
            &anim.rigs,
            &anim.postures,
            ctx.physics,
            ctx.poses,
            &mut anim.pose_cache,
        );
        attention::update(
            ctx.tick,
            ctx.seed,
            false,
            &mut anim.attention_plans,
            &mut anim.attentions,
            &anim.attention_styles,
            &anim.attention_members,
            &mut anim.attention_history,
            &mut anim.attention_roster,
            ctx.physics,
            ctx.poses,
            &mut anim.pose_cache,
        )?;
        bindings::apply_outputs(
            &anim.rigs,
            &anim.postures,
            &mut anim.pose_inputs,
            &driven_counts,
        )?;
        if anim.config.write_presentation {
            bindings::sync_presentation(&anim.rigs, &anim.postures, &anim.dialogues, ctx.poses);
        }
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let anim = state
            .as_any_mut()
            .downcast_mut::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        anim.tick = ctx.tick;

        attention::update(
            ctx.tick,
            ctx.seed,
            true,
            &mut anim.attention_plans,
            &mut anim.attentions,
            &anim.attention_styles,
            &anim.attention_members,
            &mut anim.attention_history,
            &mut anim.attention_roster,
            ctx.physics,
            ctx.poses,
            &mut anim.pose_cache,
        )?;
        bindings::capture(
            &anim.rigs,
            &anim.postures,
            &mut anim.pose_inputs,
            &anim.pose_cache,
            ctx.physics,
            ctx.poses,
        )?;
        physical::update_post_physics(
            ctx.tick,
            &mut anim.puppets,
            &mut anim.drives,
            ctx.physics,
            &ctx.stage.terrain,
            ctx.poses,
        )?;
        ensemble::update(
            ctx.tick,
            &mut anim.ensembles,
            &mut anim.roles,
            ctx.physics,
            ctx.poses,
        )?;
        matcher::warp(ctx.tick, &mut anim.warps, &anim.movers, ctx.physics, ctx.poses)?;
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let anim = state
            .as_any_mut()
            .downcast_mut::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        anim.shift(delta);
        Ok(())
    }

    fn pose_provider<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn PoseProvider> {
        state
            .as_any()
            .downcast_ref::<AnimationState>()
            .map(|s| s as &dyn PoseProvider)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<AnimationState>(),
            next.as_any_mut().downcast_mut::<AnimationState>(),
        ) else {
            return Ok(());
        };
        macro_rules! carry_map {
            ($field:ident) => {
                for id in &carry.entities {
                    if let Some(v) = old.$field.get(id) {
                        new.$field.insert(id.clone(), v.clone());
                    }
                }
            };
        }
        carry_map!(motion_banks);
        carry_map!(performers);
        carry_map!(rigs);
        carry_map!(postures);
        carry_map!(contact_indices);
        carry_map!(motion_pages);
        carry_map!(libraries);
        carry_map!(movers);
        carry_map!(motion_details);
        carry_map!(warps);
        carry_map!(followers);
        carry_map!(attentions);
        carry_map!(attention_styles);
        carry_map!(attention_members);
        carry_map!(ensembles);
        carry_map!(roles);
        carry_map!(puppets);
        carry_map!(drives);
        carry_map!(speech_pages);
        carry_map!(utterances);
        carry_map!(dialogues);
        carry_map!(pose_inputs);
        carry_map!(attachments);
        carry_map!(adaptations);
        carry_map!(legacy_tracks);
        carry_map!(pose_cache);
        for id in &carry.entities {
            if let Some(body) = old.body_room.actors.get(id) {
                new.body_room.actors.insert(id.clone(), body.clone());
            }
            for slot in 0..2 {
                if let Some(sample) = old.attention_history.records[slot].roots.get(id) {
                    new.attention_history.records[slot]
                        .roots
                        .insert(id.clone(), *sample);
                }
            }
            if let Some(gaze) = old.attention_roster.rows.get(id) {
                new.attention_roster.rows.insert(id.clone(), gaze.clone());
            }
        }
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let vec2 = json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let vec4 = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
        let accepted = json!({"type": "object", "required": ["accepted"], "properties": {"accepted": {"type": "boolean"}}});
        let accepted_code = json!({"type": "object", "required": ["accepted", "code"], "properties": {"accepted": {"type": "boolean"}, "code": {"type": "integer"}}});
        let actor_param = json!({"type": "object", "required": ["actor"], "properties": {"actor": {"type": "string"}}});

        macro_rules! comp_desc {
            ($ty:ty) => {
                ComponentSchemaDesc {
                    name: <$ty>::COMPONENT_NAME,
                    summary: <$ty>::COMPONENT_SUMMARY,
                    schema: <$ty>::component_schema(),
                }
            };
        }

        PluginScriptSchema {
            components: vec![
                comp_desc!(MotionBankComponent),
                comp_desc!(PerformerComponent),
                comp_desc!(RigComponent),
                comp_desc!(PostureComponent),
                comp_desc!(ContactIndexComponent),
                comp_desc!(MotionPageComponent),
                comp_desc!(LibraryComponent),
                comp_desc!(MoverComponent),
                comp_desc!(MotionDetailsComponent),
                comp_desc!(WarpComponent),
                comp_desc!(AttentionPlanComponent),
                comp_desc!(AttentionComponent),
                comp_desc!(AttentionStyleComponent),
                comp_desc!(AttentionMemberComponent),
                comp_desc!(FollowerComponent),
                comp_desc!(EnsembleComponent),
                comp_desc!(RoleComponent),
                comp_desc!(PuppetComponent),
                comp_desc!(DriveComponent),
                comp_desc!(SpeechPageComponent),
                comp_desc!(UtteranceComponent),
                comp_desc!(DialogueComponent),
                comp_desc!(PoseInputComponent),
                comp_desc!(AttachmentsComponent),
                comp_desc!(AdaptationComponent),
            ],
            methods: vec![
                // --- Legacy MotionBank / Performer ---
                ScriptMethodDesc::command(
                    "steer",
                    "Steer a Performer actor's locomotion velocity, facing, style, and holdFeet.",
                    json!({
                        "type": "object",
                        "required": ["actor"],
                        "properties": {
                            "actor": {"type": "string"},
                            "velocity": vec2,
                            "facing": vec2,
                            "style": {"type": "number", "minimum": 0, "maximum": 1},
                            "holdFeet": {"type": "integer", "minimum": 0, "maximum": 3}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "speak",
                    "Trigger a timed 8-viseme speech track on a Performer actor.",
                    json!({
                        "type": "object",
                        "required": ["actor", "speech"],
                        "properties": {
                            "actor": {"type": "string"},
                            "speech": {"type": "array", "items": vec4, "minItems": 8, "maxItems": 8},
                            "speechRate": {"type": "number", "minimum": 0.1, "maximum": 4}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "reset",
                    "Reset Performer, Posture, Mover, and Dialogue runtime state for an actor.",
                    actor_param.clone(),
                    accepted.clone(),
                ),
                ScriptMethodDesc::query(
                    "articulate",
                    "Evaluate 4-channel viseme mouth weights at a given time in seconds.",
                    json!({
                        "type": "object",
                        "required": ["seconds", "speech"],
                        "properties": {
                            "seconds": {"type": "number"},
                            "speech": {"type": "array", "items": vec4, "minItems": 8, "maxItems": 8}
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "mouth": vec4,
                            "active": {"type": "integer"},
                            "valid": {"type": "boolean"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "inspect",
                    "Inspect the latest solved locomotion, wrist, torso, and face channels of a Performer.",
                    actor_param.clone(),
                    json!({"type": "object"}),
                ),
                // --- Rig / Posture IK & Grip ---
                ScriptMethodDesc::command(
                    "reach",
                    "Assign or update an end-effector IK goal on a Posture chain slot.",
                    json!({
                        "type": "object",
                        "required": ["actor", "id", "slot"],
                        "properties": {
                            "actor": {"type": "string"},
                            "id": {"type": "integer", "minimum": 1, "maximum": 16777215},
                            "slot": {"type": "integer", "minimum": 0, "maximum": 127},
                            "space": {"type": "integer", "minimum": 0, "maximum": 3},
                            "relativeTo": {"type": ["string", "null"]},
                            "point": vec3,
                            "orientation": vec4,
                            "weight": {"type": "number", "minimum": 0, "maximum": 1},
                            "priority": {"type": "integer", "minimum": 0, "maximum": 255},
                            "tolerance": {"type": "number", "minimum": 0.0001, "maximum": 10},
                            "fadeTicks": {"type": "integer", "minimum": 0, "maximum": 600},
                            "releaseTicks": {"type": "integer", "minimum": 0, "maximum": 600}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "release",
                    "Fade out and release an active Posture IK goal by constraint id.",
                    json!({
                        "type": "object",
                        "required": ["actor", "id"],
                        "properties": {
                            "actor": {"type": "string"},
                            "id": {"type": "integer", "minimum": 1, "maximum": 16777215},
                            "fadeTicks": {"type": "integer", "minimum": 0, "maximum": 600}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "grip",
                    "Set finger and thumb curl weights on an active Posture IK goal.",
                    json!({
                        "type": "object",
                        "required": ["actor", "id"],
                        "properties": {
                            "actor": {"type": "string"},
                            "id": {"type": "integer", "minimum": 1, "maximum": 16777215},
                            "name": {"type": "integer"},
                            "fingers": vec4,
                            "thumb": {"type": "number", "minimum": 0, "maximum": 1}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::query(
                    "constraint",
                    "Inspect the active IK goal, error, and convergence state on a Posture slot.",
                    json!({
                        "type": "object",
                        "required": ["actor", "slot"],
                        "properties": {
                            "actor": {"type": "string"},
                            "slot": {"type": "integer", "minimum": 0, "maximum": 127}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "joint",
                    "Inspect base and solved local position/rotation of a single Rig joint.",
                    json!({
                        "type": "object",
                        "required": ["actor", "index"],
                        "properties": {
                            "actor": {"type": "string"},
                            "index": {"type": "integer", "minimum": 0, "maximum": 1023}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                // --- Motion Matching ---
                ScriptMethodDesc::command(
                    "intent",
                    "Write 6x vec4 motion-matching intent inputs on a Mover actor.",
                    json!({
                        "type": "object",
                        "required": ["actor", "input"],
                        "properties": {
                            "actor": {"type": "string"},
                            "input": {"type": "array", "items": vec4, "minItems": 6, "maxItems": 6}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::query(
                    "match",
                    "Run a read-only motion-matching search query for a Mover actor.",
                    actor_param.clone(),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "clocks",
                    "Batch-read clip clocks and contact masks for up to 32 Mover/Follower actors.",
                    json!({
                        "type": "object",
                        "required": ["actors"],
                        "properties": {
                            "actors": {"type": "array", "items": {"type": ["string", "null"]}, "maxItems": 32}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                // --- Attention / Gaze ---
                ScriptMethodDesc::query(
                    "gazeState",
                    "Inspect solved gaze filter state, target bearing, and marker observations.",
                    actor_param.clone(),
                    json!({"type": "object"}),
                ),
                // --- Ensemble / Role ---
                ScriptMethodDesc::command(
                    "enter",
                    "Preflight and start a synchronized multi-actor Ensemble sequence.",
                    json!({
                        "type": "object",
                        "required": ["group", "occurrence"],
                        "properties": {
                            "group": {"type": "string"},
                            "occurrence": {"type": "integer", "minimum": 1, "maximum": 16777215}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "interrupt",
                    "Begin smooth exit release for an active Ensemble occurrence.",
                    json!({
                        "type": "object",
                        "required": ["group", "occurrence"],
                        "properties": {
                            "group": {"type": "string"},
                            "occurrence": {"type": "integer", "minimum": 1, "maximum": 16777215}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "retime",
                    "Seek cursor or scale playback speed on an active Ensemble occurrence.",
                    json!({
                        "type": "object",
                        "required": ["group", "occurrence"],
                        "properties": {
                            "group": {"type": "string"},
                            "occurrence": {"type": "integer", "minimum": 1, "maximum": 16777215},
                            "tick": {"type": "number", "minimum": -1, "maximum": 86400},
                            "speed": {"type": "number", "minimum": 0, "maximum": 4}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::query(
                    "phase",
                    "Inspect playback status, cursor, phase, and raised markers of an Ensemble.",
                    json!({
                        "type": "object",
                        "required": ["group"],
                        "properties": {"group": {"type": "string"}}
                    }),
                    json!({"type": "object"}),
                ),
                // --- Physical Puppet / Drive ---
                ScriptMethodDesc::command(
                    "physical",
                    "Blend physical Drive limbs or full ragdoll with optional handoff impulse.",
                    json!({
                        "type": "object",
                        "required": ["actor", "mask"],
                        "properties": {
                            "actor": {"type": "string"},
                            "mask": {"type": "integer", "minimum": 0, "maximum": 4294967295u64},
                            "all": {"type": "boolean"},
                            "bodies": {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 255}},
                            "strength": {"type": "number", "minimum": 0, "maximum": 1},
                            "ticks": {"type": "integer", "minimum": 0, "maximum": 600},
                            "linear": vec3,
                            "angular": vec3
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "recover",
                    "Initiate floor-clearance check and recovery transition from full ragdoll.",
                    json!({
                        "type": "object",
                        "required": ["actor"],
                        "properties": {
                            "actor": {"type": "string"},
                            "ticks": {"type": "integer", "minimum": 2, "maximum": 600}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::query(
                    "physicalState",
                    "Inspect Puppet actuation mode, recovery clip, clearance status, and heading.",
                    actor_param.clone(),
                    json!({"type": "object"}),
                ),
                // --- Dialogue / Speech ---
                ScriptMethodDesc::command(
                    "line",
                    "Select an Utterance line, quality tier, and playback clock on a Dialogue actor.",
                    json!({
                        "type": "object",
                        "required": ["actor", "line"],
                        "properties": {
                            "actor": {"type": "string"},
                            "line": {"type": "string"},
                            "quality": {"type": "integer", "minimum": 1, "maximum": 3},
                            "allowed": {"type": "integer", "minimum": 0, "maximum": 7},
                            "source": {"type": "number", "minimum": 0, "maximum": 86400},
                            "speed": {"type": "number", "minimum": 0, "maximum": 4}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "transport",
                    "Seek, pause, or scale playback speed on a Dialogue actor.",
                    json!({
                        "type": "object",
                        "required": ["actor"],
                        "properties": {
                            "actor": {"type": "string"},
                            "source": {"type": "number", "minimum": -1, "maximum": 86400},
                            "speed": {"type": "number", "minimum": 0, "maximum": 4},
                            "pause": {"type": "boolean"}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "gaze",
                    "Set Dialogue face gaze aim vector and head tracking weight.",
                    json!({
                        "type": "object",
                        "required": ["actor", "aim"],
                        "properties": {
                            "actor": {"type": "string"},
                            "aim": vec3,
                            "headWeight": {"type": "number", "minimum": 0, "maximum": 1}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "expression",
                    "Set Dialogue mood vector and manual blink weight.",
                    json!({
                        "type": "object",
                        "required": ["actor", "mood"],
                        "properties": {
                            "actor": {"type": "string"},
                            "mood": vec4,
                            "blink": {"type": "number", "minimum": 0, "maximum": 1}
                        }
                    }),
                    accepted_code.clone(),
                ),
                ScriptMethodDesc::command(
                    "direct",
                    "Apply a timed fade override to one of the 4 Dialogue output channels.",
                    json!({
                        "type": "object",
                        "required": ["actor", "channel", "value"],
                        "properties": {
                            "actor": {"type": "string"},
                            "channel": {"type": "integer", "minimum": 0, "maximum": 3},
                            "value": vec4,
                            "mask": {"type": "integer", "minimum": 1, "maximum": 15},
                            "ticks": {"type": "integer", "minimum": 1, "maximum": 36000},
                            "fadeTicks": {"type": "integer", "minimum": 0, "maximum": 600}
                        }
                    }),
                    accepted_code,
                ),
                ScriptMethodDesc::query(
                    "face",
                    "Inspect active Dialogue quality, viseme mouth, expression, eyes, and gesture.",
                    actor_param.clone(),
                    json!({"type": "object"}),
                ),
                // --- Bindings / Bone Sampling / Presentation ---
                ScriptMethodDesc::query(
                    "sampleBone",
                    "Read current and previous world-space 4x4 joint matrices for an animated actor.",
                    json!({
                        "type": "object",
                        "required": ["actor", "node"],
                        "properties": {
                            "actor": {"type": "string"},
                            "node": {"type": "integer", "minimum": 0, "maximum": 1023},
                            "asset": {"type": "integer"},
                            "part": {"type": "integer"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "presentation",
                    "Read compact locomotion, posture, pose-input, and voice presentation summary.",
                    actor_param,
                    json!({"type": "object"}),
                ),
                // --- Generic Component Read/Write/Members Parity ---
                ScriptMethodDesc::query(
                    "readComponent",
                    "Read a character-animation component on an entity as JSON (or null).",
                    json!({
                        "type": "object",
                        "required": ["entity", "component"],
                        "properties": {
                            "entity": {"type": "string"},
                            "component": {"type": "string"}
                        }
                    }),
                    json!({}),
                ),
                ScriptMethodDesc::query(
                    "members",
                    "List sorted entity IDs carrying a specific character-animation component.",
                    json!({
                        "type": "object",
                        "required": ["component"],
                        "properties": {"component": {"type": "string"}}
                    }),
                    json!({"type": "array", "items": {"type": "string"}}),
                ),
                ScriptMethodDesc::command(
                    "writeComponent",
                    "Merge a JSON patch into a character-animation component on an entity.",
                    json!({
                        "type": "object",
                        "required": ["entity", "component", "patch"],
                        "properties": {
                            "entity": {"type": "string"},
                            "component": {"type": "string"},
                            "patch": {"type": "object"}
                        }
                    }),
                    accepted,
                ),
            ],
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let anim = state
            .as_any()
            .downcast_ref::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        match method {
            "articulate" => {
                let seconds = args.get("seconds").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let speech: [V4; 8] = match args.get("speech") {
                    Some(v) => world::parse_json_value(v)
                        .map_err(|e| format!("character-animation.articulate.speech: {e}"))?,
                    None => [[0.0; 4]; 8],
                };
                if !seconds.is_finite() {
                    return Err("character-animation.articulate.seconds must be finite".into());
                }
                let (mouth, active, valid) = speech::articulate(seconds, &speech);
                Ok(json!({
                    "mouth": mouth,
                    "active": active,
                    "valid": valid,
                }))
            }
            "inspect" => {
                let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
                if let Some(track) = anim.legacy_tracks.get(actor) {
                    Ok(track.to_inspect_json(true))
                } else {
                    Ok(PerformerTrack::default().to_inspect_json(false))
                }
            }
            "constraint" => Ok(anim.body_room.query_constraint(args)),
            "joint" => Ok(ControlRoom::query_joint(args, &anim.rigs, &anim.postures)),
            "match" => Ok(matcher::query_match(
                args,
                ctx.tick,
                &anim.libraries,
                &anim.contact_indices,
                &anim.motion_pages,
                &anim.movers,
                &anim.motion_details,
                &anim.adaptations,
                &anim.postures,
                &anim.rigs,
            )),
            "clocks" => Ok(matcher::query_clocks(args, &anim.movers, &anim.followers)),
            "gazeState" => Ok(anim.attention_roster.inspect(
                args,
                &anim.attentions,
                &anim.attention_members,
            )),
            "phase" => Ok(ensemble::query_phase(args, &anim.ensembles)),
            "physicalState" => Ok(physical::query_state(args, &anim.puppets)),
            "face" => Ok(dialogue::query_face(args, &anim.dialogues)),
            "sampleBone" => Ok(bindings::query_sample_bone(
                args,
                &anim.pose_cache,
                ctx.physics,
                ctx.poses,
            )),
            "presentation" => Ok(bindings::query_presentation(
                args,
                &anim.postures,
                &anim.pose_inputs,
                &anim.movers,
                &anim.dialogues,
            )),
            "readComponent" => {
                let entity = args
                    .get("entity")
                    .and_then(Value::as_str)
                    .ok_or("readComponent requires entity")?;
                let component = args
                    .get("component")
                    .and_then(Value::as_str)
                    .ok_or("readComponent requires component")?;
                anim.read_component_json(entity, component)
            }
            "members" => {
                let component = args
                    .get("component")
                    .and_then(Value::as_str)
                    .ok_or("members requires component")?;
                Ok(json!(anim.component_members(component)?))
            }
            _ => Err(format!("unknown animation query {PLUGIN_ID}.{method}")),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let anim = state
            .as_any_mut()
            .downcast_mut::<AnimationState>()
            .ok_or("invalid AnimationState")?;
        let tick = anim.tick.max(ctx.tick);
        match method {
            "steer" => {
                let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
                let Some(perf) = anim.performers.get_mut(actor) else {
                    return Ok(json!({"accepted": false}));
                };
                if perf.bank.as_deref().is_none_or(str::is_empty) {
                    return Ok(json!({"accepted": false}));
                }
                if let Some(v) = args.get("velocity") {
                    let vel: V2 = world::parse_json_value(v)
                        .map_err(|e| format!("character-animation.steer.velocity: {e}"))?;
                    if !vel.iter().all(|x| x.is_finite() && x.abs() <= 48.0) {
                        return Err("character-animation.steer.velocity out of [-48, 48]".into());
                    }
                    perf.velocity = vel;
                } else {
                    perf.velocity = [0.0, 0.0];
                }
                if let Some(v) = args.get("facing") {
                    let fac: V2 = world::parse_json_value(v)
                        .map_err(|e| format!("character-animation.steer.facing: {e}"))?;
                    if !fac.iter().all(|x| x.is_finite() && x.abs() <= 1.0) {
                        return Err("character-animation.steer.facing out of [-1, 1]".into());
                    }
                    perf.facing = fac;
                } else {
                    perf.facing = [0.0, 1.0];
                }
                let style = args.get("style").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                if !style.is_finite() || !(0.0..=1.0).contains(&style) {
                    return Err("character-animation.steer.style must be in [0, 1]".into());
                }
                perf.style = style;
                let hold = args.get("holdFeet").and_then(Value::as_u64).unwrap_or(0) as u32;
                if hold > 3 {
                    return Err("character-animation.steer.holdFeet must be in 0..=3".into());
                }
                perf.hold_feet = hold;
                Ok(json!({"accepted": true}))
            }
            "speak" => {
                let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
                let Some(perf) = anim.performers.get_mut(actor) else {
                    return Ok(json!({"accepted": false}));
                };
                if perf.bank.as_deref().is_none_or(str::is_empty) {
                    return Ok(json!({"accepted": false}));
                }
                let track: [V4; 8] = match args.get("speech") {
                    Some(v) => world::parse_json_value(v)
                        .map_err(|e| format!("character-animation.speak.speech: {e}"))?,
                    None => [[0.0; 4]; 8],
                };
                let rate = args
                    .get("speechRate")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32;
                if !rate.is_finite() || !(0.1..=4.0).contains(&rate) {
                    return Err("character-animation.speak.speechRate must be in [0.1, 4]".into());
                }
                let valid = speech::articulate(0.0, &track).2;
                if valid {
                    perf.speech = track;
                    perf.speech_rate = rate;
                    perf.speech_tick = tick;
                }
                Ok(json!({"accepted": valid}))
            }
            "reset" => {
                let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
                let mut exists = false;
                if anim
                    .performers
                    .get(actor)
                    .and_then(|p| p.bank.as_deref())
                    .is_some_and(|b| !b.is_empty())
                {
                    anim.legacy_tracks.remove(actor);
                    exists = true;
                }
                exists |= anim.body_room.reset(actor, &anim.postures);
                if let Some(m) = anim.movers.get_mut(actor)
                    && m.library.as_deref().is_some_and(|l| !l.is_empty())
                {
                    m.state = [[0.0; 4]; 6];
                    exists = true;
                }
                if let Some(d) = anim.dialogues.get_mut(actor)
                    && d.requested != 0
                {
                    d.source = 0.0;
                    d.start = tick;
                    d.overrides = [[0.0; 4]; 4];
                    d.source_tick = 0;
                    exists = true;
                }
                Ok(json!({"accepted": exists}))
            }
            "reach" | "release" | "grip" => anim.body_room.handle_command(
                method,
                args,
                tick,
                &anim.rigs,
                &anim.postures,
                ctx.physics,
                ctx.poses,
            ),
            "intent" => matcher::handle_intent(args, &mut anim.movers),
            "enter" | "interrupt" | "retime" => ensemble::handle_command(
                method,
                args,
                tick,
                &mut anim.ensembles,
                &anim.roles,
                ctx.physics,
                ctx.poses,
            ),
            "physical" | "recover" => physical::handle_command(
                method,
                args,
                tick,
                &mut anim.puppets,
                &mut anim.drives,
                ctx.physics,
                ctx.poses,
            ),
            "line" | "transport" | "gaze" | "expression" | "direct" => dialogue::handle_command(
                method,
                args,
                tick,
                &anim.utterances,
                &mut anim.dialogues,
            ),
            "writeComponent" => {
                let entity = args
                    .get("entity")
                    .and_then(Value::as_str)
                    .ok_or("writeComponent requires entity")?;
                let component = args
                    .get("component")
                    .and_then(Value::as_str)
                    .ok_or("writeComponent requires component")?;
                let patch = args.get("patch").ok_or("writeComponent requires patch")?;
                anim.patch_component_json(entity, component, patch)?;
                Ok(json!({"accepted": true}))
            }
            _ => Err(format!("unknown animation command {PLUGIN_ID}.{method}")),
        }
    }
}
