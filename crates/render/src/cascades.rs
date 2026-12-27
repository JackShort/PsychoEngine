//! Sun shadow cascades beyond the near and far pair. The pair keeps its
//! own textures and public bindings. The wider cascades share one depth
//! array, are centred on the same focus and refresh on a stagger, since a
//! shadow hundreds of metres away moves little between frames.
use art::*;
use serde_json::{Value, json};

/// Distant cascades of the depth array.
pub const DISTANT: usize = 2;
const WIDTHS: [f32; DISTANT] = [384., 1024.];
/// Layer of the depth array that holds the detail cascade: a small square
/// around the near part of the view, finer than the near cascade, drawn
/// every frame. Shading names it cascade 4.
pub const DETAIL: usize = DISTANT;
/// Layers of the depth array.
pub const LAYERS: usize = DISTANT + 1;
/// All sun shadow cascades: near (0), far (1), distant 0 (2), distant 1 (3), detail (4).
pub const CASCADES: usize = 2 + LAYERS;
pub const DETAIL_CASCADE: usize = 2 + DETAIL;
/// Canonical names of the five sun shadow cascades, matching index order `0..CASCADES`.
pub const NAMES: [&str; CASCADES] = ["near", "far", "distant0", "distant1", "detail"];
/// Metres across the detail cascade in every profile, so its texel is
/// this over the profile's sun map side: 3.9 mm at 2048 texels.
pub const DETAIL_WIDTH: f32 = 8.;

/// Which casters a frame gathers for a cascade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gather {
    #[default]
    All,
    /// Only what moves. The kept depth has the rest.
    Movers,
}

/// Orthographic light-space frustum of one sun shadow cascade.
/// Constructed from an affine `cascades::matrix` mapping world space into
/// WebGPU clip space `[-1, 1] x [-1, 1] x [0, 1]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frustum {
    pub clip: Mat4,
    abs_x: Vec3,
    abs_y: Vec3,
    abs_z: Vec3,
    row_len: Vec3,
    pub active: bool,
    /// Plants cast from where they stand without wind. A live distant layer
    /// sets it, because there they sway by less than a texel or little more,
    /// and its depth can then be kept.
    pub calm: bool,
    /// Zero follows the camera. Positive only on requested live distant sun layers.
    pub(crate) caster_texels_per_m: f32,
    pub gather: Gather,
    /// The frame that gathered the still casters of the kept depth. It counts from one.
    pub kept: u32,
}
impl Frustum {
    pub fn from_clip(clip: Mat4) -> Self {
        Self {
            clip,
            abs_x: clip.x_axis.truncate().abs(),
            abs_y: clip.y_axis.truncate().abs(),
            abs_z: clip.z_axis.truncate().abs(),
            row_len: vec3(
                clip.row(0).truncate().length(),
                clip.row(1).truncate().length(),
                clip.row(2).truncate().length(),
            ),
            active: true,
            calm: false,
            caster_texels_per_m: 0.,
            gather: Gather::All,
            kept: 0,
        }
    }
    /// For the frames between two turns of a cascade.
    pub fn between(clip: Mat4, kept: u32) -> Self {
        Self { calm: true, gather: Gather::Movers, kept, ..Self::from_clip(clip) }
    }
    /// For casters that all rest.
    pub fn of_still(mut self) -> Self {
        self.active &= self.gather == Gather::All;
        self
    }
    /// Whether a caster that last moved in this frame rests by now, but not
    /// yet in the kept depth. It stays among those that move until it does.
    pub fn misses(&self, moved: u32) -> bool {
        self.gather == Gather::Movers && moved >= self.kept
    }
    /// Conservative world-space AABB test against `[-1, 1] x [-1, 1] x [0, 1]`.
    /// `pad` expands each half-extent in world metres (e.g. deformation travel).
    #[inline]
    pub fn intersects_aabb(&self, lo: Vec3, hi: Vec3, pad: f32) -> bool {
        if !self.active || lo.x > hi.x {
            return false;
        }
        let c = (lo + hi) * 0.5;
        let e = (hi - lo) * 0.5 + Vec3::splat(pad);
        let p = self.clip.transform_point3(c);
        let d = self.abs_x * e.x + self.abs_y * e.y + self.abs_z * e.z;
        p.x.abs() <= 1.0 + d.x && p.y.abs() <= 1.0 + d.y && p.z + d.z >= 0.0 && p.z - d.z <= 1.0
    }
    /// Lower and upper corner of a box in the clip space of the map.
    pub fn rect(&self, center: Vec3, half: Vec3) -> crate::sun_tiles::Rect {
        let p = self.clip.transform_point3(center);
        let d = [self.abs_x, self.abs_y, self.abs_z].iter().zip(half.to_array()).fold(Vec3::ZERO, |sum, (axis, e)| sum + *axis * e);
        [p.x - d.x, p.y - d.y, p.x + d.x, p.y + d.y]
    }
    /// The same test without the near plane. Ground between the sun and the
    /// box still casts into it, flattened onto that plane.
    pub fn reaches_aabb(&self, lo: Vec3, hi: Vec3) -> bool {
        let e = (hi - lo) * 0.5;
        let p = self.clip.transform_point3((lo + hi) * 0.5);
        let d = self.abs_x * e.x + self.abs_y * e.y + self.abs_z * e.z;
        self.active && p.x.abs() <= 1.0 + d.x && p.y.abs() <= 1.0 + d.y && p.z - d.z <= 1.0
    }
    /// Conservative world-space sphere test against `[-1, 1] x [-1, 1] x [0, 1]`.
    #[inline]
    pub fn intersects_sphere(&self, center: Vec3, radius: f32) -> bool {
        if !self.active {
            return false;
        }
        let p = self.clip.transform_point3(center);
        let d = self.row_len * radius.max(0.0);
        p.x.abs() <= 1.0 + d.x && p.y.abs() <= 1.0 + d.y && p.z + d.z >= 0.0 && p.z - d.z <= 1.0
    }
}

/// Exact bit-level signature of the static depth in one sun cascade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaticKey {
    pub clip_bits: [u32; 16],
    pub sun_bits: [u32; 3],
    pub scene_gen: u64,
    pub hash: u64,
    pub count: u32,
}
impl StaticKey {
    pub fn new(clip: Mat4, sun: Vec3, scene_gen: u64, hash: u64, count: u32) -> Self {
        Self {
            clip_bits: clip.to_cols_array().map(f32::to_bits),
            sun_bits: sun.to_array().map(f32::to_bits),
            scene_gen,
            hash,
            count,
        }
    }
}

/// Exact signature of dynamic casters intersecting one sun cascade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DynamicKey {
    pub hash: u64,
    pub count: u32,
}

/// Work required for one sun cascade on this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    /// Stored depth matches the current frame bit-for-bit; skip GPU pass.
    #[default]
    Skip,
    /// Clear live depth and render static + dynamic casters in one pass.
    Full,
    /// Render static casters into the cached static layer, copy to live depth,
    /// and overlay dynamic casters (if any).
    BuildStaticAndCompose,
    /// Copy cached static depth into live depth and overlay dynamic casters (if any).
    ComposeOverStatic,
    /// The same after some tiles of the cached layer were drawn anew. See sun_tiles.rs.
    PatchStaticAndCompose,
}
impl Action {
    pub fn draws_static(self) -> bool {
        matches!(self, Self::Full | Self::BuildStaticAndCompose | Self::PatchStaticAndCompose)
    }
    pub fn draws_dynamic(self) -> bool {
        matches!(self, Self::Full | Self::BuildStaticAndCompose | Self::ComposeOverStatic | Self::PatchStaticAndCompose)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Full => "full",
            Self::BuildStaticAndCompose => "buildStatic",
            Self::ComposeOverStatic => "compose",
            Self::PatchStaticAndCompose => "patchStatic",
        }
    }
}

/// Explicit explanation of why a sun shadow cascade refreshed (or skipped) on
/// a frame. Unknown causes stay `Unknown` rather than guessing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefreshReason {
    Unchanged,
    Disabled,
    SkipMaps,
    CadenceHold,
    ColdStart,
    CutOrReset,
    OfflineFull,
    SunMoved,
    CameraMoved,
    SceneOrPageChanged,
    StaticCastersChanged,
    DynamicCastersChanged,
    WindInvalidated,
    BudgetMiss,
    BudgetEvicted,
    CadencePolicy,
    /// The next wider cascade is already as fine as the picture: see `Eye`.
    FinerThanPicture,
    Unknown,
}
impl RefreshReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Disabled => "disabled",
            Self::SkipMaps => "skipMaps",
            Self::CadenceHold => "cadenceHold",
            Self::ColdStart => "coldStart",
            Self::CutOrReset => "cutOrReset",
            Self::OfflineFull => "offlineFull",
            Self::SunMoved => "sunMoved",
            Self::CameraMoved => "cameraMoved",
            Self::SceneOrPageChanged => "sceneOrPageChanged",
            Self::StaticCastersChanged => "staticCastersChanged",
            Self::DynamicCastersChanged => "dynamicCastersChanged",
            Self::WindInvalidated => "windInvalidated",
            Self::BudgetMiss => "budgetMiss",
            Self::BudgetEvicted => "budgetEvicted",
            Self::CadencePolicy => "cadencePolicy",
            Self::FinerThanPicture => "finerThanPicture",
            Self::Unknown => "unknown",
        }
    }
}

/// Inputs required to decide and explain one cascade's refresh action.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefreshInput {
    pub static_key: StaticKey,
    pub dynamic_key: DynamicKey,
    pub center_bits: [u32; 3],
    pub width_bits: u32,
    pub wind_hash: u64,
    pub non_wind_hash: u64,
    pub force_full: bool,
    pub cut_or_reset: bool,
    pub offline: bool,
    pub allow_static_cache: bool,
    /// The light view stays for several turns, so static depth is worth
    /// keeping from its first draw on.
    pub held: bool,
    /// Fingerprint of the static casters without their detail levels.
    pub places: u64,
    /// The same of those that are not among the models of the scene.
    pub others: u64,
    /// Turns for which casters that only sway keep their depth.
    pub sway_turns: u32,
    pub cadence_due: bool,
}

/// Decided cache action together with explicit, non-fabricated reasons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub action: Action,
    pub reasons: Vec<RefreshReason>,
}

/// Turns for which still casters keep the detail level they were drawn with.
/// A walking camera refines some model in most frames, which hardly shows in
/// a shadow.
const DETAIL_TURNS: u32 = 8;

/// Per-cascade dirty-state and static/dynamic split controller.
/// Pure state machine with two-frame stability hysteresis so a smoothly moving
/// camera never wastes bandwidth populating a static cache that will immediately
/// miss on the next frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct CascadeCache {
    live_static: Option<StaticKey>,
    live_dynamic: Option<DynamicKey>,
    cached_static: Option<StaticKey>,
    live_center_bits: Option<[u32; 3]>,
    live_width_bits: Option<u32>,
    live_wind_hash: u64,
    live_non_wind_hash: u64,
    live_places: u64,
    /// Fingerprint of the still casters that are not among the models of the scene.
    others: u64,
    /// Turns since the live layer and its static casters were drawn.
    since: u32,
    static_since: u32,
    invalidated_by_scene: bool,
    pub has_static_texture: bool,
}
impl CascadeCache {
    pub fn invalidate(&mut self) {
        self.live_static = None;
        self.live_dynamic = None;
        self.cached_static = None;
        self.live_center_bits = None;
        self.live_width_bits = None;
        self.live_wind_hash = 0;
        self.live_non_wind_hash = 0;
        self.invalidated_by_scene = true;
    }
    /// Relinquishing an optional backup leaves the live depth intact.
    pub fn release_static(&mut self) {
        self.cached_static = None;
        self.has_static_texture = false;
    }
    /// Whether the live layer shows another scene, after a page arrival or
    /// the replacement of a level or material. A distant layer then draws
    /// without waiting for its turn.
    pub fn scene_changed(&self, scene_gen: u64) -> bool {
        self.live_static.is_none_or(|live| live.scene_gen != scene_gen)
    }
    pub fn decide(
        &mut self,
        static_key: StaticKey,
        dynamic_key: DynamicKey,
        force_full: bool,
        allow_static_cache: bool,
        held: bool,
    ) -> Action {
        if force_full || self.live_static.is_none() {
            self.live_static = Some(static_key);
            self.live_dynamic = Some(dynamic_key);
            if force_full || self.cached_static != Some(static_key) {
                self.cached_static = None;
            }
            return Action::Full;
        }
        if self.live_static == Some(static_key) && self.live_dynamic == Some(dynamic_key) {
            return Action::Skip;
        }
        // Static scene matches the live layer (2+ consecutive frames with identical
        // clip, sun, scene_gen, and static casters), while dynamic casters changed.
        if self.live_static == Some(static_key) {
            if allow_static_cache && static_key.count > 0 {
                self.live_dynamic = Some(dynamic_key);
                if self.cached_static == Some(static_key) && self.has_static_texture {
                    return Action::ComposeOverStatic;
                }
                self.has_static_texture = true;
                self.cached_static = Some(static_key);
                return Action::BuildStaticAndCompose;
            }
            self.live_dynamic = Some(dynamic_key);
            return Action::Full;
        }
        // Static key changed, but check if it returned to the already-cached static depth.
        if allow_static_cache
            && static_key.count > 0
            && self.cached_static == Some(static_key)
            && self.has_static_texture
        {
            self.live_static = Some(static_key);
            self.live_dynamic = Some(dynamic_key);
            return Action::ComposeOverStatic;
        }
        if held && allow_static_cache && static_key.count > 0 && dynamic_key.count > 0 {
            self.live_static = Some(static_key);
            self.live_dynamic = Some(dynamic_key);
            self.cached_static = Some(static_key);
            self.has_static_texture = true;
            return Action::BuildStaticAndCompose;
        }
        // Static key genuinely changed (e.g. camera moved, tree faded, page arrived).
        // Draw directly into live depth without thrashing the static backup.
        self.live_static = Some(static_key);
        self.live_dynamic = Some(dynamic_key);
        self.cached_static = None;
        Action::Full
    }

    /// Whether the kept depth is that of the still casters in the live layer.
    pub fn keeps_still(&self) -> bool {
        self.has_static_texture && self.cached_static.is_some() && self.cached_static == self.live_static
    }
    /// Between two turns of a layer that `keeps_still`: draw what moves where
    /// it is now. In the depth of its last turn it would stand in its own
    /// shadow as soon as it had moved by more than the lookup's bias.
    pub fn follow(&mut self, moving: DynamicKey, wind_hash: u64, non_wind_hash: u64) -> Decision {
        if self.live_dynamic.replace(moving) == Some(moving) {
            return Decision { action: Action::Skip, reasons: vec![RefreshReason::Unchanged] };
        }
        (self.live_wind_hash, self.live_non_wind_hash) = (wind_hash, non_wind_hash);
        Decision { action: Action::ComposeOverStatic, reasons: vec![RefreshReason::DynamicCastersChanged] }
    }

    /// Whether the kept depth is of this view of the same scene, with the same casters
    /// besides those that the tiles tell apart.
    pub fn keeps(&self, now: &StaticKey, others: u64) -> bool {
        self.keeps_still()
            && self.others == others
            && self.live_static.is_some_and(|live| StaticKey { hash: live.hash, count: live.count, ..*now } == live)
    }
    /// The view of the kept depth, if `now` differs from it in that and in the casters that
    /// the tiles tell apart, but in nothing else.
    pub fn moved(&self, now: &StaticKey, others: u64) -> Option<Mat4> {
        let live = self.live_static?;
        let clip = live.clip_bits;
        (clip != now.clip_bits && self.keeps(&StaticKey { clip_bits: clip, ..*now }, others)).then(|| Mat4::from_cols_array(&clip.map(f32::from_bits)))
    }
    /// A turn of a layer that `keeps` what it shows, or has `moved`. `patched` says whether some tiles
    /// of the kept depth are drawn anew, after which that shows all of `still`.
    pub fn renew(&mut self, still: StaticKey, patched: bool, places: u64, moving: DynamicKey, wind_hash: u64, non_wind_hash: u64) -> Decision {
        let (moved, changed) = self.live_static.map_or((false, false), |live| (live.clip_bits != still.clip_bits, live.hash != still.hash || live.count != still.count));
        (self.live_static, self.cached_static, self.live_places) = (Some(still), Some(still), places);
        let mut decision = self.follow(moving, wind_hash, non_wind_hash);
        if patched {
            if decision.action == Action::Skip {
                decision.reasons.clear();
            }
            decision.action = Action::PatchStaticAndCompose;
            let still = if moved { RefreshReason::CameraMoved } else if changed { RefreshReason::StaticCastersChanged } else { RefreshReason::CadencePolicy };
            decision.reasons.insert(0, still);
        }
        decision
    }

    /// Decide the cascade action and attribute every observed reason for a
    /// refresh. If a refresh occurred without any tracked cause changing,
    /// explicitly reports `[RefreshReason::Unknown]`.
    pub fn decide_explained(&mut self, mut input: RefreshInput) -> Decision {
        self.since = self.since.saturating_add(1);
        self.static_since = self.static_since.saturating_add(1);
        if let (Some(live), Some(moving), false) = (self.live_static, self.live_dynamic, input.force_full) {
            let refined = StaticKey { hash: live.hash, ..input.static_key };
            if refined == live && self.live_places == input.places && self.static_since < DETAIL_TURNS {
                input.static_key = live;
            }
            if input.static_key == live
                && moving.hash != input.dynamic_key.hash
                && moving.count == input.dynamic_key.count
                && self.live_non_wind_hash == input.non_wind_hash
                && self.since < input.sway_turns
            {
                return Decision { action: Action::Skip, reasons: vec![RefreshReason::CadenceHold] };
            }
        }
        let prev_static = self.live_static;
        let prev_dynamic = self.live_dynamic;
        let prev_center = self.live_center_bits;
        let prev_width = self.live_width_bits;
        let prev_wind = self.live_wind_hash;
        let prev_non_wind = self.live_non_wind_hash;
        let prev_invalidated = self.invalidated_by_scene;

        let action = self.decide(
            input.static_key,
            input.dynamic_key,
            input.force_full,
            input.allow_static_cache,
            input.held,
        );
        self.live_center_bits = Some(input.center_bits);
        self.live_width_bits = Some(input.width_bits);
        self.live_wind_hash = input.wind_hash;
        self.live_non_wind_hash = input.non_wind_hash;
        if action != Action::Skip {
            self.since = 0;
        }
        if action.draws_static() {
            self.static_since = 0;
            self.live_places = input.places;
            self.others = input.others;
        }
        self.invalidated_by_scene = false;

        if action == Action::Skip {
            return Decision {
                action,
                reasons: vec![RefreshReason::Unchanged],
            };
        }

        let mut reasons = Vec::with_capacity(4);
        match prev_static {
            None => {
                if prev_invalidated {
                    reasons.push(RefreshReason::SceneOrPageChanged);
                } else {
                    reasons.push(RefreshReason::ColdStart);
                }
                if input.offline {
                    reasons.push(RefreshReason::OfflineFull);
                } else if input.cut_or_reset {
                    reasons.push(RefreshReason::CutOrReset);
                }
            }
            Some(ps) => {
                let sun_changed = ps.sun_bits != input.static_key.sun_bits;
                let clip_changed = ps.clip_bits != input.static_key.clip_bits;
                let cam_changed = clip_changed
                    && (!sun_changed
                        || prev_center != Some(input.center_bits)
                        || prev_width != Some(input.width_bits));
                let scene_changed = ps.scene_gen != input.static_key.scene_gen;
                let static_casters_changed =
                    ps.hash != input.static_key.hash || ps.count != input.static_key.count;
                let dyn_changed = prev_dynamic != Some(input.dynamic_key);

                if sun_changed {
                    reasons.push(RefreshReason::SunMoved);
                }
                if cam_changed {
                    reasons.push(RefreshReason::CameraMoved);
                }
                if scene_changed {
                    reasons.push(RefreshReason::SceneOrPageChanged);
                }
                if static_casters_changed {
                    reasons.push(RefreshReason::StaticCastersChanged);
                }
                if dyn_changed {
                    let wind_changed = prev_wind != input.wind_hash;
                    let non_wind_changed = prev_non_wind != input.non_wind_hash;
                    if wind_changed {
                        reasons.push(RefreshReason::WindInvalidated);
                    }
                    if non_wind_changed || !wind_changed {
                        reasons.push(RefreshReason::DynamicCastersChanged);
                    }
                }
                if reasons.is_empty() {
                    if input.offline {
                        reasons.push(RefreshReason::OfflineFull);
                    } else if input.cut_or_reset {
                        reasons.push(RefreshReason::CutOrReset);
                    } else if input.cadence_due {
                        reasons.push(RefreshReason::CadencePolicy);
                    } else {
                        reasons.push(RefreshReason::Unknown);
                    }
                }
            }
        }
        Decision { action, reasons }
    }
}

/// The light view a live distant layer was drawn with. The sun of a day cycle
/// turns a little every tick and a walking camera moves every frame. Neither
/// shows in a wide texel at once, so the layer keeps its view for a while.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub center: Vec3,
    pub sun: Vec3,
}
impl Held {
    /// The view to draw with when it is the layer's turn, or `None` off turn.
    /// The held one stays until the sun has turned so far that the shadow of
    /// a caster half the width away moved one texel, or the focus is 1/128 of
    /// the width off. A sun four times as far off does not wait for the turn.
    pub fn next(held: Option<Self>, now: Self, width: f32, side: u32, turn: bool) -> Option<Self> {
        let Some(old) = held else { return Some(now) };
        let texels = old.sun.distance(now.sun) * 0.5 * side as f32;
        let away = old.center.distance(now.center) * 128. / width;
        if !turn && texels <= 4. && away <= 4. {
            return None;
        }
        Some(if texels <= 1. && away <= 1. { old } else { now })
    }
}

/// Texels that the sun may turn before a cascade up to 74 m takes a new view,
/// counted like those of `Held`. A soft edge hides more of a step.
const TURN: [f32; 2] = [0.5, 1.];

/// The held light view of the near, far or detail cascade. These draw their
/// moving casters in every frame, but what stands still only for a new view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near {
    pub center: Vec3,
    pub sun: Vec3,
    pub width: f32,
    /// A corner of the texel grid. The grid turns with the sun around this
    /// point, so near it no edge falls on other texels than before.
    grid: Vec3,
    /// Draws since the view was taken.
    draws: u32,
    /// The view before this one lasted, so this one probably will too and
    /// its still casters are worth a copy.
    pub lasts: bool,
}
impl Near {
    pub fn new(center: Vec3, sun: Vec3, width: f32) -> Self {
        Self { center, sun, width, grid: Vec3::ZERO, draws: 0, lasts: false }
    }
    /// The view to draw with. The held one stays until the sun has turned
    /// too far, the focus is 1/128 of the width off, or the width changed by
    /// 1/32. With `wait`, another cascade takes a new view in this frame, and
    /// a slow sun gives this one a little longer.
    pub fn next(self, now: Self, side: u32, soft: bool, wait: bool) -> Self {
        let turned = self.sun.distance(now.sun) * 0.5 * side as f32;
        let most = TURN[soft as usize] * if wait { 1.5 } else { 1. };
        if turned <= most
            && self.center.distance(now.center) <= self.width / 128.
            && (now.width - self.width).abs() <= self.width / 32.
        {
            return Self { draws: self.draws.saturating_add(1), ..self };
        }
        let grid = if self.sun == now.sun { self.grid } else { self.corner(now.center, side) };
        Self { grid, lasts: self.draws > 0, ..now }
    }
    /// The corner of the held texel grid next to `point`.
    fn corner(&self, point: Vec3, side: u32) -> Vec3 {
        let pitch = self.width / side as f32;
        let basis = light_basis(self.sun);
        let q = basis.transform_vector3(point - self.grid);
        let snapped = vec3((q.x / pitch).round() * pitch, (q.y / pitch).round() * pitch, q.z);
        self.grid + basis.transpose().transform_vector3(snapped)
    }
    pub fn clip(&self, side: u32) -> Mat4 {
        let on = |center| matrix(center, self.sun, self.width, side, 118.);
        if self.grid == Vec3::ZERO { on(self.center) } else { on(self.center - self.grid) * Mat4::from_translation(-self.grid) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// Distant cascades in use, after the near and far pair.
    pub distant: usize,
    /// Frames between two looks at the still casters of each distant cascade.
    /// Those that move are drawn in every frame once the others are kept.
    pub interval: [u32; DISTANT],
    /// Blocker search and filter taps of the soft filter, or zero.
    pub taps: [u32; 2],
    /// Whether the detail cascade is drawn and shaded.
    pub detail: bool,
}
impl Plan {
    pub fn new(compact: bool, offline: bool, cascades: bool, soft: bool) -> Self {
        let distant = match (cascades, compact) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => DISTANT,
        };
        // The compact profile keeps its single comparison per pixel.
        let taps = match (soft && !compact, offline) {
            (false, _) => [0, 0],
            (true, false) => [8, 12],
            (true, true) => [16, 24],
        };
        Self { distant, interval: if offline { [1, 1] } else if compact { [3, 3] } else { [2, 4] }, taps, detail: false }
    }
    pub fn width(layer: usize) -> f32 {
        WIDTHS[layer]
    }
    /// Cascades that the shader walks, including the near and far pair.
    pub fn count(&self) -> u32 {
        2 + self.distant as u32
    }
    /// A layer renders when its turn comes, on a cut, or when it has no
    /// depth yet. Offsetting by the layer keeps two refreshes off one frame.
    pub fn due(&self, layer: usize, frame: u32, fresh: bool) -> bool {
        layer < self.distant && (fresh || (frame + layer as u32) % self.interval[layer] == 0)
    }
    /// World radius around the focus inside which a caster can reach a
    /// distant layer's square at any sun azimuth, or zero for an unused layer.
    #[cfg(test)]
    pub fn casters(&self, layer: usize) -> f32 {
        if layer < self.distant { WIDTHS[layer] * 0.5 * std::f32::consts::SQRT_2 } else { 0. }
    }
    /// The same radius for the near and far pair, whose own caster rule
    /// is a distance from the eye. With distant cascades a far eye must not
    /// leave a hole around the focus, so the pair also takes these casters.
    pub fn pair(&self) -> f32 {
        if self.distant > 0 { 148. * 0.5 * std::f32::consts::SQRT_2 } else { 0. }
    }
    /// Shadows reach this far from the focus along the ground.
    pub fn reach(&self) -> f32 {
        if self.distant == 0 { 74. } else { WIDTHS[self.distant - 1] * 0.5 }
    }
}
/// The one camera that looks at the shadows, which may see so much at once
/// that the finer cascades show nothing the next wider one would not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    /// Distance to the centre of the cascades.
    pub away: f32,
    /// Metres across one pixel: up close, and more for each metre of distance.
    pub pixel: [f32; 2],
}
impl Eye {
    /// Texels per pixel from which on a finer cascade makes no difference, and
    /// from which on it comes back. In between it stays as it was, so that a
    /// camera at rest on the border does not switch.
    const FINE: [f32; 2] = [0.9, 1.];
    pub fn new(proj: Mat4, height: f32, away: f32) -> Self {
        let pixel = 2. / (proj.y_axis.y.abs() * height);
        Self { away, pixel: if proj.w_axis.w == 0. { [0., pixel] } else { [pixel, 0.] } }
    }
    /// Which cascades to leave out, given the texels of all in metres, with 0
    /// for those that aren't drawn, their widths, and which are left out now.
    pub fn leaves_out(&self, texels: [f32; 4], widths: [f32; 4], now: [bool; CASCADES]) -> [bool; CASCADES] {
        std::array::from_fn(|k| {
            let Some(&next) = texels.get(k + 1).filter(|&&t| t > 0.) else { return false };
            // The finer cascade has the most to show at its nearest place.
            let nearest = (self.away - 0.5 * widths[k]).max(0.);
            next <= Self::FINE[usize::from(now[k])] * (self.pixel[0] + self.pixel[1] * nearest)
        })
    }
}
/// The light view of a cascade that is left out. Every place lies outside, so
/// whoever looks for a shadow goes on to the next one.
pub const NOWHERE: Mat4 = Mat4::from_cols(Vec4::ZERO, Vec4::ZERO, Vec4::ZERO, Vec4::new(8., 8., 8., 1.));

/// Centre of the detail cascade: half its width along the view, or the
/// focus when that is nearer, so a camera close over the ground keeps the
/// ground it looks at inside the square.
pub fn detail_center(eye: Vec3, focus: Vec3) -> Vec3 {
    let ahead = focus - eye;
    let distance = ahead.length();
    if distance < 1e-4 { eye } else { eye + ahead * ((0.5 * DETAIL_WIDTH).min(distance) / distance) }
}
fn light_basis(sun: Vec3) -> Mat4 {
    let up = if sun.y.abs() > 0.992 { Vec3::Z } else { Vec3::Y };
    Mat4::look_to_rh(Vec3::ZERO, -sun, up)
}
/// Orthographic light view of a square `width` metres wide around
/// `center`, snapped to whole texels so a moving focus does not shimmer.
/// `reach` is how far the view extends toward and away from the sun.
pub fn matrix(center: Vec3, sun: Vec3, width: f32, res: u32, reach: f32) -> Mat4 {
    let basis = light_basis(sun);
    let pitch = width / res as f32;
    let q = basis.transform_point3(center);
    let eye = vec3((q.x / pitch).round() * pitch, (q.y / pitch).round() * pitch, q.z + reach);
    let view = Mat4::from_translation(-eye) * basis;
    let h = width * 0.5;
    Mat4::orthographic_rh(-h, h, -h, h, 0.01, 2. * reach + 11.) * view
}
/// Depth reach of a distant cascade. A low sun puts a caster at the edge
/// of the square about half a width nearer the light than the focus.
pub fn reach(width: f32) -> f32 {
    width * 0.5 + 96.
}
pub fn report(plan: &Plan, near: f32, side: u32, distant_side: u32) -> Value {
    let mut widths = vec![near, 148.];
    widths.extend((0..plan.distant).map(Plan::width));
    let texels: Vec<f32> = widths.iter().enumerate().map(|(i, w)| w / if i < 2 { side } else { distant_side } as f32).collect();
    let refresh = &[1, 1, plan.interval[0], plan.interval[1]][..plan.count() as usize];
    let detail = if plan.detail {
        json!({"enabled":true,"widthM":DETAIL_WIDTH,"texelM":DETAIL_WIDTH/distant_side as f32,"refreshFrames":1,
            "centre":"half its width along the view, or the focus when nearer","casters":"frustum-culled to the detail cascade"})
    } else {
        json!({"enabled":false})
    };
    json!({"cascades":plan.count(),"widthsM":widths,"texelM":texels,"reachM":plan.reach(),
        "resolution":[side,distant_side],"refreshFrames":refresh,"detail":detail,
        "filter":if plan.taps[1]>0{"blocker search and variable disk"}else{"fixed comparison"},
        "blockerTaps":plan.taps[0],"filterTaps":plan.taps[1],"softShadows":plan.taps[1]>0})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_add_cascades_and_overrides_restore_the_pair() {
        let standard = Plan::new(false, false, true, true);
        let compact = Plan::new(true, false, true, true);
        let film = Plan::new(false, true, true, true);
        assert_eq!((standard.count(), compact.count(), film.count()), (4, 3, 4));
        assert_eq!((standard.reach(), compact.reach()), (512., 192.));
        assert_eq!((standard.taps, compact.taps, film.taps), ([8, 12], [0, 0], [16, 24]));
        let pair = Plan::new(false, false, false, false);
        assert_eq!((pair.count(), pair.reach(), pair.taps), (2, 74., [0, 0]));
        assert!(!pair.due(0, 0, true));
        assert_eq!([pair.casters(0), compact.casters(1), pair.pair()], [0., 0., 0.]);
        assert!(standard.pair() > 104. && standard.pair() < standard.casters(0));
        assert!(standard.casters(1) > 512. * 1.41 && compact.casters(0) > 192. * 1.41);
        assert_eq!(report(&standard, 30., 2048, 2048)["widthsM"], json!([30., 148., 384., 1024.]));
        assert_eq!(report(&compact, 30., 1024, 1024)["refreshFrames"], json!([1, 1, 3]));
    }
    #[test]
    fn a_far_eye_leaves_out_what_the_next_cascade_shows_as_well() {
        let widths = [56., 148., 384., 1024.];
        let texels = widths.map(|w| w / 4096.);
        let proj = Mat4::perspective_rh(0.7, 16. / 9., 0.1, 4000.);
        let out = |away, height, now| Eye::new(proj, height, away).leaves_out(texels, widths, now);
        let count = |on: [bool; CASCADES]| on.iter().filter(|&&on| on).count();
        assert_eq!(count(out(60., 1440., [false; CASCADES])), 0);
        let far = out(1200., 1440., [false; CASCADES]);
        assert_eq!(far, [true, true, true, false, false]);
        // More pixels show more, and the widest one always stays.
        assert_eq!(out(1200., 2800., [false; CASCADES]), [true, true, false, false, false]);
        assert_eq!(out(1e6, 100., [false; CASCADES]), [true, true, true, false, false]);
        // On the way in and out it switches once, not back and forth.
        let border = (0..2000).map(|i| 200. + i as f32).find(|&d| out(d, 1440., [false; CASCADES])[2]).unwrap();
        assert!(out(border * 0.95, 1440., far)[2] && !out(border * 0.95, 1440., [false; CASCADES])[2]);
        assert!(!out(border * 0.8, 1440., far)[2]);
        // The pair alone, and a parallel view, whose pixels do not grow.
        let pair = Eye::new(proj, 1440., 1200.).leaves_out([texels[0], texels[1], 0., 0.], widths, [false; CASCADES]);
        assert_eq!(pair, [true, false, false, false, false]);
        let flat = Mat4::orthographic_rh(-500., 500., -300., 300., 0.1, 4000.);
        assert_eq!(count(Eye::new(flat, 1440., 0.).leaves_out(texels, widths, [false; CASCADES])), 3);
        let c = NOWHERE * vec4(3., -70., 900., 1.);
        assert!(c.w == 1. && c.x > 1. && c.y > 1. && c.z > 1.);
    }
    #[test]
    fn distant_layers_take_turns_and_film_refreshes_every_frame() {
        let plan = Plan::new(false, false, true, true);
        let turns: Vec<(bool, bool)> = (0..8).map(|f| (plan.due(0, f, false), plan.due(1, f, false))).collect();
        assert_eq!(turns.iter().filter(|t| t.0).count(), 4);
        assert_eq!(turns.iter().filter(|t| t.1).count(), 2);
        assert!(turns.iter().all(|t| !(t.0 && t.1)), "two distant layers rendered in one frame");
        assert!(plan.due(0, 1, true) && plan.due(1, 1, true));
        let film = Plan::new(false, true, true, true);
        assert!((0..5).all(|f| film.due(0, f, false) && film.due(1, f, false)));
    }
    #[test]
    fn a_distant_view_stays_until_a_slow_sun_or_the_focus_has_moved_a_little() {
        let (width, side) = (Plan::width(0), 2048);
        let at = |turned: f32, away: f32| Held { center: vec3(away, 0., 0.), sun: vec3(turned.cos(), turned.sin(), 0.) };
        let old = at(0., 0.);
        let next = |now, turn| Held::next(Some(old), now, width, side, turn);
        // One texel at half the width away.
        let texel = 2. / side as f32;
        assert_eq!(next(at(texel * 0.9, 2.9), false), None);
        assert_eq!(next(at(texel * 0.9, 2.9), true), Some(old));
        assert_eq!(next(at(texel * 1.1, 0.), false), None);
        assert_eq!(next(at(texel * 1.1, 0.), true), Some(at(texel * 1.1, 0.)));
        assert_eq!(next(at(0., 3.1), true), Some(at(0., 3.1)));
        // A fast sun, or a layer without depth, does not wait.
        assert_eq!(next(at(texel * 4.1, 0.), false), Some(at(texel * 4.1, 0.)));
        assert_eq!(Held::next(None, old, width, side, false), Some(old));
        // Nor does one whose focus went somewhere else.
        assert_eq!(next(at(0., 13.), false), Some(at(0., 13.)));
    }
    #[test]
    fn a_near_view_stays_under_a_slow_sun_and_its_texels_stay_near_the_focus() {
        let (width, side) = (18., 2048);
        let texel = 2. / side as f32;
        let sun = |turned: f32| vec3((0.7 + turned).cos(), (0.7 + turned).sin(), 0.2).normalize();
        let at = |turned: f32, away: f32| Near::new(vec3(410. + away, 2., -350.), sun(turned), width);
        let old = at(0., 0.);
        assert_eq!(old.clip(side), crate::lighting::shadow_matrix(old.center, old.sun, width, side));
        let next = |now, soft, wait| old.next(now, side, soft, wait);
        let stays = |view: Near| view.sun == old.sun && view.center == old.center && view.clip(side) == old.clip(side);
        assert!(stays(next(at(texel * 0.9, 0.13), true, false)));
        assert!(!stays(next(at(texel * 1.1, 0.), true, false)));
        assert!(stays(next(at(texel * 1.1, 0.), true, true)) && !stays(next(at(texel * 1.6, 0.), true, true)));
        assert!(!stays(next(at(0., 0.15), true, false)));
        assert!(!stays(next(at(texel * 0.6, 0.), false, false)) && stays(next(at(texel * 0.4, 0.), false, false)));
        assert!(!stays(next(Near { width: 19., ..at(0., 0.) }, true, false)));
        // Only a view after one that lasted keeps a copy of its still casters.
        let held = next(at(texel * 0.5, 0.), true, false);
        assert!(!next(at(texel * 2., 0.), true, false).lasts && held.next(at(texel * 2., 0.), side, true, false).lasts);
        // Whole texels lie between two views at the focus. Metres away the
        // grid turns by less than a texel.
        let mut view = held;
        for step in 1..40 {
            let new = view.next(at(texel * 1.2 * step as f32, 0.02 * step as f32), side, true, false);
            assert_ne!(new.sun, view.sun);
            let texels = |v: Near, p: Vec3| v.clip(side).project_point3(p) * side as f32 * 0.5;
            let off = |p: Vec3| {
                let moved = (texels(new, p) - texels(view, p)).truncate();
                (moved - moved.round()).abs().max_element()
            };
            // The first turn leaves the grid of the world's origin.
            if step > 1 {
                assert!(off(new.center) < 0.05, "{step}: {}", off(new.center));
            }
            view = new;
        }
    }
    #[test]
    fn a_wide_view_holds_low_sun_casters_and_snaps_to_texels() {
        let sun = vec3(0.86, 0.34, 0.38).normalize();
        let width = Plan::width(1);
        let clip = matrix(vec3(40., 2., -15.), sun, width, 2048, reach(width));
        // A tower at the edge of the square, toward the sun and away from it.
        for point in [vec3(40. + 500., 60., -15.), vec3(40. - 500., 0., -15.), vec3(40., 0., -15. + 505.)] {
            let p = clip.project_point3(point);
            assert!(p.x.abs() <= 1. && p.y.abs() <= 1. && (0. ..=1.).contains(&p.z), "{point} leaves the view at {p}");
        }
        // Moving the focus by less than half a texel leaves the view in place.
        let texel = width / 2048.;
        let a = matrix(vec3(0., 0., 0.), sun, width, 2048, reach(width));
        let b = matrix(vec3(texel * 0.2, 0., texel * 0.2), sun, width, 2048, reach(width));
        let (pa, pb) = (a.project_point3(Vec3::ZERO), b.project_point3(Vec3::ZERO));
        assert!((pa.x - pb.x).abs() < 1e-6 && (pa.y - pb.y).abs() < 1e-6);
        // The detail cascade sits half its width along the view, or on a
        // nearer focus.
        assert_eq!(detail_center(Vec3::ZERO, vec3(0., 0., -10.)), vec3(0., 0., -4.));
        assert_eq!(detail_center(vec3(0., 1.2, 0.), Vec3::ZERO), Vec3::ZERO);
        assert_eq!(DETAIL_WIDTH / 2048., 0.00390625);
        // The near pair keeps its original matrix.
        assert_eq!(crate::lighting::shadow_matrix(vec3(3., 1., 2.), sun, 148., 2048), matrix(vec3(3., 1., 2.), sun, 148., 2048, 118.));
    }
    #[test]
    fn ortho_frustum_culls_aabbs_and_spheres_conservatively() {
        let sun = vec3(0.54, 0.91, 0.34).normalize();
        let detail = Frustum::from_clip(matrix(vec3(0., 20., 0.), sun, DETAIL_WIDTH, 2048, 118.));
        let near = Frustum::from_clip(matrix(vec3(0., 20., 0.), sun, 18., 2048, 118.));
        // Object at cascade center hits both detail and near.
        assert!(detail.intersects_aabb(vec3(-0.5, 20., -0.5), vec3(0.5, 22., 0.5), 0.02));
        assert!(near.intersects_aabb(vec3(-0.5, 20., -0.5), vec3(0.5, 22., 0.5), 0.02));
        // Object 12 m sideways (perpendicular to sun) misses 8 m detail and 18 m near.
        let side = sun.cross(Vec3::Y).normalize();
        let far_side = vec3(0., 20., 0.) + side * 12.;
        assert!(!detail.intersects_aabb(far_side - Vec3::ONE, far_side + Vec3::ONE, 0.02));
        assert!(!near.intersects_aabb(far_side - Vec3::ONE, far_side + Vec3::ONE, 0.02));
        assert!(!detail.intersects_sphere(far_side, 1.5));
        // Object 7 m sideways misses 8 m detail (half=4m) but hits 18 m near (half=9m).
        let mid_side = vec3(0., 20., 0.) + side * 7.;
        assert!(!detail.intersects_aabb(mid_side - Vec3::ONE, mid_side + Vec3::ONE, 0.02));
        assert!(near.intersects_aabb(mid_side - Vec3::ONE, mid_side + Vec3::ONE, 0.02));
        // Tall caster 60 m toward the sun along the sun ray still casts into the 8 m detail square!
        let sunward = vec3(0., 20., 0.) + sun * 60.;
        assert!(detail.intersects_aabb(sunward - Vec3::ONE, sunward + Vec3::ONE, 0.02));
        assert!(detail.intersects_sphere(sunward, 1.0));
        // Caster 150 m toward the sun (beyond 118 m reach) is clipped by the light near plane.
        let past_near = vec3(0., 20., 0.) + sun * 150.;
        assert!(!detail.intersects_aabb(past_near - Vec3::ONE, past_near + Vec3::ONE, 0.02));
        // Inactive frustum rejects everything.
        assert!(!Frustum::default().intersects_aabb(vec3(-1., 19., -1.), vec3(1., 21., 1.), 0.02));
        assert!(!Frustum::default().intersects_sphere(vec3(0., 20., 0.), 100.));
    }
    #[test]
    fn a_layer_follows_what_moves_between_two_turns() {
        let still = StaticKey { scene_gen: 1, hash: 7, count: 3, ..Default::default() };
        let moving = |hash| DynamicKey { hash, count: 1 };
        let mut cache = CascadeCache::default();
        assert!(!cache.keeps_still());
        assert_eq!(cache.decide(still, moving(1), false, true, true), Action::Full);
        // Nothing to lay the movers over yet.
        assert!(!cache.keeps_still());
        assert_eq!(cache.decide(still, moving(2), false, true, true), Action::BuildStaticAndCompose);
        assert!(cache.keeps_still());
        assert_eq!(cache.follow(moving(3), 0, 3).action, Action::ComposeOverStatic);
        assert_eq!(cache.follow(moving(3), 0, 3).action, Action::Skip);
        // The next turn finds the layer as the last of these frames left it.
        assert_eq!(cache.decide(still, moving(3), false, true, true), Action::Skip);
        assert_eq!(cache.follow(moving(4), 0, 4).reasons, [RefreshReason::DynamicCastersChanged]);
        cache.release_static();
        assert!(!cache.keeps_still());
    }
    #[test]
    fn cascade_cache_skips_unchanged_and_splits_static_from_dynamic() {
        let sun = vec3(0.54, 0.91, 0.34).normalize();
        let clip_a = matrix(Vec3::ZERO, sun, 384., 2048, reach(384.));
        let clip_b = matrix(vec3(10., 0., 0.), sun, 384., 2048, reach(384.));
        let sk_a = StaticKey::new(clip_a, sun, 0, 111, 50);
        let sk_b = StaticKey::new(clip_b, sun, 0, 222, 50);
        let dk_0 = DynamicKey { hash: 0, count: 0 };
        let dk_1 = DynamicKey { hash: 901, count: 1 };
        let dk_2 = DynamicKey { hash: 902, count: 1 };

        let mut c = CascadeCache::default();
        // Frame 0: cold -> Full.
        assert_eq!(c.decide(sk_a, dk_1, false, true, false), Action::Full);
        assert!(!c.has_static_texture);
        // Frame 1: nothing changed -> Skip (no static texture allocated!).
        assert_eq!(c.decide(sk_a, dk_1, false, true, false), Action::Skip);
        assert!(!c.has_static_texture);
        // Frame 2: static unchanged, dynamic actor animated -> BuildStaticAndCompose.
        assert_eq!(c.decide(sk_a, dk_2, false, true, false), Action::BuildStaticAndCompose);
        assert!(c.has_static_texture);
        // Frame 3: dynamic animates again -> ComposeOverStatic (reuses static cache!).
        assert_eq!(c.decide(sk_a, dk_1, false, true, false), Action::ComposeOverStatic);
        // Frame 4: dynamic actor leaves cascade -> ComposeOverStatic once to erase shadow!
        assert_eq!(c.decide(sk_a, dk_0, false, true, false), Action::ComposeOverStatic);
        // Frame 5: still empty -> Skip!
        assert_eq!(c.decide(sk_a, dk_0, false, true, false), Action::Skip);
        // A budget cut discards only the backup. If the live image still
        // matches it remains valid, but returning demand must rebuild the
        // backup before any copy, even for the same static key.
        let mut evicted = c;
        evicted.release_static();
        assert!(!evicted.has_static_texture);
        assert_eq!(evicted.decide(sk_a, dk_0, false, true, false), Action::Skip);
        assert_eq!(evicted.decide(sk_a, dk_1, false, false, false), Action::Full);
        assert_eq!(evicted.decide(sk_a, dk_2, false, true, false), Action::BuildStaticAndCompose);
        assert_eq!(evicted.decide(sk_a, dk_1, false, true, false), Action::ComposeOverStatic);
        // Frame 6: camera moves / static changes -> Full (hysteresis avoids thrashing static cache).
        assert_eq!(c.decide(sk_b, dk_1, false, true, false), Action::Full);
        // Frame 7: page arrival bumps scene_gen -> scene_changed & Full.
        assert!(!c.scene_changed(0) && c.scene_changed(1));
        let sk_page = StaticKey::new(clip_b, sun, 1, 222, 50);
        assert_eq!(c.decide(sk_page, dk_1, false, true, false), Action::Full);
        // A held view keeps static depth from its first draw, unless nothing
        // moves in it and the live depth alone will do.
        let mut held = c;
        assert_eq!(held.decide(sk_a, dk_1, false, true, true), Action::BuildStaticAndCompose);
        assert_eq!(held.decide(sk_a, dk_2, false, true, true), Action::ComposeOverStatic);
        assert_eq!(held.decide(sk_b, dk_0, false, true, true), Action::Full);
        // Offline / cut always forces Full and never allocates static texture.
        let mut offline = CascadeCache::default();
        assert_eq!(offline.decide(sk_a, dk_1, true, false, false), Action::Full);
        assert_eq!(offline.decide(sk_a, dk_1, true, false, false), Action::Full);
        assert!(!offline.has_static_texture);
    }

    #[test]
    fn refresh_reasons_distinguish_camera_sun_wind_dynamic_and_unknown() {
        let sun_a = vec3(0.54, 0.91, 0.34).normalize();
        let sun_b = vec3(0.35, 0.90, 0.26).normalize();
        let center_a = Vec3::ZERO;
        let center_b = vec3(12., 0., 0.);
        let clip_a = matrix(center_a, sun_a, 148., 2048, 118.);
        let clip_cam = matrix(center_b, sun_a, 148., 2048, 118.);
        let clip_sun = matrix(center_b, sun_b, 148., 2048, 118.);

        let mk = |clip, sun, center: Vec3, scene_gen, sh, sc, dh, dc, wh, nwh| RefreshInput {
            static_key: StaticKey::new(clip, sun, scene_gen, sh, sc),
            dynamic_key: DynamicKey { hash: dh, count: dc },
            center_bits: center.to_array().map(f32::to_bits),
            width_bits: 148f32.to_bits(),
            wind_hash: wh,
            non_wind_hash: nwh,
            force_full: false,
            cut_or_reset: false,
            offline: false,
            allow_static_cache: true,
            held: false,
            places: sh,
            others: 0,
            sway_turns: 0,
            cadence_due: false,
        };

        let mut c = CascadeCache::default();
        // Cold start
        let d0 = c.decide_explained(mk(clip_a, sun_a, center_a, 0, 10, 5, 0, 0, 0, 0));
        assert_eq!(d0.action, Action::Full);
        assert_eq!(d0.reasons, vec![RefreshReason::ColdStart]);

        // Unchanged -> Skip
        let d1 = c.decide_explained(mk(clip_a, sun_a, center_a, 0, 10, 5, 0, 0, 0, 0));
        assert_eq!(d1.action, Action::Skip);
        assert_eq!(d1.reasons, vec![RefreshReason::Unchanged]);

        // Wind only -> WindInvalidated (no false dynamic door or camera blame)
        let d2 = c.decide_explained(mk(clip_a, sun_a, center_a, 0, 10, 5, 701, 2, 701, 0));
        assert_eq!(d2.action, Action::BuildStaticAndCompose);
        assert_eq!(d2.reasons, vec![RefreshReason::WindInvalidated]);

        // Door moves while wind constant -> DynamicCastersChanged only
        let d3 = c.decide_explained(mk(clip_a, sun_a, center_a, 0, 10, 5, 702, 3, 701, 99));
        assert_eq!(d3.action, Action::ComposeOverStatic);
        assert_eq!(d3.reasons, vec![RefreshReason::DynamicCastersChanged]);

        // Camera moves only (same static casters & dynamic state) -> CameraMoved
        let d4 = c.decide_explained(mk(clip_cam, sun_a, center_b, 0, 10, 5, 702, 3, 701, 99));
        assert_eq!(d4.action, Action::Full);
        assert_eq!(d4.reasons, vec![RefreshReason::CameraMoved]);

        // Sun moves only (camera still at center_b) -> SunMoved (not CameraMoved!)
        let d5 = c.decide_explained(mk(clip_sun, sun_b, center_b, 0, 10, 5, 702, 3, 701, 99));
        assert_eq!(d5.action, Action::Full);
        assert_eq!(d5.reasons, vec![RefreshReason::SunMoved]);

        // Forced refresh with identical inputs and no cut/offline/cadence -> Unknown!
        let mut mystery = mk(clip_sun, sun_b, center_b, 0, 10, 5, 702, 3, 701, 99);
        mystery.force_full = true;
        let d6 = c.decide_explained(mystery);
        assert_eq!(d6.action, Action::Full);
        assert_eq!(d6.reasons, vec![RefreshReason::Unknown]);

        // Casters that only took another detail level wait. A caster that
        // came, went or moved does not.
        let mut c = CascadeCache::default();
        let at = |sh, places, sc, dh, wh, nwh, sway_turns| RefreshInput {
            places,
            others: 0,
            sway_turns,
            ..mk(clip_a, sun_a, center_a, 0, sh, sc, dh, 2, wh, nwh)
        };
        assert_eq!(c.decide_explained(at(10, 1, 5, 1, 1, 7, 0)).action, Action::Full);
        for _ in 1..DETAIL_TURNS {
            assert_eq!(c.decide_explained(at(11, 1, 5, 1, 1, 7, 0)).action, Action::Skip);
        }
        assert_eq!(c.decide_explained(at(11, 1, 5, 1, 1, 7, 0)).reasons, vec![RefreshReason::StaticCastersChanged]);
        assert!(c.decide_explained(at(12, 2, 5, 1, 1, 7, 0)).action.draws_static());
        assert!(c.decide_explained(at(13, 2, 6, 1, 1, 7, 0)).action.draws_static());
        // Plants that only sway wait their turns, but not beside a caster
        // that moves.
        assert!(c.decide_explained(at(13, 2, 6, 2, 2, 7, 3)).reasons == vec![RefreshReason::CadenceHold]);
        assert!(c.decide_explained(at(13, 2, 6, 3, 3, 7, 3)).reasons == vec![RefreshReason::CadenceHold]);
        assert_eq!(c.decide_explained(at(13, 2, 6, 4, 4, 7, 3)).action, Action::BuildStaticAndCompose);
        assert_eq!(c.decide_explained(at(13, 2, 6, 5, 5, 8, 3)).action, Action::ComposeOverStatic);

        // Explicit scene invalidation reports SceneOrPageChanged, not ColdStart
        c.invalidate();
        let d7 = c.decide_explained(mk(clip_sun, sun_b, center_b, 1, 10, 5, 702, 3, 701, 99));
        assert_eq!(d7.action, Action::Full);
        assert_eq!(d7.reasons, vec![RefreshReason::SceneOrPageChanged]);
    }
}
