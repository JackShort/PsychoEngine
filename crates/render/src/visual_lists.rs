//! The lists that a frame is drawn from, and how the pieces of the actors get
//! into them.
//!
//! In a city nearly every actor rests, and what it shows is known from the last
//! frame. What is left is to ask where it is seen, and that depends on no other
//! actor. So groups of neighbours do it on all threads, each into lists of its
//! own, and `Turns` joins them. An actor that does not rest needs what all share,
//! such as the table of joints, and is worked out alone. It has its turn between
//! those that came before and after it, so every list has the order of the
//! actors, whoever rests, and does not depend on the number of threads.
use super::*;
use crate::{cascades::{CASCADES, DISTANT, Frustum, Gather}, materials::custom::Parameters, nearby::Nearby, rig::View, shadow_attribution::RawCasterSubmission, shadows::Caster, sun_tiles::Still};
use world::Presentation;

/// Actors in a group. Enough for a thread to be worth its waking, and few enough
/// that no thread waits long for the last one.
const GROUP: usize = 256;

/// What the pieces of a frame are asked against, the same for all.
pub(super) struct Env<'a> {
    pub catalog: &'a Catalog,
    pub sight: Sight<'a>,
    /// Of the parts that the player holds.
    pub vm_sight: Option<Sight<'a>>,
    pub has_viewmodels: bool,
    pub model_bias: f32,
    pub aim: demand::Aim,
    pub boxes: Option<crate::rig::BoxTest>,
    pub sun: Option<[Frustum; CASCADES]>,
    /// A lamp or a cascade needs shadows from stationary props this frame.
    pub still_casters: bool,
    pub still_maps: u8,
    /// What the map of soft shadows holds.
    pub haze: Option<Frustum>,
    /// See `Planner::picture`.
    pub picture: u32,
    pub lamps: Option<&'a Nearby>,
    pub focus: Vec3,
    pub pair: f32,
    pub wind: f32,
    pub wind_clock: f32,
    pub bends: &'a [crate::bends::Row],
    pub bends_moving: bool,
    pub seconds: f32,
    pub reset: bool,
    pub lit: bool,
    pub filming: bool,
    pub advancing: bool,
    pub strands: bool,
    /// Whether somebody wants the pieces that nothing sees, too.
    pub gathers: bool,
    pub audit: bool,
    pub attributes: bool,
    /// See `Detail::turn`.
    pub turn: u64,
    pub traced_sent: u64,
    /// The boxes in the bounce light beyond which a piece is one box.
    pub split_limit: usize,
    pub available: usize,
    pub frame: Option<[f64; 3]>,
    pub previous: boxes::Previous<'a>,
    /// Without per-actor preview overrides, a hidden actor needs only its placement.
    pub dormant: Option<&'a world::arcade::Shown<'a>>,
    /// By actor, whether something simulated belongs to it, and by model,
    /// whether its simulated meshes are being fitted. Empty if there is nothing.
    pub simulated: &'a [bool],
    pub fitting: &'a [bool],
    /// By model, whether its strands are still being tied to its cards.
    pub tying: &'a [bool],
}
/// The actor that a part belongs to.
pub(super) struct Who<'a> {
    pub root: usize,
    pub part: usize,
    pub id: &'a str,
    pub tag: u32,
    /// Whether the game can move it, or a hand or a live change has. See `Root::wanders`.
    pub driven: bool,
    pub breaks: bool,
    /// Whether anything moves it or an animation does.
    pub animated: bool,
    /// Metres that the actor adds to the distance by which its see-through pieces are sorted.
    pub sort_offset: f32,
}
/// What the cameras ask of one part. Decide first and submit the requests
/// only once its mesh and material are known to be ready for this view.
struct Projection<'a> {
    sight: Option<Sight<'a>>,
    view: &'a View,
    visible: bool,
    px: f32,
    high: bool,
    step: u8,
    request: Option<u32>,
    finer: Option<u32>,
}
impl<'a> Projection<'a> {
    fn new(env: &Env<'a>, part: &Part, model: &Model, loaded: Option<u32>, bounds: Bounds, seen: Bounds) -> Self {
        let center = bounds.center();
        let r = bounds.radius();
        // Refine, sort and estimate texel demand for the view that
        // sees this part largest. Viewmodel parts cull and LOD against
        // the dedicated viewmodel frustum (independent FOV and tight near clip).
        let active_sight = if part.viewmodel { env.vm_sight } else { Some(env.sight) };
        let (view, visible, px) = if let Some(s) = active_sight {
            let view = s.nearest(center, r + 0.05);
            let distance = center.distance(view.eye);
            let visible = match &env.boxes {
                Some(planes) if !part.viewmodel => planes.visible(seen.lo, seen.hi, 0.05),
                _ => s.visible_box(seen.lo, seen.hi, 0.05),
            };
            let min_dist = if part.viewmodel { 0.01 } else { 0.05 };
            let px = 2. * r * view.px / (distance - 0.3 * r).max(min_dist);
            (view, visible, px)
        } else {
            (env.sight.first(), false, 0.)
        };
        Self::at(env, model, loaded, active_sight, view, visible, px, part.slot, part.drawn, part.high, part.step)
    }
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn at(env: &Env<'a>, model: &Model, loaded: Option<u32>, active_sight: Option<Sight<'a>>, view: &'a View, visible: bool, px: f32, slot: usize, drawn: bool, high: bool, step: u8) -> Self {
        // A film's choice after a cut and the obstacles of a simulation
        // step must be independent of the level the last picture chose.
        let clear = env.advancing || (env.reset || !drawn) && env.filming;
        let (mut high, mut step) = if clear { (false, 0) } else { (high, step) };
        let (mut request, mut finer) = (None, None);
        if let Some(detail) = &model.detail {
            let compact = model_threshold(view, env.model_bias);
            let limit = detail.threshold * compact;
            let near = visible && px >= limit * 0.65;
            request = (near && loaded.is_none()).then_some(detail.page);
            finer = (model.page.is_some() && (near || high)).then_some(detail.page);
            if !env.advancing {
                step = model.step(px / compact, if high { step } else { u8::MAX });
                let wanted = px >= limit * if high { 0.82 } else { 1. };
                high = wanted && loaded.is_some() && !env.fitting.get(slot).is_some_and(|&f| f);
            }
        }
        Self { sight: active_sight, view, visible, px, high, step, request, finer }
    }
    fn apply(&self, env: &Env, part: &mut Part, out: &mut Lists) {
        part.refracts = env.filming || part.viewmodel || refracts(self.px, part.refracts);
        (part.high, part.step) = (self.high, self.step);
        if let Some(page) = self.request { out.requests.push(page); }
        if let Some(page) = self.finer { out.finer.push(page); }
    }
}
/// Tests shared by the complete walk and the skinned worker jobs. They
/// depend on the current cameras and lamps, never last frame's visibility.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ShadowTests {
    cascades: [bool; CASCADES],
    shadow: bool,
}
impl ShadowTests {
    fn new(env: &Env, part: &Part, keyed: bool, bounds: Bounds, seen: Bounds) -> Self {
        let mut cascades = [false; CASCADES];
        if let Some(frustums) = &env.sun && part.casts {
            for (k, frustum) in frustums.iter().enumerate() {
                cascades[k] = frustum.intersects_aabb(seen.lo, seen.hi, PAD);
            }
        }
        let center = bounds.center();
        let shadow = (env.sun.is_none() || keyed) && part.casts && match env.lamps {
            Some(lamps) => lamps.reaches(center, bounds.half()),
            None => {
                let r = bounds.radius();
                env.sight.distance(center) <= 140. + r
                    || env.pair > 0. && center.distance(env.focus) <= env.pair + r
            }
        };
        Self { cascades, shadow }
    }
}
/// A worker can project an ordinary skin after fitting the bones. It
/// records what to request, but the ordered pass still submits it.
pub(super) struct SkinView {
    pub bounds: Bounds,
    shadows: ShadowTests,
    visible: bool,
    px: f32,
    high: bool,
    step: u8,
    request: Option<u32>,
    finer: Option<u32>,
}
impl SkinView {
    fn new(env: &Env, part: &Part, model: &Model, gpu: &SourceModel, keyed: bool, bounds: Bounds) -> Self {
        let Projection { visible, px, high, step, request, finer, .. } =
            Projection::new(env, part, model, gpu.loaded, bounds, bounds);
        let shadows = ShadowTests::new(env, part, keyed, bounds, bounds);
        Self { bounds, shadows, visible, px, high, step, request, finer }
    }
    fn projection<'a>(&self, env: &Env<'a>) -> Projection<'a> {
        debug_assert!(env.boxes.is_some());
        Projection {
            sight: Some(env.sight), view: env.sight.first(), visible: self.visible,
            px: self.px, high: self.high, step: self.step, request: self.request, finer: self.finer,
        }
    }
}
/// Complete material and shadow work for a projected rig. Upload and
/// proxy allocation still happen in actor order. The palette index in
/// each draw is relative to the part until then.
pub(super) struct Section {
    pub made: Option<(rest::Made, rest::Hits)>,
    pub culled: bool,
    pub light: Option<rest::Leaves>,
    pub held: bool,
    pub limit: usize,
}
impl SkinView {
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &self, env: &Env, root: &Root, part: &Part, model: &Model, gpu: &SourceModel,
        world: Mat4, moved: Option<beat::Moved>, stand: &ready::Stand, custom: Option<&Parameters>,
        bounds: &[Bounds], stamps: &mut samples::Stamps, sections: &mut Vec<Section>,
    ) -> Range<usize> {
        let state = &stand.state;
        if !part.trees.is_empty() || !part.broken_traced.is_empty() || part.rest.is_some()
            || part.form.is_some() || !root.dress.as_ref().is_some_and(|d| d.matches(state))
        {
            return 0..0;
        }
        let now = Now {
            view: env.sight.first(), sight: Some(env.sight), visible: self.visible, shadow_only: part.shadow_only,
            px: self.px, diameter: 2. * self.bounds.radius(), cascades: self.shadows.cascades,
            shadow: self.shadows.shadow, tested_piece: model.pieces.len() == 1,
            section_mask: if stand.driven { state.section_mask } else { part.section_mask },
            rigged: true, dynamic: true, moved: part.moved, broken: false, rests: false,
            traced_active: false, broken_traced: false,
        };
        let first = sections.len();
        let mut rows = None;
        let mut prefix = None;
        let level = (self.high, self.step);
        stamps.clear();
        for (i, &b) in bounds.iter().enumerate() {
            let mut section = Section { made: None, culled: false, light: None, held: false, limit: 0 };
            if now.hides(i) {
                sections.push(section);
                continue;
            }
            let Some(paint) = part.paints.fixed(level, i, custom)
                .filter(|p| p.slab.is_none() && model.pieces[i].tress.is_none())
            else {
                // No state has changed; the entire actor takes the general path.
                sections.truncate(first);
                return 0..0;
            };
            if !paint.unseen {
                let shade = if now.view.compact { paint.shade.round() } else { paint.shade };
                let haze = now.is_haze(env, paint.blend, paint.custom[0]);
                let shadows = if shade > 0. { now.casts(env, b, b, false, haze) } else { Default::default() };
                let hits = rest::Hits { visible: now.in_view(env, b), ..shadows };
                if hits.any() {
                    let joint = part.pose.starts[model.pieces[i].skin.unwrap()];
                    let made = make_draw(
                        model, gpu, part, i, root.tag, world, level, env.sight, paint, shade, paint.cutoff,
                        false, haze, 0, 0, false, None, hits.near || hits.sun(), env.frame, None,
                        Some(joint), &mut rows, &mut prefix, stamps,
                    );
                    section.made = Some((made, hits));
                } else {
                    section.culled = true;
                }
                let solid = moved.map_or(b, |m| m.along(part.held.as_ref().unwrap().rows[i].solid));
                if part.gi && !root.home.as_ref().is_some_and(|h| h.far)
                    && paint.coverage > 0. && paint.opacity > 0.45 && solid.radius() > 0.015
                {
                    let volume = &gpu.volume[i];
                    section.limit = volume.probe_budget(world, env.split_limit, env.available);
                    if moved.is_some() {
                        section.held = true;
                    } else if !paint.sheer {
                        let bones = if env.split_limit == 0 { &volume.compact_occluders } else { &volume.occluders };
                        let divides = bones.len() > 1 && volume.rest.transform(world).radius() > 0.4;
                        let whole = |b: Bounds, coverage: f32| {
                            if coverage <= 0. { return None; }
                            let (lo, hi) = rest::thick(b);
                            let mut proxy = BoxProxy::bounds(lo, hi, paint.albedo.clamp(Vec3::ZERO, Vec3::ONE), root.tag, paint.power);
                            if coverage < 1. { proxy.albedo[3] = -coverage; }
                            if paint.leafy { proxy = proxy.leaves(); }
                            Some((proxy.envelope(root.tag), None))
                        };
                        let mut split = vec![];
                        if divides && (root.beat.every > 1 || bones.len() <= section.limit) {
                            let start = part.pose.starts[model.pieces[i].skin.unwrap()];
                            split.reserve(bones.len());
                            split.extend(bones.iter().filter_map(|&(bone, bounds, fill)| {
                                let joint = part.pose.joints[start + bone];
                                if joint == Mat4::ZERO { return None; }
                                whole(bounds.transform(world * joint), fill * paint.coverage)
                            }));
                        }
                        let one = whole(b, volume.filled(None, volume.rest, world, paint.coverage));
                        section.light = Some(rest::Leaves::new(one, split, if divides { bones.len() } else { usize::MAX }));
                    }
                }
            }
            sections.push(section);
        }
        first..sections.len()
    }
}

/// Only fixed, single-part roots can use a retained draw. Keep their rows
/// consecutive without reserving one for each animated actor, pooled effect
/// or streamed placement. A root's address still identifies the row to
/// invalidate when a mesh reloads or a placement changes.
#[derive(Default)]
pub(super) struct Props {
    slots: Vec<usize>,
    rows: Vec<Option<Prop>>,
}
impl Props {
    pub(super) fn clear(&mut self) {
        self.slots.clear();
        self.rows.clear();
    }
    pub(super) fn fit(&mut self, roots: &[Root], catalog: &Catalog) {
        if self.slots.len() == roots.len() { return; }
        self.clear();
        let mut count = 0;
        self.slots.extend(roots.iter().map(|root| {
            // Temporary visibility, placement edits and page residency do
            // not change which roots are eligible for this cache.
            if root.controller.is_some() || root.rigged || root.breaks
                || !matches!(root.parts.as_slice(), [part] if part.form.is_none() && !part.viewmodel && catalog.models[part.slot].pieces.len() == 1)
            {
                return usize::MAX;
            }
            count += 1;
            count - 1
        }));
        self.rows.resize_with(count, || None);
    }
    #[inline]
    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut Option<Prop>> {
        self.rows.get_mut(*self.slots.get(index)?)
    }
    #[cfg(test)]
    fn get(&self, index: usize) -> Option<&Prop> {
        self.rows.get(*self.slots.get(index)?)?.as_ref()
    }
}
/// Compact facts about a stationary, single-piece prop. In particular, an
/// unseen one needs no chase through part, pose, rest and material for the
/// bounce light. It still asks for its pages and casts into every active map.
pub(super) struct Prop {
    slot: usize,
    bounds: Bounds,
    radius: f32,
    base: u32,
    fine: Option<(u32, u8)>,
    epoch: Option<u64>,
    piece: std::sync::Arc<rest::Prepared>,
    /// The prepared draw travels with its prop, keeping runs of visible
    /// placements sequential even when the rest poses were made far apart.
    made: rest::Made,
    drawn: bool,
    refracts: bool,
    step: u8,
    casts: bool,
    shadow_only: bool,
    traced: bool,
    shade: bool,
    moved: u32,
    sort: f32,
    solid: bool,
    leaves: bool,
}
impl Prop {
    fn of(part: &Part, bounds: Bounds, base: u32, fine: Option<(u32, u8)>, traced: bool, row: &rest::Row) -> Option<Self> {
        let piece = row.prepared.as_ref()?;
        let made = &piece.made;
        if made.haze || made.bulges || made.custom_masked || made.wind { return None; }
        Some(Self {
            slot: part.slot, bounds, radius: bounds.radius(), base, fine,
            epoch: row.program.stationary()?, piece: piece.clone(), made: *made,
            drawn: part.drawn, refracts: part.refracts, step: part.step,
            casts: part.casts, shadow_only: part.shadow_only, traced,
            shade: made.shade > 0., moved: part.moved, sort: part.sort_offset, solid: false,
            leaves: piece.leaves.is_some(),
        })
    }
    fn draw(&mut self, out: &mut Lists, index: usize, root: &mut Root, env: &Env, models: &[SourceModel], custom: Option<&Parameters>) -> bool {
        let Some(boxes) = &env.boxes else { return false };
        let gpu = &models[self.slot];
        if gpu.base != Some(self.base)
            || self.epoch.is_some() && self.epoch != custom.map(Parameters::epoch)
            || env.simulated.get(index).is_some_and(|&s| s) { return false; }
        let model = &env.catalog.models[self.slot];
        let b = self.bounds;
        let view = env.sight.first();
        let squared = b.center().distance_squared(view.eye);
        let px = 2. * self.radius * view.px / (squared.sqrt() - 0.3 * self.radius).max(0.05);
        // A piece that passed at the smaller margin also passes at the
        // larger one. Try first what was likeliest in the last picture.
        let seen = self.drawn && boxes.visible(b.lo, b.hi, 0.04);
        let visible = seen || boxes.visible(b.lo, b.hi, 0.05);
        let shown = seen || (!self.drawn && visible && boxes.visible(b.lo, b.hi, 0.04));
        let p = Projection::at(env, model, gpu.loaded, Some(env.sight), view, visible, px, self.slot, self.drawn, self.fine.is_some(), self.step);
        if gpu.loaded.filter(|_| p.high).map(|page| (page, p.step)) != self.fine { return false; }
        if let Some(page) = p.request { out.requests.push(page); }
        if let Some(page) = p.finer { out.finer.push(page); }
        let glass = env.filming || refracts(px, self.refracts);
        if (self.drawn, self.step, self.refracts) != (visible, p.step, glass) {
            (self.drawn, self.step, self.refracts) = (visible, p.step, glass);
            let part = &mut root.parts[0];
            (part.drawn, part.step, part.refracts) = (visible, p.step, glass);
        }
        if self.leaves {
            out.stationary(&self.piece, env);
        }
        let camera = shown && !self.shadow_only;
        let shadow = self.casts && (env.sun.is_none() || out.keys.is_some());
        let mut hits = if !self.shade || !self.casts {
            rest::Hits::default()
        } else if self.moved == 0 && !shadow {
            env.stationary(b)
        } else {
            self.now(env, visible, px, shadow).casts(env, b, b, true, false)
        };
        if !hits.near && !hits.sun() {
            if !camera {
                out.stats.culled += 1;
                return true;
            }
            if self.solid {
                let made = &self.made;
                out.ordinary(env, b, b, made, custom, sorted_at(squared, self.sort), p.high, &made.object);
                out.stats.visible += 1;
                return true;
            }
        }
        hits.visible = camera;
        let now = self.now(env, visible, px, shadow);
        self.submit(out, index, root, env, model, gpu, custom, &now, hits);
        true
    }
    fn now<'a>(&self, env: &Env<'a>, visible: bool, px: f32, shadow: bool) -> Now<'a> {
        Now {
            view: env.sight.first(), sight: Some(env.sight), visible, shadow_only: self.shadow_only, px, diameter: self.radius * 2.,
            cascades: [self.casts; CASCADES], shadow, tested_piece: false,
            section_mask: u32::MAX, rigged: false, dynamic: false, moved: self.moved, broken: false,
            rests: true, traced_active: self.traced, broken_traced: false,
        }
    }
    /// Keep the full submission's matrices and casting state off the fast path.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn submit(&mut self, out: &mut Lists, index: usize, root: &mut Root, env: &Env, model: &Model,
              gpu: &SourceModel, custom: Option<&Parameters>, now: &Now, hits: rest::Hits) {
        let made = &self.made;
        let b = self.bounds;
        let part = &mut root.parts[0];
        let matrix = part.previous[0];
        let who = Who { root: index, part: 0, id: &root.id, tag: root.tag, driven: false, breaks: false, animated: false, sort_offset: 0. };
        let sent = rest::Sent { made: *made, hits, matrix, old: matrix, bounds: b, reach: b, joints: 0, morph: 0, sim: false };
        out.stats.visible += usize::from(hits.visible);
        out.piece(env, &who, now, custom, part, model, gpu, 0, sent);
        // Once the glow settles, drawing only to the camera has no pose,
        // material or history to update until this row changes.
        self.solid = part.glow[0].ttl == 0 && !made.clear && !made.strand && made.family != 2 && made.family != 3
            && !part.cluster_jobs.first().is_some_and(Option::is_some);
    }
}

impl Env<'_> {
    /// Only cascades that have to redraw the static depth see these pieces.
    #[inline]
    fn stationary(&self, reach: Bounds) -> rest::Hits {
        let mut hits = rest::Hits::default();
        let mut todo = self.still_maps;
        if todo != 0 && let Some(maps) = &self.sun {
            while todo != 0 {
                let k = todo.trailing_zeros() as usize;
                todo &= todo - 1;
                hits.cascades[k] = maps[k].intersects_aabb(reach.lo, reach.hi, PAD);
            }
        }
        hits
    }
}
/// Where a part is seen in this frame and how it is drawn.
pub(super) struct Now<'a> {
    pub view: &'a View,
    sight: Option<Sight<'a>>,
    pub visible: bool,
    shadow_only: bool,
    /// Its size on screen in pixels.
    pub px: f32,
    diameter: f32,
    cascades: [bool; CASCADES],
    shadow: bool,
    /// The part and piece have identical shadow bounds, and choose has
    /// already tested them. Fixed props defer those tests until submission.
    tested_piece: bool,
    pub section_mask: u32,
    pub rigged: bool,
    pub dynamic: bool,
    /// See `Part::moved`.
    moved: u32,
    pub broken: bool,
    pub rests: bool,
    /// Whether the traced scene shows some of it, and whether these are the pieces it broke into.
    pub traced_active: bool,
    pub broken_traced: bool,
}
/// Authored conventional shadow geometry at the light's sampling density.
/// The camera's choice is an upper bound. Use the part's diameter, never an
/// individual wheel or hand: all sections of the model change together.
fn sun_range(
    model: &Model, piece: usize, camera_step: u8, pixels: f32,
    base: Option<u32>, loaded: Option<u32>, camera_count: u32,
) -> Option<(u32, u32, bool)> {
    let detail = model.detail.as_ref()?;
    if !pixels.is_finite() || pixels <= 0. {
        return None;
    }
    let coarse = pixels < detail.threshold;
    let (start, count) = if coarse {
        let p = &model.pieces[piece];
        (base? + p.first, p.count)
    } else {
        let step = model.step(pixels, u8::MAX);
        if step <= camera_step {
            return None;
        }
        let [first, n] = model.range(step, piece);
        (loaded? + first, n)
    };
    // Never remove a caster because a section lacks a simpler mesh.
    (count > 0 && count < camera_count).then_some((start, count, coarse))
}

const PAD: f32 = 0.02;

fn model_threshold(view: &View, bias: f32) -> f32 {
    if view.compact { 1.23 * bias } else { 1. }
}
impl Now<'_> {
    /// Whether a piece belongs to a section that is not shown.
    pub fn hides(&self, i: usize) -> bool {
        cfg!(not(fault = "section_mask_ignore_hide")) && i < 32 && self.section_mask & 1 << i == 0
    }
    pub fn in_view(&self, env: &Env, b: Bounds) -> bool {
        self.visible && !self.shadow_only && match &env.boxes {
            Some(camera) if std::ptr::eq(self.view, env.sight.first()) => camera.visible(b.lo, b.hi, 0.04),
            _ => self.sight.is_some_and(|s| s.visible_box(b.lo, b.hi, 0.04)),
        }
    }
    /// Whether the shadow maps of lamps see a piece, and which cascades gather it.
    /// `still` is a piece that surely doesn't move.
    pub fn in_shadow(&self, env: &Env, b: Bounds, reach: Bounds, still: bool) -> (bool, [bool; CASCADES]) {
        // The part was tested against the same lamps, cascades and margins.
        // The gather mask is per material, so still apply it to stationary pieces.
        if self.tested_piece {
            let mut hits = self.cascades;
            if still && let Some(frustums) = &env.sun {
                for (hit, frustum) in hits.iter_mut().zip(frustums) {
                    *hit = *hit && (frustum.gather == Gather::All || frustum.misses(self.moved));
                }
            }
            #[cfg(test)]
            assert_eq!((self.shadow, hits), self.subpiece(env, b, reach, still));
            return (self.shadow, hits);
        }
        self.subpiece(env, b, reach, still)
    }
    #[inline]
    fn subpiece(&self, env: &Env, b: Bounds, reach: Bounds, still: bool) -> (bool, [bool; CASCADES]) {
        let near = self.shadow && match env.lamps {
            Some(lamps) => lamps.reaches(b.center(), b.half()),
            None => {
                let (center, radius) = (b.center(), b.radius());
                env.sight.distance(center) <= 140. + radius || env.pair > 0. && center.distance(env.focus) <= env.pair + radius
            }
        };
        let mut hits = [false; CASCADES];
        if let Some(frustums) = &env.sun {
            for (k, frustum) in frustums.iter().enumerate() {
                let gathers = !still || frustum.gather == Gather::All || frustum.misses(self.moved);
                hits[k] = self.cascades[k] && gathers && frustum.intersects_aabb(reach.lo, reach.hi, PAD);
            }
        }
        (near, hits)
    }
    /// Whether a piece that only casts shadows gathers in the map of soft ones, if it is
    /// see-through and has a `program`. No other shadow map draws it then.
    pub fn is_haze(&self, env: &Env, blend: bool, program: u32) -> bool {
        self.shadow_only && blend && program != 0 && env.haze.is_some()
    }
    /// Which maps see the shadow of a piece.
    pub fn casts(&self, env: &Env, b: Bounds, reach: Bounds, still: bool, haze: bool) -> rest::Hits {
        if haze {
            let seen = env.haze.is_some_and(|f| f.intersects_aabb(reach.lo, reach.hi, PAD));
            return rest::Hits { haze: seen, ..Default::default() };
        }
        let (near, cascades) = self.in_shadow(env, b, reach, still);
        rest::Hits { near, cascades, ..Default::default() }
    }
    #[inline]
    fn hits(&self, env: &Env, made: &rest::Made, bounds: Bounds, reach: Bounds) -> rest::Hits {
        let still = !self.dynamic && !made.bulges && !made.custom_masked && !(made.wind && env.bends_moving);
        let shadows = if made.shade > 0. && (made.haze || !still || env.still_casters || self.moved != 0) {
            self.casts(env, bounds, reach, still, made.haze)
        } else { Default::default() };
        rest::Hits { visible: self.in_view(env, reach), ..shadows }
    }
    /// A piece that was kept, unless nothing sees it.
    pub fn sent(&self, env: &Env, made: &rest::Made, bounds: Bounds, reach: Bounds, matrix: &Mat4) -> Option<rest::Sent> {
        let hits = self.hits(env, made, bounds, reach);
        (hits.any() || env.gathers).then(|| rest::Sent { made: *made, hits, matrix: *matrix, old: *matrix, bounds, reach, joints: made.object.meta[1] & JOINT_MASK, morph: 0, sim: false })
    }
}
/// A clustered placement on its way to `Jobs`.
#[derive(Default)]
pub(super) struct Placed {
    job: usize,
    /// Its row in the frame's instances, or `None` if only its shadow shows.
    instance: Option<u32>,
    style: crate::refinement::Style,
    matrix: Mat4,
    joint_base: u32,
    vis_eligible: bool,
    foliage: bool,
    wind: bool,
    joints: Vec<Mat4>,
}
/// What tells whether the depth that the sun's cascades keep still holds.
#[derive(Clone, Copy, Default)]
pub(super) struct Sums {
    pub static_hash: [u64; CASCADES],
    /// The same without what the detail level changes.
    pub static_places: [u64; CASCADES],
    pub static_count: [u32; CASCADES],
    pub dynamic_hash: [u64; CASCADES],
    pub dynamic_count: [u32; CASCADES],
    pub wind_hash: [u64; CASCADES],
    pub non_wind_dynamic_hash: [u64; CASCADES],
}
impl Sums {
    fn add(&mut self, o: &Self) {
        for k in 0..CASCADES {
            self.static_hash[k] = self.static_hash[k].wrapping_add(o.static_hash[k]);
            self.static_places[k] = self.static_places[k].wrapping_add(o.static_places[k]);
            self.static_count[k] += o.static_count[k];
            self.dynamic_hash[k] = self.dynamic_hash[k].wrapping_add(o.dynamic_hash[k]);
            self.dynamic_count[k] += o.dynamic_count[k];
            self.wind_hash[k] = self.wind_hash[k].wrapping_add(o.wind_hash[k]);
            self.non_wind_dynamic_hash[k] = self.non_wind_dynamic_hash[k].wrapping_add(o.non_wind_dynamic_hash[k]);
        }
    }
}
/// Mixed so well that a sum of these tells which of them it holds, in whatever
/// order they were added.
fn spread(v: u64) -> u64 {
    let v = (v ^ v >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let v = (v ^ v >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ v >> 31
}

/// The lists of the planner while it goes through the actors, or those of a group.
#[derive(Default)]
pub(super) struct Lists {
    objects: Vec<Object>,
    instances: Vec<Object>,
    opaque: Vec<Pending>,
    transparent: Vec<Pending>,
    surface_layers: Vec<Pending>,
    haze: Vec<Pending>,
    viewmodel_opaque: Vec<Pending>,
    viewmodel_transparent: Vec<Pending>,
    shadow: Vec<Pending>,
    sun_static: [Vec<Pending>; CASCADES],
    sun_dynamic: [Vec<Pending>; CASCADES],
    /// The still casters of the wide maps that gather them, see sun_tiles.rs.
    stills: [Vec<Still>; DISTANT],
    sun_static_attr: [Vec<RawCasterSubmission>; CASCADES],
    sun_dynamic_attr: [Vec<RawCasterSubmission>; CASCADES],
    sun_piece_masks: Vec<(u8, u8)>,
    sun: Sums,
    boxes: Vec<crate::behind::Piece>,
    placed: Vec<Placed>,
    custom_cuts: Vec<CustomRange>,
    cut_casters: Vec<CutCaster>,
    keys: Option<Vec<Caster>>,
    movers: Vec<Caster>,
    pub proxies: Vec<BoxProxy>,
    runs: boxes::Runs,
    /// All rows take the unsplit bounce proxy. Their positions in the
    /// joined frame need not be known while filling a worker's list.
    compact_group: bool,
    planes: Vec<(usize, BoxProxy)>,
    pub traced: Vec<crate::traced::DynamicUpdate>,
    requests: Vec<u32>,
    finer: Vec<u32>,
    pub ahead: Vec<u32>,
    asks: Vec<demand::Ask>,
    #[cfg(any(test, feature = "path-tracer"))]
    gathered: Option<Vec<Gathered>>,
    has_wind: bool,
    pub stats: Stats,
    #[cfg(test)]
    fixed: usize,
}
/// What a group has between two points, and its place in the joined lists.
#[derive(Clone, Copy)]
struct Stretch {
    group: usize,
    a: Mark,
    b: Mark,
    at: Mark,
    end: Mark,
    /// Whether its boxes in the bounce light come as the group made them.
    whole: bool,
}
/// The places of one stretch in the joined lists.
struct Places<'l> {
    stretch: &'l Stretch,
    opaque: &'l mut [Pending],
    transparent: &'l mut [Pending],
    surface_layers: &'l mut [Pending],
    haze: &'l mut [Pending],
    shadow: &'l mut [Pending],
    sun_static: [&'l mut [Pending]; CASCADES],
    sun_dynamic: [&'l mut [Pending]; CASCADES],
    placed: &'l mut [Placed],
    cut_casters: &'l mut [CutCaster],
    proxies: &'l mut [BoxProxy],
    planes: &'l mut [(usize, BoxProxy)],
}
impl Places<'_> {
    fn fill(&mut self, group: &mut Group, roots: &[Root]) {
        let (from, rooms) = (&mut group.lists, &group.rooms);
        let Stretch { a, b, at, .. } = self.stretch;
        // What names a row of another list names it by its new place.
        let objects = (at.objects as u32).wrapping_sub(a.objects as u32);
        let boxed = (at.boxes as u32).wrapping_sub(a.boxes as u32);
        let instances = (at.instances as u32).wrapping_sub(a.instances as u32);
        // The rows are already in their final lists. Only their relative
        // indices change. Do not copy complete draw and shadow records again.
        for p in self.opaque.iter_mut() {
            p.object = p.object.wrapping_add(objects);
            p.boxed = p.boxed.wrapping_add(boxed);
        }
        if objects != 0 {
            let moved = |rows: &mut [Pending]| {
                for p in rows { p.object = p.object.wrapping_add(objects); }
            };
            moved(self.transparent);
            moved(self.surface_layers);
            moved(self.haze);
            moved(self.shadow);
            for k in 0..CASCADES {
                moved(self.sun_static[k]);
                moved(self.sun_dynamic[k]);
            }
            for c in self.cut_casters.iter_mut() { c.object = c.object.wrapping_add(objects); }
        }
        for (to, p) in self.placed.iter_mut().zip(&mut from.placed[a.placed..b.placed]) {
            *to = std::mem::take(p);
            to.instance = to.instance.map(|i| i.wrapping_add(instances));
        }
        if self.stretch.whole {
            for (row, _) in self.planes.iter_mut() {
                *row = *row - a.proxies + at.proxies;
            }
        } else {
            let (mut proxies, mut planes) = (0, 0);
            for room in &rooms[a.rooms..b.rooms] {
                let [root, part, row] = room.of.map(|v| v as usize);
                let row = roots[root].parts[part].rest.as_ref().map(|r| &r.rows[row]);
                let Some((row, leaves)) = row.and_then(|r| Some((r, r.leaves()?))) else { continue };
                let (first, boxes) = (at.proxies + proxies, leaves.boxes(room.splits));
                for (to, &proxy) in self.proxies[proxies..].iter_mut().zip(boxes) {
                    *to = if room.splits { proxy } else { row.whole(proxy) };
                }
                let own = leaves.planes(room.splits);
                for (to, &(i, plane)) in self.planes[planes..].iter_mut().zip(own) {
                    *to = (first + i, plane);
                }
                (proxies, planes) = (proxies + boxes.len(), planes + own.len());
            }
        }
    }
}
/// The parts of `list` at each stretch, from the first to the last.
fn cut<'l, T>(mut list: &'l mut [T], stretches: &'l [Stretch], of: impl Fn(&Mark) -> usize + 'l)
    -> impl Iterator<Item = &'l mut [T]> + 'l
{
    let mut gone = 0;
    stretches.iter().map(move |s| {
        let (at, end) = (of(&s.at), of(&s.end));
        let (part, rest) = std::mem::take(&mut list).split_at_mut(end - gone);
        let first = at - std::mem::replace(&mut gone, end);
        list = rest;
        &mut part[first..]
    })
}
/// How long the lists of a group were at some point.
#[derive(Clone, Copy, Default, PartialEq)]
struct Mark {
    objects: usize,
    instances: usize,
    opaque: usize,
    transparent: usize,
    surface_layers: usize,
    haze: usize,
    shadow: usize,
    sun_static: [usize; CASCADES],
    sun_dynamic: [usize; CASCADES],
    stills: [usize; DISTANT],
    sun_piece_masks: usize,
    boxes: usize,
    placed: usize,
    cut_casters: usize,
    keys: usize,
    movers: usize,
    proxies: usize,
    planes: usize,
    traced: usize,
    rooms: usize,
}
impl Lists {
    /// Swap with the planner those lists that it goes on with after the actors.
    fn swap(&mut self, p: &mut Planner) {
        use std::mem::swap;
        swap(&mut self.objects, &mut p.objects);
        swap(&mut self.instances, &mut p.instances);
        swap(&mut self.opaque, &mut p.opaque.pending);
        swap(&mut self.transparent, &mut p.transparent.pending);
        swap(&mut self.surface_layers, &mut p.surface_layers.pending);
        swap(&mut self.haze, &mut p.haze.pending);
        swap(&mut self.viewmodel_opaque, &mut p.viewmodel_opaque.pending);
        swap(&mut self.viewmodel_transparent, &mut p.viewmodel_transparent.pending);
        swap(&mut self.shadow, &mut p.shadow.pending);
        for k in 0..CASCADES {
            swap(&mut self.sun_static[k], &mut p.sun_static[k].pending);
            swap(&mut self.sun_dynamic[k], &mut p.sun_dynamic[k].pending);
        }
        swap(&mut self.stills, &mut p.stills);
        swap(&mut self.sun_static_attr, &mut p.sun_static_attr);
        swap(&mut self.sun_dynamic_attr, &mut p.sun_dynamic_attr);
        swap(&mut self.sun_piece_masks, &mut p.sun_piece_masks);
        swap(&mut self.boxes, &mut p.boxes);
        swap(&mut self.custom_cuts, &mut p.custom_cuts);
        swap(&mut self.cut_casters, &mut p.cut_casters);
        swap(&mut self.keys, &mut p.shadow_keys);
        swap(&mut self.movers, &mut p.shadow_movers);
        swap(&mut self.proxies, &mut p.proxies.boxes);
        swap(&mut self.planes, &mut p.proxies.planes);
        swap(&mut self.traced, &mut p.traced_updates);
        #[cfg(any(test, feature = "path-tracer"))]
        swap(&mut self.gathered, &mut p.gathered);
        swap(&mut self.stats, &mut p.stats);
    }
    /// Take the lists of the planner, which has cleared them.
    pub fn open(&mut self, p: &mut Planner, limit: usize) {
        self.runs.begin(limit);
        self.clear(p.shadow_keys.is_some());
        self.swap(p);
    }
    /// Give them back and tell it the rest.
    pub fn close(&mut self, p: &mut Planner) {
        self.swap(p);
        self.runs.end();
        p.proxies.settle(&self.runs);
        p.has_wind = self.has_wind;
        p.requests.extend(self.requests.drain(..));
        p.pages.finer.extend(self.finer.drain(..));
        p.ahead.pages.extend(self.ahead.drain(..));
        p.demand.settle(&self.asks);
        for placed in self.placed.drain(..) {
            let Some(instance) = placed.instance else {
                p.jobs.pose(placed.job, placed.joint_base);
                continue;
            };
            let (job, instance) = (placed.job, instance as usize);
            p.jobs.submit_skinned(job, instance, placed.matrix, placed.style, placed.joint_base, placed.vis_eligible, placed.foliage, &placed.joints);
            p.jobs.set_wind(job, placed.wind);
        }
        p.sun_static_hash = self.sun.static_hash;
        p.sun_static_places = self.sun.static_places;
        p.sun_static_count = self.sun.static_count;
        p.sun_dynamic_hash = self.sun.dynamic_hash;
        p.sun_dynamic_count = self.sun.dynamic_count;
        p.sun_wind_hash = self.sun.wind_hash;
        p.sun_non_wind_dynamic_hash = self.sun.non_wind_dynamic_hash;
    }
    fn clear(&mut self, keys: bool) {
        self.objects.clear();
        self.instances.clear();
        for list in [
            &mut self.opaque, &mut self.transparent, &mut self.surface_layers, &mut self.haze, &mut self.shadow,
            &mut self.viewmodel_opaque, &mut self.viewmodel_transparent,
        ] {
            list.clear();
        }
        self.sun_static.iter_mut().chain(&mut self.sun_dynamic).for_each(Vec::clear);
        self.stills.iter_mut().for_each(Vec::clear);
        self.sun_static_attr.iter_mut().chain(&mut self.sun_dynamic_attr).for_each(Vec::clear);
        self.sun_piece_masks.clear();
        self.sun = Sums::default();
        self.boxes.clear();
        self.placed.clear();
        self.custom_cuts.clear();
        self.cut_casters.clear();
        if keys {
            self.keys.get_or_insert_default().clear();
        } else {
            self.keys = None;
        }
        self.movers.clear();
        self.proxies.clear();
        self.planes.clear();
        self.traced.clear();
        self.requests.clear();
        self.finer.clear();
        self.ahead.clear();
        self.asks.clear();
        self.has_wind = false;
        self.stats = Stats::default();
        #[cfg(test)]
        { self.fixed = 0; }
    }
    fn mark(&self, rooms: usize) -> Mark {
        Mark {
            objects: self.objects.len(),
            instances: self.instances.len(),
            opaque: self.opaque.len(),
            transparent: self.transparent.len(),
            surface_layers: self.surface_layers.len(),
            haze: self.haze.len(),
            shadow: self.shadow.len(),
            sun_static: self.sun_static.each_ref().map(Vec::len),
            sun_dynamic: self.sun_dynamic.each_ref().map(Vec::len),
            stills: self.stills.each_ref().map(Vec::len),
            sun_piece_masks: self.sun_piece_masks.len(),
            boxes: self.boxes.len(),
            placed: self.placed.len(),
            cut_casters: self.cut_casters.len(),
            keys: self.keys.as_ref().map_or(0, Vec::len),
            movers: self.movers.len(),
            proxies: self.proxies.len(),
            planes: self.planes.len(),
            traced: self.traced.len(),
            rooms,
        }
    }
    /// Make room for what a group has between two points, which `fill` brings. What comes
    /// after it can be added at once.
    fn join(&mut self, group: &mut Group, a: Mark, b: Mark, split_limit: usize) -> Option<Stretch> {
        if a == b {
            return None;
        }
        // Bulk-copy each consecutive range once (memory.copy in Wasm).
        // Later, the workers only relocate indices or split over-budget proxies.
        fn append<T: Copy>(list: &mut Vec<T>, from: &[T], a: usize, b: usize) {
            if a < b { list.extend_from_slice(&from[a..b]); }
        }
        let from = &group.lists;
        let at = self.mark(0);
        self.objects.extend_from_slice(&from.objects[a.objects..b.objects]);
        self.instances.extend_from_slice(&from.instances[a.instances..b.instances]);
        self.boxes.extend_from_slice(&from.boxes[a.boxes..b.boxes]);
        append(&mut self.opaque, &from.opaque, a.opaque, b.opaque);
        append(&mut self.transparent, &from.transparent, a.transparent, b.transparent);
        append(&mut self.surface_layers, &from.surface_layers, a.surface_layers, b.surface_layers);
        append(&mut self.haze, &from.haze, a.haze, b.haze);
        append(&mut self.shadow, &from.shadow, a.shadow, b.shadow);
        for k in 0..CASCADES {
            append(&mut self.sun_static[k], &from.sun_static[k], a.sun_static[k], b.sun_static[k]);
            append(&mut self.sun_dynamic[k], &from.sun_dynamic[k], a.sun_dynamic[k], b.sun_dynamic[k]);
        }
        for k in 0..DISTANT {
            append(&mut self.stills[k], &from.stills[k], a.stills[k], b.stills[k]);
        }
        self.sun_piece_masks.extend_from_slice(&from.sun_piece_masks[a.sun_piece_masks..b.sun_piece_masks]);
        self.placed.resize_with(at.placed + (b.placed - a.placed), Placed::default);
        append(&mut self.cut_casters, &from.cut_casters, a.cut_casters, b.cut_casters);
        if let (Some(keys), Some(from)) = (&mut self.keys, &from.keys) {
            append(keys, from, a.keys, b.keys);
        }
        self.movers.extend_from_slice(&from.movers[a.movers..b.movers]);
        self.traced.extend_from_slice(&from.traced[a.traced..b.traced]);
        // The group took as many boxes as it wanted. That holds while there is room for all.
        let whole = from.compact_group || at.proxies + (b.proxies - a.proxies) + group.most <= split_limit;
        if whole {
            self.proxies.extend_from_slice(&from.proxies[a.proxies..b.proxies]);
            append(&mut self.planes, &from.planes, a.planes, b.planes);
        } else {
            let (mut proxies, mut planes) = (at.proxies, at.planes);
            for room in &mut group.rooms[a.rooms..b.rooms] {
                room.splits = room.count.checked_add(proxies).is_some_and(|n| n <= split_limit);
                let takes = room.takes[usize::from(room.splits)];
                (proxies, planes) = (proxies + takes[0] as usize, planes + takes[1] as usize);
            }
            self.proxies.resize(proxies, BoxProxy::default());
            self.planes.resize(planes, Default::default());
        }
        Some(Stretch { group: 0, a, b, at, end: self.mark(0), whole })
    }
    /// Bring what the groups have into the places that `join` made for it, on all threads.
    fn fill(&mut self, groups: &mut [Group], stretches: &[Stretch], roots: &[Root]) {
        let mut opaque = cut(&mut self.opaque, stretches, |m| m.opaque);
        let mut transparent = cut(&mut self.transparent, stretches, |m| m.transparent);
        let mut surface_layers = cut(&mut self.surface_layers, stretches, |m| m.surface_layers);
        let mut haze = cut(&mut self.haze, stretches, |m| m.haze);
        let mut shadow = cut(&mut self.shadow, stretches, |m| m.shadow);
        let mut indices = 0..;
        let mut sun_static = self.sun_static.each_mut().map(|list| {
            let k = indices.next().unwrap();
            cut(list, stretches, move |m| m.sun_static[k])
        });
        let mut indices = 0..;
        let mut sun_dynamic = self.sun_dynamic.each_mut().map(|list| {
            let k = indices.next().unwrap();
            cut(list, stretches, move |m| m.sun_dynamic[k])
        });
        let mut placed = cut(&mut self.placed, stretches, |m| m.placed);
        let mut cut_casters = cut(&mut self.cut_casters, stretches, |m| m.cut_casters);
        let mut proxies = cut(&mut self.proxies, stretches, |m| m.proxies);
        let mut planes = cut(&mut self.planes, stretches, |m| m.planes);
        // Slice the joined rows once. A single contiguous job table
        // replaces a temporary vector for every list and worker group.
        let mut places: Vec<_> = stretches.iter().map(|stretch| Places {
            stretch,
            opaque: opaque.next().unwrap(),
            transparent: transparent.next().unwrap(),
            surface_layers: surface_layers.next().unwrap(),
            haze: haze.next().unwrap(),
            shadow: shadow.next().unwrap(),
            sun_static: sun_static.each_mut().map(|v| v.next().unwrap()),
            sun_dynamic: sun_dynamic.each_mut().map(|v| v.next().unwrap()),
            placed: placed.next().unwrap(),
            cut_casters: cut_casters.next().unwrap(),
            proxies: proxies.next().unwrap(),
            planes: planes.next().unwrap(),
        }).collect();
        let mut rest = places.as_mut_slice();
        let mut work = Vec::with_capacity(groups.len());
        for (i, group) in groups.iter_mut().enumerate() {
            let n = rest.iter().take_while(|p| p.stretch.group == i).count();
            if n == 0 { continue; }
            let (own, later) = rest.split_at_mut(n);
            rest = later;
            work.push((group, own));
        }
        debug_assert!(rest.is_empty());
        let fill = |_: usize, (group, own): &mut (&mut Group, &mut [Places])| own.iter_mut().for_each(|p| p.fill(group, roots));
        crate::prepare::fill(&mut work, 3, fill);
    }
    /// What does not depend on the order, once for the whole group.
    fn add(&mut self, from: &Self) {
        self.requests.extend_from_slice(&from.requests);
        self.finer.extend_from_slice(&from.finer);
        self.ahead.extend_from_slice(&from.ahead);
        self.asks.extend_from_slice(&from.asks);
        for cut in &from.custom_cuts {
            if !self.custom_cuts.iter().any(|r| r.style() == cut.style()) {
                self.custom_cuts.push(*cut);
            }
        }
        self.has_wind |= from.has_wind;
        self.sun.add(&from.sun);
        self.stats.add(&from.stats);
    }
    pub fn flush(&mut self, env: &Env) {
        self.runs.flush(&env.previous, &mut self.proxies, &mut self.planes);
    }
    /// With a single worker the order and room for these boxes are known.
    /// Copy consecutive unchanged boxes in one go, including their planes.
    fn stationary(&mut self, piece: &std::sync::Arc<rest::Prepared>, env: &Env) {
        if self.compact_group {
            if let Some(leaves) = &piece.leaves { self.stand(leaves, None, 0); }
            return;
        }
        if self.runs.retains(piece, [self.proxies.len(), self.planes.len()]) {
            return;
        }
        let Some(leaves) = &piece.leaves else { return };
        self.flush(env);
        let at = [self.proxies.len(), self.planes.len()];
        self.stand(leaves, None, env.split_limit);
        self.runs.put(piece, at, [self.proxies.len(), self.planes.len()]);
    }
    /// The boxes that stand for a piece in the bounce light: several while there
    /// is room for them, or else one.
    pub fn stand(&mut self, leaves: &rest::Leaves, row: Option<&rest::Row>, limit: usize) {
        let at = self.proxies.len();
        let split = leaves.splits(at, limit);
        self.proxies.extend_from_slice(leaves.boxes(split));
        if let Some(row) = row.filter(|_| !split) {
            self.proxies[at..].iter_mut().for_each(|p| *p = row.whole(*p));
        }
        let planes = leaves.planes(split);
        if !planes.is_empty() {
            self.planes.extend(planes.iter().map(|&(i, plane)| (at + i, plane)));
        }
    }
    /// Submit a piece's bounce boxes in model order, even when it is culled.
    #[inline]
    pub fn leaves(
        &mut self,
        held: Option<&rest::Leaves>,
        fresh: Option<&rest::Leaves>,
        row: Option<&rest::Row>,
        moved: Option<&beat::Moved>,
        limit: usize,
    ) {
        if let Some(leaves) = held {
            let of = leaves.boxes(leaves.splits(self.proxies.len(), limit));
            self.proxies.extend(of.iter().map(|&proxy| moved.map_or(proxy, |m| m.leaf(proxy))));
        } else if let Some(leaves) = fresh {
            self.stand(leaves, row, limit);
        }
    }
    /// A fixed prop with one rigid piece has no controller to sample, no
    /// moving trees to tell the traced scene about, and no second part that
    /// could make us roll this one back. Its cached pose lasts until a page,
    /// material, placement or origin change. The cameras and lights still
    /// decide what it draws every frame.
    fn fixed(&mut self, index: usize, root: &mut Root, cached: Option<&mut Option<Prop>>, env: &Env, models: &[SourceModel], custom: Option<&Parameters>) -> bool {
        let mut cached = cached;
        if let Some(slot) = cached.as_deref_mut() {
            // Invalidate on placement, rebase or reload. An offscreen prop can
            // then be visited without reading its much larger actor record.
            debug_assert!(slot.is_none() || root.look.is_some() && !root.placed && root.visible);
            if let Some(prop) = slot
                && prop.draw(self, index, root, env, models, custom)
            {
                #[cfg(test)]
                { self.fixed += 1; }
                return true;
            }
            *slot = None;
        }
        if root.wanders() || root.home.is_some() || root.look.is_none() || !root.visible || root.rigged || root.breaks
            || env.simulated.get(index).is_some_and(|&s| s)
        {
            return false;
        }
        let [part] = root.parts.as_mut_slice() else { return false };
        let Some(kept) = &part.rest else { return false };
        let Some(bounds) = kept.fixed() else { return false };
        if !part.shows() || part.form.is_some() || !kept.rows[0].ready
            || kept.rows[0].leaves().is_some_and(|l| l.large_tile) {
            return false;
        }
        let (model, gpu) = (&env.catalog.models[part.slot], &models[part.slot]);
        let Some(base) = gpu.base else { return false };
        let projection = Projection::new(env, part, model, gpu.loaded, bounds, bounds);
        let high = gpu.loaded.filter(|_| projection.high).map(|page| (page, projection.step));
        let traced_active = part.trees.iter().any(|t| t.active);
        if !kept.fits(base, high, traced_active) {
            return false;
        }
        let id = part.piece_materials.first().and_then(Option::as_ref).filter(|m| m.programmable).and_then(|m| m.id.as_deref());
        if !part.rest.as_mut().unwrap().rows[0].holds(custom, id) {
            return false;
        }
        #[cfg(test)]
        { self.fixed += 1; }
        projection.apply(env, part, self);
        part.drawn = projection.visible;
        let row = &part.rest.as_ref().unwrap().rows[0];
        if let Some(slot) = cached && !part.viewmodel {
            *slot = Prop::of(part, bounds, base, high, traced_active, row);
        }
        if let Some(piece) = &row.prepared {
            self.stationary(piece, env);
            let made = &piece.made;
            // Its piece and its part have identical bounds. Do the lamp and
            // cascade tests once, at the piece, where cached maps can skip them.
            let now = Now {
                view: projection.view,
                sight: projection.sight,
                visible: projection.visible,
                shadow_only: part.shadow_only,
                px: projection.px,
                diameter: bounds.radius() * 2.,
                cascades: [part.casts; CASCADES],
                tested_piece: false,
                shadow: part.casts && (env.sun.is_none() || self.keys.is_some()),
                section_mask: part.section_mask,
                rigged: false,
                dynamic: false,
                moved: part.moved,
                broken: false,
                rests: true,
                traced_active,
                broken_traced: false,
            };
            if let Some(sent) = now.sent(env, made, bounds, bounds, &part.previous[0]) {
                let who = Who {
                    root: index, part: 0, id: &root.id, tag: root.tag, driven: false,
                    breaks: false, animated: false, sort_offset: 0.,
                };
                self.stats.visible += usize::from(sent.hits.visible);
                self.piece(env, &who, &now, custom, part, model, gpu, 0, sent);
            } else {
                self.stats.culled += 1;
            }
        }
        true
    }
    /// Find out where a part is seen, which detail it shows, and tell the traced scene of it.
    /// `bounds` and `seen` hold it without and with the plants pressed down, and `current` has
    /// its pieces.
    #[allow(clippy::too_many_arguments)]
    pub fn choose<'a>(
        &mut self,
        env: &Env<'a>,
        who: &Who,
        part: &mut Part,
        model: &Model,
        loaded: Option<u32>,
        state: &Presentation,
        world: Mat4,
        [bounds, seen]: [Bounds; 2],
        current: &[(Mat4, Bounds, Option<Bounds>, Bounds, Bounds)],
        rests: bool,
        driven: bool,
        skin: Option<&SkinView>,
    ) -> Now<'a> {
        let reset = env.reset || !part.drawn;
        let broken = state.pieces.as_ref().filter(|_| part.form == Some(Form::Broken));
        let center = bounds.center();
        let r = bounds.radius();
        let last_high = (part.high, part.step);
        let projection = skin.map_or_else(
            || Projection::new(env, part, model, loaded, bounds, seen),
            |s| s.projection(env),
        );
        #[cfg(test)]
        if let Some(s) = skin {
            let expected = Projection::new(env, part, model, loaded, bounds, seen);
            let fields = |p: &Projection| (p.visible, p.px.to_bits(), p.high, p.step, p.request, p.finer);
            assert_eq!(fields(&projection), fields(&expected));
            assert!(std::ptr::eq(projection.view, expected.view));
            assert_eq!(s.shadows, ShadowTests::new(env, part, self.keys.is_some(), bounds, seen));
        }
        projection.apply(env, part, self);
        let Projection { sight: active_sight, view, visible, px, .. } = projection;
        if env.advancing || reset && env.filming {
            part.tress = 0.;
        }
        let ShadowTests { cascades, shadow } = skin.map_or_else(
            || ShadowTests::new(env, part, self.keys.is_some(), bounds, seen),
            |s| s.shadows,
        );
        let any_sun = cascades.iter().any(|&v| v);
        let section_mask = if driven { state.section_mask } else { part.section_mask };
        // Classify rigid driven parts dynamically while they move, fade or
        // switch LOD so they do not thrash cached static village depth.
        // One whose pieces lie still keeps its place in the static depth.
        let rigged = !model.rig.is_empty() && broken.is_none();
        let dynamic = if rigged {
            true
        } else if who.driven && any_sun {
            use std::hash::Hasher;
            let (non_lod_stamp, stamp) = if part.stamped && (part.high,part.step) == last_high {
                (part.last_non_lod_stamp, part.last_shadow_stamp)
            } else {
                let mut h = samples::Fold::default();
                h.write(bytemuck::bytes_of(&world));
                h.write_u32(state.opacity.to_bits());
                h.write_u32(section_mask);
                h.write_u64(broken.map_or(0, |p| p.version));
                let non_lod_stamp = h.finish().max(1);
                h.write_u8(if part.high {1+part.step} else {0});
                (non_lod_stamp, h.finish().max(1))
            };
            part.stamped = true;
            // A mover out of view still casts and still moves.
            if env.reset {
                part.last_shadow_stamp = stamp;
                part.last_non_lod_stamp = non_lod_stamp;
                part.dynamic_ttl = 0;
                part.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
            } else if part.last_shadow_stamp != 0 && part.last_shadow_stamp != stamp {
                let mut reason = crate::shadow_attribution::CasterReasons::EMPTY;
                if part.last_non_lod_stamp != 0 && part.last_non_lod_stamp != non_lod_stamp {
                    reason.insert(crate::shadow_attribution::CasterReasons::MOVED);
                }
                if (part.high,part.step) != last_high {
                    reason.insert(crate::shadow_attribution::CasterReasons::LOD_CHANGED);
                }
                if reason.is_empty() {
                    reason.insert(crate::shadow_attribution::CasterReasons::UNKNOWN);
                }
                part.last_shadow_stamp = stamp;
                part.last_non_lod_stamp = non_lod_stamp;
                part.dynamic_ttl = 16;
                part.dynamic_reason = reason;
            } else {
                part.last_shadow_stamp = stamp;
                part.last_non_lod_stamp = non_lod_stamp;
                part.dynamic_ttl = part.dynamic_ttl.saturating_sub(1);
                if part.dynamic_ttl == 0 {
                    part.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
                }
            }
            part.dynamic_ttl > 0
        } else {
            false
        };
        // Hair with both forms shows strands once it is wide enough
        // on screen and cards below that. The limit to leave is
        // lower than the one to enter, and the change takes a few
        // frames: strands thin out over cards that are still there.
        if model.strand_pixels > 0. && !env.advancing {
            let mut wide = 0f32;
            for (i, piece) in model.pieces.iter().enumerate() {
                if piece.tress == Some(Tress::Strands) {
                    let b = current[i].1;
                    wide = wide.max(2. * b.radius() * view.px / (b.center().distance(view.eye) - 0.3 * b.radius()).max(0.05));
                }
            }
            let limit = model.strand_pixels * if part.tress > 0. { 0.82 } else { 1. };
            let wanted = env.strands && part.high && wide >= limit && !env.tying.get(part.slot).is_some_and(|&t| t);
            part.tress = strand_fade(part.tress, wanted, reset);
            self.stats.strand_px = self.stats.strand_px.max(wide);
        } else {
            part.tress = 0.;
        }
        let has_traced = !part.trees.is_empty() && broken.is_none() || (!part.broken_traced.is_empty() && broken.is_some());
        let traced_active = has_traced
            && state.opacity >= 0.9999
            && world.is_finite()
            && world.determinant().abs() >= 1e-12;
        let broken_traced = traced_active
            && broken.is_some()
            && (0..part.traced.len().min(32)).all(|i| !part.traced[i] || (section_mask & (1u32 << i)) != 0);
        // Shared trees have their nodes at rest. As long as a node is
        // away from there, each tree that holds it steps aside for
        // others that are placed where their node is.
        let shares = |kind, clips: bool| {
            part.trees.iter().any(|t| t.kind == kind && section_mask & t.sections == t.sections)
                && part.rest_nodes.iter().all(|&(node, rest, moved)| {
                    moved && !clips || part.pose.world.get(node).is_some_and(|m| m.abs_diff_eq(rest, 1e-4))
                })
        };
        let whole = shares(traced::TreeKind::Whole, true);
        let settled = whole || shares(traced::TreeKind::Still, false);
        // An actor can rest while a clip moves its nodes.
        let (mut still, mut same) = (rests, true);
        // Every prepared skin uses the part's transform for all its pieces.
        let tree_world = |i: usize| if skin.is_some() { world } else { current[i].0 };
        for tree in &mut part.trees {
            // Pieces that share a tree are traced while all of them show.
            let active = traced_active
                && broken.is_none()
                && section_mask & tree.sections == tree.sections
                && match tree.kind {
                    traced::TreeKind::Whole => whole,
                    traced::TreeKind::Still => settled && !whole,
                    traced::TreeKind::Own => !whole,
                    traced::TreeKind::Spare => !settled,
                };
            same &= tree.active == active;
            still &= !active || !part.on_nodes || part.previous[tree.piece] == tree_world(tree.piece);
            tree.active = active;
        }
        part.told = part.told.filter(|t| still && same && t.1 == traced_active);
        // Nodes that move far away follow in every fourth frame. The
        // rest pose that comes after is told as soon as it is due.
        let waits = part.on_nodes
            && same
            && part.told.is_none()
            && center.distance(view.eye) - r > TRACED_NODES_NEAR
            && !(env.traced_sent + who.root as u64).is_multiple_of(4);
        if !part.trees.is_empty()
            && !waits
            && (who.driven || who.breaks || part.on_nodes)
            && part.told.get_or_insert((env.traced_sent, traced_active)).0 >= env.traced_sent
        {
            let tint = traced::instance_tint(part, Vec3::from_array(state.tint));
            for tree in &part.trees {
                self.traced.push(crate::traced::DynamicUpdate {
                    slot: tree.slot,
                    world: if part.on_nodes && !tree.kind.shared() { tree_world(tree.piece) } else { world },
                    tint,
                    emission: part.emission * state.emission,
                    active: tree.active,
                });
            }
        }
        if let Some(pieces) = broken
            && !part.broken_traced.is_empty()
        {
            let unchanged = rests
                && part.broken_told.is_some_and(|(sent, ver, act)| {
                    sent < env.traced_sent && ver == pieces.version && act == broken_traced
                });
            if !unchanged {
                part.broken_told = Some((env.traced_sent, pieces.version, broken_traced));
                let itint = traced::instance_tint(part, Vec3::from_array(state.tint));
                let em = part.emission * state.emission;
                for &(joint, slot) in &part.broken_traced {
                    let jm = pieces.joints.get(joint).copied().unwrap_or(Mat4::ZERO);
                    let pw = world * jm;
                    let active = broken_traced
                        && jm != Mat4::ZERO
                        && pw.is_finite()
                        && pw.determinant().abs() >= 1e-12;
                    self.traced.push(crate::traced::DynamicUpdate {
                        slot,
                        world: if active { pw } else { Mat4::IDENTITY },
                        tint: itint,
                        emission: em,
                        active,
                    });
                }
            }
        }
        Now {
            view,
            sight: active_sight,
            visible,
            shadow_only: part.shadow_only,
            px,
            diameter: 2. * r,
            cascades,
            shadow,
            tested_piece: model.pieces.len() == 1,
            section_mask,
            rigged,
            dynamic,
            moved: part.moved,
            broken: broken.is_some(),
            rests,
            traced_active: broken_traced || part.trees.iter().any(|t| t.active),
            broken_traced,
        }
    }
    fn ask(&mut self, aim: &demand::Aim, b: Bounds, made: &rest::Made, custom: Option<&Parameters>) {
        let object = &made.object;
        let opacity = object.tint.w;
        if made.texture.is_some() || made.emissive.is_some() {
            aim.ask(&mut self.asks, b, 0., opacity, made.texture, made.emissive, made.clear);
        }
        // Relief and secondary layered maps are read where their colour map is.
        if made.relief.is_some() { aim.ask(&mut self.asks, b, 0., opacity, made.relief, None, made.clear); }
        if made.second.is_some() { aim.ask(&mut self.asks, b, 0., opacity, made.second, None, made.clear); }
        // A custom surface samples the layers its parameters name.
        if object.custom_mat[0] != 0
            && let Some(cm) = custom
        {
            for layer in cm.surfaces(object.custom_mat[0], object.custom_mat[1]) {
                if made.texture != Some(layer) {
                    aim.ask(&mut self.asks, b, 0., opacity, Some(layer), None, made.clear);
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn pending(made: &rest::Made, object: &Object, object_row: u32, lit: bool, glass: bool, reach: Bounds, one_body: bool, distance: f32) -> Pending {
        let rest::Made { start, count, program, .. } = *made;
        Pending {
            start,
            count,
            distance,
            object: object_row,
            frosted: glass && made.roughness > 0.,
            glass,
            program,
            masked: made.masked,
            deferred: made.deferred && !lit,
            custom_master: object.custom_mat[0],
            unlit: object.custom_mat[2] & crate::materials::custom::UNLIT != 0,
            reach: if made.clear { reach.center().extend(reach.radius()) } else { Vec4::ZERO },
            half: Vec3::ZERO,
            boxed: 0,
            faces: one_body && solid_glass(object),
        }
    }
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn ordinary(&mut self, env: &Env, b: Bounds, reach: Bounds, made: &rest::Made, custom: Option<&Parameters>, distance: f32, high: bool, object: &Object) {
        self.ask(&env.aim, b, made, custom);
        let lit = env.lit && made.light != 0;
        // Only transparent draws can require separate front and back faces.
        let mut item = Self::pending(made, object, self.objects.len() as u32, lit, false, reach, false, distance);
        self.objects.push(*object);
        if lit { self.objects.last_mut().unwrap().custom_mat[3] = made.light; }
        if made.clear {
            // Flat surface layers and ordinary alpha draws never split into panes.
            let flags = if object.custom_mat[0] != 0 { object.custom_mat[2] } else { 0 };
            if flags & crate::materials::custom::ON_SURFACE != 0 {
                self.stats.surface_layers += 1;
                self.surface_layers.push(item);
            } else {
                self.transparent.push(item);
            }
            self.stats.bending += usize::from(flags & crate::materials::custom::BENDS_SCENE != 0);
            self.stats.transparent += 1;
            self.stats.transparent_triangles += made.count as usize / 3;
        } else {
            item.boxed = self.boxes.len() as u32;
            self.opaque.push(item);
            self.boxes.push(crate::behind::Piece::new(reach.lo, reach.hi));
            self.stats.programs[made.program as usize] += 1;
            self.stats.opaque_triangles += made.count as usize / 3;
        }
        self.stats.families[made.family] += 1;
        self.stats.triangles += made.count as usize / 3;
        self.stats.submitted += 1;
        self.stats.high += high as usize;
    }
    /// A retained piece has no skin, morph or simulation. Decide whether
    /// it reaches any list before copying the prepared material or matrices.
    /// For a camera-only draw write the instance straight into its final slot.
    #[allow(clippy::too_many_arguments)]
    fn retained(&mut self, env: &Env, who: &Who, now: &Now, custom: Option<&Parameters>, part: &mut Part,
                model: &Model, gpu: &SourceModel, i: usize, row: &rest::Row, world: &Mat4, made: &rest::Made) {
        let (bounds, reach) = (row.bounds, row.reach);
        let hits = now.hits(env, made, bounds, reach);
        if !env.gathers && !hits.near && !hits.haze && !hits.sun() {
            if !hits.visible {
                self.stats.culled += 1;
                return;
            }
            if std::ptr::eq(now.view, env.sight.first()) && !env.audit && !part.viewmodel
                && !made.wind && !made.bulges && !made.strand && made.family != 2 && made.family != 3 && model.pieces[i].skin.is_none()
                && !(now.dynamic && now.broken) && !part.cluster_jobs.get(i).is_some_and(Option::is_some)
                && (!made.clear || !solid_glass(&made.object))
            {
                let distance = sorted_at(bounds.center().distance_squared(now.view.eye), part.sort_offset + who.sort_offset);
                self.ordinary(env, bounds, reach, made, custom, distance, part.high, &made.object);
                let object = self.objects.last_mut().unwrap();
                object.previous = rows(*world);
                let glow = object.glow.truncate();
                if part.glow[i].live(glow, object.uv_xform, made.glow_map, world.is_nan(), env.reset) && glow.max_element() > 0. {
                    object.response.y += LIVE_GLOW;
                }
                return;
            }
        }
        let sent = rest::Sent { made: *made, hits, matrix: *world, old: *world, bounds, reach, joints: made.object.meta[1] & JOINT_MASK, morph: 0, sim: false };
        self.piece(env, who, now, custom, part, model, gpu, i, sent);
    }
    /// Put a piece into every list that draws it.
    #[allow(clippy::too_many_arguments)]
    pub fn piece(
        &mut self,
        env: &Env,
        who: &Who,
        now: &Now,
        custom: Option<&Parameters>,
        part: &mut Part,
        model: &Model,
        gpu: &SourceModel,
        i: usize,
        sent: rest::Sent,
    ) {
        let piece = &model.pieces[i];
        let rest::Sent { made, hits, matrix, old, bounds: b, reach, joints, morph, sim: has_pres_sim } = sent;
            let rest::Made { mut object, start, count, program, shadow_master, shadow_masked, .. } = made;
            let (has_wpo, custom_masked_prog) = (made.bulges, made.custom_masked);
            let (piece_shadow, piece_cascades, piece_any_sun) = (hits.near, hits.cascades, hits.sun());
            let bc = b.center();
            self.has_wind |= made.wind;
            let wind_moving = made.wind && env.wind != 0.;
            let bent = made.wind && crate::bends::over(env.bends, reach.lo, reach.hi).next().is_some();
            let bends = piece.skin.is_some() && now.rigged;
            let moving = matrix != old
                || bends
                || now.dynamic && now.broken
                || morph != 0
                || has_pres_sim
                || wind_moving
                || has_wpo;
            let glow = object.glow.truncate();
            if part.glow[i].live(glow, object.uv_xform, made.glow_map, moving, env.reset) && glow.max_element() > 0. {
                object.response.y += LIVE_GLOW;
            }
            object.previous = rows(old);
            if hits.visible {
                let first = std::ptr::eq(now.view, env.sight.first());
                if first && !piece_shadow && !piece_any_sun && !hits.haze && !env.gathers && !env.audit && !part.viewmodel
                    && (!made.clear || !solid_glass(&object)) && !made.strand && made.family != 2 && made.family != 3
                    && !part.cluster_jobs.get(i).is_some_and(Option::is_some)
                {
                    let distance = sorted_at(b.center().distance_squared(now.view.eye), part.sort_offset + who.sort_offset);
                    self.ordinary(env, b, reach, &made, custom, distance, part.high, &object);
                    self.stats.skinned += piece.skin.is_some() as usize;
                    return;
                }
                let aim = if first { &env.aim } else { &demand::Aim::new(now.view.clip) };
                self.ask(aim, b, &made, custom);
            }
            let lit = env.lit && made.light != 0;
            if lit {
                object.custom_mat[3] = made.light;
            }
            #[cfg(any(test, feature = "path-tracer"))]
            if let Some(all) = &mut self.gathered
                && !part.viewmodel
            {
                all.push(Gathered {
                    object,
                    matrix,
                    start,
                    count,
                    job: part.cluster_jobs.get(i).copied().flatten().filter(|_| !made.clear),
                    casts: made.traced,
                    blend: made.blend,
                    opacity: object.tint.w,
                    cutoff: object.glow.w,
                    family: made.family as u32,
                    weight: made.weight,
                    place: made.light,
                    moves: who.animated || piece.skin.is_some() || morph != 0,
                });
            }
            let glass = made.family == 2 && part.refracts;
            if made.family == 2 && !glass {
                object.custom_mat[2] |= STRAIGHT_GLASS;
            }
            let object_row = self.objects.len() as u32;
            self.objects.push(object);
            // Tinted glass covers a share of the texels of a shadow map.
            let mut caster_row = object_row;
            if made.shade < 1. && (piece_shadow || piece_any_sun) {
                caster_row += 1;
                self.objects.push(Object { tint: object.tint.truncate().extend(object.tint.w * made.shade), ..object });
            }
            if hits.haze {
                // What adds up has no order, so the same meshes come together.
                self.haze.push(Pending {
                    start,
                    count,
                    object: caster_row,
                    custom_master: object.custom_mat[0],
                    ..Default::default()
                });
                self.stats.haze += 1;
            }
            if hits.visible {
                let item = Self::pending(&made, &object, object_row, lit, glass, reach, gpu.volume[i].bodies.len() == 1,
                    sorted_at(bc.distance_squared(now.view.eye), part.sort_offset + who.sort_offset));
                self.stats.families[made.family] += 1;
                if made.strand {
                    self.stats.strand_parts += 1;
                    self.stats.strand_triangles += count as usize / 3;
                }
                if !part.viewmodel && made.family == 3 {
                    // The nearest the piece can be to the eye bounds
                    // how far its light spreads on screen.
                    let nearest = b.center().distance(now.view.eye) - b.radius();
                    self.stats.flesh = self.stats.flesh.max(crate::skin::reach(made.weight, now.view.px, nearest.max(0.05)));
                }
                let mut used_cluster = false;
                // Glass of several bodies draws them by themselves while
                // they are large enough to be told apart.
                let bodies = &gpu.volume[i].bodies;
                let wide = || 2. * b.radius() * now.view.px / (bc.distance(now.view.eye) - b.radius()).max(0.05);
                let apart = now.sight.filter(|_| {
                    made.clear
                        && made.family == 2
                        && bodies.len() > 1
                        && !part.high
                        && object.custom_mat[0] == 0
                        && piece.skin.is_none()
                        && morph == 0
                        && !has_pres_sim
                        && !both_sides()
                        && wide() > BODY_PX * (bodies.len() as f32).sqrt()
                });
                if made.clear {
                    let list = if part.viewmodel {
                        &mut self.viewmodel_transparent
                    } else if object.custom_mat[0] != 0 && object.custom_mat[2] & crate::materials::custom::ON_SURFACE != 0 {
                        self.stats.surface_layers += 1;
                        &mut self.surface_layers
                    } else {
                        &mut self.transparent
                    };
                    if let Some(sight) = apart {
                        for body in bodies {
                            let (object, middle) = body_of(&object, body, made.flat, sight);
                            list.push(Pending {
                                start: gpu.base.unwrap_or(0) + body.first,
                                count: body.count,
                                distance: sorted_at(middle.distance_squared(now.view.eye), part.sort_offset + who.sort_offset),
                                object: self.objects.len() as u32,
                                faces: solid_glass(&object),
                                ..item
                            });
                            self.objects.push(object);
                        }
                    } else {
                        list.push(item);
                    }
                }
                if part.viewmodel {
                    if made.clear {
                        self.stats.viewmodel_transparent += 1;
                        self.stats.transparent += 1;
                        self.stats.transparent_triangles += count as usize / 3;
                        self.stats.viewmodel_triangles += count as usize / 3;
                    } else {
                        self.stats.programs[program as usize] += 1;
                        self.stats.viewmodel_opaque += 1;
                        self.stats.opaque_triangles += count as usize / 3;
                        self.stats.viewmodel_triangles += count as usize / 3;
                        self.viewmodel_opaque.push(item);
                    }
                } else if made.clear {
                    self.stats.transparent += 1;
                    self.stats.transparent_triangles += count as usize / 3;
                    self.stats.refractive += usize::from(glass);
                    let scene = if object.custom_mat[0] != 0 { object.custom_mat[2] } else { 0 };
                    self.stats.bending += usize::from(scene & crate::materials::custom::BENDS_SCENE != 0);
                    self.stats.frosted += usize::from(glass && made.roughness > 0.);
                } else if !has_wpo && let Some(&Some(job))=part.cluster_jobs.get(i) {
                    used_cluster = true;
                    let master = object.custom_mat[0];
                    let vis_eligible = master == 0 && program == Program::Plain && !item.masked && morph == 0 && !has_pres_sim && !made.wind && !made.slab;
                    let style = if master == 0 {
                        self.stats.cut_programs[program as usize] += 1;
                        crate::refinement::Style { program: program as u32, ..Default::default() }
                    } else {
                        let range = CustomRange { master, program, masked: made.masked, deferred: made.deferred, start: 0, end: 0, cuts: true };
                        self.stats.custom_cuts += 1;
                        if !self.custom_cuts.iter().any(|r| r.style() == range.style()) {
                            self.custom_cuts.push(range);
                        }
                        range.style()
                    };
                    // A skinned cluster poses its node bounds on the GPU from
                    // the same `model_joints` slice the vertex shader reads.
                    self.placed.push(Placed {
                        job,
                        instance: Some(self.instances.len() as u32),
                        style,
                        matrix,
                        joint_base: joints,
                        vis_eligible,
                        foliage: made.foliage,
                        wind: made.wind,
                        // Without them on the graphics card the bounds need the joints here.
                        joints: match piece.skin {
                            Some(skin) if joints == 0 => {
                                let first = part.pose.starts[skin];
                                part.pose.joints[first..first + model.rig.skins[skin].joints.len()].to_vec()
                            }
                            _ => vec![],
                        },
                    });
                    self.instances.push(object);
                    self.stats.programs[program as usize] += 1;
                } else {
                    self.stats.programs[program as usize] += 1;
                    self.stats.opaque_triangles += count as usize / 3;
                    self.opaque.push(Pending { boxed: self.boxes.len() as u32, ..item });
                    self.boxes.push(crate::behind::Piece::new(reach.lo, reach.hi));
                }
                self.stats.submitted += 1;
                self.stats.high += part.high as usize;
                if !used_cluster {
                    self.stats.triangles += count as usize / 3;
                }
                self.stats.skinned += piece.skin.is_some() as usize;
            } else {
                self.stats.culled += 1;
                // Its shadow is cut by the same posed bounds.
                if let Some(&Some(job)) = part.cluster_jobs.get(i)
                    && piece.skin.is_some()
                {
                    self.placed.push(Placed { job, joint_base: joints, ..Default::default() });
                }
            }
            if !piece_shadow && !piece_any_sun { return }
            let (mut piece_stamp, mut still_stamp) = (0u64, 0u64);
            let compute_stamp = |from: u64, wind_moving: bool| {
                use std::hash::Hasher;
                let mut hash = samples::Fold::after(from);
                // Even a stationary transform can displace vertices at
                // either clock. This also applies to the calm lamp stamp.
                if has_wpo {
                    hash.write_u32(env.seconds.to_bits());
                    hash.write_u32(env.wind_clock.to_bits());
                }
                if wind_moving {
                    hash.write_u32(env.wind.to_bits());
                    hash.write_u32(env.wind_clock.to_bits());
                }
                if bent {
                    for row in crate::bends::over(env.bends, reach.lo, reach.hi) {
                        hash.write(bytemuck::bytes_of(row));
                    }
                }
                hash.finish()
            };
            // Shadow maps cut what the camera would cut.
            let cut = part.cluster_jobs.get(i).copied().flatten().filter(|_| !has_wpo && !made.clear);
            let lamp_cut = cut.is_some() && piece_shadow && self.keys.is_some() && env.sun.is_some();
            let mut radius = reach.radius();
            if piece_shadow {
                if let Some(keys) = &mut self.keys {
                    // Lamps keep depth that only the wind has outdated.
                    still_stamp = compute_stamp(made.stamp, false);
                    if !wind_moving {
                        piece_stamp = still_stamp;
                    }
                    let gust = u64::from(env.wind.to_bits()) << 32 | u64::from(env.wind_clock.to_bits());
                    let turns = now.rigged || now.broken || morph != 0 || has_pres_sim || has_wpo;
                    let can = turns || who.driven;
                    let caster = crate::shadows::Caster {
                        center: reach.center(),
                        half: reach.half(),
                        stamp: still_stamp,
                        sway: if wind_moving { gust } else { 0 },
                        cut: lamp_cut,
                        step: if now.rests { 0. } else if turns { STRIDE } else { travelled(old, matrix, radius) },
                    };
                    // What sways has turns of its own. An exposure of a
                    // film may not depend on earlier ones.
                    // The pieces of a broken model are movers from the first moment on.
                    let moves = part.stirs[i].moves(still_stamp) || now.broken;
                    if can && !wind_moving && !env.filming && moves {
                        radius = -radius;
                        self.movers.push(caster);
                    } else {
                        keys.push(caster);
                    }
                }
                if !lamp_cut {
                    self.shadow.push(Pending {
                        start,
                        count,
                        distance: bc.distance_squared(now.view.eye),
                        object: caster_row,
                        frosted: false, glass: false,
                        program: Program::Plain,
                        masked: shadow_masked,
                        deferred: false,
                        custom_master: shadow_master,
                        unlit: false,
                        reach: reach.center().extend(radius),
                        half: reach.half(),
                        boxed: 0,
                        faces: false,
                    });
                }
                if env.sun.is_none() {
                    self.stats.shadow += 1;
                    self.stats.shadow_triangles += count as usize / 3;
                }
            }
            let mut sun_masks = [0u8; 2];
            if env.sun.is_some() && piece_any_sun {
                let piece_non_wind_dynamic = now.dynamic
                    || bends
                    || morph != 0
                    || has_pres_sim
                    || (bent && env.bends_moving)
                    || custom_masked_prog
                    || has_wpo;
                // Differs between a cascade where plants sway and a calm one.
                let attribution = |piece_dynamic: bool, wind_moving: bool, coarse: bool| {
                    use crate::shadow_attribution::{
                        BoundsAabb, CasterBucket, CasterLod, CasterReasons,
                    };
                    let lod = if part.high && !coarse {
                        CasterLod::Fine
                    } else if cut.is_some() {
                        CasterLod::Cut
                    } else if part.cluster_jobs.get(i).is_some_and(Option::is_some) {
                        CasterLod::Foundation
                    } else {
                        CasterLod::Coarse
                    };
                    let (bucket, reasons) = if piece_dynamic {
                        let mut r = CasterReasons::EMPTY;
                        if bends {
                            r.insert(CasterReasons::SKINNED);
                        }
                        if has_pres_sim {
                            r.insert(CasterReasons::PRESENTATION_SIM);
                        }
                        if !model.rig.is_empty() && piece.skin.is_none() {
                            r.insert(CasterReasons::MOVED);
                        }
                        if !now.rigged && now.dynamic {
                            r.insert(part.dynamic_reason);
                        }
                        if morph != 0 {
                            r.insert(CasterReasons::MORPH);
                        }
                        if wind_moving {
                            r.insert(CasterReasons::WIND);
                        }
                        if bent && env.bends_moving {
                            r.insert(CasterReasons::FOLIAGE_BEND);
                        }
                        if custom_masked_prog || has_wpo {
                            r.insert(CasterReasons::CUSTOM_MATERIAL);
                        }
                        if r.is_empty() {
                            r.insert(CasterReasons::UNKNOWN);
                        }
                        (CasterBucket::Dynamic, r)
                    } else {
                        (CasterBucket::Static, CasterReasons::STATIC_FULL_REDRAW)
                    };
                    (
                        lod,
                        bucket,
                        reasons,
                        ((who.root as u64) << 32) | (who.part as u64),
                        BoundsAabb::from_min_max(reach.lo.to_array(), reach.hi.to_array()),
                    )
                };
                // Mix entity tag and piece index so identical instances cannot cancel.
                let id_mix = ((u64::from(who.tag) << 32) | (i as u64)).wrapping_mul(0x9e3779b97f4a7c15);
                let mut sun_stamps = [0u64; 2];
                let mut static_mask = 0u8;
                let mut dynamic_mask = 0u8;
                let piece_dist = bc.distance_squared(now.view.eye);
                // A cluster cut, alpha-tested silhouette or vertex deformation
                // must use the geometry and bindings chosen for this frame.
                let can_reduce = part.high && cut.is_none() && !made.masked && !shadow_masked
                    && !has_wpo && !custom_masked_prog && !has_pres_sim && morph == 0
                    && !made.clear && !made.foliage && !made.strand && !made.wind
                    && !part.cluster_jobs.get(i).is_some_and(Option::is_some);
                for (k, &hit) in piece_cascades.iter().enumerate() {
                    if !hit {
                        continue;
                    }
                    let Some(frustum) = env.sun.as_ref().map(|f| &f[k]) else { continue };
                    let calm = wind_moving && frustum.calm;
                    let wind_moving = wind_moving && !calm;
                    let piece_dynamic = piece_non_wind_dynamic || wind_moving || frustum.misses(now.moved);
                    if frustum.gather == Gather::Movers && !piece_dynamic {
                        continue;
                    }
                    if sun_stamps[calm as usize] == 0 {
                        let stamp = if calm {
                            if still_stamp == 0 {
                                still_stamp = compute_stamp(made.stamp, false);
                            }
                            still_stamp
                        } else {
                            if piece_stamp == 0 {
                                piece_stamp = compute_stamp(made.stamp, wind_moving);
                            }
                            piece_stamp
                        };
                        // The kept depth of a cut follows the camera's detail.
                        let turn = if cut.is_some() { env.turn.wrapping_mul(0xd6e8_feb8_6659_fd93) } else { 0 };
                        sun_stamps[calm as usize] = (stamp ^ id_mix ^ turn).max(1);
                    }
                    let mut sun_stamp = sun_stamps[calm as usize];
                    let (mut start, mut count, mut coarse) = (start, count, false);
                    if can_reduce && frustum.caster_texels_per_m > 0.
                        && let Some(range) = sun_range(
                            model, i, part.step,
                            now.diameter * frustum.caster_texels_per_m / model_threshold(now.view, env.model_bias),
                            gpu.base, gpu.loaded, count,
                        )
                    {
                        use std::hash::Hasher;
                        (start, count, coarse) = range;
                        // Continue the same depth hash as the camera with the
                        // submitted range. The placement key is unchanged.
                        let mut hash = samples::Fold::after(made.place);
                        hash.write_u32(start);
                        hash.write_u32(count);
                        sun_stamp = (compute_stamp(hash.finish(), false) ^ id_mix).max(1);
                    }
                    let item = Pending {
                        start,
                        count,
                        distance: piece_dist,
                        object: caster_row,
                        frosted: false, glass: false,
                        program: Program::Plain,
                        masked: shadow_masked,
                        deferred: false,
                        custom_master: shadow_master,
                        unlit: false,
                        reach: reach.center().extend(radius),
                        half: reach.half(),
                        boxed: 0,
                        faces: false,
                    };
                    if piece_dynamic {
                        if piece_non_wind_dynamic {
                            part.moved = env.picture;
                        }
                        if cut.is_none() {
                            self.sun_dynamic[k].push(item);
                        }
                        self.sun.dynamic_hash[k] = self.sun.dynamic_hash[k].wrapping_add(spread(sun_stamp));
                        self.sun.dynamic_count[k] += 1;
                        if wind_moving {
                            self.sun.wind_hash[k] = self.sun.wind_hash[k].wrapping_add(spread(sun_stamp));
                        }
                        if !wind_moving || piece_non_wind_dynamic {
                            self.sun.non_wind_dynamic_hash[k] = self.sun.non_wind_dynamic_hash[k].wrapping_add(spread(sun_stamp));
                        }
                        if env.attributes {
                            let (lod, bucket, reasons, instance_key, bounds) = attribution(true, wind_moving, coarse);
                            self.sun_dynamic_attr[k].push(crate::shadow_attribution::RawCasterSubmission {
                                cascade: k,
                                source: crate::shadow_attribution::CasterSource::Visual,
                                asset: model.source.clone(),
                                lod,
                                bucket,
                                instance_key,
                                draw_key: u64::from(start),
                                triangles: count as usize / 3,
                                bounds,
                                reasons,
                                entity: Some(who.id.to_string()),
                                tag: Some(who.tag),
                            });
                        }
                        dynamic_mask |= 1u8 << k;
                    } else {
                        if cut.is_none() {
                            self.sun_static[k].push(item);
                        }
                        self.sun.static_hash[k] = self.sun.static_hash[k].wrapping_add(spread(sun_stamp));
                        let place = spread(compute_stamp(made.place, false) ^ id_mix);
                        self.sun.static_places[k] = self.sun.static_places[k].wrapping_add(place);
                        if let Some(stills) = k.checked_sub(2).and_then(|k| self.stills.get_mut(k)).filter(|_| frustum.calm) {
                            let place = place ^ (who.part as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                            stills.push(Still { place, detail: spread(sun_stamp) as u32, rect: frustum.rect(reach.center(), reach.half() + PAD) });
                        }
                        self.sun.static_count[k] += 1;
                        if env.attributes {
                            let (lod, bucket, reasons, instance_key, bounds) = attribution(false, wind_moving, coarse);
                            self.sun_static_attr[k].push(crate::shadow_attribution::RawCasterSubmission {
                                cascade: k,
                                source: crate::shadow_attribution::CasterSource::Visual,
                                asset: model.source.clone(),
                                lod,
                                bucket,
                                instance_key,
                                draw_key: u64::from(start),
                                triangles: count as usize / 3,
                                bounds,
                                reasons,
                                entity: Some(who.id.to_string()),
                                tag: Some(who.tag),
                            });
                        }
                        static_mask |= 1u8 << k;
                    }
                }
                if static_mask != 0 || dynamic_mask != 0 {
                    self.sun_piece_masks.push((static_mask, dynamic_mask));
                }
                sun_masks = [static_mask, dynamic_mask];
            }
            if let Some(job) = cut.filter(|_| lamp_cut || sun_masks != [0; 2]) {
                self.cut_casters.push(CutCaster {
                    master: shadow_master,
                    masked: shadow_masked,
                    job,
                    object: caster_row,
                    matrix,
                    wind: made.wind,
                    least: count,
                    masks: sun_masks,
                    lamps: lamp_cut,
                    reach: reach.center().extend(radius),
                    half: reach.half(),
                });
            }
    }
}

/// An actor that a group could not finish.
struct Left {
    root: usize,
    /// The place in `Group::marks` of where its lists were then.
    mark: usize,
    /// Where it stands, if that is known.
    stand: Option<usize>,
    /// Start of any precomputed bounds, up to the next actor or the group's end.
    skin: usize,
    view: Option<usize>,
    sections: Range<usize>,
}
/// What a piece takes up in the bounce light.
pub(super) struct Room {
    /// Actor, part and piece.
    of: [u32; 3],
    /// The room it asks for to be split, as in `Leaves`.
    count: usize,
    /// Its boxes and planes while it is whole, and while it is split.
    takes: [[u32; 2]; 2],
    splits: bool,
}
/// Neighbours in the list of actors, and what those of them that rest show.
#[derive(Default)]
pub(super) struct Group {
    lists: Lists,
    /// All that stands in the bounce light.
    rooms: Vec<Room>,
    /// The most room that one of these asks for.
    most: usize,
    marks: Vec<Mark>,
    left: Vec<Left>,
    // Only unrigged actors have a placement here. Keep these large rows
    // separate so a run of rigged actors only steps through tiny indices.
    stands: Vec<ready::Stand>,
    skin: Vec<Bounds>,
    views: Vec<SkinView>,
    sections: Vec<Section>,
    stamps: samples::Stamps,
    /// Scratch for one actor. Only the final boxes live until submission.
    joints: Vec<Option<Mat4>>,
}
/// What `Lists::choose` changes in a part. It has to find the same once more if the rest of the
/// actor turns out to need more work.
struct Before {
    part: usize,
    form: (bool, u8, f32),
    stamps: (u64, u64, u8, bool),
    reason: crate::shadow_attribution::CasterReasons,
    told: Option<(u64, bool)>,
    /// Where the notes of its traced trees begin.
    trees: usize,
}
impl Before {
    fn of(index: usize, part: &Part, trees: &mut Vec<bool>) -> Self {
        let from = trees.len();
        trees.extend(part.trees.iter().map(|t| t.active));
        Self {
            part: index,
            form: (part.high, part.step, part.tress),
            stamps: (part.last_shadow_stamp, part.last_non_lod_stamp, part.dynamic_ttl, part.stamped),
            reason: part.dynamic_reason,
            told: part.told,
            trees: from,
        }
    }
    fn restore(&self, part: &mut Part, trees: &[bool]) {
        (part.high, part.step, part.tress) = self.form;
        (part.last_shadow_stamp, part.last_non_lod_stamp, part.dynamic_ttl, part.stamped) = self.stamps;
        part.dynamic_reason = self.reason;
        part.told = self.told;
        part.trees.iter_mut().zip(&trees[self.trees..]).for_each(|(t, was)| t.active = *was);
    }
}
impl Root {
    /// Whether it has a skeleton that `ready::Ready` poses. The pieces of a broken model have
    /// one as well, but the simulation places them.
    pub(super) fn has_rig(&self, catalog: &Catalog) -> bool {
        self.parts.iter().any(|p| p.form != Some(Form::Broken) && !catalog.models[p.slot].rig.is_empty())
    }
}
impl Group {
    #[cfg(test)]
    pub fn left(&self) -> usize {
        self.left.len()
    }
    #[cfg(test)]
    pub(super) fn skin_len(&self) -> usize {
        self.skin.len()
    }
    #[cfg(test)]
    pub(super) fn prepared(&self) -> usize {
        self.sections.len()
    }
    #[cfg(test)]
    pub(super) fn projected(&self) -> usize {
        self.views.len()
    }
    fn leave(&mut self, root: usize, stand: Option<usize>) {
        // A rig queued directly after a deferred actor has no intervening
        // scenery. In a crowd the mark can describe hundreds of actors.
        if stand.is_some() || self.left.last().is_none_or(|last| last.root + 1 != root) {
            let now = self.lists.mark(self.rooms.len());
            if self.marks.last() != Some(&now) {
                self.marks.push(now);
            }
        }
        self.left.push(Left { root, mark: self.marks.len() - 1, stand, skin: self.skin.len(), view: None, sections: 0..0 });
    }
    fn fill(
        &mut self,
        first: usize,
        roots: &mut [Root],
        slots: &[usize],
        cached: &mut [Option<Prop>],
        ready: &ready::Ready,
        env: &Env,
        models: &[SourceModel],
        ahead: &ahead::Ahead,
        custom: Option<&Parameters>,
        lookup: &(impl Fn(&mut Root) -> ready::Stand + Sync),
    ) {
        let mut saved = Reuse::default();
        self.lists.compact_group = env.split_limit == 0;
        let mut cache = cached.iter_mut();
        self.skin.clear();
        self.views.clear();
        self.sections.clear();
        let mut poses = ready.worlds(first).peekable();
        let mut stands = ready.stands(first).peekable();
        for (root, index) in roots.iter_mut().zip(first..) {
            if root.rigged {
                self.leave(index, None);
                // Pose evaluation has finished, including any sample shared
                // with an earlier actor. The serial walk still owns palette
                // assignment, history, material resolution and draw order.
                while poses.peek().is_some_and(|p| p.0 < index) {
                    poses.next();
                }
                while stands.peek().is_some_and(|p| p.0 < index) {
                    stands.next();
                }
                if let [part] = root.parts.as_slice()
                    && let Some((_, stand)) = stands.next_if(|p| p.0 == index)
                {
                    let (world, moved) = if let Some((_, world)) = poses.next_if(|p| p.0 == index) {
                        (world, None)
                    } else if part.keeps(&root.beat) && !part.viewmodel && part.form.is_none()
                        && !root.absent(stand) && part.stands(&stand.state) && part.rest.is_none()
                    {
                        let world = stand.parent * part.local;
                        let Some(m) = part.held.as_ref().and_then(|h| h.moved(world)) else { continue };
                        (world, Some(m))
                    } else { continue };
                    let model = &env.catalog.models[part.slot];
                    let gpu = &models[part.slot];
                    if gpu.base.is_some() && !part.viewmodel && !model.pieces.is_empty() && gpu.volume.len() == model.pieces.len()
                        && model.pieces.iter().all(|p| p.skin.is_some() && p.morph.is_none())
                        && gpu.volume.iter().all(|v| v.shapes.is_none())
                    {
                        // Only a single-view, undeformed skin can be tested here.
                        let project = env.boxes.is_some() && model.strand_pixels <= 0.
                            && !env.simulated.get(index).is_some_and(|&s| s)
                            && model.pieces.iter().all(|piece| piece.material.wind.is_none()
                                && !part.finish.shading.or(piece.material.shading).and_then(|s| s.displacement_scale).is_some_and(|d| d > 0.))
                            && !part.piece_materials.iter().flatten().any(|m| m.has_vertex && m.max_displacement > 0.);
                        let mut all = Bounds::default();
                        if let Some(moved) = moved {
                            let rows = &part.held.as_ref().unwrap().rows;
                            if !project || rows.len() != model.pieces.len() || rows.iter().any(|r| r.offset.is_some()) {
                                continue;
                            }
                            for row in rows {
                                let b = moved.around(row.bounds);
                                all.union(b);
                                self.skin.push(b);
                            }
                        } else {
                            self.joints.clear();
                            self.joints.extend(part.pose.joints.iter().map(|&joint| (joint != Mat4::ZERO).then(|| world * joint)));
                            for (piece, volume) in model.pieces.iter().zip(&gpu.volume) {
                                let start = part.pose.starts[piece.skin.unwrap()];
                                let b = volume.in_world(world, Some(&self.joints[start..]), None);
                                all.union(b);
                                self.skin.push(b);
                            }
                        }
                        if project {
                            let left = self.left.last_mut().unwrap();
                            left.view = Some(self.views.len());
                            let view = SkinView::new(env, part, model, gpu, self.lists.keys.is_some(), all);
                            left.sections = view.prepare(env, root, part, model, gpu, world, moved, stand, custom,
                                &self.skin[left.skin..], &mut self.stamps, &mut self.sections);
                            self.views.push(view);
                        }
                    }
                }
                continue;
            }
            if self.lists.compact_group {
                // Eligible props are dense, in the order of these non-rigged roots.
                let row = slots.get(index - first).filter(|&&i| i != usize::MAX).map(|_| cache.next().unwrap());
                if self.lists.fixed(index, root, row, env, models, custom) { continue; }
            }
            if root.still_hidden(env, &mut self.lists) { continue; }
            let stand = lookup(root);
            if root.absent(&stand) {
                root.withdraw(stand.parent, env.traced_sent, &mut self.lists);
                continue;
            }
            if !saved.draw(&mut self.lists, index, root, &stand, env, models, ahead, custom, Some((&mut self.rooms, &mut self.most))) {
                self.leave(index, Some(self.stands.len()));
                self.stands.push(stand);
            }
        }
    }
}
/// A single ordinary draw whose only dependencies on its placement are bounds,
/// depth sorting, motion and glow. Animated materials still check their stamp.
pub(super) struct Moving {
    pub made: rest::Made,
    pub base: u32,
    pub stamp: rest::Stamp,
}
impl Moving {
    pub fn accepts(part: &Part, model: &Model, paint: &paint::Paint) -> bool {
        let [piece] = model.pieces.as_slice() else { return false };
        model.rig.is_empty() && model.detail.is_none() && !part.high && part.form.is_none()
            && part.trees.is_empty() && part.broken_traced.is_empty() && !part.viewmodel && model.strand_pixels <= 0.
            && part.place == 0 && piece.skin.is_none() && piece.node.is_none() && piece.morph.is_none()
            && piece.tress.is_none() && piece.material.wind.is_none() && paint.slab.is_none() && !paint.bulges
            && !matches!(paint.family as usize, 2 | 3) && paint.transmission <= 0.
            && !part.cluster_jobs.first().is_some_and(Option::is_some)
            && !part.finish.shading.or(piece.material.shading).and_then(|s| s.displacement_scale).is_some_and(|d| d > 0.)
            && !part.piece_materials.first().and_then(Option::as_ref).is_some_and(|m| m.has_vertex)
    }
}
impl Lists {
    /// A rigid actor, such as a pair of crossed billboards, can turn on
    /// every frame without changing its shaders or geometry. Validate all
    /// parts before touching any history or output so a cache miss can
    /// return the entire actor to its ordered turn.
    #[allow(clippy::too_many_arguments)]
    pub fn moving(&mut self, index: usize, root: &mut Root, stand: &ready::Stand,
              env: &Env, models: &[SourceModel], custom: Option<&Parameters>,
              refresh: Option<(&mut Parameters, paint::Tables)>) -> bool {
        let Some(boxes) = &env.boxes else { return false };
        let state = &stand.state;
        if !stand.driven || state.clip.is_some() || state.pieces.is_some()
            || env.simulated.get(index).is_some_and(|&s| s)
            || root.look.is_none() || root.look != rest::Look::new(root, state, root.last_parent, true)
        {
            return false;
        }
        let Some(dress) = &mut root.dress else { return false };
        if refresh.is_none() && !dress.matches(state) {
            return false;
        }
        for part in &root.parts {
            let Some(cached) = &part.paints.moving else { return false };
            let haze = cached.made.haze && env.haze.is_some();
            if !part.stands(state) || part.rest.is_some() || part.gi || part.casts && !haze || part.shadow_only != haze
                || part.viewmodel || !part.trees.is_empty() || !part.broken_traced.is_empty()
                || models[part.slot].base != Some(cached.base)
            {
                return false;
            }
        }
        let rests = refresh.is_none() && stand.parent == root.last_parent;
        let custom = if let Some((parameters, tables)) = refresh {
            let [part] = root.parts.as_mut_slice() else { return false };
            let id = part.piece_materials.first().and_then(Option::as_ref).filter(|m| m.programmable).and_then(|m| m.id.as_deref());
            let cached = part.paints.moving.as_mut().unwrap();
            // Only the ordered walk can allocate a new parameter slot. Do
            // not keep the old slot alive when replacing it, even offscreen.
            let Some(id) = id else { return false };
            if !cached.stamp.current(parameters, id) || cached.made.custom_masked {
                return false;
            }
            let name = env.catalog.models[part.slot].pieces[0].material_name.as_deref();
            let Some(over) = dress.parameters(state, name) else { return false };
            let Some(row) = parameters.resolve_slot(id, Some(&over.params), |surface| {
                tables.surfaces.get(surface).copied().unwrap_or(crate::materials::custom::UNBOUND_SURFACE_SLOT)
            }) else { return false };
            debug_assert_eq!(cached.made.object.custom_mat[0], row[0]);
            cached.made.object.custom_mat[1] = row[1];
            cached.stamp = rest::Stamp::of(Some(parameters), Some(Some(id)), row[1]);
            // A later slow path must never see a paint for the previous row.
            part.paints.fit(None, 1);
            paint::Dress::worn(&mut root.dress, state);
            Some(&*parameters)
        } else {
            for part in &mut root.parts {
                let id = part.piece_materials.first().and_then(Option::as_ref).filter(|m| m.programmable).and_then(|m| m.id.as_deref());
                if !part.paints.moving.as_mut().unwrap().stamp.holds(custom, id) {
                    return false;
                }
            }
            custom
        };
        let mut submitted = false;
        let driven = root.wanders();
        for (index_in_actor, part) in root.parts.iter_mut().enumerate() {
            let gpu = &models[part.slot];
            let world = stand.parent * part.local;
            let old = if env.reset || !part.drawn { world } else { part.previous[0] };
            let b = gpu.volume[0].in_world(world, None, None);
            if part.shadow_only {
                // The smoke can cast a shadow in the play area without the
                // card being visible. Keep cascade motion history for a
                // switch back to conventional shadows as well.
                let who = Who {
                    root: index, part: index_in_actor, id: &root.id, tag: root.tag,
                    driven, breaks: root.breaks, animated: root.movable, sort_offset: state.sort_offset,
                };
                let model = &env.catalog.models[part.slot];
                part.stamped &= rests;
                let now = self.choose(env, &who, part, model, gpu.loaded, state, world, [b, b], &[], rests, true, None);
                part.previous[0] = world;
                part.drawn = now.visible;
                part.gone = None;
                let hits = now.casts(env, b, b, false, true);
                if !hits.haze {
                    self.stats.culled += 1;
                    continue;
                }
                let mut made = part.paints.moving.as_ref().unwrap().made;
                made.object.current = rows(world);
                let sent = rest::Sent {
                    made, hits, matrix: world, old, bounds: b, reach: b, joints: 0, morph: 0, sim: false,
                };
                self.piece(env, &who, &now, custom, part, model, gpu, 0, sent);
                continue;
            }
            let cached = part.paints.moving.as_mut().unwrap();
            let view = env.sight.first();
            let seen = part.drawn && boxes.visible(b.lo, b.hi, 0.04);
            let visible = seen || boxes.visible(b.lo, b.hi, 0.05);
            let shown = seen || (!part.drawn && visible && boxes.visible(b.lo, b.hi, 0.04));
            let distance = b.center().distance_squared(view.eye);
            let radius = b.radius();
            let px = 2. * radius * view.px / (distance.sqrt() - 0.3 * radius).max(0.05);
            part.refracts = env.filming || refracts(px, part.refracts);
            part.previous[0] = world;
            part.drawn = visible;
            part.gone = None;
            if !shown {
                self.stats.culled += 1;
                continue;
            }
            let made = &mut cached.made;
            made.object.current = rows(world);
            made.object.previous = rows(old);
            self.ordinary(env, b, b, made, custom, sorted_at(distance, part.sort_offset + state.sort_offset), false, &made.object);
            let object = self.objects.last_mut().unwrap();
            let glow = object.glow.truncate();
            if part.glow[0].live(glow, object.uv_xform, made.glow_map, world != old, env.reset) && glow.max_element() > 0. {
                object.response.y += LIVE_GLOW;
            }
            submitted = true;
        }
        root.last_parent = stand.parent;
        root.look.as_mut().unwrap().parent = stand.parent;
        (root.hidden, root.gone) = (false, false);
        (root.beat.load, root.beat.px) = (0, 0.);
        self.stats.visible += usize::from(submitted);
        true
    }
}
/// Scratch for reusing unchanged actors. A single worker can write straight
/// into the finished list, with no group buffers to allocate or merge.
#[derive(Default)]
pub(super) struct Reuse<'a> {
    before: Vec<Before>,
    trees: Vec<bool>,
    nows: Vec<(usize, Mat4, Now<'a>)>,
}
impl<'a> Reuse<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        out: &mut Lists,
        index: usize,
        root: &mut Root,
        stand: &ready::Stand,
        env: &Env<'a>,
        models: &[SourceModel],
        ahead: &ahead::Ahead,
        custom: Option<&Parameters>,
        mut grouped: Option<(&mut Vec<Room>, &mut usize)>,
    ) -> bool {
        if root.parts.first().is_some_and(|p| p.paints.moving.is_some())
            && out.moving(index, root, stand, env, models, custom, None)
        {
            return true;
        }
        let Self { before, trees, nows } = self;
        let ready::Stand { state, parent, driven } = stand;
        // Reject moving parts before comparing material overrides.
        let known = |p: &Part| !p.stands(state) || models[p.slot].base.is_none() || p.rest.is_some();
        if root.look.is_none() || env.simulated.get(index).is_some_and(|&s| s) || !root.parts.iter().all(known)
            || !rest::Look::rests(root, state, *parent, *driven)
        {
            return false;
        }
        (before.clear(), trees.clear(), nows.clear());
        let from = [out.ahead.len(), out.traced.len(), out.requests.len(), out.finer.len()];
        let mut who = Who {
            root: index,
            part: 0,
            id: &root.id,
            tag: root.tag,
            driven: root.wanders(),
            breaks: root.breaks,
            animated: root.movable,
            sort_offset: state.sort_offset,
        };
        let mut holds = true;
        for (part_index, part) in root.parts.iter_mut().enumerate() {
            who.part = part_index;
            if !part.stands(state) {
                if part.form == Some(Form::Broken) {
                    ahead.ask(part.slot, *parent * part.local, env.sight, &mut out.ahead);
                }
                part.withdraw(who.driven || who.breaks, env.traced_sent, &mut out.traced);
                continue;
            }
            part.gone = None;
            let (model, gpu) = (&env.catalog.models[part.slot], &models[part.slot]);
            let Some(base) = gpu.base else { continue };
            before.push(Before::of(part_index, part, trees));
            let mut kept = part.rest.take().expect("asked for above");
            let world = *parent * part.local;
            let (bounds, seen) = kept.blow(env.wind, env.bends);
            let now = out.choose(env, &who, part, model, gpu.loaded, state, world, [bounds, seen], &[], true, *driven, None);
            kept.fit(base, if part.high { gpu.loaded.map(|page| (page, part.step)) } else { None }, now.traced_active);
            holds = (0..model.pieces.len()).all(|i| now.hides(i) || (
                kept.rows[i].holds(custom, part.program(i).flatten())
                    && (env.split_limit != 0 || !kept.rows[i].leaves().is_some_and(|l| l.large_tile))
            ));
            part.rest = Some(kept);
            if !holds {
                break;
            }
            nows.push((part_index, world, now));
        }
        if !holds {
            before.iter().for_each(|b| b.restore(&mut root.parts[b.part], trees));
            out.ahead.truncate(from[0]);
            out.traced.truncate(from[1]);
            out.requests.truncate(from[2]);
            out.finer.truncate(from[3]);
            return false;
        }
        root.last_parent = *parent;
        (root.hidden, root.gone) = (false, false);
        (root.beat.load, root.beat.px) = (0, 0.);
        let submitted = out.stats.submitted;
        for (part_index, world, now) in nows.iter() {
            let part = &mut root.parts[*part_index];
            who.part = *part_index;
            let model = &env.catalog.models[part.slot];
            let kept = part.rest.take().expect("put back above");
            out.stats.logical_joints += part.pose.joints.len();
            // Those of a hidden section are never made.
            for (i, row) in kept.rows.iter().enumerate().filter(|(_, r)| r.ready) {
                if let Some(leaves) = row.leaves() {
                    if out.compact_group {
                        out.stand(leaves, Some(row), 0);
                    } else if let Some((rooms, most)) = grouped.as_mut() {
                        rooms.push(Room { of: [index, *part_index, i].map(|v| v as u32), count: leaves.count, takes: leaves.takes(), splits: false });
                        // A later join assigns room in actor order.
                        out.stand(leaves, Some(row), isize::MAX as usize);
                        if leaves.count < isize::MAX as usize {
                            **most = (**most).max(leaves.count);
                        }
                    } else if !kept.sways {
                        out.stationary(row.prepared.as_ref().unwrap(), env);
                    } else {
                        out.flush(env);
                        out.stand(leaves, Some(row), env.split_limit);
                    }
                }
                let Some(piece) = &row.prepared else { continue };
                out.retained(env, &who, now, custom, part, model, &models[part.slot], i, row, world, &piece.made);
            }
            part.rest = Some(kept);
            (part.clock, part.held) = (None, None);
            part.drawn = now.visible;
        }
        out.stats.visible += usize::from(out.stats.submitted != submitted);
        true
    }
}
impl Root {
    /// Recheck actors in reserve without constructing a temporary presentation.
    /// A hidden actor can move before appearing, so always keep its current place.
    fn still_hidden(&mut self, env: &Env, out: &mut Lists) -> bool {
        if self.hidden && self.hand.is_none()
            && let Some(shown) = env.dormant
            && let Some(id) = &self.controller
            && let Some(pose) = shown.hidden_at(id, &mut self.pose_hint)
        {
            self.withdraw(placement::driven(pose, self.relative), env.traced_sent, out);
            return true;
        }
        false
    }
    /// Take it out of the frame, as nothing of it shows.
    pub(super) fn withdraw(&mut self, parent: Mat4, sent: u64, out: &mut Lists) {
        self.last_parent = parent;
        self.hidden = true;
        self.look = None;
        out.stats.hidden += 1;
        if self.gone {
            return;
        }
        let wanders = self.wanders();
        self.gone = self.parts.iter_mut().fold(true, |gone, p| p.withdraw(wanders, sent, &mut out.traced) && gone);
    }
}
impl Part {
    /// The id of the program that shades a piece, if it has one of its own.
    pub(super) fn program(&self, i: usize) -> Option<Option<&str>> {
        self.piece_materials.get(i).and_then(Option::as_ref).filter(|m| m.programmable).map(|m| m.id.as_deref())
    }
}
/// Work out the actors that rest, on all threads.
#[allow(clippy::too_many_arguments)]
pub(super) fn gather(
    groups: &mut Vec<Group>,
    roots: &mut [Root],
    props: &mut Props,
    ready: &ready::Ready,
    keys: bool,
    env: &Env,
    models: &[SourceModel],
    ahead: &ahead::Ahead,
    custom: Option<&Parameters>,
    lookup: &(impl Fn(&mut Root) -> ready::Stand + Sync),
) {
    groups.resize_with(roots.len().div_ceil(GROUP), Group::default);
    let mut slots = props.slots.as_slice();
    let mut rows = props.rows.as_mut_slice();
    let mut work: Vec<_> = roots.chunks_mut(GROUP).zip(groups).enumerate().map(|(i, (chunk, group))| {
        let (span, next) = slots.split_at(chunk.len().min(slots.len()));
        slots = next;
        let count = span.iter().filter(|&&i| i != usize::MAX).count();
        let (part, next) = std::mem::take(&mut rows).split_at_mut(count);
        rows = next;
        // Last frame's work is a scheduling hint only. A dense crowd can
        // have many times more sections than a group of scenery. Start
        // those runs first so one heavy group doesn't finish alone.
        let weight = group.skin.len().saturating_mul(4).saturating_add(group.lists.objects.len())
            .saturating_add(group.lists.proxies.len()).saturating_add(group.lists.stats.culled);
        (std::cmp::Reverse(weight), i * GROUP, chunk, group, span, part)
    }).collect();
    if work.len() > 4 {
        work.sort_unstable_by_key(|w| (w.0, w.1));
    }
    let fill = |_: usize, (_, first, roots, group, span, part): &mut (_, usize, &mut [Root], &mut Group, &[usize], &mut [Option<Prop>])| {
        group.lists.clear(keys);
        (group.rooms.clear(), group.marks.clear(), group.left.clear(), group.stands.clear());
        group.most = 0;
        group.fill(*first, roots, span, part, ready, env, models, ahead, custom, lookup);
    };
    crate::prepare::fill(&mut work, 3, fill);
}
/// Joins the lists of the groups and hands out the actors that they left.
pub(super) struct Turns<'g> {
    groups: &'g mut [Group],
    /// The present group and the next of the actors it left.
    now: (usize, usize),
    stretches: Vec<Stretch>,
    /// Without groups, the actors that are to come.
    alone: Range<usize>,
}
impl<'g> Turns<'g> {
    pub fn of(groups: &'g mut [Group]) -> Self {
        Self { groups, now: Default::default(), stretches: vec![], alone: 0..0 }
    }
    pub fn alone(roots: usize) -> Self {
        Self { groups: &mut [], now: Default::default(), stretches: vec![], alone: 0..roots }
    }
    /// Consume the common stretches of scenery without building an optional
    /// presentation per prop. Stop at the first actor requiring a full pose.
    #[inline(never)]
    pub fn simple(&mut self, out: &mut Lists, roots: &mut [Root], props: &mut Props, env: &Env, models: &[SourceModel], custom: Option<&Parameters>) -> Option<usize> {
        while let Some(index) = self.alone.next() {
            let root = &mut roots[index];
            if !out.fixed(index, root, props.get_mut(index), env, models, custom) && !root.still_hidden(env, out) {
                return Some(index);
            }
        }
        None
    }
    /// The next actor to work out. What comes before it has its place in `out`, but is not in it
    /// until this answers with `None`.
    pub fn next(&mut self, out: &mut Lists, roots: &[Root], split_limit: usize) -> Option<(usize, Option<&ready::Stand>, &[Bounds], Option<&SkinView>, &mut [Section])> {
        while self.now.0 < self.groups.len() {
            let (index, next) = self.now;
            let group = &mut self.groups[index];
            let prior = next.checked_sub(1).map(|i| group.left[i].mark);
            let left = group.left.get(next).map(|l| (l.root, l.mark, l.stand));
            // Consecutive actors often share the same mark. No scenery to
            // join in between them, so don't even load the list lengths.
            if left.is_none() || prior != left.map(|l| l.1) {
                let at = prior.map_or_else(Mark::default, |i| group.marks[i]);
                let end = left.map_or_else(|| group.lists.mark(group.rooms.len()), |l| group.marks[l.1]);
                if let Some(s) = out.join(group, at, end, split_limit) {
                    self.stretches.push(Stretch { group: index, ..s });
                }
            }
            if let Some((root, _, stand)) = left {
                self.now = (index, next + 1);
                let group = &mut self.groups[index];
                let start = group.left[next].skin;
                let end = group.left.get(next + 1).map_or(group.skin.len(), |l| l.skin);
                let view = group.left[next].view.map(|i| &group.views[i]);
                let sections = &mut group.sections[group.left[next].sections.clone()];
                return Some((root, stand.map(|i| &group.stands[i]), &group.skin[start..end], view, sections));
            }
            group.stands.clear();
            out.add(&group.lists);
            self.now = (index + 1, 0);
        }
        if !self.stretches.is_empty() {
            out.fill(self.groups, &std::mem::take(&mut self.stretches), roots);
        }
        self.alone.next().map(|i| (i, None, &[][..], None, &mut [][..]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::tests::{camera, handed_on, project, triangle};
    use world::parallel::with_threads;

    /// Every list that a frame leaves behind.
    fn everything(plan: &Planner) -> Vec<String> {
        let pending = |b: &[Batch]| b.iter().flat_map(|b| &b.pending).map(|p| (p.object, p.start, p.boxed, p.reach.to_array(), p.half.to_array())).collect::<Vec<_>>();
        let casters = plan.cut_casters.iter().map(|c| (c.job, c.object, c.masks, c.reach.to_array(), c.half.to_array())).collect::<Vec<_>>();
        let jobs = plan.jobs.rows.iter().map(|j| (j.instance, j.style)).collect::<Vec<_>>();
        let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        vec![
            handed_on(plan),
            format!("{:?}", plan.proxies.news().places),
            format!("{:?}", plan.traced_updates),
            format!("{:?} {:?} {:?}", plan.requests, plan.pages.finer, plan.ahead.pages),
            format!("{:?} {:?}", bits(&plan.demand.scores), bits(&plan.demand.translucent_scores)),
            format!("{:?} {:?}", pending(&plan.sun_static), pending(&plan.sun_dynamic)),
            format!("{casters:?} {jobs:?} {:?}", bytemuck::cast_slice::<_, u32>(&plan.objects)),
            format!("{:?}", plan.roots.iter().flat_map(|r| &r.parts).map(|p| (p.drawn, p.high, p.step, p.dynamic_ttl, p.last_shadow_stamp)).collect::<Vec<_>>()),
            format!("{:?} {:?}", plan.stats.omitted_proxies, (plan.stats.refractive, plan.stats.transparent_triangles, plan.stats.cut_programs)),
        ]
    }

    #[test]
    fn dormant_actors_keep_their_placement_and_wake_on_the_first_visible_picture() {
        let mut p = project(json!([
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"box"}}}
        ]));
        p.game.play = Some(Default::default());
        p.kits.clear();
        p.game.requirements.clear();
        let rules = "return {step(f){return {}}}";
        p.scripts.insert(p.game.rules.clone(), rules.into());
        let mut run = world::Run::new(&p, &world::cook_rules(rules).unwrap(), 17, 0).unwrap();
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "box");
        m.visuals.slots = vec![0];
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        for frame in 0..6 {
            let pose = run.state.play.as_mut().unwrap().poses.get_mut("actor").unwrap();
            pose.visible = frame == 0 || frame == 4;
            pose.translation[0] = frame as f32;
            let shown = run.state.shown(1.);
            with_threads(1, || plan.extract_actors(&m.visuals, &camera(), 0., false, false, 128, None, None, Some(&shown), |id| {
                assert!(!(2..4).contains(&frame), "built a full pose for a dormant actor");
                shown.get(id)
            }));
            assert_eq!(plan.roots[0].last_parent.w_axis.x, frame as f32);
            assert_eq!(plan.stats.hidden, usize::from(frame != 0 && frame != 4));
        }
    }

    #[test]
    fn unchanged_proxy_runs_span_movers_and_end_when_the_order_changes() {
        let p = project(json!([
            {"id":"a","name":"A","components":{"Visual":{"kind":"model","asset":"wall"}}},
            {"id":"b","name":"B","components":{"Driver":{},"Visual":{"kind":"model","asset":"wall"}}},
            {"id":"c","name":"C","components":{"Visual":{"kind":"model","asset":"wall","parts":[{"kind":"model","asset":"wall"}]}}},
            {"id":"d","name":"D","components":{"Driver":{},"Visual":{"kind":"model","asset":"wall"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "wall");
        m.visuals.slots = vec![0; 5];
        m.visuals.models[0].pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
        let [mut fast, mut slow] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        for frame in 0..32 {
            let limit = if (15..22).contains(&frame) { 3 } else { 99 };
            let pose = |id: &str| Some(Presentation {
                visible: id != "b" || !(7..12).contains(&frame),
                translation: [if id == "b" { frame as f32 * 0.1 } else { 0. }, 0., 0.],
                rotation: Quat::from_rotation_y(if frame >= 10 { 0.3 } else { 0. }).to_array(),
                tint: if id == "d" && frame >= 4 { [0.25; 3] } else { [1.; 3] },
                ..Default::default()
            });
            for (plan, audit) in [(&mut fast, false), (&mut slow, true)] {
                plan.sun_frustums = Some([Frustum::between(Mat4::IDENTITY, 1); CASCADES]);
                with_threads(if frame == 26 { 2 } else { 1 }, || {
                    plan.extract(&m.visuals, &camera(), frame as f32 / 60., false, audit, limit, None, pose)
                });
            }
            if frame == 5 {
                assert!(fast.lists.runs.retained() >= 2);
            }
            assert_eq!(everything(&fast), everything(&slow), "frame {frame}");
        }
    }

    #[test]
    fn distant_sun_keeps_camera_and_near_ranges_and_hashes_the_actual_mesh() {
        let p = project(json!([{"id":"post","name":"Post","components":{"Visual":{"kind":"model","asset":"prop"}}}]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "prop");
        m.visuals.slots = vec![0];
        let model = &mut m.visuals.models[0];
        model.detail = Some(Detail { page: 32, threshold: 18., ranges: vec![[0, 12]] });
        model.steps.push(Step { below: 65., ranges: vec![[12, 6]] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 6, visual_indices: 18, ..Default::default() });
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        plan.models[0].loaded = Some(30);
        let eye = camera();
        let mut hashes = Vec::new();
        for frame in 0..6 {
            // One live coarse layer, one intermediate layer, the rest at camera detail.
            let on = matches!(frame, 1..=4);
            if frame == 3 {
                plan.models[0].loaded = Some(60);
            }
            let mut layers = [Frustum::from_clip(eye.clip); CASCADES];
            if on {
                layers[2].caster_texels_per_m = 10.;
                layers[3].caster_texels_per_m = 1.;
            }
            plan.sun_frustums = Some(layers);
            with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60., frame == 0, false,
                0, None, |_| unreachable!()));
            assert!(plan.roots[0].parts[0].high);
            let start = if frame >= 3 { 60 } else { 30 };
            for k in 0..CASCADES {
                let item = &plan.sun_static[k].pending[0];
                let want = match (on, k) {
                    (true, 2) => (start + 12, 6),
                    (true, 3) => (0, 3),
                    _ => (start, 12),
                };
                assert_eq!((item.start, item.count), want, "frame {frame}, layer {k}");
            }
            hashes.push(plan.sun_static_hash);
        }
        assert_eq!(hashes[0][0], hashes[1][0]);
        assert_ne!(hashes[0][2], hashes[1][2]);
        assert_ne!(hashes[0][3], hashes[1][3]);
        assert_eq!(hashes[1], hashes[2]);
        assert_ne!(hashes[2][2], hashes[3][2]);
        assert_eq!(hashes[2][3], hashes[3][3]);
        assert_eq!(hashes[3], hashes[4]);
        assert_ne!(hashes[4][3], hashes[5][3]);
    }

    #[test]
    fn sun_ranges_never_upgrade_the_camera_or_erase_a_piece() {
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "prop");
        let model = &mut m.visuals.models[0];
        model.detail = Some(Detail { page: 32, threshold: 18., ranges: vec![[0, 12]] });
        model.steps.push(Step { below: 65., ranges: vec![[12, 6]] });
        let choose = |px, step, count| sun_range(model, 0, step, px, Some(17), Some(32), count);
        assert_eq!(choose(90., 1, 6), None);
        assert_eq!(choose(64., 1, 6), None);
        assert_eq!(choose(64., 0, 12), Some((44, 6, false)));
        assert_eq!(choose(10., 1, 6), Some((17, 3, true)));
        assert_eq!(choose(10., 1, 3), None);
        assert_eq!(choose(f32::NAN, 0, 12), None);
        model.pieces[0].count = 0;
        assert_eq!(sun_range(model, 0, 0, 8., Some(17), Some(32), 12), None);
        model.steps[0].ranges[0][1] = 0;
        assert_eq!(sun_range(model, 0, 0, 48., Some(17), Some(32), 12), None);
    }

    #[test]
    fn retained_props_follow_visibility_lamps_gestures_and_detail() {
        let p = project(json!([
            {"id":"lamp","name":"Lamp","components":{"Visual":{"kind":"model","asset":"prop"}}},
            {"id":"post","name":"Post","components":{"Transform":{"translation":[40,0,0]},"Visual":{"kind":"model","asset":"prop"}}},
            {"id":"shade","name":"Shade","components":{"Visual":{"kind":"model","asset":"prop","shadowOnly":true}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "prop");
        m.visuals.slots = vec![0; 3];
        let model = &mut m.visuals.models[0];
        model.pieces[0].material.glow = [0.5; 3];
        model.pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
        model.detail = Some(Detail { page: 32, threshold: 18., ranges: vec![[0, 3]] });
        model.steps.push(Step { below: 65., ranges: vec![[3, 3]] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 6, visual_indices: 6, ..Default::default() });
        let [mut fast, mut slow] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        for frame in 0..68 {
            let shift = if (16..=28).contains(&frame) { -40. } else { 0. };
            let clip = Mat4::from_scale(Vec3::splat(0.05)) * Mat4::from_translation(vec3(shift, 0., 0.));
            let px = match frame { 36..=40 => 220., 41..=45 => 22., _ => 700. };
            let eye = View { clip, px, compact: frame > 28, ..camera() };
            for (plan, audit) in [(&mut fast, false), (&mut slow, true)] {
                // Start with only the visible camera. Switch to a held and a redrawn
                // cascade and to lamps that want shadows for an offscreen prop.
                plan.sun_frustums = Some(std::array::from_fn(|_| if (20..25).contains(&frame) {
                    Frustum::from_clip(clip)
                } else {
                    Frustum::between(clip, 1)
                }));
                plan.shadow_keys = (16..25).contains(&frame).then(Vec::new);
                let mut lamps = Nearby::default();
                lamps.fill([(Vec3::ZERO, 8.)].into_iter());
                plan.lamp_reach = Some(lamps);
                if frame == 30 { plan.models[0].loaded = Some(12); }
                if frame == 49 { plan.models[0].loaded = Some(41); }
                if frame == 54 { plan.set_origin(vec3(12., 0., 0.)); }
                if frame == 59 { plan.forget(); }
                let held = placed::HeldPose {
                    id: "lamp".into(), asset: None, translation: [36., 0., 0.],
                    rotation: [0., 0., 0., 1.], scale: [1.; 3],
                };
                plan.hold(&p, &m, if (62..65).contains(&frame) { std::slice::from_ref(&held) } else { &[] });
                with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60., frame == 0 || frame == 24, audit,
                    frame / 8 % 8, None, |_| unreachable!()));
            }
            if frame == 14 {
                assert!(fast.props.get(0).is_some_and(|p| p.solid));
                assert!(fast.props.get(1).is_some_and(|p| !p.drawn));
            }
            if frame == 62 { assert!(fast.props.get(0).is_none()); }
            assert_eq!(everything(&fast), everything(&slow), "frame {frame}");
        }
    }

    #[test]
    fn retained_sections_keep_glow_and_alpha_draws_when_cameras_and_shadows_change() {
        let p = project(json!([
            {"id":"block","name":"Block","components":{"Visual":{"kind":"model","asset":"block"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "block");
        m.visuals.slots = vec![0];
        let pieces = &mut m.visuals.models[0].pieces;
        let first = g.indices.len();
        for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
            g.indices.push(g.vertices.len() as u32);
            g.vertices.push(ModelVertex::new(pos + Vec3::Z, Vec3::Z, Vec2::ZERO));
        }
        let mut layer = Piece::measure(&g, first).unwrap();
        layer.material.blend = true;
        layer.material.color[3] = 0.5;
        pieces.push(layer);
        pieces[0].material.glow = [0.7; 3];
        let [mut fast, mut slow] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        for frame in 0..36 {
            let shift = if (12..16).contains(&frame) { -48. } else { 0. };
            let clip = camera().clip * Mat4::from_translation(vec3(shift, 0., 0.));
            let eye = View { clip, eye: vec3(frame as f32 * 0.25, 0., 10.), ..camera() };
            for (plan, audit) in [(&mut fast, false), (&mut slow, true)] {
                plan.sun_frustums = Some(std::array::from_fn(|_| if (20..23).contains(&frame) {
                    Frustum::from_clip(clip)
                } else {
                    Frustum::between(clip, 1)
                }));
                plan.shadow_keys = (9..13).contains(&frame).then(Vec::new);
                if frame == 25 { plan.forget(); }
                with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60., frame == 0 || frame == 28,
                    audit, 32, None, |_| unreachable!()));
            }
            assert_eq!(everything(&fast), everything(&slow), "frame {frame}");
        }
    }

    #[test]
    fn retained_draws_refresh_on_detail_changes_and_repaint_at_the_same_address() {
        let p = project(json!([
            {"id":"wall","name":"Wall","components":{"Visual":{"kind":"model","asset":"wall"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "wall");
        m.visuals.slots = vec![0];
        m.visuals.models[0].detail = Some(Detail { page: 32, threshold: 100., ranges: vec![[0, 3]] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
        let [mut fast, mut audit] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        let mut before = None;
        for frame in 0..72 {
            let compact = (16..32).contains(&frame) || frame >= 64;
            let eye = View { compact, ..camera() };
            let page = if frame < 40 { 12 } else { 27 };
            if frame == 48 {
                before = Some(fast.objects[0].tint);
                m.visuals.models[0].pieces[0].material.color = [0.1, 0.5, 0.8, 1.];
            }
            for (plan, full) in [(&mut fast, false), (&mut audit, true)] {
                plan.model_bias = if frame < 64 { 3. } else { 1. };
                plan.models[0].loaded = Some(page);
                plan.sun_frustums = Some([Frustum::between(eye.clip, 1); CASCADES]);
                if frame == 48 {
                    plan.forget_model(0);
                    assert!(plan.props.get(0).is_none());
                }
                with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60., frame == 0,
                    full, 128, None, |_| unreachable!()));
            }
            assert_eq!(everything(&fast), everything(&audit), "frame {frame}");
            let start = if (16..32).contains(&frame) { 0 } else { page };
            assert_eq!(fast.opaque.draws[0].indices.start, start, "frame {frame}");
            if let Some(tint) = before { assert_ne!(fast.objects[0].tint, tint); }
            if matches!(frame, 15 | 31 | 63) {
                let prop = fast.props.get(0).unwrap();
                assert!(prop.solid);
                assert_eq!(prop.made.start, start);
                assert_eq!(prop.made.object.tint, fast.objects[0].tint);
            }
        }
    }

    #[test]
    fn retained_rows_skip_controllers_without_changing_invalidation_indices() {
        let p = project(json!([
            {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"moving"}}},
            {"id":"left","name":"Left","components":{"Visual":{"kind":"model","asset":"left"}}},
            {"id":"effect","name":"Effect","components":{"Driver":{},"Visual":{"kind":"model","asset":"moving"}}},
            {"id":"right","name":"Right","components":{"Visual":{"kind":"model","asset":"right"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        for name in ["moving", "left", "right"] { triangle(&mut m, &mut g, name); }
        m.visuals.slots = vec![0, 1, 0, 2];
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        for frame in 0..6 {
            with_threads(1, || plan.extract(&m.visuals, &camera(), frame as f32 / 60.,
                frame == 0, false, 128, None, |_| Some(world::Presentation::default())));
        }
        assert_eq!(plan.props.rows.len(), 2);
        assert!(plan.props.get_mut(0).is_none() && plan.props.get_mut(2).is_none());
        assert!(plan.props.get(1).is_some() && plan.props.get(3).is_some());
        plan.forget_model(2);
        assert!(plan.props.get(1).is_some() && plan.props.get(3).is_none());
        plan.forget_model(0);
        assert!(plan.props.get(1).is_some());
        plan.forget();
        assert!(plan.props.rows.is_empty());
    }

    #[test]
    fn moving_alpha_draws_follow_history_materials_and_camera_cuts() {
        let p = project(json!([{"id":"card","name":"Card","components":{"Driver":{},
            "Visual":{"kind":"model","asset":"card","gi":false,"castsShadow":false}}}]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "card");
        m.visuals.slots = vec![0];
        let piece = &mut m.visuals.models[0].pieces[0];
        piece.material.blend = true;
        piece.material.glow = [0.5; 3];
        for threads in [1, 3] {
            let [mut fast, mut fresh] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
            let mut pose = world::Presentation::default();
            for frame in 0..32 {
                pose.translation = [if frame < 2 || (4..9).contains(&frame) { 90. + frame as f32 } else { frame as f32 * 0.012 }, 0., 0.];
                pose.visible = frame != 13;
                pose.sort_offset = (frame % 3) as f32;
                pose.section_mask = if frame == 16 { 0 } else { u32::MAX };
                pose.opacity = if frame >= 20 { 0.7 } else { 1. };
                pose.tint = if frame == 12 { [0.2, 0.9, 0.3] } else { [1.; 3] };
                pose.emission = if frame == 13 { 2.0 } else { 1.0 };
                pose.wetness = (frame == 14).then_some(0.7);
                pose.roughness = (frame == 17).then_some(0.2);
                pose.metallic = (frame == 18).then_some(0.8);
                pose.layer_blend = (frame == 19).then_some(0.6);
                if frame == 26 { pose.materials.clear(); }
                if frame == 24 {
                    pose.materials.insert("*".into(), world::MaterialOverride { tint: Some([0.3, 1., 0.2]), ..Default::default() });
                }
                let eye = View { clip: camera().clip * Mat4::from_rotation_y(frame as f32 * 0.01),
                    compact: frame > 10, ..camera() };
                for (plan, audit) in [(&mut fast, false), (&mut fresh, true)] {
                    if frame == 28 { plan.forget_model(0); }
                    with_threads(threads, || plan.extract(&m.visuals, &eye, frame as f32 / 60.,
                        frame == 0 || frame == 11, audit, 16, None, |_| Some(pose.clone())));
                }
                assert_eq!(everything(&fast), everything(&fresh), "frame {frame}, threads {threads}");
                if frame == 1 || frame == 2 {
                    // Start offscreen and move immediately into view. Both
                    // frames reuse the template without losing motion history.
                    assert!(fast.roots[0].parts[0].paints.moving.is_some());
                    assert_eq!(fast.left(), 0);
                }
            }
        }
    }

    #[test]
    fn moving_parts_keep_order_and_reject_a_late_miss_together() {
        let p = project(json!([{"id":"pair","name":"Pair","components":{"Driver":{},
            "Visual":{"kind":"group","gi":false,"castsShadow":false,"parts":[
                {"kind":"model","asset":"core","gi":false,"castsShadow":false},
                {"kind":"model","asset":"rim","gi":false,"castsShadow":false,"translation":[21.,0.,0.]}
            ]}}}]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "core");
        triangle(&mut m, &mut g, "rim");
        m.visuals.slots = vec![0, 1];
        m.visuals.models[1].pieces[0].material.blend = true;
        m.visuals.models[1].pieces[0].material.glow = [0.25; 3];
        for threads in [1, 3] {
            let [mut fast, mut fresh] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
            for frame in 0..40 {
                let x = [-51., -50., -19., -12., -0.01, 0.01, 1.2, 3.][frame % 8];
                let pose = world::Presentation {
                    translation: [x, 0., 0.], visible: frame != 9, sort_offset: (frame % 3) as f32,
                    section_mask: if frame == 17 { 0 } else { u32::MAX },
                    opacity: if frame >= 22 { 0.8 } else { 1. },
                    ..Default::default()
                };
                if frame == 13 {
                    fast.roots[0].parts[1].paints.moving = None;
                }
                for (plan, audit) in [(&mut fast, false), (&mut fresh, true)] {
                    if frame == 28 { plan.forget_model(1); }
                    with_threads(threads, || plan.extract(&m.visuals, &camera(), frame as f32 / 60.,
                        frame == 0 || frame == 20, audit, 16, None, |_| Some(pose.clone())));
                }
                assert_eq!(everything(&fast), everything(&fresh), "frame {frame}, threads {threads}");
                if frame == 1 || frame == 2 {
                    assert!(fast.roots[0].parts.iter().all(|p| p.paints.moving.is_some()));
                    assert_eq!(fast.left(), 0);
                }
            }
        }
    }

    #[test]
    fn parameter_refresh_never_keeps_a_previous_builtin_override() {
        let mut state = world::Presentation::default();
        state.materials.insert("ink".into(), world::MaterialOverride {
            params: [("age".into(), world::materials::ParamValue::Scalar(1.))].into(), ..Default::default()
        });
        let mut dress = None;
        paint::Dress::worn(&mut dress, &state);
        let kept = dress.as_ref().unwrap();
        state.materials.get_mut("ink").unwrap().params.insert("age".into(), world::materials::ParamValue::Scalar(2.));
        assert!(kept.parameters(&state, Some("ink")).is_some());
        assert!(kept.parameters(&state, Some("paper")).is_none());
        state.tint[0] = 0.3;
        assert!(kept.parameters(&state, Some("ink")).is_none());
        state.tint[0] = 1.;
        let old = state.clone();
        state.materials.get_mut("ink").unwrap().uv_scale = Some([2., 2.]);
        assert!(kept.parameters(&state, Some("ink")).is_none());
        paint::Dress::worn(&mut dress, &state);
        assert!(dress.as_ref().unwrap().parameters(&old, Some("ink")).is_none());
    }


    #[test]
    fn shadow_only_cards_follow_the_soft_shadow_map_even_outside_the_view() {
        let mut p = project(json!([{"id":"shade","name":"Shade","components":{"Driver":{},
            "Visual":{"kind":"model","asset":"shade","material":"veil","gi":false,"shadowOnly":true}}}]));
        p.materials.insert("veil".into(), world::materials::MaterialAsset {
            blend: world::materials::BlendMode::Translucent,
            surface: Some("var o = oe_surface(p); return o;".into()),
            ..Default::default()
        });
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "shade");
        m.visuals.slots = vec![0];
        // Programmable materials require a live epoch to reuse a draw.
        let Some((device, _queue)) = crate::test_card::device() else { return };
        let mut materials = crate::materials::CustomMaterials::new(&device, &p);
        let eye = camera();
        for threads in [1, 3] {
            let [mut fast, mut fresh] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
            for frame in 0..32 {
                let x = [90., 92., 36., 38., 4., 2., 0., 1.][frame % 8];
                let pose = world::Presentation {
                    translation: [x, 0., 0.], visible: frame != 11, ..Default::default()
                };
                for (plan, audit) in [(&mut fast, false), (&mut fresh, true)] {
                    let shift = if frame % 8 < 4 { -36. } else { 0. };
                    let map = Frustum::from_clip(eye.clip * Mat4::from_translation(vec3(shift, 0., 0.)));
                    plan.haze_frustum = (!(14..19).contains(&frame)).then_some(map);
                    plan.sun_frustums = Some([map; CASCADES]);
                    with_threads(threads, || plan.extract_with_custom(&m.visuals, &eye, frame as f32 / 60.,
                        frame == 0 || frame == 10, audit, 16, None, Some(&mut materials), |_| Some(pose.clone())));
                }
                assert_eq!(everything(&fast), everything(&fresh), "frame {frame}, threads {threads}");
                assert_eq!(fast.stats.haze, fresh.stats.haze);
                if frame == 2 {
                    assert_eq!(fast.stats.haze, 1);
                    assert!(fast.roots[0].parts[0].paints.moving.as_ref().is_some_and(|m| m.made.haze));
                    assert_eq!(fast.left(), 0);
                }
            }
        }
    }


    #[test]
    fn one_piece_shadow_bounds_follow_lamps_and_cached_cascades() {
        // The test-only assertion in in_shadow compares against the piece
        // tests, including for a moving part just outside the camera.
        let p = project(json!([{"id":"post","name":"Post","components":{
            "Driver":{},"Visual":{"kind":"model","asset":"post"}}}]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "post");
        m.visuals.slots = vec![0];
        let [mut fast, mut reference] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        for frame in 0..36 {
            let x = [0., 21., 21.01, 21.1, 139., 143.][frame / 6];
            let eye = camera();
            for (plan, audit) in [(&mut fast, false), (&mut reference, true)] {
                plan.sun_frustums = Some(std::array::from_fn(|k| {
                    if (frame + k) % 3 == 0 { Frustum::between(eye.clip, 1) }
                    else { Frustum::from_clip(eye.clip) }
                }));
                plan.shadow_keys = (frame % 2 == 1).then(Vec::new);
                with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60.,
                    frame == 0, audit, 0, None, |_| Some(world::Presentation {
                        translation: [x, 0., 0.], ..Default::default()
                    })));
            }
            assert_eq!(everything(&fast), everything(&reference), "frame {frame}");
        }
    }

    #[test]
    fn prop_lists_match_with_a_moving_actor_before_them() {
        let mut actors = vec![json!({"id":"first","name":"First","components":{
            "Driver":{},"Visual":{"kind":"model","asset":"post"}}})];
        actors.extend((1..192).map(|i| json!({"id":format!("post{i}"),"name":"Post","components":{
            "Transform":{"translation":[if i % 11 == 0 { 40 } else { i % 8 },0,0]},
            "Visual":{"kind":"model","asset":"post"}}})));
        let p = project(Value::Array(actors));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "post");
        m.visuals.slots = vec![0; 192];
        let model = &mut m.visuals.models[0];
        model.pieces[0].material.glow = [0.1; 3];
        model.pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
        model.detail = Some(Detail { page: 32, threshold: 100., ranges: vec![[0, 3]] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
        let [mut fast, mut slow] = [(); 2].map(|_| Planner::new(&p, &m, &mut g).unwrap());
        for frame in 0..52 {
            let x = if (32..38).contains(&frame) { (frame - 31) as f32 * 7. } else { 0. };
            let clip = camera().clip * Mat4::from_translation(vec3(-x + 0.01 * (frame % 3) as f32, 0., 0.));
            let eye = View { clip, eye: vec3(x, 0., 10.), compact: frame >= 24, ..camera() };
            for (plan, audit) in [(&mut fast, false), (&mut slow, true)] {
                plan.sun_frustums = Some(std::array::from_fn(|_| if frame == 20 {
                    Frustum::from_clip(clip)
                } else {
                    Frustum::between(clip, 1)
                }));
                plan.shadow_keys = (frame == 21).then(Vec::new);
                plan.model_bias = if (25..29).contains(&frame) { 3. } else { 1. };
                if frame == 23 { plan.models[0].loaded = Some(12); }
                if frame == 30 { plan.models[0].loaded = Some(18); }
                if frame == 43 { plan.forget_model(0); }
                if frame == 48 { plan.set_origin(vec3(6., 0., 0.)); }
                with_threads(1, || plan.extract(&m.visuals, &eye, frame as f32 / 60., frame == 0,
                    audit, 140 + frame % 4, None, |_| Some(world::Presentation {
                        visible: frame % 2 == 0, ..Default::default()
                    })));
            }
            assert_eq!(everything(&fast), everything(&slow), "frame {frame}");
        }
    }

    #[test]
    fn compact_detail_changes_requests_without_dropping_the_base_mesh() {
        let p = project(json!([
            {"id":"lamp","name":"Lamp","components":{"Visual":{"kind":"model","asset":"lamp"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "lamp");
        m.visuals.slots = vec![0];
        m.visuals.models[0].detail = Some(Detail { page: 32, threshold: 100., ranges: vec![[0, 3]] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
        let mut plan = Planner::new(&p, &m, &mut g).unwrap();
        for (compact, bias, fine) in [(true, 1., true), (true, 3., false), (false, 3., true), (true, 1., true)] {
            plan.model_bias = bias;
            let views = [View { compact, ..camera() }];
            with_threads(1, || plan.extract(&m.visuals, Sight::new(&views), 0., false, false, 128, None, |_| None));
            assert_eq!(plan.requests.contains(&32), fine);
            assert_eq!(plan.stats.opaque_triangles, 1);
        }
    }

    #[test]
    fn fixed_props_follow_the_camera_and_only_their_own_pages() {
        let p = project(json!([
            {"id":"lamp","name":"Lamp","components":{"Visual":{"kind":"model","asset":"lamp"}}},
            {"id":"wall","name":"Wall","components":{"Transform":{"translation":[12,0,0]},"Visual":{"kind":"model","asset":"wall"}}},
            {"id":"far","name":"Far","components":{"Transform":{"translation":[-55,0,0]},"Visual":{"kind":"model","asset":"wall"}}},
            {"id":"shade","name":"Shade","components":{"Visual":{"kind":"model","asset":"wall","shadowOnly":true}}},
            {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"wall"}}},
            {"id":"pair","name":"Pair","components":{"Visual":{"kind":"model","asset":"wall","parts":[
                {"kind":"model","asset":"lamp"},{"kind":"model","asset":"lamp"}]}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        triangle(&mut m, &mut g, "lamp");
        triangle(&mut m, &mut g, "wall");
        m.visuals.slots = vec![0, 1, 1, 1, 1, 1, 0, 0];
        m.visuals.models[0].pieces[0].material.glow = [0.5; 3];
        m.visuals.models[0].detail = Some(Detail { page: 32, threshold: 20., ranges: vec![[0, 3]] });
        m.visuals.models[1].pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
        let [mut fast, mut reference] = [(); 2].map(|_| {
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.trace(&m.visuals, &m.traced, &g, crate::traced::VISUAL_ROWS);
            plan
        });
        assert_eq!(fast.models[0].roots, [0, 5]);
        for frame in 0..18 {
            let clip = Mat4::from_scale(Vec3::splat(0.05)) * Mat4::from_translation(vec3(frame as f32 * 4., 0., 0.));
            let eyes = [View { clip, px: if frame == 8 { 5. } else { 700. }, ..camera() }, camera()];
            let sight = Sight::new(&eyes[..if frame >= 12 { 2 } else { 1 }]);
            for (plan, audit) in [(&mut fast, false), (&mut reference, true)] {
                if frame == 4 {
                    plan.models[0].loaded = Some(12);
                    if audit {
                        plan.forget();
                    } else {
                        plan.forget_model(0);
                        assert!(plan.roots[0].look.is_none() && plan.roots[5].look.is_none());
                        assert!(plan.roots[1].look.is_some() && plan.roots[1].dress.is_some());
                    }
                }
                if frame == 10 { plan.models[1].base = Some(31); }
                if frame == 14 { plan.set_origin(vec3(10., 0., 0.)); }
                plan.shadow_keys = (frame % 3 == 0).then(Vec::new);
                plan.sun_frustums = (frame % 4 != 0).then(|| std::array::from_fn(|k| {
                    if k == 0 { Frustum::from_clip(clip) } else { Frustum::between(clip, 1) }
                }));
                with_threads(1, || plan.extract(&m.visuals, sight, frame as f32, frame == 0, audit, frame % 8, None, |id| {
                    assert_eq!(id, "actor");
                    Some(Presentation { translation: [frame as f32, 0., 0.], ..Default::default() })
                }));
            }
            if frame == 3 { assert_eq!(fast.lists.fixed, 4); }
            if frame == 4 { assert_eq!(fast.lists.fixed, 3); }
            if frame == 14 { assert_eq!(fast.lists.fixed, 0); }
            assert_eq!(everything(&fast), everything(&reference), "frame {frame}");
        }
    }

    #[test]
    fn actors_that_rest_are_drawn_the_same_by_any_number_of_threads_and_by_none_apart() {
        use art::visual::wind::Wind;
        const ACTORS: usize = 3 * GROUP + 40;
        const KINDS: [&str; 4] = ["wall", "tree", "pane", "hall"];
        let entities: Vec<_> = (0..ACTORS)
            .map(|i| {
                let visual = match KINDS[i % 4] {
                    "hall" => json!({"kind":"model","asset":"hall","form":"whole","parts":[
                        {"kind":"model","asset":"rubble","form":"broken"}]}),
                    kind => json!({"kind":"model","asset":kind}),
                };
                json!({"id":format!("a{i}"),"name":format!("A {i}"),"components":{"Driver":{},"Visual":visual}})
            })
            .collect();
        let p = project(json!(entities));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        ["wall", "tree", "pane", "hall", "rubble"].iter().for_each(|name| triangle(&mut m, &mut g, name));
        let models = &mut m.visuals.models;
        models[0].pieces[0].boxes = vec![[[-1., 0., -0.1], [0., 1., 0.1]], [[0., 0., -0.1], [1., 1., 0.1]]];
        models[0].detail = Some(Detail { page: 32, threshold: 8., ranges: vec![[0, 3]] });
        models[1].pieces[0].material.wind = Some(Wind { amplitude: 0.22, flutter: 0.04, frequency: 1.5 });
        let glass = world::shading::Shading { family: world::shading::Family::Glass, ..Default::default() };
        (models[2].pieces[0].material.shading, models[2].pieces[0].material.color) = (Some(glass), [0.3, 0.1, 0.1, 1.]);
        models[4].pieces[0].skin = Some(0);
        models[4].rig.nodes = vec![Node::default()];
        models[4].rig.skins.push(Skin { joints: vec![0], inverse: vec![Mat4::IDENTITY.to_cols_array()] });
        m.pages.push(art::scene::Page { id: 32, visual_vertices: 3, visual_indices: 3, ..Default::default() });
        for i in 0..ACTORS {
            m.visuals.slots.push(i as u32 % 4);
            if i % 4 == 3 {
                m.visuals.slots.push(4);
            }
        }
        let state = |id: &str, frame: usize| {
            let i: usize = id[1..].parse().unwrap();
            let step = match i % 11 {
                // Some always move, some stop now and then, and most stand still.
                0 => frame,
                1 => frame / 5,
                _ => 0,
            };
            Presentation {
                translation: [(i % 40) as f32 - 20. + step as f32 * 0.1, (i / 40) as f32 - 10., -((i % 7) as f32)],
                visible: i % 13 != 5 || frame / 4 % 2 == 0,
                opacity: if i % 17 == 3 && frame > 8 { 0.6 } else { 1. },
                pieces: (i % 4 == 3 && i % 5 == frame / 3).then(|| world::visual::Pieces { version: 1, joints: vec![Mat4::IDENTITY].into() }),
                ..Default::default()
            }
        };
        let wide = Frustum::from_clip(Mat4::orthographic_rh(-15., 15., -15., 15., -100., 100.));
        let mut run = |threads: usize, alone: bool, limit: usize| {
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.sun_frustums = Some([wide; CASCADES]);
            plan.shadow_keys = Some(vec![]);
            // Every third wall is drawn as clusters.
            for root in plan.roots.iter_mut().step_by(12) {
                root.parts[0].cluster_jobs = vec![Some(plan.jobs.add(0, root.tag))];
            }
            (0..24)
                .map(|frame| {
                    (plan.wind, plan.wind_clock) = (1. + (frame / 6) as f32, frame as f32);
                    if frame == 12 {
                        plan.models[0].loaded = Some(24);
                        plan.forget();
                    }
                    // Walls change their detail as the camera comes closer.
                    let view = View { px: 100. + frame as f32 * 60., ..camera() };
                    with_threads(threads, || plan.extract(&m.visuals, &view, frame as f32 / 60., frame == 0, alone, limit, None, |id| Some(state(id, frame))));
                    let left: usize = plan.groups.iter().map(|g| g.left.len()).sum();
                    if !alone && threads == 1 { assert!(plan.groups.is_empty()); }
                    if !alone && threads > 1 && frame % 6 == 5 {
                        assert!(left > ACTORS / 15 && left < ACTORS / 2, "{left} are left in frame {frame}");
                    }
                    everything(&plan)
                })
                .collect::<Vec<_>>()
        };
        // With room for all boxes, for some that are split, and for hardly any.
        for limit in [usize::MAX, ACTORS, 300] {
            let one_by_one = run(1, true, limit);
            for threads in [1, 2, 7, 16] {
                for (frame, (a, b)) in one_by_one.iter().zip(run(threads, false, limit)).enumerate() {
                    for (k, (a, b)) in a.iter().zip(&b).enumerate() {
                        assert!(a == b, "list {k} of frame {frame} differs on {threads} threads with room for {limit}");
                    }
                }
            }
        }
    }
}
