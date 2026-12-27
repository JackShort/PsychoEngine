//! Poses made before the loop over the actors, on all threads.
//!
//! The planner walks its actors in order on one thread. Posing one depends on
//! no other, so where threads are worth it `Planner::pose` does that part for
//! every actor with a skeleton beforehand, whatever its model, and the loop
//! only reads. The shared samples are handed out and filled in the order of
//! the loop, so the poses, the shared palettes and the numbers in the report
//! are those of one thread. With little to pose or no workers, the loop
//! poses each actor itself.
use super::*;
use world::{
    Presentation,
    visual::{
        Animation,
        evaluator::{Playback, Source},
        joints::{Blend, History},
    },
};

/// The work of a frame, in joints that play one clip, from which threads help.
/// It takes one thread about 0.15 ms. Waking the others takes most of that.
const LEAST: usize = 2000;

/// About how much work a pose is. With a pose graph, a fade or a layer it takes
/// two to three times as long as with one clip.
pub(super) fn weight(rig: &Rig, animation: Option<&Animation>) -> usize {
    (rig.nodes.len() + rig.joint_count()) / 2 * if animation.is_some_and(blends) { 3 } else { 1 }
}
pub(super) fn blends(a: &Animation) -> bool {
    a.graph.is_some() || a.locomotion.is_some() || a.transition.is_some() || a.inertialize.is_some() || !a.layers.is_empty()
}

/// The names a part's joint layers are found by.
#[derive(Clone, Copy, Default)]
pub(super) struct Names {
    entity: u32,
    part: u32,
    asset: u32,
    /// Whether it is the actor's own model, which a running sequence can pose.
    primary: bool,
}
impl Names {
    /// Without joint layers in the game nobody asks for the names.
    pub fn new(joints: Option<(&History, f32)>, root: &str, part: &Part, model: &Model) -> Self {
        use world::plugin::entity_key as key;
        let names = joints.map_or_else(Self::default, |_| Self { entity: key(root), part: part.part_key, asset: key(&model.source), ..Default::default() });
        Self { primary: part.primary, ..names }
    }
    pub fn blend<'a>(self, joints: Option<(&'a History, f32)>, state: &'a Presentation) -> Blend<'a> {
        let blend = joints
            .map(|(history, alpha)| history.blend(self.entity, self.part, self.asset, alpha))
            .unwrap_or_default();
        if self.primary { blend.staged(state) } else { blend }
    }
}

/// Where an actor stands and what it shows, before anything is drawn.
pub(super) struct Stand {
    pub state: Presentation,
    pub parent: Mat4,
    /// Whether the game moves it.
    pub driven: bool,
}
impl Root {
    pub(super) fn placed_stand(&self, seconds: f32, pose: Option<Presentation>) -> Stand {
        let mut stand = match pose {
            Some(state) => Stand { parent: placement::driven(&state, self.relative), state, driven: true },
            None => Stand {
                parent: self.fallback,
                state: Presentation { visible: self.visible, seconds, ..Default::default() },
                driven: false,
            },
        };
        if let Some(held) = &self.hand {
            stand.parent = **held;
        }
        stand
    }
    /// Whether its own controls decide how it moves, not those of a parent.
    pub(super) fn direct(&self) -> bool {
        self.controller.as_deref() == Some(self.id.as_str())
    }
    /// Whether nothing of it shows in this frame.
    pub(super) fn absent(&self, stand: &Stand) -> bool {
        // An actor that left its cell is where its pose says, or nowhere.
        let lost = self.home.is_some() && self.movable && !stand.driven;
        lost || !stand.state.visible || (!self.direct() && !self.visible) || stand.state.opacity <= 0.
    }
}
impl Part {
    pub(super) fn shows(&self) -> bool {
        self.finish.color[3] > 0.
    }
    /// The pose of the last frame becomes the previous one. The buffers of
    /// the one before it take the new pose.
    pub(super) fn turn_pose(&mut self) {
        std::mem::swap(&mut self.pose.joints, &mut self.previous_joints);
        std::mem::swap(&mut self.pose.morphs, &mut self.previous_morphs);
    }
}

/// What the evaluator said about one pose.
#[derive(Clone, Copy)]
pub(super) struct Made {
    pub stats: PoseStats,
    pub clock: Option<ClipTime>,
    pub reused: bool,
}
struct Actor {
    root: usize,
    stand: Option<Stand>,
}
pub(super) struct Work {
    root: usize,
    part: usize,
    slot: usize,
    /// Its row in `Ready::actors`.
    actor: usize,
    clip: Option<usize>,
    looping: bool,
    speed: f32,
    animated: bool,
    missing: bool,
    pub model: Mat4,
    names: Names,
    source: Source,
    pub made: Made,
}
impl Work {
    pub fn selected<'a>(&self, state: &'a Presentation) -> (Option<usize>, Option<&'a Animation>, bool, bool) {
        (self.clip, state.animation.as_ref().filter(|_| self.animated), self.looping, self.missing)
    }
    fn playback<'a>(&self, state: &'a Presentation) -> Playback<'a> {
        Playback {
            model: self.model,
            animation: state.animation.as_ref().filter(|_| self.animated),
            clip: self.clip,
            seconds: state.seconds,
            speed: self.speed,
            looping: self.looping,
        }
    }
}

/// The poses of a frame until the loop has read them. The lists keep their
/// room from frame to frame, and each pose stays in the buffers of its part.
#[derive(Default)]
pub(super) struct Ready {
    /// The actors with a skeleton, in the order of the loop.
    rigged: Vec<usize>,
    /// Pose budgeting also counts skeletons used for fractures. Newly held
    /// preview objects are appended beyond the indexed scene.
    paced: Vec<usize>,
    indexed: usize,
    /// What the poses of this frame weigh so far. The next frame goes by it.
    pub weight: usize,
    actors: Vec<Actor>,
    work: Vec<Work>,
    /// Set by tests and measurements in place of `LEAST`.
    #[cfg(test)]
    pub least: Option<usize>,
    /// Poses that the loop did not have to make.
    #[cfg(test)]
    pub ahead: usize,
}
impl Ready {
    /// Find the actors with a skeleton again, after the list has changed.
    pub fn find(&mut self, roots: &mut [Root], catalog: &Catalog) {
        self.rigged.clear();
        self.indexed = roots.len();
        self.paced.clear();
        for (i, root) in roots.iter_mut().enumerate() {
            root.rigged = root.has_rig(catalog);
            self.rigged.extend(root.rigged.then_some(i));
            if root.rigged || root.parts.iter().any(|p| !catalog.models[p.slot].rig.is_empty()) {
                self.paced.push(i);
            } else {
                root.beat = Default::default();
            }
        }
    }
    /// The original root numbers are also the phases used to stagger poses.
    pub fn paced(&self, total: usize) -> impl Iterator<Item = usize> + Clone + '_ {
        self.paced.iter().copied().chain(self.indexed..total)
    }
    fn least(&self) -> usize {
        #[cfg(test)]
        if let Some(n) = self.least {
            return n;
        }
        LEAST
    }
    /// Pose everybody that `extract_with_custom` is about to pose, if the last
    /// frame had enough to do.
    #[allow(clippy::too_many_arguments)]
    pub fn pose(
        &mut self,
        catalog: &Catalog,
        roots: &mut [Root],
        models: &mut [SourceModel],
        keys: &Tracks,
        joints: Option<(&History, f32)>,
        viewmodel_preview: Option<Mat4>,
        skips: impl Fn(usize) -> bool,
        lookup: &(impl Fn(&mut Root) -> Stand + Sync),
    ) {
        self.actors.clear();
        self.work.clear();
        #[cfg(test)]
        {
            self.ahead = 0;
        }
        if std::mem::take(&mut self.weight) < self.least() || !crate::prepare::parallel() {
            return;
        }
        // Sampling a controller can blend transforms, joint layers and shader
        // parameters. Assign disjoint ranges of the sparse rigged list to workers.
        // Plan clips in root order afterwards, exactly as for a single thread.
        self.actors.extend(self.rigged.iter().copied().filter(|&i| !skips(i))
            .map(|root| Actor { root, stand: None }));
        let count = self.actors.len();
        let mut rest = roots;
        let mut start = 0;
        let mut spans: Vec<_> = self.actors.chunks_mut(16).map(|actors| {
            let end = actors.last().unwrap().root + 1;
            let (here, later) = std::mem::take(&mut rest).split_at_mut(end - start);
            rest = later;
            let at = start;
            start = end;
            (actors, at, here)
        }).collect();
        crate::prepare::fill(&mut spans, 3, |_, (actors, start, here)| {
            for actor in actors.iter_mut() {
                actor.stand = Some(lookup(&mut here[actor.root - *start]));
            }
        });

        // Keep the pose buffers on the parts. Only a compact reference goes
        // through the evaluator, not two moves of a complete Pose per actor.
        let mut poses = Vec::with_capacity(count);
        let mut actor_index = 0;
        for (actors, start, mut here) in spans {
            let mut from = start;
            for actor in actors {
                let index = actor.root;
                let (_, tail) = here.split_at_mut(index - from);
                let (root, later) = tail.split_first_mut().unwrap();
                here = later;
                from = index + 1;
                let stand = actor.stand.as_ref().unwrap();
                let id = actor_index;
                actor_index += 1;
                if root.absent(stand) { continue; }
                let direct = root.direct();
                for (i, part) in root.parts.iter_mut().enumerate() {
                    let model = &catalog.models[part.slot];
                    // The ordered walk consumes no pose before the model's
                    // base page arrives. A queued one would stall its cursor.
                    if model.rig.is_empty() || models[part.slot].base.is_none()
                        || !part.stands(&stand.state) || part.form == Some(Form::Broken) || part.keeps(&root.beat)
                    {
                        continue;
                    }
                    let names = Names::new(joints, &root.id, part, model);
                    let (clip, animation, looping, missing) = placement::select(
                        &model.rig, &stand.state, direct, stand.driven, part.primary, part.clip, part.looping,
                    );
                    let world = stand.parent * part.local;
                    let mut work = Work {
                        root: index,
                        part: i,
                        slot: part.slot,
                        actor: id,
                        clip,
                        looping,
                        speed: part.speed,
                        animated: animation.is_some(),
                        missing,
                        model: if part.viewmodel { viewmodel_preview.map_or(world, |m| m * world) } else { world },
                        names,
                        source: Source::Own,
                        made: Made { stats: PoseStats::default(), clock: None, reused: false },
                    };
                    work.source = models[part.slot].samples.clips.plan(&model.rig, &work.playback(&stand.state), names.blend(joints, &stand.state));
                    if work.source.evaluates() {
                        self.weight += weight(&model.rig, animation);
                    }
                    part.turn_pose();
                    poses.push(&mut part.pose);
                    self.work.push(work);
                }
            }
        }
        let actors = &self.actors;
        // Small runs amortize the shared work queue lock for crowds. The
        // order of completed evaluations never determines palette indices.
        let mut runs: Vec<_> = self.work.chunks_mut(8).zip(poses.chunks_mut(8)).collect();
        crate::prepare::fill(&mut runs, 2, |_, (jobs, poses)| {
            for (work, pose) in jobs.iter_mut().zip(poses.iter_mut()) {
                if work.source.evaluates() {
                    let state = &actors[work.actor].stand.as_ref().unwrap().state;
                    work.made.stats = catalog.models[work.slot].rig.controlled_staged(
                        keys, work.playback(state), pose, work.names.blend(joints, state),
                    );
                }
            }
        });
        for (work, pose) in self.work.iter_mut().zip(poses) {
            (work.made.clock, work.made.reused) = models[work.slot].samples.clips.settle(work.source, pose);
        }
        #[cfg(test)]
        {
            self.ahead = self.work.len();
        }
    }
    /// No sample rows were preplanned before the walk.
    pub fn inline(&self) -> bool {
        self.work.is_empty()
    }
    /// World transforms of the poses already evaluated, in root/part order.
    /// A preparation group can start here without looking up a controller.
    pub fn worlds(&self, first: usize) -> impl Iterator<Item = (usize, Mat4)> + '_ {
        let begin = self.work.partition_point(|w| w.root < first);
        self.work[begin..].iter().map(|w| (w.root, w.model))
    }
    /// The placements of freshly sampled and held rigs, in root order.
    pub fn stands(&self, first: usize) -> impl Iterator<Item = (usize, &Stand)> + '_ {
        let begin = self.actors.partition_point(|a| a.root < first);
        self.actors[begin..].iter().filter_map(|a| Some((a.root, a.stand.as_ref()?)))
    }
    pub fn walk(&mut self) -> Walk<'_> {
        Walk { actors: &self.actors, work: &self.work, weight: &mut self.weight }
    }
    pub fn finish(&mut self) {
        self.actors.clear();
    }
}
/// Borrow the placements in preparation order. A placement lives until the
/// walk is over, so a part may still read the pose while using its actor.
pub(super) struct Walk<'a> {
    actors: &'a [Actor],
    work: &'a [Work],
    pub weight: &'a mut usize,
}
impl<'a> Walk<'a> {
    pub fn stand(&mut self, root: usize) -> Option<&'a Stand> {
        let (actor, rest) = self.actors.split_first().filter(|(a, _)| a.root == root)?;
        self.actors = rest;
        actor.stand.as_ref()
    }
    pub fn planned(&mut self, root: usize, part: usize) -> Option<&'a Work> {
        let (work, rest) = self.work.split_first().filter(|(w, _)| (w.root, w.part) == (root, part))?;
        self.work = rest;
        Some(work)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rig::View, visual::tests::{camera, handed_on, project, triangle}};
    use world::parallel::with_threads;

    /// A chain of bones with a mesh and two clips that turn and move them.
    fn chain(m: &mut Manifest, g: &mut Stream, name: &str, bones: usize) {
        triangle(m, g, name);
        let vertices = g.vertices.len();
        for (i, v) in g.vertices[vertices - 3..].iter_mut().enumerate() {
            v.joints[0] = (i % bones) as u16;
        }
        let first = g.indices.len() - 3;
        let model = m.visuals.models.last_mut().unwrap();
        model.pieces[0] = Piece::measure(g, first).unwrap();
        model.pieces[0].skin = Some(0);
        model.rig.nodes = (0..bones)
            .map(|i| {
                let mut node = Node { name: format!("bone{i}"), parent: i.checked_sub(1), ..Default::default() };
                node.rest.translation = [0., 0.3, 0.05];
                node
            })
            .collect();
        model.rig.skins.push(Skin { joints: (0..bones).collect(), inverse: vec![Mat4::IDENTITY.to_cols_array(); bones] });
        for (clip, speed) in [("walk", 1.), ("run", 2.3)] {
            let mut channels = vec![];
            for node in 0..bones {
                for path in [Path::Translation, Path::Rotation] {
                    channels.push(Channel { node, path, curve: Curve::Linear, first: g.keys.len() as u32, count: 3 });
                    for k in 0..3 {
                        let a = (node + 1) as f32 * 0.21 * speed * (k % 2) as f32;
                        let value = if path == Path::Rotation { Quat::from_rotation_x(a).to_array() } else { [a * 0.1, 0.3, a, 0.] };
                        g.keys.push(Key { time: k as f32 * 0.5, value });
                    }
                }
            }
            model.rig.clips.push(Clip { name: clip.into(), length: 1., channels });
        }
    }
    #[test]
    fn an_absent_rig_page_does_not_strand_later_poses() {
        let p = project(json!([
            {"id":"missing","name":"Missing","components":{"Driver":{},"Visual":{"kind":"model","asset":"away"}}},
            {"id":"left","name":"Left","components":{"Driver":{},"Visual":{"kind":"model","asset":"here"}}},
            {"id":"right","name":"Right","components":{"Driver":{},"Visual":{"kind":"model","asset":"here"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "away", 3);
        chain(&mut m, &mut g, "here", 4);
        m.visuals.slots.extend([0, 1, 1]);
        let keys = g.keys.clone();
        let mut run = |threads| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.ready.least = Some(0);
            let base = plan.models[0].base;
            let mut frames = vec![];
            for frame in 0..5 {
                let time = frame as f32 / 10.;
                let missing = frame == 1 || frame == 2;
                plan.models[0].base = if missing { None } else { base };
                with_threads(threads, || plan.extract(&m.visuals, &camera(), time, frame == 0, false, 40, None, |_| {
                    Some(Presentation { clip: Some("walk".into()), seconds: time, ..Default::default() })
                }));
                if threads > 1 {
                    assert_eq!(plan.ready.ahead, if missing { 2 } else { 3 });
                }
                frames.push((bytemuck::cast_slice::<_, u32>(&plan.joints).to_vec(), handed_on(&plan)));
            }
            frames
        };
        assert_eq!(run(1), run(3));
    }
    /// Multiple sections of one skin share a transform, but have distinct
    /// shadow stamps, culling, material and GI occupancy. Compare the audit
    /// path (staged) to direct submission at both sides of the split limit.
    #[test]
    fn direct_skin_submission_has_identical_sections_proxies_and_history() {
        let p = project(json!([
            {"id":"one","name":"One","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig"}}},
            {"id":"two","name":"Two","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig"}}}
        ]));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "rig", 4);
        m.visuals.slots = vec![0, 0];
        for x in [2., 6., 25.] {
            let first = g.indices.len();
            for bone in 0..3 {
                for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
                    let mut v = ModelVertex::new(pos + vec3(x, bone as f32 * 0.25, 0.), Vec3::Z, Vec2::ZERO);
                    v.joints[0] = bone;
                    g.indices.push(g.vertices.len() as u32);
                    g.vertices.push(v);
                }
            }
            let mut piece = Piece::measure(&g, first).unwrap();
            piece.skin = Some(0);
            m.visuals.models[0].pieces.push(piece);
        }
        let keys = g.keys.clone();
        let mut run = |audit, threads| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.shadow_keys = Some(vec![]);
            plan.ready.least = Some(0);
            let mut frames = vec![];
            for (frame, budget) in [0, 5, 40, 2, 0, 10].into_iter().enumerate() {
                let seconds = frame as f32 / 60.;
                let mut view = camera();
                view.compact = frame % 2 == 0;
                with_threads(threads, || plan.extract(&m.visuals, &view, seconds, frame == 0, audit, budget, None, |id| {
                    let first = id == "one";
                    Some(Presentation {
                        translation: [if first { seconds } else { 1. + seconds }, 0., 0.],
                        clip: Some("walk".into()),
                        seconds: if first || frame == 1 { seconds } else { 0.25 + seconds },
                        section_mask: if first && frame == 2 { 0b1011 } else { u32::MAX },
                        visible: first || frame != 3,
                        ..Default::default()
                    })
                }));
                assert!(plan.stats.skinned > 0);
                if plan.ready.ahead > 0 && !audit && frame == 0 {
                    assert_eq!(plan.groups.iter().map(|g| g.skin_len()).sum::<usize>(), 8);
                    assert_eq!(plan.groups.iter().map(|g| g.projected()).sum::<usize>(), 2);
                }
                frames.push((bytemuck::cast_slice::<_, u32>(&plan.joints).to_vec(), handed_on(&plan)));
            }
            frames
        };
        let serial = run(true, 1);
        assert_eq!(run(false, 1), serial);
        assert_eq!(run(false, 3), serial);
    }

    #[test]
    fn projected_crowds_keep_palette_order_shadow_rows_and_held_light() {
        // Large enough for several draw groups. Many consecutive entries
        // share a palette while each has its own transform and cull result.
        const N: usize = 540;
        let p = project(Value::Array((0..N).map(|i| json!({
            "id":format!("actor{i}"),"name":"Crowd",
            "components":{"Driver":{},"Visual":{"kind":"model","asset":"rig"}}
        })).collect()));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "rig", 4);
        m.visuals.slots = vec![0; N];
        for x in [2., 17.] {
            let start = g.indices.len();
            for bone in 0..3 {
                for v in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
                    let mut vertex = ModelVertex::new(v + vec3(x, bone as f32 * 0.25, 0.), Vec3::Z, Vec2::ZERO);
                    vertex.joints[0] = bone;
                    g.indices.push(g.vertices.len() as u32);
                    g.vertices.push(vertex);
                }
            }
            let mut piece = Piece::measure(&g, start).unwrap();
            piece.skin = Some(0);
            m.visuals.models[0].pieces.push(piece);
        }
        let keys = g.keys.clone();
        let [mut fast, mut reference] = [(); 2].map(|_| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.ready.least = Some(0);
            plan.beats.budget = Some(1);
            plan
        });
        let mut held = 0;
        let mut prepared = 0;
        for frame in 0..19 {
            let time = frame as f32 / 90.;
            let mut eye = camera();
            eye.px = 18.;
            eye.compact = frame % 2 == 0;
            for (plan, threads) in [(&mut fast, 4), (&mut reference, 1)] {
                plan.model_bias = if (4..11).contains(&frame) { 3. } else { 1. };
                plan.shadow_keys = (frame % 4 != 1).then(Vec::new);
                plan.sun_frustums = (frame % 4 != 3).then(|| {
                    std::array::from_fn(|_| crate::cascades::Frustum::from_clip(eye.clip))
                });
                let limit = [0, 15, 8000, 1001][frame % 4];
                with_threads(threads, || plan.extract(&m.visuals, &eye, time, frame == 0 || frame == 14, false, limit, None, |id| {
                    let i: usize = id.strip_prefix("actor").unwrap().parse().unwrap();
                    Some(Presentation {
                        translation: [(i % 42) as f32 + time, 0., 0.],
                        clip: Some("walk".into()), seconds: time + (i % 8) as f32 * 0.1,
                        visible: (i + frame) % 29 != 7,
                        opacity: if (i + frame) % 31 == 8 { 0.82 } else { 1. },
                        section_mask: if (i + frame) % 13 == 1 { 0b101 } else { u32::MAX },
                        ..Default::default()
                    })
                }));
            }
            held += fast.stats.held;
            prepared += fast.groups.iter().map(|g| g.prepared()).sum::<usize>();
            assert_eq!(fast.stats.held, reference.stats.held);
            assert_eq!(fast.stats.shared_palettes, reference.stats.shared_palettes);
            assert_eq!(bytemuck::cast_slice::<_, u32>(&fast.joints), bytemuck::cast_slice::<_, u32>(&reference.joints));
            assert_eq!(handed_on(&fast), handed_on(&reference), "frame {frame}");
        }
        assert!(held > N && prepared > N);
    }

    const KINDS: usize = 9;
    /// What actor `i` does in a frame. It changes now and then.
    fn state(i: usize, frame: usize) -> Presentation {
        let kind = (i + frame / 4) % KINDS;
        // Every fourth actor walks in step with others.
        let seconds = if i % 4 == 0 { 0.2 } else { i as f32 * 0.137 } + frame as f32 / 60.;
        let animation = match kind {
            0 | 1 => Value::Null,
            2 => json!({"layers":[{"clip":"run","seconds":seconds,"weight":0.7,"additive":true}]}),
            3 => json!({"layers":[{"clip":"run","seconds":seconds,"weight":0.4,"mask":"bone1"}]}),
            4 => json!({"fade":0.3,"transition":{"clip":"run","seconds":seconds,"rate":1.,"elapsed":0.1,"duration":0.3}}),
            5 => json!({"inertialize":{"serial":i,"elapsed":0.1,"duration":0.4,
                "from":[{"clip":"run","seconds":0.3,"rate":1.}],"to":[{"clip":"walk","seconds":0.,"rate":1.}]}}),
            6 => json!({"look":[{"node":"bone1","target":[3.,2.,5.],"weight":0.8}],
                "ik":[{"root":"bone0","joint":"bone1","end":"bone2","target":[0.4,0.6,0.2]}]}),
            7 => json!({"graph":{"id":"g","state":"m","serial":1,"samples":[
                {"clip":"walk","seconds":seconds % 1.,"step":0.,"looping":true,"weight":0.6,"key":[1,0]},
                {"clip":"run","seconds":seconds % 1.,"step":0.,"looping":true,"weight":0.4,"key":[1,1]}]}}),
            _ => json!({"layers":[{"clip":"none such","seconds":0.}],"look":[{"node":"nobody","target":[0.,0.,0.]}]}),
        };
        Presentation {
            translation: [(i % 8) as f32 - 4., (i / 8) as f32 - 3., 0.],
            clip: (kind != 1).then(|| if i % 3 == 0 { "run" } else { "walk" }.into()),
            seconds,
            visible: (i + frame) % 11 != 0,
            opacity: if (i + frame) % 13 == 0 { 0. } else { 1. },
            animation: (!animation.is_null()).then(|| serde_json::from_value(animation).unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn serial_sample_owners_change_with_visibility_and_match_parallel_parts() {
        let entities = ["first", "second"].map(|id| json!({
            "id":id, "name":id, "components":{"Driver":{},"Visual":{
                "kind":"model","asset":"pair",
                "parts":[{"kind":"model","asset":"pair","translation":[0.2,0.,0.]}]
            }}
        }));
        let p = project(json!(entities));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "pair", 3);
        m.visuals.slots.extend([0; 4]);
        let keys = g.keys.clone();
        let mut run = |threads| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.ready.least = Some(0);
            let mut frames = vec![];
            for frame in 0..4 {
                let time = frame as f32 / 10.;
                with_threads(threads, || plan.extract(&m.visuals, &camera(), time, frame == 0, false, 40, None, |id| {
                    Some(Presentation {
                        clip: Some("walk".into()),
                        seconds: time,
                        visible: id != "first" || frame % 2 == 0,
                        ..Default::default()
                    })
                }));
                let stats = &plan.stats;
                assert_eq!((stats.sampled, stats.reused), (1, if frame % 2 == 0 { 3 } else { 1 }));
                frames.push((bytemuck::cast_slice::<_, u32>(&plan.joints).to_vec(), handed_on(&plan)));
            }
            frames
        };
        assert_eq!(run(1), run(2));
    }

    /// Everything that a frame hands on, down to the bits of the joints and
    /// the numbers of the report, on any number of threads.
    #[test]
    fn poses_made_ahead_on_any_number_of_threads_are_those_of_the_loop() {
        // More than three sparse groups of rigged roots exercise the
        // parallel placement path as well as parallel evaluation.
        const ACTORS: usize = 80;
        let mut entities = vec![];
        for i in 0..ACTORS {
            let asset = ["small", "tall", "stone"][i % 3];
            let mut visual = json!({"kind":"model","asset":asset,"speed":1. + (i % 5) as f32 * 0.25});
            if i % 7 == 0 {
                // A second figure and a stone on the same actor.
                visual["parts"] = json!([{"kind":"model","asset":"tall","clip":"run","translation":[0.2,0.,0.]},{"kind":"model","asset":"stone"}]);
            }
            let mut components = json!({"Visual":visual});
            if i % 10 != 9 {
                components["Driver"] = json!({});
            }
            entities.push(json!({"id":format!("actor{i}"),"name":format!("Actor {i}"),"components":components}));
        }
        let p = project(json!(entities));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "small", 3);
        chain(&mut m, &mut g, "tall", 7);
        triangle(&mut m, &mut g, "stone");
        for i in 0..ACTORS {
            m.visuals.slots.push(i as u32 % 3);
            if i % 7 == 0 {
                m.visuals.slots.extend([1, 2]);
            }
        }
        let keys = g.keys.clone();
        let mut history = History::default();
        let turned: world::visual::film::Pose = serde_json::from_value(json!({
            "part":"Visual","asset":"tall","inherit":true,
            "joints":[{"node":2,"weight":0.5,"afterIk":false,"additive":true,"translation":[0.,0.4,0.]}]
        })).unwrap();
        history.direct("actor1", &turned);

        // Who turns the joint of an actor in every other frame.
        #[derive(Clone, Copy, PartialEq)]
        enum By {
            Nobody,
            Film,
            Cutscene,
        }
        let mut run = |threads: usize, least: usize, by: By| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.shadow_keys = Some(vec![]);
            plan.ready.least = Some(least);
            let mut frames = vec![];
            for frame in 0..24 {
                let view = View { px: 700., ..camera() };
                let joints = (by == By::Film && frame % 2 == 0).then_some((&history, 0.5));
                let mut asked = vec![];
                with_threads(threads, || plan.extract(&m.visuals, &view, frame as f32 / 60., frame == 0 || frame == 17, true, 40, joints, |id| {
                    asked.push(id.to_owned());
                    let mut state = state(id[5..].parse().unwrap(), frame);
                    if by == By::Cutscene && frame % 2 == 0 && id == "actor1" {
                        state.staged = Some(Box::new(turned.clone()));
                    }
                    Some(state)
                }));
                let s = &plan.stats;
                let counts = [s.sampled, s.reused, s.shared_palettes, s.logical_joints, s.fades, s.layers, s.look, s.ik, s.missing_clips, s.unresolved, s.skinned];
                asked.sort();
                frames.push((
                    bytemuck::cast_slice::<_, u32>(&plan.joints).to_vec(),
                    handed_on(&plan),
                    counts,
                    json!(plan.marks).to_string(),
                    asked,
                ));
                assert_eq!(plan.ready.ahead > 0, threads > 1 && least == 0, "{threads} threads, frame {frame}");
            }
            frames
        };
        let alone = run(1, 0, By::Film);
        let total = |k: usize| alone.iter().map(|f| f.2[k]).sum::<usize>();
        assert!((0..11).all(|k| total(k) > 0), "{:?}", (0..11).map(total).collect::<Vec<_>>());
        for threads in [2, 3, 8, 24] {
            for (frame, (a, b)) in alone.iter().zip(run(threads, 0, By::Film)).enumerate() {
                assert!(*a == b, "frame {frame} differs on {threads} threads");
            }
        }
        // With little to pose the loop does it all, as in a browser.
        assert!(alone == run(8, usize::MAX, By::Film));
        assert!(alone[0] != run(1, 0, By::Nobody)[0], "the turned joint shows");
        // A running game poses as a film does.
        for (threads, least) in [(1, 0), (8, 0), (1, usize::MAX)] {
            assert!(alone == run(threads, least, By::Cutscene));
        }

        // Steps between two pictures leave no trace in the second one.
        let mut pictures = |threads: usize, steps: bool| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.shadow_keys = Some(vec![]);
            plan.ready.least = Some(0);
            plan.sim_obstacles = true;
            let mut shown = vec![];
            for frame in 0..12 {
                plan.pres_sim.steps = frame % 4 != 3;
                if plan.pres_sim.steps && !steps {
                    continue;
                }
                let view = View { px: 700., ..camera() };
                with_threads(threads, || plan.extract(&m.visuals, &view, frame as f32 / 60., false, true, 40, None, |id| {
                    Some(state(id[5..].parse().unwrap(), frame))
                }));
                // As `update` does it after cloth.
                plan.restore_shown();
                assert_eq!(plan.ready.ahead > 0, threads > 1);
                if !plan.pres_sim.steps {
                    shown.push((bytemuck::cast_slice::<_, u32>(&plan.joints).to_vec(), handed_on(&plan)));
                }
            }
            shown
        };
        let straight = pictures(1, false);
        assert!(straight == pictures(1, true) && straight == pictures(8, true));
    }

    /// A crowd that is posed in turns looks like one that is posed for every
    /// picture, but for limbs that lag behind by less than a pixel.
    #[test]
    fn a_distant_crowd_is_posed_in_turns_and_its_boxes_go_along() {
        const ACTORS: usize = 60;
        let entities: Vec<_> = (0..ACTORS)
            .map(|i| json!({"id":format!("actor{i}"),"name":format!("Actor {i}"),"components":{"Driver":{},"Visual":{"kind":"model","asset":"tall"}}}))
            .collect();
        let p = project(json!(entities));
        let (mut m, mut g) = (Manifest::default(), Stream::default());
        chain(&mut m, &mut g, "tall", 7);
        m.visuals.slots = vec![0; ACTORS];
        let keys = g.keys.clone();
        // Actor 0 is near. The others walk in the distance, some of them out of view, and some turn.
        let state = |i: usize, frame: usize| {
            let t = frame as f32 / 60.;
            let turn = if i % 3 == 0 { t * 0.8 } else if i % 7 == 0 { t * 9. } else { 0. };
            Presentation {
                translation: if i == 0 { [0., 0., 5.] } else { [(i % 10) as f32 * 9. - 45. + t * 1.4, 0., -400. - (i / 10) as f32 * 9.] },
                rotation: Quat::from_rotation_y(turn).to_array(),
                clip: Some("walk".into()),
                seconds: i as f32 * 0.137 + t,
                visible: true,
                opacity: 1.,
                ..Default::default()
            }
        };
        struct Picture {
            held: usize,
            posed: usize,
            visible: usize,
            joints: Vec<Joint>,
            boxes: Vec<BoxProxy>,
            parts: Vec<(Vec<Mat4>, bool)>,
        }
        let mut run = |budget: usize, reset: bool, audit: bool, film: bool, pace: f32| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.shadow_keys = Some(vec![]);
            plan.beats.budget = Some(budget);
            plan.filming = film;
            (0..40)
                .map(|frame| {
                    let eye = vec3(0., 0., 10.);
                    let clip = Mat4::perspective_rh(0.3, 0.4, 0.1, 2000.) * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
                    let view = View { eye, clip, px: 900., compact: false };
                    plan.extract(&m.visuals, &view, 1. + frame as f32 * pace / 60., reset || frame == 0, audit, 4096, None, |id| {
                        Some(state(id[5..].parse().unwrap(), frame))
                    });
                    Picture {
                        held: plan.stats.held,
                        posed: plan.stats.sampled + plan.stats.reused,
                        visible: plan.stats.visible,
                        joints: plan.joints.clone(),
                        boxes: plan.proxies.to_vec(),
                        parts: plan.roots.iter().map(|r| (r.parts[0].pose.joints.clone(), r.parts[0].drawn)).collect(),
                    }
                })
                .collect::<Vec<_>>()
        };
        let all = run(usize::MAX, false, false, false, 1.);
        let turns = run(0, false, false, false, 1.);
        assert!(all.iter().all(|f| f.held == 0 && f.posed == ACTORS));
        // Nothing is kept at a cut, for a report, in a film or while time stands still.
        for (reset, audit, film, pace) in [(true, false, false, 1.), (false, true, false, 1.), (false, false, true, 1.), (false, false, false, 0.)] {
            assert!(run(0, reset, audit, film, pace).iter().all(|f| f.held == 0), "{reset} {audit} {film} {pace}");
        }
        let mut ages = [0; ACTORS];
        for (frame, (now, true_now)) in turns.iter().zip(&all).enumerate() {
            assert_eq!(now.held + now.posed, ACTORS);
            assert!((10..ACTORS - 10).contains(&now.visible), "{} in view", now.visible);
            assert_eq!(now.boxes.len(), true_now.boxes.len(), "the light probes notice every other number");
            if frame > 2 {
                // Each picture has about as much to do.
                assert!((ACTORS / 6..=ACTORS / 2).contains(&now.posed), "frame {frame}: {} posed", now.posed);
            }
            let mut stay = [false; ACTORS];
            for i in 0..ACTORS {
                let joints = &now.parts[i].0;
                // Everybody walks, so a pose that stays is one that was kept.
                let stays = frame > 0 && *joints == turns[frame - 1].parts[i].0;
                ages[i] = if stays { ages[i] + 1 } else { 0 };
                stay[i] = stays;
                assert!(ages[i] < 4 && (i > 0 || !stays), "frame {frame}, actor {i}");
                assert!(stays || *joints == true_now.parts[i].0, "frame {frame}, actor {i}");
            }
            assert_eq!(stay.iter().filter(|s| **s).count(), now.held);
            // What the graphics card gets: a pose that stays has not moved, and a new one
            // comes from the one shown last.
            assert!(now.joints.len() / 7 >= now.visible / 2);
            for rows in now.joints.chunks(7) {
                let i = now.parts.iter().position(|p| p.0.iter().zip(rows).all(|(a, b)| *a == b.current)).unwrap();
                let still = rows.iter().all(|j| j.previous == j.current);
                let seen = frame > 0 && turns[frame - 1].parts[i].1;
                let from_last = seen && rows.iter().zip(&turns[frame - 1].parts[i].0).all(|(j, old)| j.previous == *old);
                assert!(if stay[i] || !seen { still } else { from_last }, "frame {frame}, actor {i}");
            }
            for (a, b) in now.boxes.iter().zip(&true_now.boxes) {
                assert_eq!(a.albedo, b.albedo);
                let off = (0..3).flat_map(|k| [a.min[k] - b.min[k], a.max[k] - b.max[k]]).fold(0f32, |m, v| m.max(v.abs()));
                // These figures are 4 m tall and throw their limbs about. A pixel is 0.45 m there.
                assert!(off < 0.9, "frame {frame}: a box is {off} m off");
            }
        }
        // Bounds hold what they held, wherever a small turn has taken it.
        let own = Bounds { lo: vec3(-0.5, 0., -0.3), hi: vec3(0.7, 1.9, 0.4) };
        let held = beat::Held { world: Mat4::from_translation(vec3(3., 0., -9.)), rows: vec![] };
        let now = Mat4::from_translation(vec3(3.2, 0.1, -8.9)) * Mat4::from_rotation_y(0.03);
        let around = held.moved(now).unwrap().around(own.transform(held.world));
        for corner in 0..8 {
            let pick = |k: usize| if corner >> k & 1 == 0 { own.lo[k] } else { own.hi[k] };
            let at = now.transform_point3(vec3(pick(0), pick(1), pick(2)));
            assert!(at.cmpge(around.lo).all() && at.cmple(around.hi).all(), "{at} {around:?}");
        }
        assert!(held.moved(now * Mat4::from_rotation_y(0.2)).is_none());
    }
}
