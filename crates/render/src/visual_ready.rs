//! Poses made before the loop over the actors, on all threads.
//!
//! The planner walks its actors in order on one thread. Posing one depends on
//! no other, so where threads are worth it `Planner::pose` does that part for
//! every actor with a skeleton beforehand, whatever its model, and the loop
//! only reads. The shared samples are handed out and filled in the order of
//! the loop, so the poses, the shared palettes and the numbers in the report
//! are those of one thread. In a browser, and with little to pose, nothing
//! here runs and the loop poses each actor itself.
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
    let blends = animation.is_some_and(|a| {
        a.graph.is_some() || a.locomotion.is_some() || a.transition.is_some() || a.inertialize.is_some() || !a.layers.is_empty()
    });
    (rig.nodes.len() + rig.joint_count()) / 2 * if blends { 3 } else { 1 }
}

/// The names a part's joint layers are found by.
#[derive(Clone, Copy, Default)]
pub(super) struct Names {
    entity: u32,
    part: u32,
    asset: u32,
}
impl Names {
    /// Without joint layers in the game nobody asks for the names.
    pub fn new(joints: Option<(&History, f32)>, root: &str, part: u32, model: &Model) -> Self {
        use world::plugin::entity_key as key;
        joints.map_or_else(Self::default, |_| Self { entity: key(root), part, asset: key(&model.source) })
    }
    pub fn blend(self, joints: Option<(&History, f32)>) -> Blend<'_> {
        joints
            .map(|(history, alpha)| history.blend(self.entity, self.part, self.asset, alpha))
            .unwrap_or_default()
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
    pub(super) fn stand(&self, seconds: f32, lookup: &mut impl FnMut(&str) -> Option<Presentation>) -> Stand {
        match self.controller.as_deref().and_then(lookup) {
            Some(state) => Stand { parent: placement::driven(&state, self.relative), state, driven: true },
            None => Stand {
                parent: self.fallback,
                state: Presentation { visible: self.visible, seconds, ..Default::default() },
                driven: false,
            },
        }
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
struct Work {
    root: usize,
    part: usize,
    slot: usize,
    /// Its row in `Ready::actors`.
    actor: usize,
    clip: Option<usize>,
    looping: bool,
    speed: f32,
    animated: bool,
    model: Mat4,
    names: Names,
    source: Source,
    pose: Pose,
    made: Made,
}
impl Work {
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
    /// What the poses of this frame weigh so far. The next frame goes by it.
    pub weight: usize,
    actors: Vec<Actor>,
    work: Vec<Work>,
    next_actor: usize,
    next_work: usize,
    /// Set by tests and measurements in place of `LEAST`.
    #[cfg(test)]
    pub least: Option<usize>,
    /// Poses that the loop did not have to make.
    #[cfg(test)]
    pub ahead: usize,
}
impl Ready {
    /// Find the actors with a skeleton again, after the list has changed.
    pub fn find(&mut self, roots: &[Root], catalog: &Catalog) {
        let rigged = |r: &Root| r.parts.iter().any(|p| !catalog.models[p.slot].rig.is_empty());
        self.rigged.clear();
        self.rigged.extend(roots.iter().enumerate().filter(|(_, r)| rigged(r)).map(|(i, _)| i));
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
        seconds: f32,
        joints: Option<(&History, f32)>,
        viewmodel_preview: Option<Mat4>,
        skips: impl Fn(usize) -> bool,
        lookup: &mut impl FnMut(&str) -> Option<Presentation>,
    ) {
        self.actors.clear();
        self.work.clear();
        (self.next_actor, self.next_work) = (0, 0);
        #[cfg(test)]
        {
            self.ahead = 0;
        }
        if std::mem::take(&mut self.weight) < self.least() || world::parallel::configured_threads() <= 1 {
            return;
        }
        for &index in self.rigged.iter().filter(|&&i| !skips(i)) {
            let root = &mut roots[index];
            let stand = root.stand(seconds, lookup);
            if !root.absent(&stand) {
                let direct = root.direct();
                for i in 0..root.parts.len() {
                    let model = &catalog.models[root.parts[i].slot];
                    if model.rig.is_empty() || !root.parts[i].stands(&stand.state) || root.parts[i].form == Some(Form::Broken) {
                        continue;
                    }
                    let names = Names::new(joints, &root.id, root.parts[i].part_key, model);
                    let part = &mut root.parts[i];
                    let (clip, animation, looping, _) = placement::select(
                        &model.rig, &stand.state, direct, stand.driven, part.primary, part.clip, part.looping,
                    );
                    let mut work = Work {
                        root: index,
                        part: i,
                        slot: part.slot,
                        actor: self.actors.len(),
                        clip,
                        looping,
                        speed: part.speed,
                        animated: animation.is_some(),
                        model: if part.viewmodel {
                            viewmodel_preview.map_or(stand.parent * part.local, |m| m * (stand.parent * part.local))
                        } else {
                            stand.parent * part.local
                        },
                        names,
                        source: Source::Own,
                        pose: Pose::default(),
                        made: Made { stats: PoseStats::default(), clock: None, reused: false },
                    };
                    work.source = models[part.slot].samples.clips.plan(&model.rig, &work.playback(&stand.state), names.blend(joints));
                    if work.source.evaluates() {
                        self.weight += weight(&model.rig, animation);
                    }
                    part.turn_pose();
                    std::mem::swap(&mut part.pose, &mut work.pose);
                    self.work.push(work);
                }
            }
            self.actors.push(Actor { root: index, stand: Some(stand) });
        }
        let actors = &self.actors;
        let evaluate = |_: usize, work: &mut Work| {
            if work.source.evaluates() {
                let state = &actors[work.actor].stand.as_ref().expect("nobody has read it yet").state;
                work.made.stats = catalog.models[work.slot].rig.controlled_staged(
                    keys, work.playback(state), &mut work.pose, work.names.blend(joints),
                );
            }
        };
        world::parallel::par_for_each_mut_or_alone(&mut self.work, 2, evaluate);
        for work in &mut self.work {
            (work.made.clock, work.made.reused) = models[work.slot].samples.clips.settle(work.source, &mut work.pose);
            std::mem::swap(&mut roots[work.root].parts[work.part].pose, &mut work.pose);
        }
        #[cfg(test)]
        {
            self.ahead = self.work.len();
        }
    }
    /// What is known of the actor that the loop has reached.
    pub fn stand(&mut self, root: usize) -> Option<Stand> {
        let actor = self.actors.get_mut(self.next_actor).filter(|a| a.root == root)?;
        self.next_actor += 1;
        actor.stand.take()
    }
    /// The outcome for the part that the loop has reached, whose pose is made.
    pub fn made(&mut self, root: usize, part: usize) -> Option<Made> {
        let work = self.work.get(self.next_work).filter(|w| (w.root, w.part) == (root, part))?;
        self.next_work += 1;
        Some(work.made)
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

    /// Everything that a frame hands on, down to the bits of the joints and
    /// the numbers of the report, on any number of threads.
    #[test]
    fn poses_made_ahead_on_any_number_of_threads_are_those_of_the_loop() {
        const ACTORS: usize = 44;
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

        let mut run = |threads: usize, least: usize, directed: bool| {
            g.keys.clone_from(&keys);
            let mut plan = Planner::new(&p, &m, &mut g).unwrap();
            plan.shadow_keys = Some(vec![]);
            plan.ready.least = Some(least);
            let mut frames = vec![];
            for frame in 0..24 {
                let view = View { px: 700., ..camera() };
                let joints = (directed && frame % 2 == 0).then_some((&history, 0.5));
                let mut asked = vec![];
                with_threads(threads, || plan.extract(&m.visuals, &view, frame as f32 / 60., frame == 0 || frame == 17, true, 40, joints, |id| {
                    asked.push(id.to_owned());
                    Some(state(id[5..].parse().unwrap(), frame))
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
        let alone = run(1, 0, true);
        let total = |k: usize| alone.iter().map(|f| f.2[k]).sum::<usize>();
        assert!((0..11).all(|k| total(k) > 0), "{:?}", (0..11).map(total).collect::<Vec<_>>());
        for threads in [2, 3, 8, 24] {
            for (frame, (a, b)) in alone.iter().zip(run(threads, 0, true)).enumerate() {
                assert!(*a == b, "frame {frame} differs on {threads} threads");
            }
        }
        // With little to pose the loop does it all, as in a browser.
        assert!(alone == run(8, usize::MAX, true));
        assert!(alone[0] != run(1, 0, false)[0], "the turned joint shows");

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
}
