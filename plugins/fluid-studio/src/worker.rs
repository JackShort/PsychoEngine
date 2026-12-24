//! `--tool fluid-studio FOLDER` of the authoring player: simulate what the
//! order in the folder asks for, unless it was kept from before, and draw it.
use crate::{
    gpu::{
        Gpu,
        draw::{Lamps, Painter, Scene},
        solver::{Solver, Stop, Take},
    },
    order::{self, Channel, Limited, Moment, ORDER, Order, RUN, Range, Run, Seam, Shot, Word},
    volume::Volume,
};
use std::{
    fs,
    io::Write,
    path::Path,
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
    let order: Order = serde_json::from_slice(&fs::read(folder.join(ORDER)).map_err(text)?).map_err(text)?;
    let frames = order.frames();
    let known = fs::read(order.run.join(RUN)).ok().and_then(|b| serde_json::from_slice::<Run>(&b).ok());
    let run = match known.filter(|r| ready(r, &order, &frames)) {
        Some(run) => run,
        None => simulate(gpu, &order, &frames, say)?,
    };
    let painter = Painter::new(gpu)?;
    let mut tops = vec![0.; order.shots.len()];
    let mut done = 0;
    let range = run.range.unwrap_or(([-0.5, 0., -0.5], [0.5, 1., 0.5]));
    for frame in &frames {
        let shots: Vec<usize> = (0..order.shots.len()).filter(|i| order.shots[*i].frame == *frame).collect();
        if shots.is_empty() || !run.kept.contains(frame) {
            continue;
        }
        let data = fs::read(order.run.join(order::volume(*frame))).map_err(text)?;
        let volume = Volume::read(&data).ok_or("a kept volume cannot be read")?;
        let mut lit: Vec<(Lamps, Scene)> = vec![];
        for i in shots {
            say(&Word::Drawing { done, of: order.shots.len() })?;
            let Shot { camera, channel, .. } = &order.shots[i];
            let lamps = if *channel == Channel::Gas { Lamps::Left(camera.azimuth) } else { Lamps::Stage };
            if !lit.iter().any(|l| l.0 == lamps) {
                lit.push((lamps, painter.scene(&order.doc, &volume, range, lamps)?));
            }
            let Some((_, scene)) = lit.iter().find(|l| l.0 == lamps) else { continue };
            let picture = painter.draw(scene, camera, *channel)?;
            tops[i] = picture.most;
            fs::write(folder.join(Order::picture(i)), &picture.rgba).map_err(text)?;
            done += 1;
        }
    }
    say(&Word::Done { run: Box::new(run), tops })
}
/// Whether a run from before has all frames that it can have.
fn ready(run: &Run, order: &Order, frames: &[u32]) -> bool {
    let end = run.limited.as_ref().map_or(u32::MAX, |l| l.frame);
    frames.iter().filter(|f| **f < end).all(|f| run.kept.contains(f) && order.run.join(order::volume(*f)).is_file())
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
                            Solver::memory(bricks).next_multiple_of(256)
                        ));
                    }
                    run.limited = Some(Limited { frame: frame as u32, bricks, room, needs: Solver::memory(bricks) });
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
