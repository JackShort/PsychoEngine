//! `--tool fluid-studio FOLDER` of the authoring player: simulate what the
//! order in the folder asks for, unless it was kept from before, and draw it.
use crate::{
    gpu::{
        Gpu,
        draw::{Lamps, Painter, Scene},
        solver::{Stop, Take},
    },
    mesh,
    order::{self, Channel, Limited, Moment, ORDER, Order, RUN, Range, Run, Seam, Shot, Word},
    volume::Volume,
};
use half::f16;
use std::{
    fs,
    io::Write,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn run(folder: &Path, card: (wgpu::AdapterInfo, wgpu::Device, wgpu::Queue)) -> Res<()> {
    let done = Gpu::new(card).and_then(|gpu| work(&gpu, folder, &mut say));
    // The engine reads the reason from here. The error itself ends the player.
    done.inspect_err(|reason| {
        let _ = say(&Word::Failed { reason: reason.clone() });
    })
}
fn say(word: &Word) -> Res<()> {
    let mut out = std::io::stdout().lock();
    let line = serde_json::to_string(word).map_err(text)?;
    // A closed pipe is the only way to hear that nobody waits any more.
    writeln!(out, "{line}").and_then(|()| out.flush()).map_err(|e| format!("the engine is gone: {e}"))
}

pub fn work(gpu: &Gpu, folder: &Path, say: &mut dyn FnMut(&Word) -> Res<()>) -> Res<()> {
    let mut order: Order = serde_json::from_slice(&fs::read(folder.join(ORDER)).map_err(text)?).map_err(text)?;
    for (_, m) in order.doc.models_mut() {
        let data = fs::read(order.run.join(mesh::file(&m.file))).map_err(|e| format!("the model `{}` cannot be read: {e}", m.name))?;
        let mesh = mesh::Mesh::read(&data).ok_or_else(|| format!("the model `{}` is broken", m.name))?;
        m.solid = Some(Arc::new(mesh::Solid::new(mesh, m.hollow)));
    }
    let frames = order.frames();
    let known = fs::read(order.run.join(RUN)).ok().and_then(|b| serde_json::from_slice::<Run>(&b).ok());
    let run = match known.filter(|r| ready(r, &order, &frames)) {
        Some(run) => run,
        None => gpu.whole(|| simulate(gpu, &order, &frames, say))?,
    };
    let range = run.range.unwrap_or(([-0.5, 0., -0.5], [0.5, 1., 0.5]));
    let mut easel = Easel { gpu, painter: Painter::new(gpu)?, order: &order, folder, range, tops: vec![0.; order.shots.len()], done: 0 };
    let mut shown: Vec<u32> = order.shots.iter().map(|s| s.frame).filter(|f| *f < end(&run)).collect();
    if let Some(request) = &order.lattice {
        crate::resample::Grid::fit(request.bounds, request.settings)?;
        let bytes = (request.settings.edge as u64).pow(3) * 4 * request.frames.len() as u64;
        if request.frames.is_empty() || request.frames.len() > 512 || bytes > 32 << 20
            || request.frames.iter().any(|&n| n >= end(&run) || n > order.doc.frames()) {
            return Err("invalid volume frame selection".into());
        }
        shown.extend_from_slice(&request.frames);
    }
    shown.sort_unstable();
    shown.dedup();
    if order.passing && shown.iter().any(|f| !run.kept.contains(f)) {
        gpu.whole(|| replay(gpu, &mut easel, &shown, &run, say))?;
    } else {
        for frame in shown.iter().filter(|f| run.kept.contains(f)) {
            let data = fs::read(order.run.join(order::volume(*frame))).map_err(text)?;
            easel.paint(*frame, &Volume::read(&data).ok_or("a kept volume cannot be read")?, say)?;
        }
    }
    let tops = easel.tops;
    say(&Word::Done { run: Box::new(run), tops })
}
/// The first frame that a run does not have.
fn end(run: &Run) -> u32 {
    run.limited.as_ref().map_or(u32::MAX, |l| l.frame)
}
/// Whether a run from before has all frames that it can have.
fn ready(run: &Run, order: &Order, frames: &[u32]) -> bool {
    frames.iter().filter(|f| **f < end(run)).all(|f| run.kept.contains(f) && order.run.join(order::volume(*f)).is_file())
}

fn half_floats(numbers: &[[f32; 4]]) -> Vec<u8> {
    bytemuck::pod_collect_to_vec(&numbers.iter().map(|p| p.map(f16::from_f32)).collect::<Vec<_>>())
}

struct Easel<'a> {
    gpu: &'a Gpu,
    painter: Painter<'a>,
    order: &'a Order,
    folder: &'a Path,
    range: Range,
    tops: Vec<f32>,
    done: usize,
}
impl Easel<'_> {
    /// Every shot of one frame.
    fn paint(&mut self, frame: u32, volume: &Volume, say: &mut dyn FnMut(&Word) -> Res<()>) -> Res<()> {
        if let Some(request) = self.order.lattice.as_ref().filter(|v| v.frames.contains(&frame)) {
            let grid = crate::resample::Grid::fit(request.bounds, request.settings)?;
            grid.capture(volume)?.write(&self.folder.join(order::sample(frame)))?;
        }
        let mut lit: Vec<(Lamps, Scene)> = vec![];
        for (i, Shot { camera, channel, .. }) in self.order.shots.iter().enumerate().filter(|(_, s)| s.frame == frame) {
            say(&Word::Drawing { done: self.done, of: self.order.shots.len() })?;
            if *channel == Channel::Ground {
                let numbers = self.painter.ground(&self.order.doc, volume, camera)?;
                fs::write(self.folder.join(Order::picture(i)), half_floats(&numbers)).map_err(text)?;
                self.done += 1;
                continue;
            }
            let lamps = Lamps::of(*channel, camera);
            if !lit.iter().any(|l| l.0 == lamps) {
                lit.push((lamps, self.gpu.whole(|| self.painter.scene(&self.order.doc, volume, self.range, lamps))?));
            }
            let Some((_, scene)) = lit.iter().find(|l| l.0 == lamps) else { continue };
            let pixels = if channel.film() {
                let numbers = self.gpu.whole(|| self.painter.numbers(scene, camera, *channel))?;
                half_floats(&numbers)
            } else {
                let picture = self.gpu.whole(|| self.painter.draw(scene, camera, *channel))?;
                self.tops[i] = picture.most;
                picture.rgba
            };
            fs::write(self.folder.join(Order::picture(i)), &pixels).map_err(text)?;
            self.done += 1;
        }
        Ok(())
    }
}
/// Simulate once more and draw the frames as they pass.
fn replay(gpu: &Gpu, easel: &mut Easel, shown: &[u32], run: &Run, say: &mut dyn FnMut(&Word) -> Res<()>) -> Res<()> {
    let doc = &easel.order.doc;
    easel.done = 0;
    let clock = Instant::now();
    let mut take = Take::new(gpu, doc)?;
    let last = (end(run) - 1).min(doc.frames());
    let first = -i64::from(doc.warm_frames());
    for frame in first..=i64::from(last) {
        if frame > first {
            take.advance().map_err(|e| match e {
                Stop::Full { .. } => "the memory was full earlier than the first time".to_owned(),
                Stop::Failed(reason) => reason,
            })?;
        }
        say(&Word::Simulating { frame, frames: doc.frames(), bricks: take.solver.bricks() as u32, seconds: clock.elapsed().as_secs_f64() })?;
        let Ok(n) = u32::try_from(frame) else { continue };
        if shown.contains(&n) || n == last {
            let volume = take.solver.volume()?;
            easel.paint(n, &volume, say)?;
            if n == last && run.limited.is_none() && volume.digest() != run.digest {
                return Err("the second simulation came out different from the first, so a film of it would not fit".into());
            }
        }
    }
    Ok(())
}

fn wider(range: &mut Option<Range>, more: Option<Range>) {
    let Some(b) = more else { return };
    *range = Some(range.map_or(b, |a| (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k])))));
}
fn simulate(gpu: &Gpu, order: &Order, frames: &[u32], say: &mut dyn FnMut(&Word) -> Res<()>) -> Res<Run> {
    let doc = &order.doc;
    let end = doc.frames();
    let clock = Instant::now();
    let mut take = Take::new(gpu, doc)?;
    let mut run = Run { card: gpu.name.clone(), backend: gpu.backend.clone(), ..Run::default() };
    fs::create_dir_all(&order.run).map_err(text)?;
    // Without its report nobody takes these files for a finished run.
    let _ = fs::remove_file(order.run.join(RUN));
    let mut said = Instant::now() - Duration::from_secs(9);
    // The first two frames and the last two tell how well a loop closes.
    let mut ends: Vec<Volume> = vec![];
    let first = -i64::from(doc.warm_frames());
    for frame in first..=i64::from(end) {
        // The state before the first step is a frame too, if an empty one.
        if frame > first {
            match take.advance() {
                Ok(()) => {}
                Err(Stop::Full { bricks, room }) => {
                    if frame <= 0 {
                        return Err(format!(
                            "the memory is full before the first picture: {bricks} bricks and room for {room}. Give fluid({{ memory: {} }}) in MiB, larger cells, or a shorter warm",
                            take.solver.memory(bricks).next_multiple_of(256)
                        ));
                    }
                    run.limited = Some(Limited { frame: frame as u32, bricks, room, needs: take.solver.memory(bricks) });
                    break;
                }
                Err(Stop::Failed(reason)) => return Err(reason),
            }
        }
        if said.elapsed() > Duration::from_millis(400) {
            said = Instant::now();
            say(&Word::Simulating { frame, frames: end, bricks: take.solver.bricks() as u32, seconds: clock.elapsed().as_secs_f64() })?;
        }
        let Ok(n) = u32::try_from(frame) else { continue };
        if n < end || doc.repeat.is_none() {
            let moment = Moment { frame: n, ..take.solver.moment() };
            wider(&mut run.range, moment.visible);
            run.moments.push(moment);
        }
        let closes = doc.repeat.is_some() && (n < 2 || n + 2 > end);
        let kept = frames.contains(&n);
        if kept || closes || n == end {
            let volume = take.solver.volume()?;
            run.digest = volume.digest();
            if kept {
                let mut file = std::io::BufWriter::new(fs::File::create(order.run.join(order::volume(n))).map_err(text)?);
                volume.write(&mut file).and_then(|()| file.flush()).map_err(text)?;
                run.kept.push(n);
            }
            if closes {
                ends.push(volume);
            }
        }
    }
    if let [first, second, before, last] = ends.as_slice() {
        run.seam = Some(Seam { seam: last.differs(first), step: (first.differs(second) + before.differs(last)) / 2. });
    }
    run.tally = take.solver.tally.clone();
    // Whole or not at all.
    fs::write(order.run.join(RUN), serde_json::to_vec(&run).map_err(text)?).map_err(text)?;
    Ok(run)
}
