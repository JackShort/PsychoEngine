//! Pull-on-demand read-only world bridge for Psychoscript SDK invocations.
//! Shares the scoped thread-local frozen snapshot guard in `sdk::scene` so
//! scripts pull only the actors, components, queries and hierarchy nodes they
//! actually inspect, converting hot Rust structs straight into `HostCtx` values.
use super::*;
use crate::geometry::PointIndex;
use crate::physics::Pose;
use psychoscript::{Args, HostCtx, HostFunction, HostItemsHooks, Val};
use std::sync::Arc;

pub(crate) const MAX_VISITS: u32 = u32::MAX / 2;
const MAX_QUERY_INPUT: usize = usize::MAX / 2;
const MAX_AGGREGATES: usize = usize::MAX / 2;
const MAX_COLUMNS: usize = usize::MAX / 2;

/// The names on `Object.prototype` that an actor can have.
const EVERY_OBJECT_HAS: [&str; 7] = [
    "constructor", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "toString", "valueOf",
];

#[derive(Clone)]
pub(super) enum ActorMode {
    Full,
    Projected(ActorView),
    Behavior,
}

/// The actors a script can see, in the order of their names. All calls of a
/// tick share one list, because they all read the state from before the tick.
#[derive(Clone, Default)]
pub(super) struct Visible(Arc<[String]>);

impl Visible {
    pub fn new(ids: Vec<String>) -> Self {
        debug_assert!(ids.is_sorted());
        Self(ids.into())
    }
    pub fn contains(&self, id: &str) -> bool {
        self.0.binary_search_by(|v| v.as_str().cmp(id)).is_ok()
    }
}
impl std::ops::Deref for Visible {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.0
    }
}

/// Where the visible actors are. Nobody moves while the scripts of a tick run, so all their
/// queries can share this. The first one goes without, since it would cost it more than it saves.
#[derive(Default)]
pub(super) struct Places {
    of: Option<Visible>,
    /// Empty if somebody is nowhere. Then queries go through all actors.
    index: Option<Arc<PointIndex>>,
}
impl Places {
    fn prepare(scene: &scene::Scene) -> Option<Arc<PointIndex>> {
        let visible = &scene.world.visible;
        let mut places = scene.places.lock().unwrap_or_else(|e| e.into_inner());
        if !places.of.as_ref().is_some_and(|of| Arc::ptr_eq(&of.0, &visible.0)) {
            *places = Self { of: Some(visible.clone()), index: None };
        } else if places.index.is_none() {
            let index = PointIndex::new(visible.iter().map(|id| actor_translation(scene, id)));
            places.index = Some(Arc::new(index.unwrap_or_default()));
        }
        places.index.clone()
    }
    /// The actors in a box in ascending order, if that is known without asking all of them.
    fn within(index: &PointIndex, min: [f64; 3], max: [f64; 3]) -> Option<Vec<usize>> {
        let mut found = Vec::new();
        let stats = index.visit(min, max, |i, _| found.push(i));
        found.sort_unstable();
        (stats.indexed > 0).then_some(found)
    }
}

pub(super) struct WorldScope {
    pub active: bool,
    pub is_world: bool,
    pub scene_graph: bool,
    pub mode: ActorMode,
    pub readable: Set<String>,
    pub visible: Visible,
    pub visits: u32,
    pub matched: u32,
    pub read_bytes: usize,
    pub byte_budget: usize,
    pub busy: bool,
    pub fault: Option<String>,
    pub slots: Slots,
}
/// The free actors of all pools, for the calls of one module.
#[derive(Default)]
pub(super) struct Slots {
    pub module: String,
    pub free: Arc<Map<String, Vec<Handle>>>,
    pub taken: Taken,
}
/// What a call got to know of the free actors.
#[derive(Default)]
pub(super) struct Taken {
    /// How many it got from each pool, from the front.
    pub count: Map<String, usize>,
    /// It read the whole list, which depends on the calls before it.
    pub listed: bool,
}
impl Slots {
    /// The free actors of a pool that the module may use, without those that the call has got.
    fn left(&self, spawn: &Set<String>, pool: &str) -> &[Handle] {
        let all = self.free.get(pool).filter(|_| spawn.contains(pool)).map_or(&[][..], Vec::as_slice);
        &all[self.taken.count.get(pool).map_or(0, |n| *n)..]
    }
}

impl Default for WorldScope {
    fn default() -> Self {
        Self {
            active: false,
            is_world: false,
            scene_graph: false,
            mode: ActorMode::Behavior,
            readable: Set::new(),
            visible: Visible::default(),
            visits: 0,
            matched: 0,
            read_bytes: 0,
            byte_budget: 0,
            busy: false,
            fault: None,
            slots: Slots::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct ReadReport {
    pub read_bytes: usize,
    pub taken: Taken,
}

fn set<'a>(cx: &mut HostCtx<'a>, obj: Val<'a>, key: &str, val: Val<'a>) -> Result<()> {
    cx.set(obj, key, val).map_err(|e| cx.format_val(e))
}

#[inline]
fn vec3_val<'a>(cx: &mut HostCtx<'a>, v: [f32; 3]) -> Val<'a> {
    let items = [
        Val::num(f64::from(v[0])),
        Val::num(f64::from(v[1])),
        Val::num(f64::from(v[2])),
    ];
    cx.array(&items)
}

#[inline]
fn quat_val<'a>(cx: &mut HostCtx<'a>, v: [f32; 4]) -> Val<'a> {
    let items = [
        Val::num(f64::from(v[0])),
        Val::num(f64::from(v[1])),
        Val::num(f64::from(v[2])),
        Val::num(f64::from(v[3])),
    ];
    cx.array(&items)
}

fn handle_val<'a>(cx: &mut HostCtx<'a>, h: &Handle) -> Result<Val<'a>> {
    let o = cx.object_with_capacity(3);
    let world = cx.string(&h.world);
    let id = cx.string(&h.id);
    set(cx, o, "world", world)?;
    set(cx, o, "id", id)?;
    set(cx, o, "generation", Val::num(f64::from(h.generation)))?;
    Ok(o)
}

fn str_array_val<'a>(cx: &mut HostCtx<'a>, items: &[String]) -> Result<Val<'a>> {
    if items.len() <= 8 {
        let mut stack = [Val::undefined(); 8];
        for (dst, s) in stack.iter_mut().zip(items) {
            *dst = cx.string(s);
        }
        Ok(cx.array(&stack[..items.len()]))
    } else {
        let arr = cx.array_with_capacity(items.len());
        for s in items {
            let v = cx.string(s);
            cx.array_push(arr, v).map_err(|e| cx.format_val(e))?;
        }
        Ok(arr)
    }
}

fn transform_struct_val<'a>(cx: &mut HostCtx<'a>, t: &crate::Transform) -> Result<Val<'a>> {
    let o = cx.object_with_capacity(3);
    let tr = vec3_val(cx, t.translation);
    let rot = quat_val(cx, t.rotation);
    let sc = vec3_val(cx, t.scale);
    set(cx, o, "translation", tr)?;
    set(cx, o, "rotation", rot)?;
    set(cx, o, "scale", sc)?;
    Ok(o)
}

fn opt_str_val<'a>(cx: &mut HostCtx<'a>, s: Option<&str>) -> Val<'a> {
    match s {
        Some(text) => cx.string(text),
        None => Val::null(),
    }
}

fn json_val<'a>(cx: &mut HostCtx<'a>, v: &Value) -> Result<Val<'a>> {
    crate::rules::component(cx, v, 0)
}

fn actor_translation(scene: &scene::Scene, id: &str) -> [f32; 3] {
    if let Some(body) = scene.physics.pose(id) {
        body.translation
    } else if let Some(pose) = scene.poses.get(id) {
        pose.translation
    } else {
        [0.; 3]
    }
}

fn actor_rotation(scene: &scene::Scene, id: &str) -> [f32; 4] {
    if let Some(body) = scene.physics.pose(id) {
        body.rotation
    } else if let Some(pose) = scene.poses.get(id) {
        pose.rotation
    } else {
        [0., 0., 0., 1.]
    }
}

fn decorated_animation_json(scene: &scene::Scene, id: &str, pose: &Presentation) -> Result<Value> {
    let mut anim = json!({});
    if let Some(a) = &pose.animation {
        anim["animation"] = json!(a);
    }
    scene
        .stage
        .timelines
        .decorate(id, &mut anim, scene.previous_poses().get(id), pose)?;
    Ok(anim)
}

pub(super) fn actor_markers(
    stage: &Stage,
    poses: &Map<String, Presentation>,
    previous: &crate::Patched<Presentation>,
    id: &str,
) -> Result<Value> {
    if !stage.timelines.has_actor(id) {
        return Ok(Value::Array(Vec::new()));
    }
    let Some(pose) = poses.get(id) else {
        return Ok(Value::Array(Vec::new()));
    };
    let mut tmp = json!({});
    if let Some(a) = &pose.animation {
        tmp["animation"] = json!(a);
    }
    stage.timelines.decorate(id, &mut tmp, previous.get(id), pose)?;
    Ok(tmp
        .get("markers")
        .filter(|v| v.is_array())
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new())))
}

fn write_body_fields<'a>(
    cx: &mut HostCtx<'a>,
    obj: Val<'a>,
    scene: &scene::Scene,
    id: &str,
    body: &Pose,
    include_world_pos_nav: bool,
) -> Result<()> {
    let vel = vec3_val(cx, body.velocity);
    let ang = vec3_val(cx, body.angular_velocity);
    let support = opt_str_val(cx, body.support.as_deref());
    let frame = opt_str_val(cx, body.frame.as_deref());
    set(cx, obj, "velocity", vel)?;
    set(cx, obj, "angularVelocity", ang)?;
    set(cx, obj, "enabled", Val::bool(body.enabled))?;
    set(cx, obj, "sleeping", Val::bool(body.sleeping))?;
    set(cx, obj, "grounded", Val::bool(body.grounded))?;
    set(cx, obj, "support", support)?;
    if body.frame.is_some() {
        set(cx, obj, "frame", frame)?;
    }
    if let Some(mv) = &body.movement {
        let v = json_val(cx, &json!(mv))?;
        set(cx, obj, "movement", v)?;
    }
    if !body.wheels.is_empty() {
        let v = json_val(cx, &json!(&body.wheels))?;
        set(cx, obj, "wheels", v)?;
    }
    if let Some(def) = scene.physics.body(id) {
        set(cx, obj, "mass", Val::num(f64::from(def.mass)))?;
        if let Some(inertia) = scene.physics.principal_inertia(id) {
            let v = vec3_val(cx, inertia);
            set(cx, obj, "inertia", v)?;
        }
        if let Some(ori) = scene.physics.principal_orientation(id) {
            let v = quat_val(cx, ori);
            set(cx, obj, "inertiaOrientation", v)?;
        }
        let com = vec3_val(cx, def.center_of_mass);
        set(cx, obj, "centerOfMass", com)?;
        if include_world_pos_nav
            && let Some(wcom) = scene.physics.center_of_mass(id)
        {
            let v = vec3_val(cx, wcom);
            set(cx, obj, "worldCenterOfMass", v)?;
        }
        set(cx, obj, "autoInertia", Val::bool(def.inertia.is_none()))?;
    }
    if include_world_pos_nav
        && let Some(nav) = scene.route_report(id)
    {
        let v = json_val(cx, &nav)?;
        set(cx, obj, "navigation", v)?;
    }
    Ok(())
}

fn write_scene_graph_fields<'a>(
    cx: &mut HostCtx<'a>,
    obj: Val<'a>,
    scene: &scene::Scene,
    id: &str,
    include_local: bool,
) -> Result<()> {
    let name = scene
        .stage
        .hierarchy
        .name(id)
        .unwrap_or(id);
    let name_v = cx.string(name);
    set(cx, obj, "name", name_v)?;
    let parent = scene
        .stage
        .hierarchy
        .parent(id)
        .filter(|pid| scene.members.contains_key(*pid))
        .map(String::as_str);
    let parent_v = opt_str_val(cx, parent);
    set(cx, obj, "parent", parent_v)?;
    let kids: Vec<String> = scene
        .stage
        .hierarchy
        .children(id)
        .filter(|k| scene.members.contains_key(*k))
        .cloned()
        .collect();
    let kids_v = str_array_val(cx, &kids)?;
    set(cx, obj, "children", kids_v)?;
    if include_local && let Some(local) = scene.locals.get(id) {
        let local_v = transform_struct_val(cx, local)?;
        set(cx, obj, "local", local_v)?;
    }
    Ok(())
}

fn component_val<'a>(
    cx: &mut HostCtx<'a>,
    scene: &scene::Scene,
    id: &str,
    key: &str,
) -> Result<Val<'a>> {
    let scope = &scene.world;
    if !scope.readable.contains(key) {
        return Ok(Val::null());
    }
    let Some(pose) = scene.poses.get(id) else {
        return Ok(Val::null());
    };
    let Some(member) = scene.members.get(id) else {
        return Ok(Val::null());
    };
    match key {
        "Transform" => {
            let local = if scope.scene_graph {
                scene.locals.get(id)
            } else {
                None
            };
            let o = cx.object_with_capacity(if local.is_some() { 4 } else { 3 });
            let tr = vec3_val(cx, actor_translation(scene, id));
            let rot = quat_val(cx, actor_rotation(scene, id));
            let sc = vec3_val(cx, pose.scale);
            set(cx, o, "translation", tr)?;
            set(cx, o, "rotation", rot)?;
            set(cx, o, "scale", sc)?;
            if let Some(l) = local {
                let lv = transform_struct_val(cx, l)?;
                set(cx, o, "local", lv)?;
            }
            Ok(o)
        }
        "Visual" => {
            let o = cx.object_with_capacity(6);
            let clip = opt_str_val(cx, pose.clip.as_deref());
            let tint = vec3_val(cx, pose.tint);
            set(cx, o, "clip", clip)?;
            set(cx, o, "seconds", Val::num(f64::from(pose.seconds)))?;
            set(cx, o, "tint", tint)?;
            set(cx, o, "visible", Val::bool(pose.visible))?;
            set(cx, o, "emission", Val::num(f64::from(pose.emission)))?;
            set(cx, o, "opacity", Val::num(f64::from(pose.opacity)))?;
            if pose.sort_offset != 0. {
                set(cx, o, "sortOffset", Val::num(f64::from(pose.sort_offset)))?;
            }
            if let Some(v) = pose.roughness {
                set(cx, o, "roughness", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.metallic {
                set(cx, o, "metallic", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.wetness {
                set(cx, o, "wetness", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.wetness_direct {
                set(cx, o, "wetnessDirect", Val::bool(v))?;
            }
            if let Some(v) = pose.layer_blend {
                set(cx, o, "layerBlend", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.layer_blend_offset {
                set(cx, o, "layerBlendOffset", Val::num(f64::from(v)))?;
            }
            if !pose.materials.is_empty() {
                let v = json_val(cx, &json!(pose.materials))?;
                set(cx, o, "materials", v)?;
            }
            Ok(o)
        }
        "Driver" => {
            let o = cx.object_with_capacity(1);
            let data = scene
                .stage
                .actors
                .get(id)
                .map(|d| json_val(cx, &d.data))
                .transpose()?
                .unwrap_or_else(Val::null);
            set(cx, o, "data", data)?;
            Ok(o)
        }
        "Light" => match &pose.light {
            Some(l) => json_val(cx, &json!(l)),
            None => Ok(Val::null()),
        },
        "Emitter" => match &pose.emitter {
            Some(e) => json_val(cx, &json!(e)),
            None => Ok(Val::null()),
        },
        "Body" => {
            if scene.physics.body(id).is_none() {
                return Ok(Val::null());
            }
            let Some(body) = scene.physics.pose(id) else {
                return Ok(Val::null());
            };
            let include_world_pos_nav = scope.is_world || scope.readable.contains("Transform");
            let o = cx.object_with_capacity(14);
            write_body_fields(cx, o, scene, id, body, include_world_pos_nav)?;
            Ok(o)
        }
        "Animation" => {
            if pose.animation.is_none() && !scene.stage.timelines.has_actor(id) {
                return Ok(cx.object());
            }
            let anim = decorated_animation_json(scene, id, pose)?;
            let o = cx.object_with_capacity(3);
            for k in ["animation", "markers", "rootDelta"] {
                if let Some(v) = anim.get(k) {
                    let jv = json_val(cx, v)?;
                    set(cx, o, k, jv)?;
                }
            }
            Ok(o)
        }
        _ => match member.components.get(key) {
            Some(v) => json_val(cx, v),
            None => Ok(Val::null()),
        },
    }
}

fn actor_val<'a>(cx: &mut HostCtx<'a>, scene: &scene::Scene, id: &str) -> Result<Val<'a>> {
    let scope = &scene.world;
    let Some(pose) = scene.poses.get(id) else {
        return Ok(Val::undefined());
    };
    let Some(member) = scene.members.get(id) else {
        return Ok(Val::undefined());
    };
    scene.stage.plan.as_ref().ok_or("missing SDK plan for world view")?;
    let tags = scene.stage.actors.tags(id);
    let layer = scene.physics.body(id).map_or(0, |b| b.layer);

    match &scope.mode {
        ActorMode::Full => {
            let has_body = scene.physics.pose(id).is_some();
            let o = cx.object_with_capacity(if has_body { 28 } else { 14 });
            let tr = vec3_val(cx, actor_translation(scene, id));
            let rot = quat_val(cx, actor_rotation(scene, id));
            let sc = vec3_val(cx, pose.scale);
            let clip = opt_str_val(cx, pose.clip.as_deref());
            let tint = vec3_val(cx, pose.tint);
            set(cx, o, "translation", tr)?;
            set(cx, o, "rotation", rot)?;
            set(cx, o, "scale", sc)?;
            set(cx, o, "visible", Val::bool(pose.visible))?;
            set(cx, o, "clip", clip)?;
            set(cx, o, "seconds", Val::num(f64::from(pose.seconds)))?;
            set(cx, o, "tint", tint)?;
            set(cx, o, "emission", Val::num(f64::from(pose.emission)))?;
            set(cx, o, "opacity", Val::num(f64::from(pose.opacity)))?;
            if pose.sort_offset != 0. {
                set(cx, o, "sortOffset", Val::num(f64::from(pose.sort_offset)))?;
            }
            if let Some(v) = pose.roughness {
                set(cx, o, "roughness", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.metallic {
                set(cx, o, "metallic", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.wetness {
                set(cx, o, "wetness", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.wetness_direct {
                set(cx, o, "wetnessDirect", Val::bool(v))?;
            }
            if let Some(v) = pose.layer_blend {
                set(cx, o, "layerBlend", Val::num(f64::from(v)))?;
            }
            if let Some(v) = pose.layer_blend_offset {
                set(cx, o, "layerBlendOffset", Val::num(f64::from(v)))?;
            }
            if !pose.materials.is_empty() {
                let v = json_val(cx, &json!(pose.materials))?;
                set(cx, o, "materials", v)?;
            }
            if let Some(l) = &pose.light {
                let v = json_val(cx, &json!(l))?;
                set(cx, o, "light", v)?;
            }
            if let Some(e) = &pose.emitter {
                let v = json_val(cx, &json!(e))?;
                set(cx, o, "emitter", v)?;
            }
            if pose.animation.is_some() || scene.stage.timelines.has_actor(id) {
                let anim = decorated_animation_json(scene, id, pose)?;
                if let Some(map) = anim.as_object() {
                    for (k, v) in map {
                        let jv = json_val(cx, v)?;
                        set(cx, o, k, jv)?;
                    }
                }
            }
            if let Some(body) = scene.physics.pose(id) {
                write_body_fields(cx, o, scene, id, body, true)?;
            } else if let Some(nav) = scene.route_report(id) {
                let v = json_val(cx, &nav)?;
                set(cx, o, "navigation", v)?;
            }
            if let Some(spec) = scene.stage.actors.get(id) {
                let data = json_val(cx, &spec.data)?;
                set(cx, o, "data", data)?;
            }
            let h = handle_val(cx, &member.handle)?;
            let tv = str_array_val(cx, tags)?;
            set(cx, o, "handle", h)?;
            set(cx, o, "tags", tv)?;
            set(cx, o, "layer", Val::num(f64::from(layer)))?;
            if scope.scene_graph {
                write_scene_graph_fields(cx, o, scene, id, true)?;
            }
            Ok(o)
        }
        ActorMode::Projected(view) => {
            let extra_sg = scope.scene_graph && view.pose_only();
            let o = cx.object_with_capacity(8);
            let h = handle_val(cx, &member.handle)?;
            let tv = str_array_val(cx, tags)?;
            set(cx, o, "handle", h)?;
            set(cx, o, "tags", tv)?;
            set(cx, o, "layer", Val::num(f64::from(layer)))?;
            if extra_sg {
                write_scene_graph_fields(cx, o, scene, id, true)?;
            }
            if let ActorView::Fields(proj) = view {
                let mut anim_cache: Option<Value> = None;
                let mut wrote_translation = false;
                for field in &proj.fields {
                    match field.as_str() {
                        "translation" => {
                            let v = vec3_val(cx, actor_translation(scene, id));
                            set(cx, o, "translation", v)?;
                            wrote_translation = true;
                        }
                        "rotation" => {
                            let v = quat_val(cx, actor_rotation(scene, id));
                            set(cx, o, "rotation", v)?;
                        }
                        "scale" => {
                            let v = vec3_val(cx, pose.scale);
                            set(cx, o, "scale", v)?;
                        }
                        "visible" => set(cx, o, "visible", Val::bool(pose.visible))?,
                        "clip" => {
                            let v = opt_str_val(cx, pose.clip.as_deref());
                            set(cx, o, "clip", v)?;
                        }
                        "seconds" => set(cx, o, "seconds", Val::num(f64::from(pose.seconds)))?,
                        "sectionMask" => {
                            if pose.section_mask != u32::MAX {
                                set(cx, o, "sectionMask", Val::num(f64::from(pose.section_mask)))?;
                            }
                        }
                        "tint" => {
                            let v = vec3_val(cx, pose.tint);
                            set(cx, o, "tint", v)?;
                        }
                        "emission" => set(cx, o, "emission", Val::num(f64::from(pose.emission)))?,
                        "opacity" => set(cx, o, "opacity", Val::num(f64::from(pose.opacity)))?,
                        "sortOffset" => set(cx, o, "sortOffset", Val::num(f64::from(pose.sort_offset)))?,
                        "roughness" => {
                            if let Some(v) = pose.roughness {
                                set(cx, o, "roughness", Val::num(f64::from(v)))?;
                            }
                        }
                        "metallic" => {
                            if let Some(v) = pose.metallic {
                                set(cx, o, "metallic", Val::num(f64::from(v)))?;
                            }
                        }
                        "wetness" => {
                            if let Some(v) = pose.wetness {
                                set(cx, o, "wetness", Val::num(f64::from(v)))?;
                            }
                        }
                        "wetnessDirect" => {
                            if let Some(v) = pose.wetness_direct {
                                set(cx, o, "wetnessDirect", Val::bool(v))?;
                            }
                        }
                        "layerBlend" => {
                            if let Some(v) = pose.layer_blend {
                                set(cx, o, "layerBlend", Val::num(f64::from(v)))?;
                            }
                        }
                        "layerBlendOffset" => {
                            if let Some(v) = pose.layer_blend_offset {
                                set(cx, o, "layerBlendOffset", Val::num(f64::from(v)))?;
                            }
                        }
                        "materials" => {
                            if !pose.materials.is_empty() {
                                let v = json_val(cx, &json!(pose.materials))?;
                                set(cx, o, "materials", v)?;
                            }
                        }
                        "data" => {
                            if let Some(spec) = scene.stage.actors.get(id) {
                                let v = json_val(cx, &spec.data)?;
                                set(cx, o, "data", v)?;
                            }
                        }
                        "light" => {
                            if let Some(l) = &pose.light {
                                let v = json_val(cx, &json!(l))?;
                                set(cx, o, "light", v)?;
                            }
                        }
                        "emitter" => {
                            if let Some(e) = &pose.emitter {
                                let v = json_val(cx, &json!(e))?;
                                set(cx, o, "emitter", v)?;
                            }
                        }
                        "navigation" => {
                            if let Some(nav) = scene.route_report(id) {
                                let v = json_val(cx, &nav)?;
                                set(cx, o, "navigation", v)?;
                            }
                        }
                        "velocity" | "angularVelocity" | "enabled" | "sleeping" | "grounded"
                        | "support" | "frame" | "movement" | "wheels" | "mass" | "inertia"
                        | "inertiaOrientation" | "centerOfMass" | "worldCenterOfMass"
                        | "autoInertia" => {
                            if let Some(body) = scene.physics.pose(id) {
                                write_single_body_field(cx, o, scene, id, body, field)?;
                            }
                        }
                        "animation" | "clipDuration" | "clipTime" | "clipEnded" | "markers"
                        | "rootDelta" => {
                            if anim_cache.is_none()
                                && (pose.animation.is_some() || scene.stage.timelines.has_actor(id))
                            {
                                anim_cache = Some(decorated_animation_json(scene, id, pose)?);
                            }
                            if let Some(v) = anim_cache.as_ref().and_then(|a| a.get(field)) {
                                let jv = json_val(cx, v)?;
                                set(cx, o, field, jv)?;
                            }
                        }
                        _ => {}
                    }
                }
                if !wrote_translation && proj.components.contains("Transform") {
                    let v = vec3_val(cx, actor_translation(scene, id));
                    set(cx, o, "translation", v)?;
                }
            }
            Ok(o)
        }
        ActorMode::Behavior => {
            let o = cx.object_with_capacity(8);
            let h = handle_val(cx, &member.handle)?;
            let tv = str_array_val(cx, tags)?;
            set(cx, o, "handle", h)?;
            set(cx, o, "tags", tv)?;
            set(cx, o, "layer", Val::num(f64::from(layer)))?;
            if scope.scene_graph {
                write_scene_graph_fields(cx, o, scene, id, false)?;
            }
            if scope.readable.contains("Transform") {
                let v = vec3_val(cx, actor_translation(scene, id));
                set(cx, o, "translation", v)?;
                if scope.scene_graph && let Some(l) = scene.locals.get(id) {
                    let lv = transform_struct_val(cx, l)?;
                    set(cx, o, "local", lv)?;
                }
            }
            let comps = cx.object_with_capacity(scope.readable.len());
            for key in &scope.readable {
                if has_component(scene, id, key) {
                    let cv = component_val(cx, scene, id, key)?;
                    set(cx, comps, key, cv)?;
                }
            }
            set(cx, o, "components", comps)?;
            Ok(o)
        }
    }
}

fn write_single_body_field<'a>(
    cx: &mut HostCtx<'a>,
    obj: Val<'a>,
    scene: &scene::Scene,
    id: &str,
    body: &Pose,
    field: &str,
) -> Result<()> {
    match field {
        "velocity" => {
            let v = vec3_val(cx, body.velocity);
            set(cx, obj, "velocity", v)?;
        }
        "angularVelocity" => {
            let v = vec3_val(cx, body.angular_velocity);
            set(cx, obj, "angularVelocity", v)?;
        }
        "enabled" => set(cx, obj, "enabled", Val::bool(body.enabled))?,
        "sleeping" => set(cx, obj, "sleeping", Val::bool(body.sleeping))?,
        "grounded" => set(cx, obj, "grounded", Val::bool(body.grounded))?,
        "support" => {
            let v = opt_str_val(cx, body.support.as_deref());
            set(cx, obj, "support", v)?;
        }
        "frame" => {
            let v = opt_str_val(cx, body.frame.as_deref());
            set(cx, obj, "frame", v)?;
        }
        "movement" => {
            if let Some(mv) = &body.movement {
                let v = json_val(cx, &json!(mv))?;
                set(cx, obj, "movement", v)?;
            }
        }
        "wheels" => {
            if !body.wheels.is_empty() {
                let v = json_val(cx, &json!(&body.wheels))?;
                set(cx, obj, "wheels", v)?;
            }
        }
        "mass" => {
            if let Some(def) = scene.physics.body(id) {
                set(cx, obj, "mass", Val::num(f64::from(def.mass)))?;
            }
        }
        "inertia" => {
            if let Some(inertia) = scene.physics.principal_inertia(id) {
                let v = vec3_val(cx, inertia);
                set(cx, obj, "inertia", v)?;
            }
        }
        "inertiaOrientation" => {
            if let Some(ori) = scene.physics.principal_orientation(id) {
                let v = quat_val(cx, ori);
                set(cx, obj, "inertiaOrientation", v)?;
            }
        }
        "centerOfMass" => {
            if let Some(def) = scene.physics.body(id) {
                let v = vec3_val(cx, def.center_of_mass);
                set(cx, obj, "centerOfMass", v)?;
            }
        }
        "worldCenterOfMass" => {
            if let Some(wcom) = scene.physics.center_of_mass(id) {
                let v = vec3_val(cx, wcom);
                set(cx, obj, "worldCenterOfMass", v)?;
            }
        }
        "autoInertia" => {
            if let Some(def) = scene.physics.body(id) {
                set(cx, obj, "autoInertia", Val::bool(def.inertia.is_none()))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn has_component(scene: &scene::Scene, id: &str, key: &str) -> bool {
    if !scene.world.readable.contains(key) {
        return false;
    }
    match key {
        "Transform" | "Visual" | "Driver" | "Animation" => scene.poses.contains_key(id),
        "Body" => scene.physics.body(id).is_some(),
        "Light" => scene.poses.get(id).is_some_and(|p| p.light.is_some()),
        "Emitter" => scene.poses.get(id).is_some_and(|p| p.emitter.is_some()),
        _ => scene
            .members
            .get(id)
            .is_some_and(|m| m.components.contains_key(key)),
    }
}

enum AggSeg {
    Key(String),
    Index(usize),
}

struct AggMetric {
    name: String,
    component: String,
    path: Vec<AggSeg>,
    samples: u64,
    missing: u64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
}

enum AggRead {
    Missing,
    Number(f64),
    Invalid,
}

fn read_agg_value(scene: &scene::Scene, id: &str, comp: &str, path: &[AggSeg]) -> Result<AggRead> {
    if !has_component(scene, id, comp) {
        return Ok(AggRead::Missing);
    }
    let Some(pose) = scene.poses.get(id) else {
        return Ok(AggRead::Missing);
    };
    // Fast direct paths for hot numeric fields without JSON serialization.
    match comp {
        "Transform" => {
            if path.len() == 2
                && let (AggSeg::Key(field), AggSeg::Index(idx)) = (&path[0], &path[1])
            {
                return Ok(match field.as_str() {
                    "translation" if *idx < 3 => {
                        AggRead::Number(f64::from(actor_translation(scene, id)[*idx]))
                    }
                    "rotation" if *idx < 4 => {
                        AggRead::Number(f64::from(actor_rotation(scene, id)[*idx]))
                    }
                    "scale" if *idx < 3 => AggRead::Number(f64::from(pose.scale[*idx])),
                    _ => AggRead::Missing,
                });
            }
            let mut val = json!({
                "translation": actor_translation(scene, id),
                "rotation": actor_rotation(scene, id),
                "scale": pose.scale,
            });
            if scene.world.scene_graph
                && let Some(l) = scene.locals.get(id)
            {
                val["local"] = json!(l);
            }
            return Ok(walk_json_agg(&val, path));
        }
        "Body" => {
            let Some(body) = scene.physics.pose(id) else {
                return Ok(AggRead::Missing);
            };
            if path.len() == 2
                && let (AggSeg::Key(field), AggSeg::Index(idx)) = (&path[0], &path[1])
            {
                match field.as_str() {
                    "velocity" if *idx < 3 => return Ok(AggRead::Number(f64::from(body.velocity[*idx]))),
                    "angularVelocity" if *idx < 3 => {
                        return Ok(AggRead::Number(f64::from(body.angular_velocity[*idx])));
                    }
                    _ => {}
                }
            }
            if path.len() == 1
                && let AggSeg::Key(field) = &path[0]
                && field == "mass"
                && let Some(def) = scene.physics.body(id)
            {
                return Ok(AggRead::Number(f64::from(def.mass)));
            }
            let mut val = json!(body);
            if let Some(def) = scene.physics.body(id) {
                val["mass"] = json!(def.mass);
                if let Some(inertia) = scene.physics.principal_inertia(id) {
                    val["inertia"] = json!(inertia);
                }
                if let Some(ori) = scene.physics.principal_orientation(id) {
                    val["inertiaOrientation"] = json!(ori);
                }
                val["centerOfMass"] = json!(def.center_of_mass);
                let include_nav = scene.world.is_world || scene.world.readable.contains("Transform");
                if include_nav && let Some(wcom) = scene.physics.center_of_mass(id) {
                    val["worldCenterOfMass"] = json!(wcom);
                }
                val["autoInertia"] = json!(def.inertia.is_none());
                if include_nav
                    && let Some(nav) = scene.route_report(id)
                {
                    val["navigation"] = nav;
                }
            }
            return Ok(walk_json_agg(&val, path));
        }
        "Visual" => {
            if path.len() == 1
                && let AggSeg::Key(field) = &path[0]
            {
                match field.as_str() {
                    "seconds" => return Ok(AggRead::Number(f64::from(pose.seconds))),
                    "emission" => return Ok(AggRead::Number(f64::from(pose.emission))),
                    "opacity" => return Ok(AggRead::Number(f64::from(pose.opacity))),
                    _ => {}
                }
            }
            let val = json!({
                "clip": pose.clip, "seconds": pose.seconds, "tint": pose.tint,
                "visible": pose.visible, "emission": pose.emission, "opacity": pose.opacity,
            });
            return Ok(walk_json_agg(&val, path));
        }
        "Driver" => {
            let val = json!({"data": scene.stage.actors.get(id).map_or(Value::Null, |d| d.data.clone())});
            return Ok(walk_json_agg(&val, path));
        }
        "Light" => {
            return Ok(pose
                .light
                .as_ref()
                .map_or(AggRead::Missing, |l| walk_json_agg(&json!(l), path)));
        }
        "Emitter" => {
            return Ok(pose
                .emitter
                .as_ref()
                .map_or(AggRead::Missing, |e| walk_json_agg(&json!(e), path)));
        }
        "Animation" => {
            let anim = decorated_animation_json(scene, id, pose)?;
            let mut val = serde_json::Map::new();
            for k in ["animation", "markers", "rootDelta"] {
                if let Some(v) = anim.get(k) {
                    val.insert(k.into(), v.clone());
                }
            }
            return Ok(walk_json_agg(&Value::Object(val), path));
        }
        _ => {}
    }
    let Some(val) = scene.members.get(id).and_then(|m| m.components.get(comp)) else {
        return Ok(AggRead::Missing);
    };
    Ok(walk_json_agg(val, path))
}

fn walk_json_agg(root: &Value, path: &[AggSeg]) -> AggRead {
    let mut cur = root;
    for seg in path {
        cur = match (cur, seg) {
            (Value::Object(map), AggSeg::Key(k)) => match map.get(k) {
                Some(v) => v,
                None => return AggRead::Missing,
            },
            (Value::Array(arr), AggSeg::Index(i)) => match arr.get(*i) {
                Some(v) => v,
                None => return AggRead::Missing,
            },
            _ => return AggRead::Missing,
        };
    }
    match cur {
        Value::Null => AggRead::Missing,
        Value::Number(n) => match n.as_f64() {
            Some(x) if x.is_finite() => AggRead::Number(x),
            _ => AggRead::Invalid,
        },
        _ => AggRead::Invalid,
    }
}

fn bad_query(why: impl std::fmt::Display) -> String {
    format!("invalid_query {why}")
}

fn parse_vec3(v: &Value) -> Result<[f64; 3]> {
    let arr = v
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| bad_query("expected a finite three-vector"))?;
    let mut out = [0.0; 3];
    for (i, item) in arr.iter().enumerate() {
        let Some(x) = item.as_f64().filter(|x| x.is_finite()) else {
            return Err(bad_query("expected a finite three-vector"));
        };
        out[i] = x;
    }
    Ok(out)
}

/// The count after `all` more visits. Past the limit it stays there, so a script that catches the
/// error can't go on with a smaller query.
fn visited(visits: &mut u32, all: usize) -> Result<u32> {
    let after = visits.saturating_add(u32::try_from(all).unwrap_or(u32::MAX));
    if after > MAX_VISITS {
        *visits = MAX_VISITS + 1;
        return Err("query visit budget".into());
    }
    Ok(after)
}

fn run_query<'a>(cx: &mut HostCtx<'a>, scene: &mut scene::Scene, filter: &Value) -> Result<Val<'a>> {
    let map = filter
        .as_object()
        .ok_or_else(|| bad_query("expected a filter object"))?;
    const KEYS: &[&str] = &[
        "limit",
        "tag",
        "near",
        "min",
        "max",
        "layer",
        "has",
        "columns",
        "radius",
        "aggregate",
    ];
    for k in map.keys() {
        if !KEYS.contains(&k.as_str()) {
            return Err(bad_query(format!("unknown filter {k}")));
        }
    }
    let limit = match map.get("limit") {
        None | Some(Value::Null) => 64usize,
        Some(v) => {
            let n = v
                .as_i64()
                .filter(|&n| (0..=65_536).contains(&n))
                .ok_or_else(|| bad_query("limit must be 0..65536"))?;
            n as usize
        }
    };
    let layer = match map.get("layer") {
        None => None,
        Some(v) => {
            let n = v
                .as_u64()
                .filter(|&n| n <= u64::from(u32::MAX))
                .ok_or_else(|| bad_query("layer mask"))?;
            Some(n as u32)
        }
    };
    let tag = match map.get("tag") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad_query("tag"))?;
            Some(s)
        }
    };
    let readable = |k: &str| -> Result<()> {
        if !scene.world.readable.contains(k) {
            return Err(bad_query(format!("undeclared read {k}")));
        }
        Ok(())
    };
    let mut has = Vec::new();
    if let Some(v) = map.get("has") {
        let arr = v
            .as_array()
            .filter(|a| a.len() <= MAX_COLUMNS)
            .ok_or_else(|| bad_query("has expects up to 32 component IDs"))?;
        for item in arr {
            let field = item
                .as_str()
                .ok_or_else(|| bad_query("undeclared read "))?;
            readable(field)?;
            has.push(field);
        }
    }
    let mut columns = Vec::new();
    let has_columns = map.contains_key("columns");
    if let Some(v) = map.get("columns") {
        let arr = v
            .as_array()
            .filter(|a| a.len() <= MAX_COLUMNS)
            .ok_or_else(|| bad_query("columns expects up to 32 component IDs"))?;
        for item in arr {
            let field = item
                .as_str()
                .ok_or_else(|| bad_query("undeclared read "))?;
            readable(field)?;
            if matches!(field, "ref" | "id" | "distance") {
                return Err(bad_query(format!("reserved column {field}")));
            }
            columns.push(field);
        }
    }
    let near = match map.get("near") {
        None => None,
        Some(v) => {
            readable("Transform")?;
            Some(parse_vec3(v)?)
        }
    };
    let min = match map.get("min") {
        None => None,
        Some(v) => {
            readable("Transform")?;
            Some(parse_vec3(v)?)
        }
    };
    let max = match map.get("max") {
        None => None,
        Some(v) => {
            readable("Transform")?;
            Some(parse_vec3(v)?)
        }
    };
    if let (Some(lo), Some(hi)) = (min, max)
        && (0..3).any(|i| lo[i] > hi[i])
    {
        return Err(bad_query("empty bounds"));
    }
    let radius = match map.get("radius") {
        None => None,
        Some(v) => {
            if near.is_none() {
                return Err(bad_query("radius needs a center and nonnegative distance"));
            }
            let r = v
                .as_f64()
                .filter(|r| r.is_finite() && *r >= 0.0)
                .ok_or_else(|| bad_query("radius needs a center and nonnegative distance"))?;
            Some(r)
        }
    };
    let mut metrics: Vec<AggMetric> = Vec::new();
    if let Some(agg) = map.get("aggregate")
        && !agg.is_null()
    {
        let agg_map = agg
            .as_object()
            .ok_or_else(|| bad_query("aggregate expects a map"))?;
        if agg_map.len() > MAX_AGGREGATES {
            return Err(bad_query("at most eight numeric aggregates"));
        }
        for (name, path_val) in agg_map {
            if name.is_empty() || name.len() > 64 || name.starts_with('_') {
                return Err(bad_query("aggregate name"));
            }
            let arr = path_val
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= 8)
                .ok_or_else(|| bad_query("aggregate needs a component path"))?;
            let comp = arr[0]
                .as_str()
                .ok_or_else(|| bad_query("undeclared read "))?;
            readable(comp)?;
            let mut segs = Vec::with_capacity(arr.len() - 1);
            for item in arr {
                let ok = item
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 96)
                    || item.as_u64().is_some();
                if !ok {
                    return Err(bad_query("aggregate path"));
                }
            }
            for item in &arr[1..] {
                if let Some(s) = item.as_str() {
                    segs.push(AggSeg::Key(s.to_owned()));
                } else if let Some(n) = item.as_u64() {
                    segs.push(AggSeg::Index(n as usize));
                }
            }
            metrics.push(AggMetric {
                name: name.clone(),
                component: comp.to_owned(),
                path: segs,
                samples: 0,
                missing: 0,
                sum: 0.0,
                min: None,
                max: None,
            });
        }
    }

    let mut region = None;
    if radius.is_some() || min.is_some() || max.is_some() {
        let places = Places::prepare(scene);
        let (mut lo, mut hi) = (min.unwrap_or([f64::NEG_INFINITY; 3]), max.unwrap_or([f64::INFINITY; 3]));
        if let (Some(c), Some(r)) = (near, radius) {
            for i in 0..3 {
                // A little more than the radius, since both ends are rounded. Distances decide.
                let r = r + (r + c[i].abs()) * 1e-9;
                (lo[i], hi[i]) = (lo[i].max(c[i] - r), hi[i].min(c[i] + r));
            }
        }
        region = places.map(|places| (places, lo, hi));
    }
    let stage = scene.stage.clone();
    stage.plan.as_ref().ok_or("missing SDK plan for query")?;
    // Every query counts all visible actors, however few of them it looks at.
    let (before, all) = (scene.world.visits, scene.world.visible.len());
    let after = visited(&mut scene.world.visits, all)?;
    let some = region.and_then(|(places, lo, hi)| Places::within(&places, lo, hi));
    let mut found: Vec<(usize, f64)> = Vec::new();
    for i in 0..some.as_ref().map_or(all, Vec::len) {
        let idx = some.as_ref().map_or(i, |some| some[i]);
        let id = &scene.world.visible[idx];
        scene.world.visits = before + idx as u32 + 1;
        if let Some(want_tag) = tag {
            let tags = stage.actors.tags(id);
            if !tags.iter().any(|t| t == want_tag) {
                continue;
            }
        }
        if let Some(mask) = layer {
            let actor_layer = scene.physics.body(id).map_or(0, |b| b.layer);
            if (mask & actor_layer) == 0 {
                continue;
            }
        }
        if !has.is_empty() && !has.iter().all(|k| has_component(scene, id, k)) {
            continue;
        }
        let mut distance = 0.0f64;
        if min.is_some() || max.is_some() || near.is_some() {
            let p = actor_translation(scene, id);
            let p64 = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
            if let Some(lo) = min
                && (0..3).any(|i| p64[i] < lo[i])
            {
                continue;
            }
            if let Some(hi) = max
                && (0..3).any(|i| p64[i] > hi[i])
            {
                continue;
            }
            if let Some(c) = near {
                let dx = p64[0] - c[0];
                let dy = p64[1] - c[1];
                let dz = p64[2] - c[2];
                distance = (dx * dx + dy * dy + dz * dz).sqrt();
                if let Some(r) = radius
                    && distance > r
                {
                    continue;
                }
            }
        }
        for m in &mut metrics {
            match read_agg_value(scene, id, &m.component, &m.path)? {
                AggRead::Missing => m.missing += 1,
                AggRead::Invalid => {
                    return Err(bad_query(format!("{} requires finite numbers", m.name)));
                }
                AggRead::Number(x) => {
                    if !x.is_finite() || !(m.sum + x).is_finite() {
                        return Err(bad_query(format!("{} requires finite numbers", m.name)));
                    }
                    if m.samples == 0 || x < m.min.unwrap_or(x) {
                        m.min = Some(x);
                    }
                    if m.samples == 0 || x > m.max.unwrap_or(x) {
                        m.max = Some(x);
                    }
                    m.samples += 1;
                    m.sum += x;
                }
            }
        }
        found.push((idx, distance));
    }
    scene.world.visits = after;
    let total = found.len();
    scene.world.matched = scene.world.matched.saturating_add(total as u32);
    let take = total.min(limit);
    if near.is_some() {
        // Actors are in the order of their names, so ties are too.
        let order = |a: &(usize, f64), b: &(usize, f64)| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0));
        if (1..total).contains(&take) {
            found.select_nth_unstable_by(take, order);
        }
        found[..take].sort_unstable_by(order);
    }
    charge_read_bytes(scene, 64 + take * (96 + columns.len() * 64))?;

    let rows = cx.array_with_capacity(take);
    for &(idx, dist) in &found[..take] {
        let id = &scene.world.visible[idx];
        let member = &scene.members[id];
        let entry = cx.object_with_capacity(3 + columns.len());
        let id_v = cx.string(id);
        let ref_v = handle_val(cx, &member.handle)?;
        set(cx, entry, "id", id_v)?;
        set(cx, entry, "ref", ref_v)?;
        set(cx, entry, "distance", Val::num(dist))?;
        if has_columns {
            for &col in &columns {
                let cv = component_val(cx, scene, id, col)?;
                set(cx, entry, col, cv)?;
            }
        }
        cx.array_push(rows, entry).map_err(|e| cx.format_val(e))?;
    }

    let out = cx.object_with_capacity(if metrics.is_empty() { 3 } else { 4 });
    set(cx, out, "count", Val::num(total as f64))?;
    set(cx, out, "truncated", Val::bool(total > limit))?;
    set(cx, out, "rows", rows)?;
    if !metrics.is_empty() {
        let agg_obj = cx.object_with_capacity(metrics.len());
        for m in &metrics {
            let mo = cx.object_with_capacity(6);
            set(cx, mo, "samples", Val::num(m.samples as f64))?;
            set(cx, mo, "missing", Val::num(m.missing as f64))?;
            if m.samples > 0 {
                set(cx, mo, "sum", Val::num(m.sum))?;
                set(cx, mo, "min", Val::num(m.min.unwrap()))?;
                set(cx, mo, "max", Val::num(m.max.unwrap()))?;
                set(cx, mo, "mean", Val::num(m.sum / m.samples as f64))?;
            } else {
                set(cx, mo, "sum", Val::null())?;
                set(cx, mo, "min", Val::null())?;
                set(cx, mo, "max", Val::null())?;
                set(cx, mo, "mean", Val::null())?;
            }
            set(cx, agg_obj, &m.name, mo)?;
        }
        set(cx, out, "aggregate", agg_obj)?;
    }
    Ok(out)
}

fn charge_read_bytes(scene: &mut scene::Scene, bytes: usize) -> Result<()> {
    let next = scene
        .world
        .read_bytes
        .checked_add(bytes)
        .ok_or("SDK per-tick data budget exceeded")?;
    if next > scene.world.byte_budget {
        let msg = "SDK per-tick data budget exceeded".to_string();
        scene.world.fault.get_or_insert_with(|| msg.clone());
        return Err(msg);
    }
    scene.world.read_bytes = next;
    Ok(())
}

fn invoke<'a>(cx: &mut HostCtx<'a>, args: Args<'a>) -> Result<Val<'a>> {
    let op = cx
        .text(args.get(0))
        .ok_or("world view requires an operation name")?
        .into_owned();

    if op == "query" {
        scene::with_current(|s| {
            if let Some(e) = &s.world.fault {
                return Err(e.clone());
            }
            if !s.world.active {
                return Err("world view requires an active Gameplay SDK invocation".into());
            }
            if s.world.busy {
                return Err("recursive world view request".into());
            }
            s.world.busy = true;
            Ok(())
        })?;
        let raw_arg = args.get(1);
        let filter = if raw_arg.is_undefined() {
            Value::Object(serde_json::Map::new())
        } else {
            let mut left = MAX_QUERY_INPUT;
            crate::rules::detached(cx, raw_arg, &mut left, 0, "invalid_query filter too large")
                .map_err(|e| {
                    if e.contains("invalid_query") {
                        e
                    } else {
                        bad_query("expected a filter object")
                    }
                })?
        };
        let res = scene::with_current(|s| run_query(cx, s, &filter));
        let _ = scene::with_current(|s| {
            s.world.busy = false;
            Ok(())
        });
        return res;
    }

    scene::with_current(|s| {
        if let Some(e) = &s.world.fault {
            return Err(e.clone());
        }
        if !s.world.active {
            return Err("world view requires an active Gameplay SDK invocation".into());
        }
        if s.world.busy {
            return Err("recursive world view request".into());
        }
        match op.as_str() {
            "stats" => {
                let arr = [Val::num(f64::from(s.world.visits)), Val::num(f64::from(s.world.matched))];
                Ok(cx.array(&arr))
            }
            "handle" => {
                let Some(id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                if !s.world.visible.contains(&id) {
                    return Ok(Val::null());
                }
                let Some(member) = s.members.get(&id) else {
                    return Ok(Val::null());
                };
                handle_val(cx, &member.handle)
            }
            // The next free actor of a pool, or nothing.
            "place" => {
                let Some(pool) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::undefined());
                };
                let stage = s.stage.clone();
                let slots = &mut s.world.slots;
                let spec = stage.plan.as_ref().and_then(|p| p.config.behaviors.get(&slots.module));
                let Some(slot) = spec.and_then(|b| slots.left(&b.spawn, &pool).first()).cloned() else {
                    return Ok(Val::undefined());
                };
                *slots.taken.count.entry(pool).or_default() += 1;
                handle_val(cx, &slot)
            }
            // All that are left, by pool.
            "places" => {
                let stage = s.stage.clone();
                let slots = &mut s.world.slots;
                slots.taken.listed = true;
                let spec = stage.plan.as_ref().and_then(|p| p.config.behaviors.get(&slots.module));
                let pools = cx.object_with_capacity(spec.map_or(0, |b| b.spawn.len()));
                for (spawn, pool) in spec.into_iter().flat_map(|b| b.spawn.iter().map(|pool| (&b.spawn, pool))) {
                    let left = slots.left(spawn, pool);
                    let list = cx.array_with_capacity(left.len());
                    for slot in left {
                        let h = handle_val(cx, slot)?;
                        cx.array_push(list, h).map_err(|e| cx.format_val(e))?;
                    }
                    set(cx, pools, pool, list)?;
                }
                Ok(pools)
            }
            "actorIds" => {
                if !s.world.is_world {
                    return Ok(cx.array(&[]));
                }
                str_array_val(cx, &s.world.visible)
            }
            "listed" => {
                let id = cx.text(args.get(1));
                Ok(Val::bool(s.world.is_world && id.is_some_and(|id| s.world.visible.contains(&id))))
            }
            // The object behind `f.actors`. The kit gives its prototype and answers for the names.
            "actors" => {
                let [get, set, delete, keys, has] = [2, 3, 4, 5, 6].map(|i| args.get(i));
                let hooks = HostItemsHooks::new(get).set(set).delete(delete).keys(keys).has(has);
                let list = cx.host_items_with(args.get(1), hooks).map_err(|e| cx.format_val(e))?;
                // Every object has these, so nobody would ask for an actor of that name.
                for id in EVERY_OBJECT_HAS {
                    if s.world.visible.contains(id) {
                        charge_read_bytes(s, 512)?;
                        let v = actor_val(cx, s, id)?;
                        self::set(cx, list, id, v)?;
                    }
                }
                Ok(list)
            }
            "actor" => {
                if !s.world.is_world {
                    return Ok(Val::undefined());
                }
                let Some(id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::undefined());
                };
                if !s.world.visible.contains(&id) {
                    return Ok(Val::undefined());
                }
                charge_read_bytes(s, 512)?;
                actor_val(cx, s, &id)
            }
            "read" => {
                let Some(id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                if !s.world.visible.contains(&id) {
                    return Ok(Val::null());
                }
                let key_arg = args.get(2);
                if key_arg.is_undefined() || key_arg.is_null() {
                    charge_read_bytes(s, 512)?;
                    let v = actor_val(cx, s, &id)?;
                    return Ok(if v.is_undefined() { Val::null() } else { v });
                }
                let Some(key) = cx.text(key_arg).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                if key.is_empty() {
                    charge_read_bytes(s, 512)?;
                    let v = actor_val(cx, s, &id)?;
                    return Ok(if v.is_undefined() { Val::null() } else { v });
                }
                charge_read_bytes(s, 128)?;
                component_val(cx, s, &id, &key)
            }
            "parent" => {
                if !s.world.scene_graph {
                    return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
                }
                let Some(id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                if !s.world.visible.contains(&id) {
                    return Ok(Val::null());
                }
                let Some(pid) = s
                    .stage
                    .hierarchy
                    .parent(&id)
                    .filter(|p| s.world.visible.contains(*p))
                else {
                    return Ok(Val::null());
                };
                let Some(member) = s.members.get(pid) else {
                    return Ok(Val::null());
                };
                handle_val(cx, &member.handle)
            }
            "children" => {
                if !s.world.scene_graph {
                    return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
                }
                let Some(id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(cx.array(&[]));
                };
                if !s.world.visible.contains(&id) {
                    return Ok(cx.array(&[]));
                }
                let kids = s.stage.hierarchy.children(&id);
                let out = cx.array_with_capacity(kids.size_hint().0);
                for k in kids {
                    if s.world.visible.contains(k)
                        && let Some(member) = s.members.get(k)
                    {
                        let h = handle_val(cx, &member.handle)?;
                        cx.array_push(out, h).map_err(|e| cx.format_val(e))?;
                    }
                }
                Ok(out)
            }
            "ancestors" => {
                if !s.world.scene_graph {
                    return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
                }
                let Some(mut cur) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(cx.array(&[]));
                };
                let out = cx.array_with_capacity(8);
                let mut seen = std::collections::BTreeSet::new();
                seen.insert(cur.clone());
                loop {
                    if !s.world.visible.contains(&cur) {
                        break;
                    }
                    let Some(pid) = s
                        .stage
                        .hierarchy
                        .parent(&cur)
                        .filter(|p| s.world.visible.contains(*p))
                        .cloned()
                    else {
                        break;
                    };
                    if !seen.insert(pid.clone()) {
                        break;
                    }
                    let Some(member) = s.members.get(&pid) else {
                        break;
                    };
                    let h = handle_val(cx, &member.handle)?;
                    cx.array_push(out, h).map_err(|e| cx.format_val(e))?;
                    cur = pid;
                }
                Ok(out)
            }
            "descendants" => {
                if !s.world.scene_graph {
                    return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
                }
                let Some(root_id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(cx.array(&[]));
                };
                let max_depth = args.get(2).as_f64().map_or(usize::MAX, |d| d as usize);
                let mut filter_tags: Option<Vec<String>> = None;
                let tags_arg = args.get(3);
                if let Some(n) = cx.array_len(tags_arg) {
                    let mut list = Vec::with_capacity(n);
                    for i in 0..n {
                        let v = cx.get_index(tags_arg, i as u32).map_err(|e| cx.format_val(e))?;
                        if let Some(t) = cx.text(v) {
                            list.push(t.into_owned());
                        }
                    }
                    filter_tags = Some(list);
                }
                s.stage.plan.as_ref().ok_or("missing SDK plan")?;
                let mut matched_ids: Vec<&str> = Vec::new();
                let hierarchy = &s.stage.hierarchy;
                let mut next: Vec<(&str, usize)> = Vec::new();
                let below = |id: &str, depth: usize, next: &mut Vec<_>| {
                    if depth < max_depth
                        && s.world.visible.contains(id)
                    {
                        let seen = hierarchy.children(id).rev().filter(|k| s.world.visible.contains(*k));
                        next.extend(seen.map(|k| (k.as_str(), depth + 1)));
                    }
                };
                below(&root_id, 0, &mut next);
                // Every entity is a child once, so more steps are a loop.
                for _ in 0..hierarchy.depth_limit() {
                    let Some((k, depth)) = next.pop() else {
                        break;
                    };
                    let ok = match filter_tags.as_deref() {
                        None | Some([]) => true,
                        Some(want) => {
                            let at = s.stage.actors.tags(k);
                            want.iter().any(|w| at.iter().any(|t| t == w))
                        }
                    };
                    if ok {
                        matched_ids.push(k);
                    }
                    below(k, depth, &mut next);
                }
                let out = cx.array_with_capacity(matched_ids.len());
                for id in matched_ids {
                    if let Some(member) = s.members.get(id) {
                        let h = handle_val(cx, &member.handle)?;
                        cx.array_push(out, h).map_err(|e| cx.format_val(e))?;
                    }
                }
                Ok(out)
            }
            "findChild" => {
                if !s.world.scene_graph {
                    return Err("scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2".into());
                }
                let Some(root_id) = cx.text(args.get(1)).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                let Some(needle) = cx.text(args.get(2)).map(|c| c.into_owned()) else {
                    return Ok(Val::null());
                };
                if !s.world.visible.contains(&root_id) {
                    return Ok(Val::null());
                }
                s.stage.plan.as_ref().ok_or("missing SDK plan")?;
                let exact_prefixed = format!("{root_id}--{needle}");
                let suffix = format!("--{needle}");
                let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
                seen.insert(root_id.as_str());
                let mut level: Vec<&str> = s
                    .stage
                    .hierarchy
                    .children(&root_id)
                    .filter(|k| s.world.visible.contains(*k))
                    .map(String::as_str)
                    .filter(|k| seen.insert(*k))
                    .collect();
                while !level.is_empty() {
                    for &k in &level {
                        let name = s
                            .stage
                            .hierarchy
                            .name(k)
                            .unwrap_or(k);
                        if name == needle || k == exact_prefixed || k.ends_with(&suffix) {
                            let member = &s.members[k];
                            return handle_val(cx, &member.handle);
                        }
                    }
                    for &k in &level {
                        let tags = s.stage.actors.tags(k);
                        if tags.iter().any(|t| t == &needle) {
                            let member = &s.members[k];
                            return handle_val(cx, &member.handle);
                        }
                    }
                    let mut next = Vec::new();
                    for &k in &level {
                        for c in s.stage.hierarchy.children(k) {
                            if s.world.visible.contains(c) && seen.insert(c.as_str()) {
                                next.push(c.as_str());
                            }
                        }
                    }
                    level = next;
                }
                Ok(Val::null())
            }
            _ => Err(format!("unknown world view operation {op}")),
        }
    })
}

pub(crate) fn host() -> HostFunction {
    HostFunction::direct(|cx, args| invoke(cx, args).map_err(|e| cx.error(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_query_follows_one_past_the_visit_limit() {
        let mut visits = MAX_VISITS - 5;
        assert_eq!(visited(&mut visits, 5), Ok(MAX_VISITS));
        assert!(visited(&mut visits, 6).is_err());
        assert!(visited(&mut visits, 1).is_err() && visited(&mut visits, 0).is_err());
        assert!(visits > MAX_VISITS, "the call fails as a whole as well");
    }
}
