//! Fixed-rate position-based cloth cooking in socket-local metres.
//! Distances have separate compliance for warp/weft, shear and bend.
//! Keeping a multiplier for each constraint makes compliance depend on the
//! fixed substep, not the order or number of solver sweeps.
use super::*;
use art::TAU;

pub(super) struct Solution {
    pub base: Vec<Vec3>,
    pub phases: Vec<Vec<Vec3>>,
    pub quality: Value,
}

struct Link {
    a: usize,
    b: usize,
    length: f32,
    axial: bool,
    alpha: f32,
    lambda: f32,
}
impl Link {
    fn solve(&mut self, p: &mut [Vec3], pins: usize) {
        let delta = p[self.b] - p[self.a];
        let d = delta.length();
        if d < 1e-9 {
            return;
        }
        let free = self.a >= pins;
        let correction = (self.length - d - self.alpha * self.lambda)
            / (self.alpha + if free { 2. } else { 1. });
        self.lambda += correction;
        let pull = delta * (correction / d);
        if free {
            p[self.a] -= pull;
        }
        p[self.b] += pull;
    }
}
struct Capsule {
    origin: Vec3,
    axis: Vec3,
    factor: Vec3,
    radius: f32,
}
impl Capsule {
    fn offset(&self, p: Vec3) -> Vec3 {
        let delta = p - self.origin;
        delta - self.axis * delta.dot(self.factor).clamp(0., 1.)
    }
    fn project(&self, p: &mut Vec3) -> bool {
        self.pad(p, 0.)
    }
    fn pad(&self, p: &mut Vec3, margin: f32) -> bool {
        let radius = self.radius + margin;
        let d = self.offset(*p);
        if d.length_squared() >= radius * radius {
            return false;
        }
        *p += d.normalize_or(Vec3::NEG_Z) * radius - d;
        true
    }
}

#[derive(Default)]
struct Quality {
    pin_error: f32,
    stretch: f32,
    compression: f32,
    gap: f32,
    displacement: f32,
}
impl Quality {
    fn sample(
        &mut self,
        current: &[Vec3],
        base: &[Vec3],
        edges: &[Link],
        bounds: &[Capsule],
        pins: usize,
    ) -> Result<()> {
        for (i, &p) in current.iter().enumerate() {
            ensure!(
                p.is_finite() && p.abs().max_element() < 64.,
                "unbounded drape. Reduce motion or panel size"
            );
            let distance = p.distance(base[i]);
            if i < pins {
                self.pin_error = self.pin_error.max(distance);
            }
            self.displacement = self.displacement.max(distance);
            for c in bounds {
                self.gap = self.gap.max(c.radius - c.offset(p).length());
            }
        }
        for link in edges.iter().filter(|e| e.axial) {
            let ratio = current[link.a].distance(current[link.b]) / link.length;
            self.stretch = self.stretch.max(ratio - 1.);
            self.compression = self.compression.max(1. - ratio);
        }
        Ok(())
    }
}

fn geometry(
    panel: &Drape,
    shape: Pattern,
    dt: f32,
) -> Result<(Vec<Vec3>, Vec<Link>, Vec<Capsule>)> {
    let [cols, rows] = panel.segments;
    let w = cols + 1;
    let mut p = vec![];
    let mut links = vec![];
    let (bias, bend) = match panel.fabric {
        Fabric::Silk => (0.00014, 0.008),
        Fabric::Linen => (0.00007, 0.003),
        Fabric::Wool => (0.00012, 0.0014),
        Fabric::Leather => (0.00003, 0.00037),
    };
    let compliance = [0.000001, bias, bend].map(|x| x / (dt * dt));
    for y in 0..=rows {
        for x in 0..=cols {
            let index = p.len();
            let point = shape.point(x as f32 / cols as f32, y as f32 / rows as f32);
            p.push(point);
            if y == 0 {
                continue;
            }
            let mut add = |a: usize, f: usize| {
                let length = point.distance(p[a]);
                links.push(Link {
                    a,
                    b: index,
                    length,
                    axial: f == 0,
                    alpha: compliance[f],
                    lambda: 0.,
                });
            };
            add(index - w, 0);
            if x > 0 {
                add(index - 1, 0);
                add(index - w - 1, 1);
            }
            if x < cols {
                add(index - w + 1, 1);
            }
            if x >= 2 {
                add(index - 2, 2);
            }
            if y >= 2 {
                add(index - 2 * w, 2);
            }
        }
    }
    let mut bounds = vec![];
    for s in &panel.supports {
        let origin = Vec3::from_array(s.a);
        let axis = Vec3::from_array(s.b) - origin;
        let c = Capsule {
            origin,
            axis,
            factor: axis / axis.length_squared().max(1e-12),
            radius: s.radius,
        };
        ensure!(
            !p[..w]
                .iter()
                .any(|p| c.offset(*p).length() < s.radius - 1e-6),
            "fixed top edge intersects a support. Move the capsule or collar"
        );
        bounds.push(c);
    }
    Ok((p, links, bounds))
}

const SWEEPS: usize = 6;
const FINISH: usize = 32;

/// The low iteration count is enough to advance inertia but leaves strain
/// at the pinned end of long panels. Project the sparse controls against
/// the original measure before interpolation. The cubic basis is convex,
/// so an upper edge-length bound on all controls also holds between them.
fn straighten(p: &mut [Vec3], pins: usize, links: &[Link], bounds: &[Capsule]) {
    for pass in 0..FINISH {
        for index in 0..links.len() {
            let link = &links[if pass % 2 == 0 {
                index
            } else {
                links.len() - 1 - index
            }];
            let shear = (link.b - link.a).abs_diff(pins) == 1;
            if !link.axial && !shear {
                continue;
            }
            let d = p[link.b] - p[link.a];
            let length = d.length();
            if length < 1e-8 {
                continue;
            }
            let limit = if link.axial { 0.004 } else { 0.092 };
            let desired = length.clamp((1. - limit) * link.length, (1. + limit) * link.length);
            let free = link.a >= pins;
            let correction = d * ((length - desired) / length * if free { 0.63 } else { 1. });
            if free {
                p[link.a] += correction;
            }
            p[link.b] -= correction;
        }
        for bound in bounds {
            for point in &mut p[pins..] {
                bound.pad(point, 0.002f32.min(bound.radius * 0.03));
            }
        }
    }
}
fn relax(p: &mut [Vec3], pins: usize, links: &mut [Link], bounds: &[Capsule]) -> usize {
    for link in links.iter_mut() {
        link.lambda = 0.;
    }
    let mut contacts = 0;
    for _ in 0..SWEEPS / 2 {
        for link in links.iter_mut() {
            link.solve(p, pins);
        }
        for link in links.iter_mut().rev() {
            link.solve(p, pins);
        }
        for capsule in bounds {
            for point in &mut p[pins..] {
                if capsule.project(point) {
                    contacts += 1;
                }
            }
        }
    }
    contacts
}

/// Sample the actual convex cubic envelope at quarter intervals, not just
/// the extrema of its control cage. A segment between two non-penetrating
/// shapes can still pass through the inside of a curved support.
fn evaluate(
    q: &mut Quality,
    phases: &[Vec<Vec3>],
    base: &[Vec3],
    links: &[Link],
    bounds: &[Capsule],
    pins: usize,
) -> Result<()> {
    let n = phases.len();
    let mut sample = base.to_vec();
    for i in 0..n {
        let [a, b, c, d] = [(i + n - 1) % n, i, (i + 1) % n, (i + 2) % n].map(|j| &phases[j]);
        for sub in 0..4 {
            let t = sub as f32 * 0.25;
            let u = 1. - t;
            let k = [
                u * u * u,
                4. - 6. * t * t + 3. * t * t * t,
                4. - 6. * u * u + 3. * u * u * u,
                t * t * t,
            ]
            .map(|v| v / 6.);
            for (j, p) in sample.iter_mut().enumerate() {
                *p = a[j] * k[0] + b[j] * k[1] + c[j] * k[2] + d[j] * k[3];
            }
            q.sample(&sample, base, links, bounds, pins)?;
        }
    }
    Ok(())
}

pub(super) fn solve(panel: &Drape, shape: Pattern) -> Result<Solution> {
    let [cols, rows] = panel.segments;
    let pins = cols + 1;
    let (samples, steps, dt) = panel.motion.as_ref().map_or((0, 0, 1. / 90.), |m| {
        let steps = (90. * m.seconds / m.samples as f32).ceil() as usize;
        (m.samples, steps, m.seconds / (steps * m.samples) as f32)
    });
    let (mut base, mut links, bounds) = geometry(panel, shape, dt)?;
    let mut contacts = 0;
    if !bounds.is_empty() {
        for _ in 0..8 {
            contacts += relax(&mut base, pins, &mut links, &bounds);
        }
    }
    let mut q = Quality::default();
    q.sample(&base, &base, &links, &bounds, pins)?;
    ensure!(
        q.gap < 0.0001 && q.stretch < 0.35,
        "panel cannot settle on the supplied supports. Move a support or reduce its radius"
    );
    let steps_per_cycle = samples * steps;
    let total = steps_per_cycle * 3;
    let mut phases = Vec::with_capacity(samples);
    if let Some(motion) = &panel.motion {
        let work =
            (total * SWEEPS + samples * FINISH) * (links.len() + bounds.len() * base.len() / 2);
        ensure!(
            work <= 55_000_000,
            "reduce panel segments, motion duration or supports to stay below 55 million solver operations"
        );
        let mut p = base.clone();
        let mut prev = p.clone();
        // Long-range attachment constraints keep the end rows from
        // accumulating the residual warp strain of every row above them.
        // Include the matching column as well as both ends of the seam.
        let anchors = base
            .iter()
            .enumerate()
            .map(|(i, q)| {
                [0, i % pins, pins - 1].map(|x| {
                    let anchor = base[x];
                    (anchor, anchor.distance(*q) * 1.003)
                })
            })
            .collect::<Vec<_>>();
        let (damping, recovery) = match panel.fabric {
            Fabric::Silk => (4.3, 9.),
            Fabric::Linen => (4.8, 12.),
            Fabric::Wool => (5.3, 18.),
            Fabric::Leather => (6.2, 35.),
        };
        let drag = (-damping * dt).exp();
        let wind = Vec3::from_array(motion.wind);
        let gust = Vec3::from_array(motion.gust);
        let gravity = Vec3::NEG_Y * motion.gravity;
        let modes = (0..p.len())
            .map(|i| {
                let u = (i % pins) as f32 / cols as f32;
                let v = (i / pins) as f32 / rows as f32;
                let (a, b) = (u * 0.87 - v * 1.49).sin_cos();
                let (c, d) = (u * 4.13 + v * 2.81).sin_cos();
                [a, b, c, d]
            })
            .collect::<Vec<_>>();
        // Two settling cycles followed by one capture. All time and phase
        // inputs are derived from integers, including the shared endpoint.
        for tick in 0..total {
            let phase = TAU * ((tick % steps_per_cycle) as f32 / steps_per_cycle as f32);
            let (s, c) = phase.sin_cos();
            let (h, k) = (phase * 2.).sin_cos();
            if tick >= total - steps_per_cycle && tick % steps == 0 {
                let mut captured = p.clone();
                straighten(&mut captured, pins, &links, &bounds);
                phases.push(captured);
            }
            for i in pins..p.len() {
                let [a, b, m, n] = modes[i];
                let wave = 0.78 * (s * b + c * a) + 0.37 * (h * n + k * m);
                let force = gravity + wind + gust * wave + (base[i] - p[i]) * recovery;
                let old = p[i];
                p[i] += drag * (old - prev[i]) + dt * dt * force;
                prev[i] = old;
            }
            for i in pins..p.len() {
                for &(pin, length) in &anchors[i] {
                    p[i] = pin + (p[i] - pin).clamp_length_max(length);
                }
            }
            // Bending lengths alone allow each crease to flip sign.
            // A weak rest direction across the weave preserves the side
            // of each pleat and leaves the warp free to swing downstream.
            for i in pins..p.len() {
                if i % pins == 0 {
                    continue;
                }
                let fix = (p[i - 1] - p[i] - base[i - 1] + base[i]) * 0.183;
                p[i] += fix;
                p[i - 1] -= fix;
            }
            contacts += relax(&mut p, pins, &mut links, &bounds);
        }
        evaluate(&mut q, &phases, &base, &links, &bounds, pins)?;
        ensure!(
            q.stretch < 0.20,
            "drape stretches by {:.1}%. Reduce acceleration, supports or segment count",
            q.stretch * 100.
        );
    }
    let quality = json!({"secondsPerStep":if total==0{0.}else{dt},"steps":total,"distanceConstraints":links.len(),
        "constraintSweeps":SWEEPS,"controlSweeps":FINISH,"pinned":pins,"contactProjections":contacts,"solvedPhaseChecks":4*samples,
        "peakStretch":q.stretch,"peakCompression":q.compression,"peakPinError":q.pin_error,
        "peakSupportPenetration":q.gap,"peakDisplacement":q.displacement});
    Ok(Solution {
        base,
        phases,
        quality,
    })
}
