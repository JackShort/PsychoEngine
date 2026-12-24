//! Camera volume, finite near plane and sight-line checks. Use authored
//! triangle geometry on request, otherwise preserve bounds-only sampling.
//! Pixel masks remain the test for rendered subject occlusion.
use super::*;
use clock::{Camera, Pose, Subject};
use framing::{Box3, View};
use glam::{DVec3, Vec3};
use std::collections::BTreeSet;
use timeline::Shot;
use world::visual::placement::Anchor;

mod mesh;
mod arm;
pub use arm::camera_arm;

struct Track {
    id: String,
    subject: Subject,
    bounds: Box3,
}
/// Lower and upper corner of a moving box in one tick, not finite while it is hidden.
pub(super) type Extent = [f32; 6];
/// Sample ceiling corresponding to 1 GiB of moving `Extent` bounds.
pub(super) const MAX_MOVING_SAMPLES: usize = (1usize << 30) / std::mem::size_of::<Extent>();
pub(super) struct Moving {
    tracks: Vec<Track>,
}
fn transform(b: Box3, pose: Pose) -> Box3 {
    let half = b.size() * 0.5;
    let e = (pose.q * DVec3::X).abs() * half.x * pose.scale.x.abs()
        + (pose.q * DVec3::Y).abs() * half.y * pose.scale.y.abs()
        + (pose.q * DVec3::Z).abs() * half.z * pose.scale.z.abs();
    let center = pose.transform(b.center());
    Box3 {
        lo: center - e,
        hi: center + e,
    }
}
impl Moving {
    pub fn count(&self) -> usize { self.tracks.len() }
    pub fn new(p: &Project, state: &world::State, ticks: u32, enabled: bool) -> Result<Self> {
        let mut tracks = vec![];
        if !enabled {
            return Ok(Self { tracks });
        }
        let mut add = |id: String, subject: Subject, bounds: Box3| -> Result<()> {
            ensure!(
                (tracks.len() + 1).saturating_mul(ticks as usize + 1) <= MAX_MOVING_SAMPLES,
                "moving clearance checks exceed 1 GiB, use a shorter take"
            );
            tracks.push(Track {
                id,
                subject,
                bounds,
            });
            Ok(())
        };
        for e in &p.scene.entities {
            if e.components.body.as_ref().is_some_and(|b| b.sensor) {
                continue;
            }
            if state.play.is_none() || e.components.prop.is_some() {
                continue;
            }
            if let Some((b, _)) = Box3::entity(e) {
                let subject = Subject::resolve(p, state, &e.id)?;
                if matches!(subject, Subject::Driver(..)) {
                    add(e.id.clone(), subject, b)?;
                }
            }
        }
        Ok(Self { tracks })
    }
    pub fn extents(&self, state: &world::State) -> Vec<Extent> {
        let extent = |t: &Track| {
            let Some(pose) = t.subject.pose(state) else {
                return [f32::NAN; 6];
            };
            let b = transform(t.bounds, pose);
            [
                b.lo.x as f32,
                b.lo.y as f32,
                b.lo.z as f32,
                b.hi.x as f32,
                b.hi.y as f32,
                b.hi.z as f32,
            ]
        };
        self.tracks.iter().map(extent).collect()
    }
}
impl Track {
    /// Where it is a fraction `t` of the way from one extent to the next.
    fn sample(&self, [from, to]: [Extent; 2], t: f64, shot: &Shot, frame: f64) -> Option<Box3> {
        let [x, y, z, r, s, w] = from;
        if !x.is_finite() {
            return None;
        }
        let [a, b, c, d, e, f] = to;
        let mut lo = Vec3::new(x, y, z).as_dvec3();
        let mut hi = Vec3::new(r, s, w).as_dvec3();
        if a.is_finite() {
            lo = lo.lerp(Vec3::new(a, b, c).as_dvec3(), t);
            hi = hi.lerp(Vec3::new(d, e, f).as_dvec3(), t);
        }
        if let Some(layer) = shot.actors.get(&self.id) {
            if layer
                .tracks
                .get("opacity")
                .is_some_and(|v| v.value(frame).x <= 0.)
            {
                return None;
            }
            if let Some(v) = layer.tracks.get("translation") {
                let offset = v.value(frame).truncate() + self.bounds.center() - (lo + hi) * 0.5;
                lo += offset;
                hi += offset;
            }
        }
        Some(Box3 { lo, hi })
    }
}

pub(super) struct Scene {
    boxes: Vec<(String, Box3)>,
    mesh: Option<mesh::Survey>,
    source: &'static str,
}
impl Scene {
    pub fn new(p: &Project, meta: Option<&Path>, enabled: bool, exact: bool) -> Result<Self> {
        let mut boxes = vec![];
        let mut mesh = None;
        if !enabled {
            return Ok(Self {
                boxes,
                mesh,
                source: "disabled",
            });
        }
        let (proxies, source): (Vec<art::scene::BoxProxy>, _) = if exact {
            let file = meta.context("meshClearance requires a sealed build")?;
            let scene:art::scene::Manifest = project::json_file(file)?;
            mesh = Some(mesh::Survey::load(p, file, &scene)?);
            (scene.proxies, "sealed triangle meshes and fallback bounds")
        } else if let Some(file) = meta {
            let v: Value = project::json_file(file)?;
            (
                serde_json::from_value(v["proxies"].clone())?,
                "sealed scenery proxies",
            )
        } else if p.scene.entities.iter().any(|e| e.components.prop.is_some()) {
            let mut temp = p.clone();
            temp.assets.clear();
            for e in &mut temp.scene.entities {
                e.components.visual = None;
                if e.components.prop.as_ref().is_some_and(|v| v.kind == "mesh") {
                    e.components.prop = None;
                }
            }
            let props = art::props::cook(&temp, &Default::default()).map_err(anyhow::Error::msg)?;
            (props.index.proxies, "procedural scenery proxies")
        } else {
            (vec![], "scene components")
        };
        let mut present = BTreeSet::new();
        for proxy in proxies {
            if let Some(e) = (proxy.min[3] as usize)
                .checked_sub(2000)
                .and_then(|id| p.scene.entities.get(id))
            {
                let b = Box3 {
                    lo: Vec3::from_slice(&proxy.min).as_dvec3(),
                    hi: Vec3::from_slice(&proxy.max).as_dvec3(),
                };
                if b.size().min_element() >= 0. {
                    boxes.push((e.id.clone(), b));
                    present.insert(&e.id);
                }
            }
        }
        for e in &p.scene.entities {
            if present.contains(&e.id)
                || e.components.body.as_ref().is_some_and(|b| b.sensor)
                || e.components.collider.as_ref().is_some_and(|v| v.sensor)
            {
                continue;
            }
            if e.components
                .prop
                .as_ref()
                .is_some_and(|p| p.kind == "water")
            {
                continue;
            }
            // Whatever follows a pose is among the moving obstacles.
            if p.game.play.is_some() && Anchor::new(p, e).map_err(anyhow::Error::msg)?.controller.is_some() {
                continue;
            }
            if let Some((bounds, _)) = Box3::entity(e) {
                let pose = Pose::matrix(art::scene::entity_matrix(p, e));
                boxes.push((e.id.clone(), transform(bounds, pose)));
            }
        }
        if let Some(survey) = &mesh {
            boxes.retain(|(id, _)| !survey.covers(id));
        }
        Ok(Self { boxes, mesh, source })
    }
    fn blockers<'a>(
        &'a self,
        take: &'a Take,
        shot: &Shot,
        a: &Camera,
        b: &Camera,
        frame: u32,
    ) -> Result<Vec<(&'a str, Box3, Box3)>> {
        let obstacles = &take.levels.scene(b.tick).obstacles;
        let mut all = Vec::with_capacity(self.boxes.len() + obstacles.tracks.len());
        for (id, bounds) in &self.boxes {
            all.push((id.as_str(), *bounds, *bounds));
        }
        let ([a0, a1], ta) = take.extents(a)?;
        let ([b0, b1], tb) = take.extents(b)?;
        for (i, track) in obstacles.tracks.iter().enumerate() {
            if self.mesh.as_ref().is_some_and(|m|m.covers(&track.id)) { continue; }
            let Some(end) = track.sample([b0[i], b1[i]], tb, shot, frame as f64) else {
                continue;
            };
            let start = track
                .sample(
                    [a0[i], a1[i]],
                    ta,
                    shot,
                    frame.saturating_sub(1).max(shot.range[0]) as f64,
                )
                .unwrap_or(end);
            all.push((track.id.as_str(), start, end));
        }
        Ok(all)
    }
    pub fn measure(
        &self,
        d: &Director,
        shot: &Shot,
        frame: u32,
        prev: Option<&Camera>,
        c: &Camera,
        radius: f64,
    ) -> Result<Test> {
        let start = prev.unwrap_or(c);
        let blockers = self.blockers(d.take, shot, start, c, frame)?;
        let floor = d.take.levels.scene(c.tick).project(d.p).game.terrain();
        let ground = (floor.form != world::Landform::Void).then_some(floor);
        let mut best = Sweep::empty();
        let mut hit = 1.1;
        let mut obstacle = None;
        let mut nearest = None;
        let near = Plane::new(c);
        let mut near_hits = BTreeSet::new();
        let mut measure = |id: &str, s: Sweep| {
            if s.clearance < best.clearance {
                best = s;
                nearest = Some(id.to_owned());
            }
            if s.contact < hit {
                hit = s.contact;
                obstacle = Some(id.to_owned());
            }
        };
        if let Some(ground) = ground {
            measure("@terrain", terrain(start.eye, c.eye, radius, below(ground, start.eye, start.target), ground));
            if near.crosses(below(ground, c.eye, c.target), ground) {
                near_hits.insert("@terrain".to_owned());
            }
        }
        for &(id, a, b) in &blockers {
            measure(id, sweep(start.eye, c.eye, a, b, radius));
            if near.intersects(b) {
                near_hits.insert(id.to_owned());
            }
        }
        if let Some(mesh) = &self.mesh {
            mesh.measure(start.eye,c.eye,&near,radius,&mut measure,&mut near_hits);
        }
        let time = |t: f64| {
            let f = if prev.is_some() {
                frame as f64 - 1. + t
            } else {
                frame as f64
            };
            json!({"frame":f,"seconds":f*d.seq.fps[1]as f64/d.seq.fps[0]as f64})
        };
        let mut result = json!({"volume":"sphere","radiusMeters":radius,"geometry":self.source,
            "staticBounds":self.boxes.len(),"movingBounds":blockers.len()-self.boxes.len(),
            "fromFrame":if prev.is_some(){frame-1}else{frame},"minimumMeters":best.clearance,"nearest":nearest,"minimumAt":nearest.as_ref().map(|_|time(best.t)),
            "collision":obstacle.is_some(),"blocker":obstacle,"contact":obstacle.as_ref().map(|_|time(hit)),
            "nearPlane":{"meters":c.planes.near,"penetrating":!near_hits.is_empty(),"blockers":near_hits}});
        if let Some(mesh) = &self.mesh {
            let source = |id:&str| if id=="@terrain" {"terrain"} else if mesh.covers(id) {"triangles"} else {"bounds"};
            result["mesh"] = mesh.summary().clone();
            result["nearestSource"] = json!(nearest.as_deref().map(source));
            result["blockerSource"] = json!(obstacle.as_deref().map(source));
        }
        Ok(Test { result })
    }
    /// Return the sight line used for obstruction review and, for a directed
    /// depth interval, the corresponding physical line starting at the eye.
    pub fn sight(
        &self,
        d: &Director,
        shot: &Shot,
        frame: u32,
        c: &Camera,
        at: DVec3,
        ignore: &str,
    ) -> Result<(Value, Option<Value>)> {
        let len = c.eye.distance(at);
        if len <= 1e-8 {
            return Ok((json!({"status":"unavailable"}), None));
        }
        let floor = d.take.levels.scene(c.tick).project(d.p).game.terrain();
        let obstacles = self.blockers(d.take, shot, c, c, frame)?;
        let trace = |start: DVec3, skip: f64| {
            // All reported distances retain the eye as their origin. Segment
            // fractions are local to the surviving piece of the ray.
            let distance = |t: f64| skip + (len - skip) * t;
            let mut fraction = 1.;
            let mut blocker = None;
            if floor.form != world::Landform::Void {
                let ground = terrain(start, at, 0., below(floor, start, at), floor);
                if ground.contact < 1. - 1e-6 {
                    fraction = ground.contact;
                    blocker = Some("@terrain");
                }
            }
            for &(id, _, b) in &obstacles {
                if id != ignore
                    && let Some(v) = ray(start, at, b)
                    && v < fraction - 1e-6
                {
                    fraction = v;
                    blocker = Some(id);
                }
            }
            if let Some(mesh) = &self.mesh
                && let Some((id, t)) = mesh.cast(start, at, ignore, fraction - 1e-6)
            {
                return json!({"status":"blocked","blocker":id,"source":"triangles",
                    "distanceMeters":len,"firstHitMeters":distance(t),"firstHit":start.lerp(at,t).to_array()});
            }
            json!({"status":if blocker.is_some(){"blocked"}else{"clear"},"blocker":blocker,
                "distanceMeters":len,"firstHitMeters":blocker.map(|_|distance(fraction))})
        };
        let physical = trace(c.eye, 0.);
        if !c.planes.enabled {
            return Ok((physical, None));
        }
        let z = View::new(c).local(at).z;
        if z < c.planes.near || z > c.planes.far {
            let state = if z < c.planes.near { "beforeNear" } else { "beyondFar" };
            return Ok((json!({"status":state,"distanceMeters":len}), Some(physical)));
        }
        // Plane distances are axial, while trace distances are radial.
        let u = c.planes.near / z;
        let skip = len * u;
        let mut visible = if len - skip <= 1e-8 {
            json!({"status":"clear","blocker":null,"distanceMeters":len,"firstHitMeters":null})
        } else {
            trace(c.eye.lerp(at, u), skip)
        };
        visible["startMeters"] = json!(skip);
        Ok((visible, Some(physical)))
    }
}
pub(super) struct Test {
    pub result: Value,
}

use art::camera::Sweep;
fn ray(a: DVec3, b: DVec3, bounds: Box3) -> Option<f64> {
    let mut lo = 0_f64;
    let mut hi = 1_f64;
    let delta = b - a;
    for i in 0..3 {
        if delta[i].abs() <= 1e-12 {
            if a[i] < bounds.lo[i] || a[i] > bounds.hi[i] {
                return None;
            }
            continue;
        }
        let p = (bounds.lo[i] - a[i]) / delta[i];
        let q = (bounds.hi[i] - a[i]) / delta[i];
        lo = lo.max(p.min(q));
        hi = hi.min(p.max(q));
        if lo > hi {
            return None;
        }
    }
    Some(lo)
}
/// Squared distance to a linearly moving box is piecewise quadratic.
// Split at each face crossing, then minimize exactly in each interval.
// A swept AABB inflated by the radius alone gives false hits at edges.
fn sweep(start: DVec3, end: DVec3, a: Box3, b: Box3, radius: f64) -> Sweep {
    let low = a.lo - start;
    let high = start - a.hi;
    let dlow = (b.lo - end) - low;
    let dhigh = (end - b.hi) - high;
    let mut bounds = [0.; 8];
    bounds[1] = 1.;
    let mut count = 2;
    for (v, dv) in [(low, dlow), (high, dhigh)] {
        for i in 0..3 {
            if dv[i].abs() < 1e-14 {
                continue;
            }
            let t = -v[i] / dv[i];
            if t > 0. && t < 1. {
                bounds[count] = t;
                count += 1;
            }
        }
    }
    bounds[..count].sort_unstable_by(f64::total_cmp);
    let mut result = Sweep::empty();
    for segment in bounds[..count].windows(2) {
        let l = segment[0];
        let r = segment[1];
        let mid = (l + r) * 0.5;
        let mut origin = DVec3::ZERO;
        let mut velocity = DVec3::ZERO;
        for i in 0..3 {
            if low[i] + dlow[i] * mid > 0. {
                origin[i] = low[i];
                velocity[i] = dlow[i];
            } else if high[i] + dhigh[i] * mid > 0. {
                origin[i] = high[i];
                velocity[i] = dhigh[i];
            }
        }
        let speed = velocity.length_squared();
        let t = if speed > 1e-20 {
            -origin.dot(velocity) / speed
        } else {
            l
        };
        let at = t.clamp(l, r);
        let minimum = (origin + velocity * at).length() - radius;
        result.enter(at, minimum);
        if minimum <= 1e-9 {
            let offset = if speed > 1e-20 {
                ((radius * radius - (origin + velocity * t).length_squared()).max(0.) / speed)
                    .sqrt()
            } else {
                0.
            };
            result.contact = result.contact.min((t - offset).clamp(l, r));
        }
    }
    result
}
/// Whether a camera is in a room below a landscape with holes and has not just
/// sunk into its ground.
fn below(terrain: &world::Terrain, eye: DVec3, target: DVec3) -> bool {
    terrain.under_facing(eye.as_vec3(), target.as_vec3())
}
/// Sweep along the ground from above it or from `below` it. In a hole a camera
/// can change from one side to the other.
fn terrain(a: DVec3, b: DVec3, radius: f64, below: bool, terrain: &world::Terrain) -> Sweep {
    // None where the ground is missing.
    let above = |t: f64| {
        let p = a.lerp(b, t);
        let (x, z) = (p.x as f32, p.z as f32);
        (!terrain.hole(x, z)).then(|| p.y - terrain.height(x, z) as f64)
    };
    let steps = (a.distance(b) * 8.).ceil().clamp(1., 4096.) as u32;
    let mut result = Sweep::empty();
    let mut side = Some(if below { -1. } else { 1. });
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let gap = above(t);
        side = gap.map(|y| side.unwrap_or(if y < 0. { -1. } else { 1. }));
        let distance = |t: f64| above(t).map_or(f64::INFINITY, |y| y * side.unwrap_or(1.) - radius);
        let d = gap.map_or(f64::INFINITY, |y| y * side.unwrap_or(1.) - radius);
        if d < 0. && result.contact > 1. && i > 0 {
            let mut left = (i - 1) as f64 / steps as f64;
            let mut right = t;
            for _ in 0..16 {
                let mid = (left + right) * 0.5;
                if distance(mid) <= 0. {
                    right = mid;
                } else {
                    left = mid;
                }
            }
            result.contact = right;
        }
        result.enter(t, d);
    }
    result
}

struct Plane {
    center: DVec3,
    right: DVec3,
    up: DVec3,
}
impl Plane {
    fn new(c: &Camera) -> Self {
        let v = View::new(c);
        let near = c.planes.near;
        let center = v.eye + near * v.forward + v.right * (near * (0.5 - v.center.x) / v.scale.x)
            - v.up * (near * (0.5 - v.center.y) / v.scale.y);
        Self {
            center,
            right: v.right * (0.5 * near / v.scale.x),
            up: v.up * (0.5 * near / v.scale.y),
        }
    }
    fn intersects(&self, b: Box3) -> bool {
        let half = b.size() * 0.5;
        let delta = self.center - b.center();
        let separated = |axis: DVec3| {
            delta.dot(axis).abs()
                > half.dot(axis.abs())
                    + self.right.dot(axis).abs()
                    + self.up.dot(axis).abs()
                    + 1e-11
        };
        if separated(self.right.cross(self.up)) {
            return false;
        }
        for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
            if separated(axis)
                || separated(axis.cross(self.right))
                || separated(axis.cross(self.up))
            {
                return false;
            }
        }
        true
    }
    fn crosses(&self, below: bool, terrain: &world::Terrain) -> bool {
        for x in [-1., 0., 1.] {
            for y in [-1., 0., 1.] {
                let p = self.center + self.right * x + self.up * y;
                let (u, v) = (p.x as f32, p.z as f32);
                let h = terrain.height(u, v) as f64;
                if (if below { p.y >= h } else { p.y <= h }) && !terrain.hole(u, v) {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camera_clearance_respects_flat_ground_and_3d_ceiling_slabs() {
        let ground: world::Terrain =
            serde_json::from_value(json!({"form":"flat","elevation":3})).unwrap();
        // Flat ground keeps cameras clear above y = 3, stops downward sweeps, and flags sunk paths.
        let clear = terrain(DVec3::new(0., 5., 0.), DVec3::new(10., 5., 0.), 0.25, false, &ground);
        assert!(clear.contact > 1. && clear.clearance > 0., "{} {}", clear.contact, clear.clearance);
        let down = terrain(DVec3::new(10., 9., 0.), DVec3::new(10., -1., 0.), 0., false, &ground);
        assert!((down.contact - 0.6).abs() < 0.02, "{}", down.contact);
        assert!(terrain(DVec3::new(10., 2.5, 0.), DVec3::new(11., 2.5, 0.), 0., false, &ground).clearance < 0.);
        let near = |x: f64, y: f64| Plane { center: DVec3::new(x, y, 0.), right: DVec3::X * 0.1, up: DVec3::Y * 0.1 };
        assert!(!near(6., 4.).crosses(false, &ground));
        assert!(near(6., 2.95).crosses(false, &ground));

        // 3D multi-level ceiling slab at y in [2.5, 3.0], x in [4, 20] leaves an opening at x in [-4, 4].
        let ceiling = Box3 { lo: DVec3::new(4., 2.5, -10.), hi: DVec3::new(20., 3.0, 10.) };
        for (a, b) in [
            ([-2., -1., 0.], [2., -1., 0.]),
            ([0., -1., 0.], [0., 6., 0.]),
            ([0., -1., 0.], [10., -1., 0.]),
        ] {
            let s = sweep(a.into(), b.into(), ceiling, ceiling, 0.25);
            assert!(s.contact > 1. && s.clearance > 0., "{a:?} {b:?}: {} {}", s.contact, s.clearance);
        }
        // Solid ceiling slab stops sweeps from both below and above.
        let up = sweep(DVec3::new(10., -1., 0.), DVec3::new(10., 9., 0.), ceiling, ceiling, 0.);
        let down = sweep(DVec3::new(10., 9., 0.), DVec3::new(10., -1., 0.), ceiling, ceiling, 0.);
        assert!((up.contact - 0.35).abs() < 1e-6 && (down.contact - 0.6).abs() < 1e-6, "{} {}", up.contact, down.contact);
    }
    #[test]
    fn sweep_rounds_the_corners() {
        let b = Box3 {
            lo: DVec3::splat(-1.),
            hi: DVec3::ONE,
        };
        let hit = sweep(DVec3::X * -4., DVec3::X * 4., b, b, 0.25);
        assert!((hit.contact - 2.75 / 8.).abs() < 1e-9);
        assert_eq!(hit.clearance, -0.25);
        let miss = sweep(
            DVec3::new(-2., 1.2, 1.2),
            DVec3::new(2., 1.2, 1.2),
            b,
            b,
            0.25,
        );
        assert!(miss.clearance > 0. && miss.contact > 1.);
        let d = Box3 {
            lo: DVec3::new(4., -1., -1.),
            hi: DVec3::new(6., 1., 1.),
        };
        let moving = sweep(DVec3::X * 2., DVec3::X * 2., b, d, 0.1);
        assert!((moving.contact - 0.18).abs() < 1e-9);
    }
}
