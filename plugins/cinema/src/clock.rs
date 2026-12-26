//! Restore trusted inputs once, sample continuous camera bindings in film time
//! and keep discrete decisions on the committed source tick. Digests and events
//! of every tick survive this pass over the world, and checkpoints to replay the
//! stretches that a shot shows.
use super::*;
use glam::{DQuat, DVec3, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use timeline::{BUSES, Shot};
use checkpoint::{Digests, Ledger, Mark, STEP, Shelf};
use std::cell::{Cell, OnceCell, RefCell};

#[path="sound.rs"]
mod sound;
#[path="sustained.rs"]
mod sustained;
#[path="occlusion.rs"]
mod occlusion;

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub at: DVec3,
    pub q: DQuat,
    pub scale: DVec3,
}
impl Pose {
    pub fn transform(self, local: DVec3) -> DVec3 {
        self.at + self.q * (local * self.scale)
    }
    pub fn matrix(m: glam::Mat4) -> Self {
        let (scale, rotation, at) = m.to_scale_rotation_translation();
        Self {
            at: at.as_dvec3(),
            q: rotation.as_dquat().normalize(),
            scale: scale.as_dvec3(),
        }
    }
}
pub(super) enum Subject {
    Driver(String, glam::Mat4),
    Scene(Pose),
}
impl Subject {
    pub fn resolve(p: &Project, s: &world::State, id: &str) -> Result<Self> {
        let e = p
            .by_id(id)
            .with_context(|| format!("unknown subject {id}"))?;
        let mut current = e;
        let mut m = glam::Mat4::IDENTITY;
        // No way up is longer than the scene, unless it is a loop.
        for _ in 0..=p.scene.entities.len() {
            if s.presentation(&current.id, 1.).is_some() {
                return Ok(Self::Driver(current.id.clone(), m));
            }
            let Some(parent) = current.parent.as_ref().and_then(|name| p.by_id(name)) else {
                break;
            };
            let tr = &current.components.transform;
            m = glam::Mat4::from_scale_rotation_translation(
                Vec3::from_array(tr.scale),
                glam::Quat::from_array(tr.rotation).normalize(),
                Vec3::from_array(tr.translation),
            ) * m;
            current = parent;
        }
        Ok(Self::Scene(Pose::matrix(art::scene::entity_matrix(p, e))))
    }
    pub fn pose(&self, s: &world::State) -> Option<Pose> {
        match self {
            Self::Driver(id, m) => {
                let pose = s.presentation(id, 1.)?;
                (pose.visible && pose.opacity > 0.).then(|| {
                    Pose::matrix(
                        glam::Mat4::from_scale_rotation_translation(
                            Vec3::from_array(pose.scale),
                            glam::Quat::from_array(pose.rotation).normalize(),
                            Vec3::from_array(pose.translation),
                        ) * *m,
                    )
                })
            }
            Self::Scene(pose) => Some(*pose),
        }
    }
}
struct Event {
    tick: u32,
    id: String,
    data: Value,
}
/// One tick of the stretches that a film shows.
pub(super) struct Row {
    lens: Option<world::Lens>,
    weather: Option<world::climate::Weather>,
    tension: f64,
    /// In the order of `Take::names`.
    poses: Vec<Option<Pose>>,
    rigs: Vec<acting::Exposure>,
    pub extents: Vec<clearance::Extent>,
}
impl Row {
    fn read(names: &[String], scene: &levels::Scene, s: &world::State) -> Result<Self> {
        let game = s.play.as_ref();
        Ok(Self {
            lens: game.map(|g| g.camera.clone()),
            weather: game.and_then(|g| g.weather.clone()),
            tension: game.and_then(|g| g.ui["tension"].as_f64()).unwrap_or(0.).clamp(0., 1.),
            poses: names.iter().map(|id| scene.pose(id, s)).collect(),
            rigs: scene.rigs.expose(s)?,
            extents: scene.obstacles.extents(s),
        })
    }
}
pub(super) struct Take {
    horizons: stabilize::Cache,
    pub levels: levels::Track,
    pub recording: Recording,
    pub hashes: Vec<String>,
    pub event_hash: String,
    /// The bindings that have a pose.
    names: Vec<String>,
    /// By stretch of `STEP` ticks. A missing one is replayed when it is first read.
    rows: Vec<OnceCell<Vec<Row>>>,
    run: RefCell<world::Run>,
    /// The state at the start of each stretch but the first. A long take has only some.
    states: Vec<checkpoint::State>,
    /// A checkpoint has let this take down, so it replays from the start.
    doubt: Cell<bool>,
    /// How often a listener at the game's camera had jumped by each tick.
    jumps: Vec<u32>,
    events: Vec<Event>,
    /// Zones tied to an entity, and where they stand at each tick.
    zones: Vec<world::audio::Zone>,
    rooms: Vec<Vec<world::audio::RoomPose>>,
    /// How often their frame had shifted by each tick.
    shifts: Vec<u32>,
    /// How far the frame of a streamed level had moved by each tick.
    frames: Vec<[f32; 3]>,
}
/// What the sequence and the recording ask of a take.
struct Order<'a> {
    layout: levels::Layout<'a>,
    begin: &'a dyn Fn() -> Result<world::Run>,
    names: Vec<String>,
    pinned: Option<&'a Recording>,
}
/// The last state at or before `tick`.
fn before(states: &[checkpoint::State], tick: u32) -> Option<usize> {
    states[..((tick / STEP) as usize).min(states.len())].iter().rposition(|s| !s.is_empty())
}
/// Bring `run` to `tick`, from the checkpoint before it if that is ahead.
fn reach(run: &mut world::Run, states: &[checkpoint::State], tick: u32) -> Result<()> {
    if let Some(index) = before(states, tick)
        && (run.state.tick > tick || run.state.tick < (index as u32 + 1) * STEP)
    {
        run.resume(&states[index].saved()?).map_err(anyhow::Error::msg)?;
    }
    ensure!(run.state.tick <= tick, "the take is past tick {tick}");
    let at = run.advance(tick - run.state.tick).map_err(anyhow::Error::msg)?;
    ensure!(at == tick, "simulation ended before required tick {tick}");
    Ok(())
}
impl Take {
    /// What a place in the frame of tick `from` gains in the frame of `tick`. A level visit starts anew.
    pub(super) fn moved(&self, from: u32, tick: u32) -> DVec3 {
        let at = |t: u32| Vec3::from_array(self.frames[t as usize]).as_dvec3();
        at(tick) - if self.levels.continuous(from, tick) { at(from) } else { DVec3::ZERO }
    }
    /// Show `see` the simulation at `tick`. Going forward is cheapest.
    pub(super) fn visit(&self, tick: u32, see: impl FnOnce(&world::Run) -> Result<()>) -> Result<()> {
        self.pass(tick, true, see)
    }
    /// The digest of a large game takes several times as long as its tick, so a reader of a
    /// whole stretch compares only where the stretch ends.
    fn pass(&self, tick: u32, compare: bool, see: impl FnOnce(&world::Run) -> Result<()>) -> Result<()> {
        let hash = self.hashes.get(tick as usize).context("tick outside the take")?;
        let mut run = self.run.borrow_mut();
        let mut go = |states: &[checkpoint::State], fresh: bool| -> Result<()> {
            if fresh || run.state.tick > tick && before(states, tick).is_none() {
                self.restart(&mut run)?;
            }
            reach(&mut run, states, tick)?;
            ensure!(!compare || run.state.digest() == *hash, "the replay left the take at tick {tick}");
            Ok(())
        };
        if self.doubt.get() || go(&self.states, false).is_err() {
            go(&[], !self.doubt.replace(true))?;
        }
        see(&run)
    }
    /// The state at the end of each stretch of `STEP` ticks, or of some in a long take. None once
    /// one has let this take down.
    pub(super) fn states(&self) -> &[checkpoint::State] {
        if self.doubt.get() { &[] } else { &self.states }
    }
    fn restart(&self, run: &mut world::Run) -> Result<()> {
        run.reset(self.recording.seed, self.recording.seat).map_err(anyhow::Error::msg)?;
        for command in &self.recording.inputs {
            run.enqueue(command.clone()).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
    pub(super) fn row(&self, tick: u32) -> Result<&Row> {
        let first = tick / STEP * STEP;
        let cell = self.rows.get((tick / STEP) as usize).context("tick outside the take")?;
        if cell.get().is_none() {
            let last = (first + STEP - 1).min(self.recording.ticks);
            let rows = loop {
                let doubt = self.doubt.get();
                let mut rows = vec![];
                for t in first..=last {
                    self.pass(t, t == last, |run| {
                        rows.push(Row::read(&self.names, self.levels.scene(t), &run.state)?);
                        Ok(())
                    })?;
                }
                // If a checkpoint let the take down on the way, the rows are wrong too.
                if self.doubt.get() == doubt {
                    break rows;
                }
            };
            let _ = cell.set(rows);
        }
        cell.get().and_then(|rows| rows.get((tick - first) as usize)).context("tick outside the take")
    }
    /// The stretches held in memory.
    #[cfg(test)]
    pub(super) fn replayed(&self) -> Vec<usize> {
        (0..self.rows.len()).filter(|&i| self.rows[i].get().is_some()).collect()
    }
    /// Moving boxes on both sides of a camera's time, and how far it is between them.
    pub(super) fn extents(&self, c: &Camera) -> Result<([&[clearance::Extent]; 2], f64)> {
        let t = self.levels.local_time(c);
        let last = if c.entry.is_none() { c.tick } else { self.levels.ordinal(c.tick) as u32 };
        let at = |t: f64| Ok::<_, anyhow::Error>(&self.row(c.tick - (last - t as u32))?.extents[..]);
        Ok(([at(t.floor())?, at(t.ceil())?], t.fract()))
    }
    pub fn record(
        p: &Project,
        code: &[u8],
        seq: &Sequence,
        source: &Project,
        a: &Value,
        models: Option<acting::Source<'_>>,
        folder: Option<&Path>,
    ) -> Result<Self> {
        ensure!(
            ["take", "recording", "recordingText"]
                .iter()
                .filter(|&&k| a.get(k).is_some())
                .count()
                <= 1,
            "choose one of recording, recordingText or a named take"
        );
        let route = match a.opt("take") {
            None => &Value::Null,
            Some(name) => source
                .routes
                .get(name)
                .with_context(|| format!("unknown take {name}"))?,
        };
        ensure!(
            route["kind"] != "film",
            "choose an input route for the take"
        );
        let supplied = a
            .get("recording")
            .or_else(|| route.get("recording"))
            .filter(|r| !r.is_null());
        let pinned: Option<Recording> = if let Some(text) = a.opt("recordingText") {
            Some(serde_json::from_str(text).context("invalid recordingText")?)
        } else {
            supplied.cloned().map(serde_json::from_value).transpose()?
        };
        let pinned = pinned.map(|r: Recording| r.as_written().into_owned());
        let seed = pinned
            .as_ref()
            .map_or(route.int("seed", p.game.seed)?, |r| r.seed);
        let seat = pinned.as_ref().map_or(
            u8::try_from(route.int("seat", world::PLAYER_NONE as u32)?)?,
            |r| r.seat,
        );
        let mut run = project::run(p, code, seed, seat)?;
        let ticks = pinned.as_ref().map_or(seq.take_end(), |r| r.ticks);
        ensure!(
            seq.take_end() <= ticks && ticks <= p.game.tick_limit,
            "take does not cover the cut or exceeds the world limit"
        );
        if let Some(r) = &pinned {
            // Each version of the engine gives a run another identity. The end of the take says
            // whether the recording plays the same here.
            ensure!(r.version == world::ENGINE_API && r.epochs.is_empty(), "incompatible take and build");
        } else {
            ensure!(
                route.int("ticks", ticks)? >= ticks,
                "named take ends before the sequence"
            );
        }
        let commands: Vec<world::Command> = match pinned.as_ref() {
            Some(r) => r.inputs.clone(),
            None => route
                .get("commands")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default(),
        };
        let fill = |run: &mut world::Run| -> Result<()> {
            for command in &commands {
                if pinned.is_some() || command.tick <= ticks {
                    run.enqueue(command.clone()).map_err(anyhow::Error::msg)?;
                }
            }
            Ok(())
        };
        fill(&mut run)?;
        let mut ids = seq
            .shots
            .iter()
            .flat_map(|s| s.binds())
            .cloned()
            .collect::<BTreeSet<_>>();
        let required = ids.clone();
        let review = inspection::Review::new(a)?;
        ids.extend(review.subjects.iter().cloned());
        let mut bindings = BTreeMap::new();
        for id in ids {
            let b = seq
                .bindings
                .get(&id)
                .cloned()
                .unwrap_or_else(|| framing::Binding {
                    entity: id.clone(),
                    ..Default::default()
                });
            match Subject::resolve(p, &run.state, &b.entity) {
                Ok(_) => (),
                Err(e) if required.contains(&id) => {
                    let shot = seq
                        .shots
                        .iter()
                        .find(|s| s.binds().any(|n| n == &id))
                        .unwrap();
                    return Err(e.context(format!(
                        "shot {} frame {} binding {id}",
                        shot.id, shot.range[0]
                    )));
                }
                Err(_) => continue,
            };
            bindings.insert(id, b);
        }
        let begin = || -> Result<world::Run> {
            let mut run = project::run(p, code, seed, seat)?;
            fill(&mut run)?;
            Ok(run)
        };
        let order = Order {
            names: bindings.keys().cloned().collect(),
            layout: levels::Layout {
                source: p, seq, models, bindings, clearance: review.has("clearance"), ticks,
            },
            begin: &begin,
            pinned: pinned.as_ref(),
        };
        let tracker = occlusion::rooms(p, &seq.audio)?;
        let mut shelf = Shelf::open(folder, p, &run, tracker.as_ref(), ticks)?;
        let marks = shelf.load();
        let known = !marks.is_empty();
        let take = match Self::follow(&order, run, tracker, &mut shelf, marks) {
            // Without the checkpoints it is either right, or wrong for its own reasons.
            Err(_) if known => Self::follow(&order, (order.begin)()?, occlusion::rooms(p, &seq.audio)?, &mut shelf, vec![]),
            done => done,
        }?;
        shelf.trim();
        Ok(take)
    }
    /// Go on from the last of `marks` to the end, and add the checkpoints on the way.
    fn follow(order: &Order, mut run: world::Run, mut tracker: Option<world::audio::RoomTracker>, shelf: &mut Shelf, mut marks: Vec<Mark>) -> Result<Self> {
        let (layout, names) = (&order.layout, &order.names);
        let ticks = layout.ticks;
        let mut levels = levels::Track::default();
        let mut ledger = Ledger::default();
        let mut states = vec![];
        levels.enter(layout, &run)?;
        ledger.note(&run, 0, tracker.as_mut(), 0);
        ledger.hashes.push(run.state.digest());
        // A recording ends with a digest to compare. Any other take goes over
        // its last known stretch again to show that it still agrees.
        let mut proof = if order.pinned.is_none() { marks.pop() } else { None };
        for mark in marks {
            ledger.append(mark.ledger);
            states.push(mark.state);
        }
        let start = states.len() as u32 * STEP;
        ensure!(ledger.hashes.len() == start as usize + 1, "incomplete checkpoints");
        for (tick, visit) in (0..=start).zip(&ledger.visits) {
            // What is bound to a level counts from its first visit.
            if !levels.knows(visit.as_ref().map(|v| v.0.as_str())) {
                reach(&mut run, &states, tick)?;
                ensure!(run.state.digest() == ledger.hashes[tick as usize], "a checkpoint has left the take");
                levels.enter(layout, &run)?;
            }
            levels.commit(visit.as_ref())?;
        }
        reach(&mut run, &states, start)?;
        if let Some(tracker) = tracker.as_mut().filter(|_| start > 0) {
            tracker.resume(&run, ledger.rooms.last().context("incomplete checkpoints")?);
        }
        let rows = (0..=ticks / STEP).map(|_| OnceCell::new()).collect::<Vec<_>>();
        let mut stretch = vec![Row::read(names, levels.scene(start), &run.state)?];
        let mut part = Ledger::default();
        let mut digests = Digests::default();
        let mut shifts = ledger.shifts.last().copied().unwrap_or(0);
        for tick in start + 1..=ticks {
            let previous = run.events.len();
            ensure!(
                run.advance(1).map_err(anyhow::Error::msg)? == tick,
                "simulation ended before required tick {tick}"
            );
            levels.enter(layout, &run)?;
            part.note(&run, previous, tracker.as_mut(), shifts);
            digests.add(&run.state);
            levels.commit(part.visits.last().and_then(Option::as_ref))?;
            shifts = part.shifts.last().copied().unwrap_or(0);
            if tick % STEP == 0 {
                part.hashes = digests.take();
                let index = states.len();
                let _ = rows[index].set(std::mem::take(&mut stretch));
                let mark = Mark { ledger: std::mem::take(&mut part), state: checkpoint::State::of(&run)? };
                match proof.take() {
                    Some(old) => ensure!(old.ledger.hashes == mark.ledger.hashes, "a checkpoint has left the take"),
                    None => shelf.keep(index, &mark),
                }
                states.push(mark.state);
                shelf.thin(&mut states, checkpoint::SHARE);
                ledger.append(mark.ledger);
            }
            stretch.push(Row::read(names, levels.scene(tick), &run.state)?);
        }
        let _ = rows[(ticks / STEP) as usize].set(stretch);
        part.hashes = digests.take();
        ledger.append(part);
        run.state.invariant().map_err(anyhow::Error::msg)?;
        let recording = run.recording();
        if let Some(expected) = order.pinned.filter(|r| r.simulation != recording.simulation) {
            ensure!(
                expected.digest == recording.digest || (!expected.seen.is_empty() && expected.seen == recording.seen),
                "incompatible take and build: the recording was made with other scripts, another world or another version of the engine, and its inputs do not lead to the same state here. Record it again on the build that you film"
            );
        } else {
            ensure!(order.pinned.is_none_or(|expected| *expected == recording), "recording integrity or state mismatch");
        }
        let raw = ledger.events.iter()
            .map(|(tick, kind, detail)| world::Event::new(*tick, kind, detail))
            .collect::<Vec<_>>();
        let mut events = Vec::new();
        for (i, event) in raw.iter().enumerate() {
            let data = if event.kind == "audio" {
                serde_json::from_str(&event.detail)?
            } else if let Some(cue) =
                layout.seq.audio["events"].get(&event.kind).and_then(Value::as_str)
            {
                json!({"cue":cue,"at":Value::Null})
            } else {
                continue;
            };
            events.push(Event {
                tick: event.tick,
                id: format!("event-{i}"),
                data,
            });
        }
        Ok(Self {
            horizons: stabilize::Cache::new(layout.seq),
            levels,
            recording,
            hashes: ledger.hashes,
            event_hash: world::fingerprint(&raw),
            names: names.clone(),
            rows,
            run: RefCell::new(run),
            states,
            doubt: Cell::new(false),
            jumps: ledger.jumps.iter().scan(0, |n, jump| { *n += u32::from(*jump); Some(*n) }).collect(),
            events,
            zones: tracker.map(|t| t.zones).unwrap_or_default(),
            rooms: ledger.rooms,
            shifts: ledger.shifts,
            frames: ledger.frames,
        })
    }
    pub fn subject(
        &self,
        id: &str,
        raw: f64,
        shot: &Shot,
        frame: f64,
    ) -> Result<(&framing::Shape, Pose)> {
        let index = self.names.binary_search_by(|name| name.as_str().cmp(id)).ok().context("unresolved subject")?;
        let left = raw.floor() as usize;
        // Visibility transitions are discrete in Presentation::sample. Match
        // the committed draw tick when a pooled actor appears or disappears.
        let right = raw.ceil() as usize;
        let b = self.row(right as u32)?.poses[index].with_context(|| {
            format!(
                "shot {} frame {frame:.3}: subject {id} unavailable at tick {right}",
                shot.id
            )
        })?;
        let shape = self.levels.scene(right as u32).shapes.get(id).context("unresolved binding")?;
        let (mut a, joined) = (b, self.levels.continuous(left as u32, right as u32));
        if let Some(key) = self.row(left as u32)?.poses[index].filter(|_| joined) {
            a = key;
            a.at += self.moved(left as u32, right as u32);
        }
        let mut pose = Pose {
            at: a.at.lerp(b.at, raw.fract()),
            q: a.q.slerp(b.q, raw.fract()),
            scale: a.scale.lerp(b.scale, raw.fract()),
        };
        if let Some(actor) = shot.actors.get(&shape.entity) {
            if let Some(t) = actor.tracks.get("scale") {
                pose.scale = t.value(frame).truncate();
            }
            if let Some(t) = actor.tracks.get("opacity") {
                ensure!(
                    t.value(frame).x > 0.,
                    "binding {id} is hidden by opacity track"
                );
            }
            if let Some(t) = actor.tracks.get("translation") {
                pose.at = t.value(frame).truncate();
            }
            if let Some(t) = actor.tracks.get("rotation") {
                pose.q = DQuat::from_array(t.value(frame).to_array()).normalize();
            }
        }
        Ok((shape, pose))
    }
    pub(super) fn anchor(&self, id: &str, raw: f64, shot: &Shot, frame: f64) -> Result<Pose> {
        let (shape, mut pose) = self.subject(id, raw, shot, frame)?;
        let tick = raw.ceil() as u32;
        if let Some(target) = self.levels.scene(tick).rigs.anchor(
            id, tick, &self.row(tick)?.rigs, self.levels.alpha(raw) as f32, shot, frame,
        )? {
            return Ok(target);
        }
        pose.at = pose.transform(shape.anchor);
        Ok(pose)
    }
}
#[derive(Clone)]
pub(super) struct Camera {
    pub tick: u32,
    pub entry: Option<levels::Change>,
    pub raw: f64,
    pub alpha: f64,
    pub eye: DVec3,
    pub target: DVec3,
    pub roll: f64,
    pub steady: Option<stabilize::Axes>,
    /// Those of a cutscene that the game plays in this take.
    pub game_lights: Vec<world::sequence::lights::Cue>,
    pub planes: clip::Planes,
    pub fov: f64,
    pub focal: f64,
    pub aperture: f64,
    pub focus: f64,
    pub shutter: f64,
    pub width: u32,
    pub height: u32,
    pub crop: [f64; 4],
    pub framing: Value,
    pub exposure: f64,
    pub grade: world::grading::Grade,
    pub correction: f64,
    pub lighting: Value,
    pub gains: Value,
    pub actors: Value,
    pub params: Value,
}
impl Camera {
    fn stamp(&self, mut row: Value) -> Value {
        if let Some(entry) = &self.entry {
            row["level"] = json!(entry.level);
            row["levelSince"] = json!(entry.tick);
        }
        row
    }
    pub fn axes(&self) -> (DVec3, DVec3) {
        match self.steady {
            Some(axes) => (axes.right, axes.up),
            None => basis((self.target - self.eye).normalize(), self.roll),
        }
    }
    pub fn info(&self) -> Value {
        let mut info = self.stamp(json!({"tick":self.tick,"takeTick":self.raw,"alpha":self.alpha,"eye":self.eye.to_array(),"target":self.target.to_array(),
            "roll":self.roll,"fov":self.fov,"focalMm":self.focal,"aperture":self.aperture,"focusMeters":self.focus,"shutter":self.shutter,
            "exposure":self.exposure,"grade":self.grade,"framing":self.framing,"terrainCorrectionMeters":self.correction,"lighting":self.lighting,"gains":self.gains,"actors":self.actors}));
        if !self.params.is_null() {
            info["params"] = self.params.clone();
        }
        self.planes.describe(&mut info, self.focus);
        if let Some(axes) = self.steady {
            info["stabilization"] = axes.describe();
        }
        info
    }
    /// Entrance pupil radius in metres and focal length in output pixels.
    /// Inspection and the actual aperture sampler must use the same pair.
    pub fn pupil(&self) -> (f64, f64) {
        let radius = self.focal * 0.0005 / self.aperture;
        let pixels = self.height as f64 * 0.5 / (0.5 * self.fov.to_radians()).tan();
        (radius, pixels)
    }
    fn optics(&self, offset: [f64; 2], pupil: [f64; 2]) -> Value {
        let (right, up) = self.axes();
        let (radius, pixels) = self.pupil();
        let delta = radius * (right * pupil[0] + up * pupil[1]);
        // Parallel-axis lens shift keeps a whole plane in focus, not just a
        // single converged point, and preserves the central camera's roll.
        let axis = framing::midpoint(self.crop);
        let shift = [
            offset[0]
                + pupil[0] * radius * pixels / self.focus
                + (axis.x - 0.5) * self.width as f64,
            offset[1] + pupil[1] * radius * pixels / self.focus
                - (axis.y - 0.5) * self.height as f64,
        ];
        let mut c = self.lighting.clone();
        c["eye"] = json!((self.eye + delta).to_array());
        c["target"] = json!((self.target + delta).to_array());
        c["alpha"] = json!(self.alpha);
        c["fov"] = json!(self.fov);
        c["roll"] = json!(self.roll);
        if self.steady.is_some() {
            // A resolved rolled vector avoids reconstructing the horizon
            // with a potentially different pole branch at f32 precision.
            c["filmUp"] = json!(up.to_array());
        }
        c["seconds"] = json!(self.raw / world::HZ as f64);
        c["filmShift"] = json!(shift);
        self.planes.wire(&mut c);
        if !self.actors.is_null() {
            c["filmActors"] = self.actors.clone();
        }
        if !self.params.is_null() {
            c["filmParams"] = self.params.clone();
        }
        c
    }
    pub fn central(&self) -> Value {
        self.stamp(json!({"tick":self.tick,"camera":self.optics([0.;2],[0.;2]),"reset":true,"weight":1.}))
    }
}
pub(super) fn basis(forward: DVec3, roll: f64) -> (DVec3, DVec3) {
    let vertical = if forward.y.abs() > 0.99995 {
        DVec3::NEG_Z
    } else {
        DVec3::Y
    };
    let side = forward.cross(vertical).normalize();
    let up = side.cross(forward);
    let (s, c) = roll.sin_cos();
    (side * c + up * s, up * c - side * s)
}
pub(super) fn bounded(name: &str, x: f64, lo: f64, hi: f64) -> Result<f64> {
    ensure!((lo..=hi).contains(&x), "{name}={x:.6} outside {lo}–{hi}");
    Ok(x)
}
pub(super) struct Director<'a> {
    pub p: &'a Project,
    pub seq: &'a Sequence,
    pub take: &'a Take,
    pub width: u32,
    pub height: u32,
}
impl Director<'_> {
    /// Fixed places in a shot count in the frame that the shot or the level visit begins in.
    pub(super) fn moved(&self, shot: &Shot, tick: u32) -> DVec3 {
        let first = shot.time(self.seq, shot.range[0] as f64 + 0.5).ceil();
        self.take.moved(first.clamp(0., self.take.recording.ticks as f64) as u32, tick)
    }
    pub fn camera(&self, shot: &Shot, frame: f64) -> Result<Camera> {
        self.resolve(shot, frame)
            .with_context(|| format!("shot {} frame {frame:.4}", shot.id))
    }
    pub fn same_level(&self, shot: &Shot, tick: u32, frame: f64) -> bool {
        let t = shot.time(self.seq, frame + 0.5).ceil() as u32;
        self.take.levels.continuous(tick,t)
    }
    fn level_cut(&self, shot: &Shot, tick: u32, frame: u32) -> bool {
        frame > shot.range[0] && !self.same_level(shot,tick,frame as f64 - 1.)
    }
    pub fn shutter_camera(&self, shot: &Shot, frame:u32, sample:f64) -> Result<Camera> {
        let center = frame as f64;
        let tick = shot.time(self.seq,center + 0.5).ceil() as u32;
        // Do not integrate a foreign scene through a cut. Clamp discarded
        // exposure phases to the nearest in-level instant instead.
        self.camera(shot,self.within_level(shot,tick,center,sample))
    }
    pub(super) fn within_level(&self, shot:&Shot, tick:u32, center:f64, sample:f64)->f64 {
        if self.same_level(shot,tick,sample) { return sample; }
        let (mut inside,mut outside) = (center,sample);
        for _ in 0..32 {
            let mid = (inside+outside)*0.5;
            if self.same_level(shot,tick,mid) { inside=mid; } else { outside=mid; }
        }
        inside
    }
    fn resolve(&self, shot: &Shot, frame: f64) -> Result<Camera> {
        self.resolve_authored(shot, frame, self.authored(shot, frame)?)
    }
    pub(super) fn history_camera(&self, shot: &Shot, frame: f64, tick: u32) -> Result<Camera> {
        // Keep source time exact when inverting a ramp. Even a tiny error
        // above an integer would address the following tick and level.
        let mut c = self.authored_at(shot, frame, f64::from(tick))?;
        if let Some(control) = &shot.stabilization {
            c.steady = Some(self.take.horizons.sample(self, shot, control, frame, &c)?);
        }
        self.resolve_authored(shot, frame, c)
    }
    fn resolve_authored(&self, shot: &Shot, frame: f64, mut camera: Camera) -> Result<Camera> {
        let old_distance = if camera.focus>0. {camera.focus} else {camera.eye.distance(camera.target)};
        if let Some(fit) = &shot.framing {
            self.fit(shot, frame, &mut camera, fit)?;
        }
        let dir = (camera.target - camera.eye).normalize();
        let minimum_focus = camera.planes.minimum_focus();
        camera.focus = if let Some(id) = &shot.focus_on {
            let at = self.take.anchor(id, camera.raw, shot, frame)?.at
                + shot.vector("focusOffset", frame, DVec3::ZERO);
            let focus = bounded("tracked focus", (at - camera.eye).dot(dir), minimum_focus, f64::MAX)?;
            if let Some(from) = &shot.focus_from {
                let u = bounded("focusMix", shot.number("focusMix", frame, 1.), 0., 1.)?;
                if u < 1. {
                    let start = self.take.anchor(from, camera.raw, shot, frame)?.at;
                    let near = bounded("rack start", (start - camera.eye).dot(dir), minimum_focus, f64::MAX)?;
                    // Optical power is linear in the reciprocal distance.
                    1. / ((1. - u) / near + u / focus)
                } else {
                    focus
                }
            } else {
                focus
            }
        } else {
            bounded(
                "focusMeters",
                shot.number("focusMeters", frame, old_distance),
                minimum_focus,
                f64::MAX,
            )?
        };
        lights::sample(self, shot, frame, &mut camera)?;
        Ok(camera)
    }
    pub fn authored(&self, shot: &Shot, frame: f64) -> Result<Camera> {
        let mut c = self.authored_base(shot, frame)?;
        if let Some(control) = &shot.stabilization {
            c.steady = Some(self.take.horizons.sample(self, shot, control, frame, &c)?);
        }
        Ok(c)
    }
    pub(super) fn authored_base(&self, shot: &Shot, frame: f64) -> Result<Camera> {
        self.authored_at(shot, frame, shot.time(self.seq, frame + 0.5))
    }
    fn authored_at(&self, shot: &Shot, frame: f64, raw: f64) -> Result<Camera> {
        let seq = self.seq;
        ensure!(
            raw >= 0. && raw <= self.take.recording.ticks as f64,
            "sampling outside take"
        );
        let tick = raw.ceil() as u32;
        let alpha = self.take.levels.alpha(raw);
        let scene = self.take.levels.scene(tick);
        let project = scene.project(self.p);
        let subject = |id: &str| self.take.anchor(id, raw, shot, frame);
        let sensor_height =
            seq.sensor_mm * (seq.crop[2] - seq.crop[0]) * self.height as f64 / self.width as f64;
        let mut grade = project.game.environment.grade.unwrap_or_default();
        let mut optics = None;
        let mut game_lights = Vec::new();
        let mut focal = 35.;
        let mut eye = DVec3::ZERO;
        let mut target = DVec3::ZERO;
        let mut roll = 0.;
        let mut up = None;
        let mut game_gains = None;
        if let Some(id) = shot.camera.as_deref() {
            let fov = if id == "game" {
                let lens = |tick| self.take.row(tick)?.lens.as_ref().context("missing game camera");
                let last = tick.saturating_sub(1);
                let (now, mut old) = (lens(tick)?, lens(last)?.clone());
                // Each tick's camera counts in the frame of that tick.
                let moved = self.take.frames[last as usize] != self.take.frames[tick as usize] && self.take.levels.continuous(last, tick);
                if moved {
                    let shift = self.take.moved(last, tick).as_vec3();
                    let lights = old.film_lights.iter_mut().flat_map(|cue| cue.places());
                    for place in [&mut old.eye, &mut old.target].into_iter().chain(lights) {
                        *place = (Vec3::from_array(*place) + shift).to_array();
                    }
                }
                // A cut of the game's own shows as a jump of the listener.
                let cut = self.take.jumps[last as usize] != self.take.jumps[tick as usize];
                let lens = now.across(&old, alpha as f32, moved.then_some(cut));
                eye = Vec3::from_array(lens.eye).as_dvec3();
                target = Vec3::from_array(lens.target).as_dvec3();
                roll = lens.roll as f64;
                grade=lens.grade.unwrap_or(grade);
                optics=lens.optics;
                game_lights=lens.film_lights;
                up=lens.up;
                game_gains=lens.gains;
                lens.fov
            } else {
                let e = project.by_id(id)
                    .with_context(|| format!("camera {id} unavailable at tick {tick}"))?;
                let lens = e
                    .components
                    .camera
                    .as_ref()
                    .context("camera component missing")?;
                let shift = Vec3::from_array(self.take.frames[tick as usize]);
                eye = (Vec3::from_array(project.position(e)) + shift).as_dvec3();
                target = (Vec3::from_array(lens.target) + shift).as_dvec3();
                grade=lens.grade.unwrap_or(grade);
                optics=lens.optics;
                lens.fov
            };
            focal = 0.5 * sensor_height
                / ((seq.crop[3] - seq.crop[1]) * (0.5 * (fov as f64).to_radians()).tan());
        }
        let position = |id: &Option<String>, name: &str, base: DVec3| -> Result<DVec3> {
            if let Some(id) = id {
                let binding = subject(id)?;
                let v = shot.vector(name, frame, DVec3::ZERO);
                let resolve = |p: Pose| p.at + if shot.local { p.q * v } else { v };
                let mut at = resolve(binding);
                let mut sum = 1.;
                for k in 1..=shot.damping_frames {
                    let weight = 1. - k as f64 / (shot.damping_frames + 1) as f64;
                    for delta in [-(k as f64), k as f64] {
                        let f = if shot.stabilization.is_some() {
                            stabilize::neighbor(self, shot, tick, frame, delta)
                        } else {
                            let f = frame + delta;
                            if f < shot.range[0] as f64 - 0.5 || f > shot.range[1] as f64 - 0.5 {
                                continue;
                            }
                            f
                        };
                        let t = shot.time(seq, f + 0.5);
                        if !self.take.levels.continuous(tick,t.ceil() as u32) { continue; }
                        let p = self.take.anchor(id, t, shot, f)?;
                        at += (resolve(p) + self.take.moved(t.ceil() as u32, tick)) * weight;
                        sum += weight;
                    }
                }
                Ok(at / sum)
            } else if shot.tracks.contains_key(name) {
                Ok(shot.vector(name, frame, base) + self.moved(shot, tick))
            } else {
                Ok(base)
            }
        };
        eye = position(&shot.follow, "eye", eye)?;
        target = position(&shot.look_at, "target", target)?;
        // Preserve weather authored through gameplay on the committed tick.
        // Only explicitly keyed film tracks override that live environment.
        let fallback = world::climate::Weather::from(&project.game.environment);
        let env = self.take.row(tick)?.weather.as_ref().unwrap_or(&fallback);
        let number = |name: &str, default: f64, lo: f64, hi: f64| {
            bounded(name, shot.number(name, frame, default), lo, hi)
        };
        let clearance = number("clearance", 0., 0., 20.)?;
        let mut correction = 0.;
        let ground = project.game.terrain();
        let aim = shot.tracks.get("rotation").map(|curve| DQuat::from_array(curve.value(frame).to_array()).normalize());
        let focus = || shot.number("focusMeters", frame, 10.);
        let at = aim.map_or(target, |q| eye + q * DVec3::NEG_Z * focus());
        // Lift out of legacy heightfield ground only when a heightfield is active.
        if clearance > 0.
            && ground.has_ground()
            && !ground.hole(eye.x as f32, eye.z as f32)
            && !ground.under_facing(eye.as_vec3(), at.as_vec3())
        {
            let floor = ground.height(eye.x as f32, eye.z as f32) as f64;
            correction = (floor + clearance - eye.y).max(0.);
            eye.y += correction;
        }
        if let Some(q) = aim {
            let dir = q * DVec3::NEG_Z;
            let (side, up) = basis(dir, 0.);
            let axis = q * DVec3::X;
            roll = axis.dot(up).atan2(axis.dot(side));
            target = eye + dir * focus();
        }
        ensure!(
            eye.is_finite()
                && target.is_finite()
                && eye.abs().max_element() <= 10000.
                && target.abs().max_element() <= 10000.
                && eye.distance(target) > 0.01,
            "invalid eye or target"
        );
        focal = number("focalMm", focal, 1., 1000.)?;
        let fov = bounded(
            "vertical field of view",
            2. * (0.5 * sensor_height / focal).atan().to_degrees(),
            4.9999,
            155.0001,
        )?;
        let aperture = number("aperture", optics.map_or(seq.aperture,|o|o.aperture as f64), 0.5, 128.)?;
        let shutter = number("shutter", seq.shutter, 0., 360.)?;
        // An explicit shot grade overrides the bound camera. Evaluate
        // numeric tracks for the sampled frame and reject any overshoot.
        grade=shot.grade.unwrap_or(grade);
        let sample=|name:&str,field:&mut f32|*field=shot.number(name,frame,*field as f64) as f32;
        sample("grade.stops",&mut grade.stops);
        sample("grade.contrast",&mut grade.contrast);
        sample("grade.saturation",&mut grade.saturation);
        sample("grade.gamma",&mut grade.gamma);
        sample("grade.vignette",&mut grade.vignette);
        sample("grade.bloom",&mut grade.bloom);
        sample("grade.bloomThreshold",&mut grade.bloom_threshold);
        sample("grade.sharpen",&mut grade.sharpen);
        sample("grade.grain",&mut grade.grain);
        for (name,field) in [("grade.whiteBalance",&mut grade.white_balance),
            ("grade.gain",&mut grade.gain),("grade.lift",&mut grade.lift)]{
            *field=shot.vector(name,frame,Vec3::from_array(*field).as_dvec3()).as_vec3().to_array();
        }
        grade.validate().map_err(anyhow::Error::msg)?;
        let exposure = number("exposure", env.exposure as f64, 0.001, 64.)?;
        let sun = shot.vector("sun", frame, Vec3::from_array(env.sun).as_dvec3());
        ensure!(
            sun.is_finite() && sun.length() > 0.0001,
            "sun direction must be nonzero"
        );
        let lighting = json!({"sun":sun.normalize().to_array(),"strength":number("strength",env.sun_strength as f64,0.,200.)?,
            "rain":number("rain",env.rain as f64,0.,1.)?,"wind":number("wind",env.wind as f64,-32.,32.)?,
            "fog":number("fog",env.fog as f64,0.,32.)?,"exposure":exposure});
        let mut gains = game_gains.map_or_else(|| json!({}), |g| json!(g));
        for name in BUSES {
            let k = format!("gain.{name}");
            if shot.tracks.contains_key(&k) {
                // On top of what a cutscene in the game does with the mix.
                gains[name] = json!(number(&k, 1., 0., 3.)? * gains[name].as_f64().unwrap_or(1.));
            }
        }
        let mut actors = Value::Null;
        for (id, layer) in &shot.actors {
            ensure!(scene.id().is_none() || project.by_id(id).is_some(),
                "actor {id} unavailable at tick {tick}");
            actors[id] = scene.rigs.actor(id,layer,shot,frame)?;
        }
        let mut params = Value::Null;
        if !shot.params.is_empty()
            && let Some(host) = project.game.play.as_ref()
        {
            let mut map = serde_json::Map::new();
            for (name, track) in &shot.params {
                let spec = host
                    .params
                    .get(name)
                    .with_context(|| format!("unknown runtime parameter {name}"))?;
                let val = world::ParamValue::from_dvec4(spec.kind, track.param_value(frame));
                let json_val = val.to_json();
                spec.parse_value(name, &json_val).map_err(anyhow::Error::msg)?;
                map.insert(name.clone(), json_val);
            }
            params = Value::Object(map);
        }
        let roll = number("roll", roll, -100., 100.)?;
        let steady = up.filter(|_| !shot.tracks.contains_key("rotation"))
            .and_then(|up| stabilize::Axes::of_game((target - eye).normalize(), Vec3::from_array(up).as_dvec3(), roll));
        Ok(Camera {
            tick,
            entry: self.take.levels.entry(tick),
            raw,
            alpha,
            eye,
            target,
            roll,
            steady,
            game_lights,
            planes: clip::Planes::sample(shot,frame)?,
            fov,
            focal,
            aperture,
            focus: optics.map_or(0.,|o|o.focus_meters as f64),
            shutter,
            width: self.width,
            height: self.height,
            crop: seq.crop,
            framing: Value::Null,
            exposure,
            grade,
            correction,
            lighting,
            gains,
            actors,
            params,
        })
    }
    pub fn describe(&self, frame: u32) -> Result<Value> {
        ensure!(frame < self.seq.end(), "frame outside sequence");
        let mut views = Vec::new();
        for (s, weight) in self.seq.views(frame) {
            let camera = self.camera(s, frame as f64)?;
            let mut info = camera.info();
            if let Some(rate) = s.tracks.get("speed") {
                info["playbackRate"] = json!(rate.value(frame as f64 + 0.5).x);
                info["takeInterval"] = json!([
                    s.time(self.seq, frame as f64),
                    s.time(self.seq, frame as f64 + 1.)
                ]);
            }
            views.push(json!({"shot":s.id,"weight":weight,"camera":info,"follow":s.follow,"lookAt":s.look_at,
                "focusOn":s.focus_on,"focusFrom":s.focus_from,"focusMix":s.number("focusMix",frame as f64,1.),
                "dampingFrames":s.damping_frames,"cut":s.range[0]==frame&&s.dissolve==0||self.level_cut(s,camera.tick,frame),"state":self.take.hashes[camera.tick as usize]}));
        }
        let mut result = json!({"frame":frame,"views":views,"fps":self.seq.fps,
            "samples":[self.seq.sample(frame),self.seq.sample(frame+1)],"take":self.take.recording.integrity});
        if !self.take.levels.changes().is_empty() {
            let dominant = self.seq.views(frame).into_iter()
                .enumerate().max_by(|(_,a),(_,b)|a.1.total_cmp(&b.1))
                .context("uncovered frame")?.0;
            result["geometryLevel"] = result["views"][dominant]["camera"]["level"].clone();
        }
        Ok(result)
    }
    pub fn check(&self) -> Result<()> {
        for s in &self.seq.shots {
            for i in s.range[0]..s.range[1] {
                self.camera(s, i as f64)?;
            }
        }
        Ok(())
    }
}

/// Digit-reversed subpixel and independent pupil samples, rotated by an
/// immutable per-frame seed. The readback stripe never enters this sequence.
fn radical(mut i: u32, base: u32, seed: u32) -> f64 {
    let mut v = world::mix(seed ^ base) as f64 / 4_294_967_296.;
    let mut scale = 1.;
    while i > 0 {
        scale *= base as f64;
        v += (i % base) as f64 / scale;
        i /= base;
    }
    v.fract()
}
pub(super) fn pass(name: &str) -> Result<(u32, bool)> {
    Ok(match name {
        "beauty" => (0, true),
        "direct" => (1, true),
        "indirect" => (2, true),
        "specular" => (3, true),
        "emission" => (10, true),
        "atmosphere" => (13, true),
        "albedo" => (7, false),
        "normal" => (14, false),
        "depth" => (11, false),
        "motion" => (0, false),
        "objectId" => (4, false),
        "materialId" => (12, false),
        // The path tracer alone has these.
        "geomNormals" | "tangents" | "bitangents" | "tangentSign" | "uv" | "backfaces" | "position" | "roughness" | "metallic" | "ao"
        | "matcap" => (0, false),
        _ => bail!("unknown film channel {name}"),
    })
}
/// The path tracer's buffer behind a pass of a traced film. None where the
/// real-time renderer draws it: motion has no counterpart among the paths.
pub(super) fn traced(name: &str) -> Option<&str> {
    Some(match name {
        "objectId" | "materialId" | "depth" => "sight",
        "normal" => "normals",
        "roughness" | "metallic" | "ao" => "material",
        "motion" | "beauty" | "interface" | "specular" | "atmosphere" => return None,
        other => other,
    })
}
/// Whether a traced pass is a part of the light, which every path adds to.
pub(super) fn light(name: &str) -> bool {
    matches!(name, "direct" | "indirect" | "emission")
}
impl Director<'_> {
    pub fn plane(&self, frame: u32, name: &str, settings: &Settings) -> Result<Value> {
        let views = self.seq.views(frame);
        if name == "interface" {
            let &(s, _) = views.iter().max_by(|a, b| a.1.total_cmp(&b.1)).context("uncovered frame")?;
            return Ok(json!({"op":"interface","sample":self.camera(s, frame as f64)?.central(),"options":settings.interface}));
        }
        let (mut debug, integrate) = pass(name)?;
        if settings.path_trace.is_some() && traced(name).is_some() {
            // Paths start from an ordinary frame.
            debug = 0;
        }
        let mut samples = Vec::new();
        let mut previous = None;
        if !integrate {
            let &(s, _) = views
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .context("uncovered frame")?;
            let camera = self.camera(s, frame as f64)?;
            samples.push(camera.central());
            if name == "motion" && frame > s.range[0] && !self.level_cut(s,camera.tick,frame) {
                if settings.motion_pairs == Some(1) {
                    // Resolve the prior exposure by destination index, even
                    // for sparse renders, held takes and backward scrubbing.
                    let last = self.seq.views(frame - 1);
                    let same_view = last.iter().max_by(|a,b|a.1.total_cmp(&b.1))
                        .is_some_and(|(shot,_)|shot.id==s.id);
                    if same_view {
                        let prior = self.camera(s, (frame - 1) as f64)?.central();
                        if prior != samples[0] {
                            previous = Some(prior);
                            samples[0]["camera"]["filmPrevious"] = json!(true);
                        }
                    }
                } else if camera.raw > s.time(self.seq, frame as f64 - 0.5) {
                    previous = Some(self.camera(s, (frame - 1) as f64)?.central());
                }
            }
            // Geometry passes select just the dominant view. Retain its ID
            // for partial-light warnings without changing old schedules.
            if !s.lights.is_empty() {
                samples[0]["shot"] = json!(&s.id);
            }
        } else {
            for (shot, weight) in views {
                let exposure = self.camera(shot, frame as f64)?.shutter / 360.;
                // The parts of the light come from the very paths of the picture.
                let traced = settings.path_trace.is_some();
                let spatial = if traced { 1 } else { settings.spatial };
                let total = settings.temporal * spatial;
                let seed = sampling::frame_seed(
                    settings.sampling_seed, &self.take.recording.integrity, &shot.id, frame,
                )?;
                for (n, phase) in (0..).zip(settings.phases(spatial)) {
                    let camera = self.shutter_camera(shot, frame, frame as f64 + phase * exposure)?;
                    let mut shift = [0.; 2];
                    let mut lens = [0.; 2];
                    if total > 1 && !traced {
                        let d = |base| radical(n + 1, base, seed);
                        shift = [d(2) - 0.5, d(3) - 0.5];
                        let r = d(5).sqrt();
                        let phi = std::f64::consts::TAU * d(7);
                        lens = [r * phi.cos(), r * phi.sin()];
                    }
                    let mut sample = json!({"tick":camera.tick,"camera":camera.optics(shift,lens),
                        "reset":n==0,"weight":weight/total as f64,"shot":shot.id,"sample":n,"seed":seed,"takeTick":camera.raw});
                    if traced {
                        // Paths choose their own points in the pupil.
                        sample["lens"] = json!([camera.pupil().0, camera.focus]);
                    }
                    samples.push(camera.stamp(sample));
                }
            }
        }
        let mut command=json!({"op":"plane","channel":name,"debug":debug,"samples":samples,"previous":previous,
            "warmup":if integrate{settings.warmup}else{0},"measure":name=="beauty"});
        if let Some(options) = &settings.path_trace {
            let kept = |lit: bool| {
                let own = settings.passes.iter().filter(|p| light(p) == lit).filter_map(|p| traced(p));
                own.map(str::to_owned).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>()
            };
            if name == "beauty" || light(name) {
                let options = engine::path_trace::Options { passes: kept(true), ..options.clone() };
                command["pathTrace"] = json!({"options":options,"moments":settings.temporal});
            } else if traced(name).is_some() {
                command["pathTrace"] = json!({"views":kept(false)});
            }
        }
        if name=="beauty" {
            // The film host applies color after shutter integration. Keep
            // it in the receipt without expanding the old game camera ABI.
            let mut display=Vec::new();
            for (shot,weight) in self.seq.views(frame){
                let view=self.camera(shot,frame as f64)?;
                display.push(json!({"weight":weight,"exposure":view.exposure,"grade":view.grade}));
            }
            command["display"]=Value::Array(display);
            if settings.interface.as_ref().is_some_and(|v|v.mode==engine::interface_layer::Mode::Composite) {
                command["interface"]=json!(world::fingerprint(&self.plane(frame,"interface",settings)?));
            }
        }
        Ok(command)
    }
    pub fn audio(&self, settings: &Settings) -> Result<Value> {
        let [start, end] = settings.range;
        let origin = self.seq.sample(start);
        let stop = self.seq.sample(end);
        let mut listeners = Vec::new();
        let mut windows=Vec::<(&Shot,u32,u32)>::new();
        let mut eyes = Vec::new();
        let context_end = settings.mix_through.unwrap_or(end);
        ensure!(
            end <= context_end && context_end <= self.seq.end(),
            "mix context outside sequence"
        );
        let priority_end = if settings.mix_through.is_some() {
            stop.div_ceil(4800) * 4800
        } else {
            stop
        };
        let (mut shifts, mut ticks) = (Vec::new(), Vec::new());
        let mut jumped = None;
        for frame in 0..context_end {
            let views = self.seq.views(frame);
            let &(s, _) = views
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .context("uncovered listener frame")?;
            if frame<end{
                if let Some((last,_,right))=windows.last_mut() && last.id==s.id {
                    *right=frame+1;
                }else{
                    windows.push((s,frame,frame+1));
                }
            }
            let c = self.camera(s, frame as f64)?;
            // Sounds count from where the level opened.
            let shift = Vec3::from_array(self.take.frames[c.tick as usize]).as_dvec3();
            let [eye, target] = [c.eye, c.target].map(|p| p - shift);
            eyes.push(eye);
            if frame > end {
                continue;
            }
            let mut listener = json!({"sample":self.seq.sample(frame),"eye":eye.to_array(),"target":target.to_array(),"roll":c.roll,
                "gains":c.gains,"cut":frame==s.range[0]&&s.dissolve==0||self.level_cut(s,c.tick,frame),"tension":self.take.row(c.tick)?.tension});
            if let Some(axes) = c.steady {
                // Both mixers receive the final banked up axis, exactly as
                // the image does. Do not apply the roll a second time.
                listener["up"] = json!(axes.up.to_array());
                listener["roll"] = json!(0.);
            }
            // The game's camera has cut since the last frame, as heard in play.
            if s.camera.as_deref() == Some("game") {
                let now = self.take.jumps[c.tick as usize];
                if jumped.replace(now).is_some_and(|last| last != now) {
                    listener["cut"] = json!(true);
                }
            }
            // The rooms jump to another frame with a listener key, which cuts.
            if let Some(&now) = self.take.shifts.get(c.tick as usize) {
                if shifts.last().is_some_and(|last| *last != now) {
                    listener["cut"] = json!(true);
                }
                shifts.push(now);
                ticks.push(c.tick);
            }
            if let Some(poses) = self.take.rooms.get(c.tick as usize)
                && let Some((zone, send)) = world::audio::room_send(&self.take.zones, poses, eye.as_vec3().to_array())
            {
                listener["room"] = json!({"zone":zone,"send":send});
            }
            listeners.push(listener);
        }
        let mut events = Vec::new();
        for (i, cue) in self.seq.cues.iter().enumerate() {
            if cue.frame >= end {
                continue;
            }
            events.push(json!({"id":format!("cue-{i}"),"cue":cue.cue,"frame":cue.frame,"gain":cue.gain,"bus":cue.bus,
                "pitch":cue.pitch,"at":cue.at,"caption":cue.caption,"sample":self.seq.sample(cue.frame)+u64::from(cue.offset_samples.unwrap_or(0))}));
        }
        sound::schedule(self.seq,&windows,&self.take.events,&mut events)?;
        let bank = occlusion::bank(self.p, &self.seq.audio)?;
        let streams = bank.as_ref().filter(|b| b.has_streams());
        if let Some(b) = streams {
            sustained::schedule(self.seq, &windows, b, &self.take.events, &mut events)?;
        }
        let mut distinct = BTreeSet::new();
        for shot in &self.seq.shots {
            if shot.mute_events || shot.range[0] >= context_end {
                continue;
            }
            let at = shot.time(self.seq, shot.range[0] as f64);
            let through = shot.time(self.seq, shot.range[1].min(context_end) as f64);
            let map = |tick: u32| -> Option<(u64, usize)> {
                if (tick as f64) < at || tick as f64 >= through {
                    return None;
                }
                let ticks = shot.event_time(self.seq, tick as f64);
                let sample = (ticks * (48000. / world::HZ as f64) + 1e-7).floor() as u64;
                if sample >= priority_end {
                    return None;
                }
                let frame = (ticks / self.seq.ticks(1.)).floor() as usize;
                Some((sample, frame.min(eyes.len() - 1)))
            };
            for e in &self.take.events {
                if e.data.get("cursor").is_some() || streams.is_some_and(|b| sustained::owns(b, &e.data)) {continue}
                let Some((sample, _)) = map(e.tick) else {
                    continue;
                };
                // Normalize a gameplay event's sub-tick offset onto the
                // output sample clock once, including cues on graph buses.
                let delta = e.data.int("offsetSamples", 0)?;
                ensure!(
                    delta < 48000 / world::HZ,
                    "event offsetSamples outside one tick"
                );
                let sample = sample + u64::from(delta);
                if sample >= stop || !distinct.insert((e.id.clone(), sample)) {
                    continue;
                }
                let mut data = e.data.clone();
                if let Some(row) = data.as_object_mut()
                    && let Some(offset) = row.remove("offsetSamples")
                {
                    row.insert("sourceOffsetSamples".into(), offset);
                }
                data["id"] = json!(format!("{}-{}", shot.id, e.id));
                data["tick"] = json!(e.tick);
                data["sample"] = json!(sample);
                events.push(data);
            }
        }
        events.sort_by_key(|e| e["sample"].as_u64());
        // Under graphMix.spatial occlusion, name the positional clips and
        // measure them. Any other bank leaves this input exactly as it was.
        let acoustics = occlusion::measure(self, bank.as_ref(), &mut events, &windows, &eyes)?;
        let mut mix = json!({"op":"mix","events":events,"listeners":listeners,"audio":self.seq.audio,
            "footfalls":{"candidates":0,"scheduled":0},"samples":stop-origin,"offset":origin});
        if let Some((rows, report)) = acoustics {
            mix["acoustics"] = json!(rows);
            mix["occlusion"] = report;
        }
        if !self.take.rooms.is_empty() {
            mix["rooms"] = json!(occlusion::room_rows(self, &windows, &ticks));
        }
        Ok(mix)
    }
}
