use super::*;
use world::{
    Landform, Physics,
    physics::{PhysicsQuery, QueryFilter, QueryIndex},
};

fn one() -> f32 {
    1.
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sound {
    pub category: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub origin: Option<[f32; 3]>,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default)]
    pub range: Option<f32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Heard {
    pub tick: u32,
    pub sequence: u32,
    pub category: String,
    pub source: Option<String>,
    pub generation: Option<u32>,
    pub origin: [f32; 3],
    pub distance: f32,
    pub emitted: f32,
    pub intensity: f32,
    pub attenuation: f32,
    pub obstructed: bool,
    pub blocker: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Near {
    pub id: String,
    pub generation: u32,
    pub position: [f32; 3],
    pub distance: f32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Visible {
    pub id: String,
    pub generation: u32,
    pub position: [f32; 3],
    pub sample: [f32; 3],
    pub distance: f32,
    pub angle: f32,
    pub exposure: f32,
}
/// Probe diagnostics go to inspection. Policy sees only accepted evidence.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Probe {
    pub id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transmittance: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}

struct Line<'a> {
    from: DVec3,
    to: DVec3,
    owner: &'a str,
    other: Option<&'a str>,
    layer: u32,
    mask: u32,
    terrain: bool,
}
impl<'a> Line<'a> {
    fn for_actor(
        p: &Profile,
        owner: &'a str,
        other: Option<&'a str>,
        from: DVec3,
        to: DVec3,
    ) -> Self {
        Self {
            from,
            to,
            owner,
            other,
            layer: p.layer,
            mask: p.mask,
            terrain: p.terrain,
        }
    }
}

/// Minimum active due agents before running parallel perception sweeps.
const NPC_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 12 };

#[cfg(test)]
thread_local! {
    /// Perception observe/emit passes this thread dispatched in parallel.
    pub(crate) static PERCEPTION_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn ray_first_indexed(
    physics: &Physics,
    terrain: &Terrain,
    index: &QueryIndex<'_>,
    mut line: Line<'_>,
) -> Result<Option<String>> {
    if let Some(plane) = physics.config().plane {
        line.from = project_plane(plane, line.from);
        line.to = project_plane(plane, line.to);
    } else if line.terrain && terrain.form != Landform::Void {
        // A grounded point exactly on the surface should not occlude
        // itself. Keep below-grade and genuinely elevated endpoints.
        for point in [&mut line.from, &mut line.to] {
            let h = f64::from(terrain.height(point.x as f32, point.z as f32));
            if (point.y - h).abs() <= 0.002 {
                point.y = h + 0.003;
            }
        }
    }
    let displacement = line.to - line.from;
    let distance = displacement.length();
    if distance < 0.002 {
        return Ok(None);
    }
    let filter = QueryFilter {
        limit: 2,
        ignore: Some(line.owner.into()),
        sensors: false,
        terrain: line.terrain,
        layer: line.layer,
        mask: line.mask,
        hit_regions: false,
    };
    let q = PhysicsQuery::Ray {
        origin: position(line.from),
        direction: position(displacement / distance),
        distance: (distance - 0.001) as f32,
        filter,
    };
    let hits = index.query(terrain, &q)?;
    Ok(hits
        .into_iter()
        .find(|h| line.other != Some(h.id.as_str()))
        .map(|h| h.id))
}

/// Lazily build one collider tree for all querying agents at the same barrier.
struct Rays<'a> {
    physics: &'a Physics,
    terrain: &'a Terrain,
    index: Option<QueryIndex<'a>>,
}
impl<'a> Rays<'a> {
    fn new(s: &Scope<'a>) -> Self {
        Self {
            physics: &s.game.physics,
            terrain: s.terrain,
            index: None,
        }
    }
    fn first(&mut self, line: Line<'_>) -> Result<Option<String>> {
        let index = self.index.get_or_insert_with(|| self.physics.query_index());
        ray_first_indexed(self.physics, self.terrain, index, line)
    }
}
/// Rendering depth never changes a planar line of sight or sound range.
fn projected(scope: &Scope<'_>, v: DVec3) -> DVec3 {
    scope
        .game
        .physics
        .config()
        .plane
        .map_or(v, |plane| project_plane(plane, v))
}
/// Shared occlusion ray test against a lazily-built `QueryIndex`, matching
/// `npc::perception` planar projection and grounded-surface tolerance.
pub(super) fn ray_blocker<'a>(
    physics: &'a Physics,
    terrain: &'a Terrain,
    index: &mut Option<QueryIndex<'a>>,
    mut from: DVec3,
    mut to: DVec3,
    ignore_a: Option<&str>,
    ignore_b: Option<&str>,
    layer: u32,
    mask: u32,
    use_terrain: bool,
) -> Result<Option<String>> {
    if let Some(plane) = physics.config().plane {
        from = project_plane(plane, from);
        to = project_plane(plane, to);
    } else if use_terrain && terrain.form != Landform::Void {
        for point in [&mut from, &mut to] {
            let h = f64::from(terrain.height(point.x as f32, point.z as f32));
            if (point.y - h).abs() <= 0.002 {
                point.y = h + 0.003;
            }
        }
    }
    let displacement = to - from;
    let distance = displacement.length();
    if distance < 0.002 {
        return Ok(None);
    }
    let filter = QueryFilter {
        limit: if ignore_b.is_some() { 2 } else { 1 },
        ignore: ignore_a.map(str::to_owned),
        sensors: false,
        terrain: use_terrain,
        layer,
        mask,
        hit_regions: false,
    };
    let q = PhysicsQuery::Ray {
        origin: position(from),
        direction: position(displacement / distance),
        distance: (distance - 0.001) as f32,
        filter,
    };
    let idx = index.get_or_insert_with(|| physics.query_index());
    let hits = idx.query(terrain, &q)?;
    Ok(hits
        .into_iter()
        .find(|h| ignore_b != Some(h.id.as_str()))
        .map(|h| h.id))
}

/// Evaluate the deterministic NPC gameplay light model (ambient + sun + named
/// static/moving local lights with optional shadow rays) at any world sample point.
pub(super) fn point_exposure<'a>(
    config: Option<&Config>,
    poses: &Map<String, Presentation>,
    live_actor: &dyn Fn(&str) -> bool,
    physics: &'a Physics,
    terrain: &'a Terrain,
    index: &mut Option<QueryIndex<'a>>,
    ignore_owner: Option<&str>,
    sample: DVec3,
    rays_used: &mut usize,
    ray_limit: usize,
) -> Result<(f32, bool)> {
    let Some(config) = config else {
        return Ok((1., false));
    };
    let project = |v: DVec3| {
        physics
            .config()
            .plane
            .map_or(v, |plane| project_plane(plane, v))
    };
    let mut light = f64::from(config.ambient);
    let mut exhausted = false;
    if let Some(sun) = &config.sun {
        if *rays_used >= ray_limit {
            exhausted = true;
        } else {
            let end = sample + vector(sun.direction).normalize() * f64::from(sun.distance);
            *rays_used += 1;
            if ray_blocker(
                physics,
                terrain,
                index,
                sample,
                end,
                ignore_owner,
                None,
                u32::MAX,
                sun.mask,
                true,
            )?
            .is_none()
            {
                light += f64::from(sun.intensity);
            }
        }
    }
    for l in config.lights.values() {
        let (to, gain) = if let Some(name) = &l.source {
            if !live_actor(name) {
                continue;
            }
            let Some(pose) = poses.get(name) else { continue };
            if !pose.visible || pose.emission <= 0. || pose.opacity <= 0. {
                continue;
            }
            (
                local(pose, l.offset),
                f64::from(pose.emission) * f64::from(pose.opacity),
            )
        } else {
            (
                vector(l.origin.ok_or("NPC lamp has no origin")?) + vector(l.offset),
                1.,
            )
        };
        let contribution =
            f64::from(l.intensity) * gain * falloff(project(sample - to).length(), l.radius);
        if contribution <= 0. {
            continue;
        }
        if l.shadows {
            if *rays_used >= ray_limit {
                exhausted = true;
                continue;
            }
            *rays_used += 1;
            if ray_blocker(
                physics,
                terrain,
                index,
                sample,
                to,
                ignore_owner,
                l.source.as_deref(),
                u32::MAX,
                l.mask,
                true,
            )?
            .is_some()
            {
                continue;
            }
        }
        light += contribution;
    }
    Ok((zero(light.clamp(0., 100_000.) as f32), exhausted))
}

fn falloff(distance: f64, radius: f32) -> f64 {
    if radius <= 0. {
        return 0.;
    }
    let level = (1. - distance / f64::from(radius)).max(0.);
    level * level
}

fn exposure_with(
    s: &Scope<'_>,
    id: &str,
    sample: DVec3,
    ray_first: &mut impl FnMut(Line<'_>) -> Result<Option<String>>,
) -> Result<(f32, usize)> {
    let config = &s.plan.config;
    let mut light = f64::from(config.ambient);
    let mut light_rays = 0usize;
    if let Some(sun) = &config.sun {
        let end = sample + vector(sun.direction).normalize() * f64::from(sun.distance);
        light_rays += 1;
        if ray_first(Line {
            from: sample,
            to: end,
            owner: id,
            other: None,
            layer: u32::MAX,
            mask: sun.mask,
            terrain: true,
        })?
        .is_none()
        {
            light += f64::from(sun.intensity)
        }
    }
    for l in config.lights.values() {
        let (to, gain) = if let Some(name) = &l.source {
            let Some(pose) = s.pose(name) else { continue };
            if !pose.visible || pose.emission <= 0. || pose.opacity <= 0. {
                continue;
            }
            (
                local(pose, l.offset),
                f64::from(pose.emission) * f64::from(pose.opacity),
            )
        } else {
            (
                vector(l.origin.ok_or("NPC lamp has no origin")?) + vector(l.offset),
                1.,
            )
        };
        let contribution =
            f64::from(l.intensity) * gain * falloff(projected(s, sample - to).length(), l.radius);
        if contribution <= 0. {
            continue;
        }
        if l.shadows {
            light_rays += 1;
            if ray_first(Line {
                from: sample,
                to,
                owner: id,
                other: l.source.as_deref(),
                layer: u32::MAX,
                mask: l.mask,
                terrain: true,
            })?
            .is_some()
            {
                continue;
            }
        }
        light += contribution;
    }
    let sensitivity = config.targets.get(id).map_or(1., |v| v.exposure);
    let alpha = s.game.poses[id].opacity;
    Ok((
        zero((light * f64::from(sensitivity) * f64::from(alpha)).clamp(0., 100_000.) as f32),
        light_rays,
    ))
}

fn exposure(
    s: &Scope<'_>,
    id: &str,
    sample: DVec3,
    rays: &mut Rays<'_>,
    stats: &mut Stats,
) -> Result<f32> {
    let (level, light_rays) = exposure_with(s, id, sample, &mut |line| rays.first(line))?;
    stats.light_rays += light_rays;
    Ok(level)
}

struct Candidate<'a> {
    id: &'a str,
    generation: u32,
    position: [f32; 3],
    sample: DVec3,
    distance: f64,
    angle: f32,
}

fn trim_sounds(list: &mut Vec<Heard>, capacity: usize, dropped: &mut u32) {
    list.sort_unstable_by(|a, b| {
        b.intensity
            .total_cmp(&a.intensity)
            .then(b.tick.cmp(&a.tick))
            .then(a.sequence.cmp(&b.sequence))
    });
    *dropped += list.len().saturating_sub(capacity) as u32;
    list.truncate(capacity);
}
struct Senses<'a, 'b> {
    scope: &'b Scope<'a>,
    rays: Rays<'a>,
    lights: Map<String, f32>,
    stats: &'b mut Stats,
    tick: u32,
}
impl Senses<'_, '_> {
    fn agent(&mut self, p: &Profile, a: &config::Assignment, state: &mut AgentState) -> Result<()> {
        let scope = self.scope;
        let view = &mut state.view;
        if view.decide {
            view.heard.clear()
        }
        let Some(owner) = scope.pose(&a.id) else {
            view.sense = false;
            view.decide = false;
            view.sense_tick = None;
            view.visible.clear();
            view.proximity.clear();
            view.heard.clear();
            state.probes.clear();
            state.pending.clear();
            return Ok(());
        };
        let due = |interval: u32| (self.tick - 1) % interval == a.phase % interval;
        view.sense = due(p.sense_every);
        view.decide = due(p.decide_every);
        self.stats.scheduled += usize::from(view.decide);
        if !view.sense {
            return Ok(());
        }
        self.stats.sensed += 1;
        view.sense_tick = Some(self.tick);
        self.stats.delivered += state.pending.len();
        view.heard.append(&mut state.pending);
        trim_sounds(&mut view.heard, p.max_signals, &mut state.dropped_sounds);
        view.proximity.clear();
        view.visible.clear();
        state.probes.clear();
        let mut log = |probe: Probe| {
            if state.probes.len() < 64 {
                state.probes.push(probe)
            }
        };
        let eye = projected(scope, local(owner, p.eye));
        let forward = if let Some(plane) = scope.game.physics.config().plane {
            // A default -Z look direction is perpendicular to the side
            // view. Use local +X until the author supplies a planar axis.
            let facing = project_plane(plane, vector(p.forward))
                .try_normalize()
                .unwrap_or(DVec3::X);
            project_plane(plane, rotation(owner) * facing)
                .try_normalize()
                .unwrap_or(DVec3::X)
        } else {
            rotation(owner) * vector(p.forward).normalize()
        };
        let min_cos = DVec2::from_angle(f64::from(p.fov).to_radians() * 0.5).x;
        let mut candidates = vec![];
        for id in a.targets.iter() {
            if id == &a.id {
                continue;
            }
            self.stats.targets += 1;
            let Some(target) = scope.pose(id) else {
                log(Probe {
                    id: id.clone(),
                    status: "inactive".into(),
                    ..Default::default()
                });
                continue;
            };
            let generation = scope.generation(id).ok_or("Inactive observation target")?;
            if p.proximity > 0. {
                let d = projected(
                    scope,
                    vector(target.translation) - vector(owner.translation),
                )
                .length();
                if d <= f64::from(p.proximity) {
                    view.proximity.push(Near {
                        id: id.clone(),
                        generation,
                        position: target.translation,
                        distance: d as f32,
                    })
                }
            }
            if !target.visible || target.opacity <= 0. {
                log(Probe {
                    id: id.clone(),
                    status: "hidden".into(),
                    ..Default::default()
                });
                continue;
            }
            let offset = scope
                .plan
                .config
                .targets
                .get(id)
                .map_or([0.; 3], |t| t.offset);
            let sample = projected(scope, local(target, offset));
            let delta = sample - eye;
            let distance = delta.length();
            if p.range <= 0. || distance > f64::from(p.range) {
                log(Probe {
                    id: id.clone(),
                    status: "range".into(),
                    distance: Some(distance as f32),
                    ..Default::default()
                });
                continue;
            }
            let direction = delta.try_normalize().unwrap_or(forward);
            let cos = direction.dot(forward).clamp(-1., 1.);
            let angle = zero(
                DVec2::new(cos, direction.cross(forward).length())
                    .to_angle()
                    .to_degrees() as f32,
            );
            if p.fov == 0. || cos + 1e-10 < min_cos {
                log(Probe {
                    id: id.clone(),
                    status: "cone".into(),
                    distance: Some(distance as f32),
                    angle: Some(angle),
                    ..Default::default()
                });
                continue;
            }
            candidates.push(Candidate {
                id,
                generation,
                position: target.translation,
                sample,
                distance,
                angle,
            });
        }
        candidates.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(b.id)));
        view.proximity
            .sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(&b.id)));
        view.proximity.truncate(p.max_signals);
        for c in candidates {
            let mut probe = Probe {
                id: c.id.to_owned(),
                distance: Some(c.distance as f32),
                angle: Some(c.angle),
                ..Default::default()
            };
            if view.visible.len() >= p.max_signals {
                probe.status = "capacity".into();
                log(probe);
                continue;
            }
            if p.occlusion {
                self.stats.sight_rays += 1;
                let line = Line::for_actor(p, &a.id, Some(c.id), eye, c.sample);
                if let Some(hit) = self.rays.first(line)? {
                    probe.status = "occluded".into();
                    probe.blocker = Some(hit);
                    log(probe);
                    continue;
                }
            }
            let light = if let Some(&level) = self.lights.get(c.id) {
                level
            } else {
                let level = exposure(scope, c.id, c.sample, &mut self.rays, self.stats)?;
                self.lights.insert(c.id.to_owned(), level);
                level
            };
            let light = if let Some(air) = &scope.plan.sight {
                let weather = scope.game.weather.as_ref().unwrap_or(&scope.plan.weather);
                let transmission =
                    air.visibility_in(position(eye), position(c.sample), self.tick, weather, scope.field);
                probe.transmittance = Some(transmission);
                if transmission < 0.02 {
                    probe.status = "atmosphere".into();
                    log(probe);
                    continue;
                }
                (light + 2.5 * weather.lightning) * transmission
            } else {
                light
            };
            probe.exposure = Some(light);
            if light < p.min_exposure {
                probe.status = "dark".into();
                log(probe);
                continue;
            }
            probe.status = "visible".into();
            log(probe);
            view.visible.push(Visible {
                id: c.id.to_owned(),
                generation: c.generation,
                position: c.position,
                sample: position(c.sample),
                distance: c.distance as f32,
                angle: c.angle,
                exposure: light,
            });
        }
        Ok(())
    }
}

/// Read-only sensing output for one due agent, committed in canonical order.
struct AgentPercept<'a> {
    proximity: Vec<Near>,
    visible: Vec<Visible>,
    probes: Vec<Probe>,
    targets: usize,
    sight_rays: usize,
    /// `(target_id, light_rays)` queried during exposure evaluation, deduplicated
    /// across all agents during the canonical commit phase to match serial `lights`.
    light_queries: Vec<(&'a str, usize)>,
}

fn sense_agent_readonly<'a>(
    scope: &Scope<'a>,
    index: Option<&QueryIndex<'a>>,
    tick: u32,
    p: &Profile,
    a: &'a config::Assignment,
    owner: &Presentation,
    lights_cache: &mut Map<&'a str, (f32, usize)>,
) -> Result<AgentPercept<'a>> {
    let mut proximity = Vec::new();
    let mut visible = Vec::new();
    let mut probes = Vec::new();
    let mut targets = 0usize;
    let mut sight_rays = 0usize;
    let mut light_queries: Vec<(&'a str, usize)> = Vec::new();
    let mut log = |probe: Probe| {
        if probes.len() < 64 {
            probes.push(probe);
        }
    };
    let eye = projected(scope, local(owner, p.eye));
    let forward = if let Some(plane) = scope.game.physics.config().plane {
        let facing = project_plane(plane, vector(p.forward))
            .try_normalize()
            .unwrap_or(DVec3::X);
        project_plane(plane, rotation(owner) * facing)
            .try_normalize()
            .unwrap_or(DVec3::X)
    } else {
        rotation(owner) * vector(p.forward).normalize()
    };
    let min_cos = DVec2::from_angle(f64::from(p.fov).to_radians() * 0.5).x;
    let mut candidates = vec![];
    for id in a.targets.iter() {
        if id == &a.id {
            continue;
        }
        targets += 1;
        let Some(target) = scope.pose(id) else {
            log(Probe {
                id: id.clone(),
                status: "inactive".into(),
                ..Default::default()
            });
            continue;
        };
        let generation = scope.generation(id).ok_or("Inactive observation target")?;
        if p.proximity > 0. {
            let d = projected(
                scope,
                vector(target.translation) - vector(owner.translation),
            )
            .length();
            if d <= f64::from(p.proximity) {
                proximity.push(Near {
                    id: id.clone(),
                    generation,
                    position: target.translation,
                    distance: d as f32,
                });
            }
        }
        if !target.visible || target.opacity <= 0. {
            log(Probe {
                id: id.clone(),
                status: "hidden".into(),
                ..Default::default()
            });
            continue;
        }
        let offset = scope
            .plan
            .config
            .targets
            .get(id)
            .map_or([0.; 3], |t| t.offset);
        let sample = projected(scope, local(target, offset));
        let delta = sample - eye;
        let distance = delta.length();
        if p.range <= 0. || distance > f64::from(p.range) {
            log(Probe {
                id: id.clone(),
                status: "range".into(),
                distance: Some(distance as f32),
                ..Default::default()
            });
            continue;
        }
        let direction = delta.try_normalize().unwrap_or(forward);
        let cos = direction.dot(forward).clamp(-1., 1.);
        let angle = zero(
            DVec2::new(cos, direction.cross(forward).length())
                .to_angle()
                .to_degrees() as f32,
        );
        if p.fov == 0. || cos + 1e-10 < min_cos {
            log(Probe {
                id: id.clone(),
                status: "cone".into(),
                distance: Some(distance as f32),
                angle: Some(angle),
                ..Default::default()
            });
            continue;
        }
        candidates.push(Candidate {
            id: id.as_str(),
            generation,
            position: target.translation,
            sample,
            distance,
            angle,
        });
    }
    candidates.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(b.id)));
    proximity.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(&b.id)));
    proximity.truncate(p.max_signals);
    let mut ray_first = |line: Line<'_>| -> Result<Option<String>> {
        let idx = index.expect("shared query index constructed when occlusion/shadows active");
        ray_first_indexed(&scope.game.physics, scope.terrain, idx, line)
    };
    for c in candidates {
        let mut probe = Probe {
            id: c.id.to_owned(),
            distance: Some(c.distance as f32),
            angle: Some(c.angle),
            ..Default::default()
        };
        if visible.len() >= p.max_signals {
            probe.status = "capacity".into();
            log(probe);
            continue;
        }
        if p.occlusion {
            sight_rays += 1;
            let line = Line::for_actor(p, &a.id, Some(c.id), eye, c.sample);
            if let Some(hit) = ray_first(line)? {
                probe.status = "occluded".into();
                probe.blocker = Some(hit);
                log(probe);
                continue;
            }
        }
        let (light, rays) = if let Some(&cached) = lights_cache.get(c.id) {
            cached
        } else {
            let res = exposure_with(scope, c.id, c.sample, &mut ray_first)?;
            lights_cache.insert(c.id, res);
            res
        };
        light_queries.push((c.id, rays));
        let light = if let Some(air) = &scope.plan.sight {
            let weather = scope.game.weather.as_ref().unwrap_or(&scope.plan.weather);
            let transmission =
                air.visibility_in(position(eye), position(c.sample), tick, weather, scope.field);
            probe.transmittance = Some(transmission);
            if transmission < 0.02 {
                probe.status = "atmosphere".into();
                log(probe);
                continue;
            }
            (light + 2.5 * weather.lightning) * transmission
        } else {
            light
        };
        probe.exposure = Some(light);
        if light < p.min_exposure {
            probe.status = "dark".into();
            log(probe);
            continue;
        }
        probe.status = "visible".into();
        log(probe);
        visible.push(Visible {
            id: c.id.to_owned(),
            generation: c.generation,
            position: c.position,
            sample: position(c.sample),
            distance: c.distance as f32,
            angle: c.angle,
            exposure: light,
        });
    }
    Ok(AgentPercept {
        proximity,
        visible,
        probes,
        targets,
        sight_rays,
        light_queries,
    })
}

impl NpcStorage {
    pub(super) fn observe(&mut self, scope: &Scope<'_>, chunk: usize) -> Result<()> {
        if world::parallel::configured_threads() > 1 {
            let tick = self.tick;
            let mut tasks: Vec<(&Profile, &config::Assignment)> = Vec::new();
            let mut due_jobs: Vec<(usize, &Profile, &config::Assignment, &Presentation)> =
                Vec::new();
            for (name, group) in &scope.plan.groups {
                let profile = &scope.plan.config.profiles[name];
                for batch in group.chunks(chunk) {
                    for assignment in batch {
                        if !self.agents.contains_key(&assignment.id) {
                            continue;
                        }
                        let task_idx = tasks.len();
                        tasks.push((profile, assignment));
                        if let Some(owner) = scope.pose(&assignment.id)
                            && (tick - 1) % profile.sense_every
                                == assignment.phase % profile.sense_every
                        {
                            due_jobs.push((task_idx, profile, assignment, owner));
                        }
                    }
                }
            }
            if due_jobs.len() >= NPC_PARALLEL_THRESHOLD {
                #[cfg(test)]
                PERCEPTION_SPLITS.with(|n| n.set(n.get() + 1));

                let needs_index = scope.plan.config.sun.is_some()
                    || scope.plan.config.lights.values().any(|l| l.shadows)
                    || due_jobs.iter().any(|(_, p, _, _)| p.occlusion);
                let shared_index = needs_index.then(|| scope.game.physics.query_index());
                let index_ref = shared_index.as_ref();

                // Phase A: Read-only parallel sensing across due agents into disjoint slots.
                let percept_results = world::parallel::par_map_chunks(
                    &due_jobs,
                    NPC_PARALLEL_THRESHOLD,
                    2,
                    |_, job_chunk| {
                        let mut local_lights: Map<&str, (f32, usize)> = Map::new();
                        job_chunk
                            .iter()
                            .map(|&(_, profile, assignment, owner)| {
                                sense_agent_readonly(
                                    scope,
                                    index_ref,
                                    tick,
                                    profile,
                                    assignment,
                                    owner,
                                    &mut local_lights,
                                )
                            })
                            .collect()
                    },
                );

                // Phase B: Deterministic canonical-order commit into AgentState and Stats.
                let mut due_cursor = 0usize;
                let mut seen_lights: Set<&str> = Set::new();
                let mut results_iter = percept_results.into_iter();
                for (task_idx, (profile, assignment)) in tasks.into_iter().enumerate() {
                    let state = self
                        .agents
                        .get_mut(&assignment.id)
                        .expect("validated agent in observe");
                    let view = &mut state.view;
                    if view.decide {
                        view.heard.clear();
                    }
                    if scope.pose(&assignment.id).is_none() {
                        view.sense = false;
                        view.decide = false;
                        view.sense_tick = None;
                        view.visible.clear();
                        view.proximity.clear();
                        view.heard.clear();
                        state.probes.clear();
                        state.pending.clear();
                        continue;
                    }
                    let due = |interval: u32| (tick - 1) % interval == assignment.phase % interval;
                    view.sense = due(profile.sense_every);
                    view.decide = due(profile.decide_every);
                    self.stats.scheduled += usize::from(view.decide);
                    if !view.sense {
                        continue;
                    }
                    debug_assert_eq!(due_jobs[due_cursor].0, task_idx);
                    due_cursor += 1;
                    let percept = results_iter
                        .next()
                        .expect("every due agent has a percept slot")?;
                    self.stats.sensed += 1;
                    view.sense_tick = Some(tick);
                    self.stats.delivered += state.pending.len();
                    view.heard.append(&mut state.pending);
                    trim_sounds(&mut view.heard, profile.max_signals, &mut state.dropped_sounds);
                    view.proximity = percept.proximity;
                    view.visible = percept.visible;
                    state.probes = percept.probes;
                    self.stats.targets += percept.targets;
                    self.stats.sight_rays += percept.sight_rays;
                    for (target_id, rays) in percept.light_queries {
                        if seen_lights.insert(target_id) {
                            self.stats.light_rays += rays;
                        }
                    }
                }
                return Ok(());
            }
        }
        let mut pass = Senses {
            scope,
            rays: Rays::new(scope),
            lights: Map::new(),
            stats: &mut self.stats,
            tick: self.tick,
        };
        for (name, group) in &scope.plan.groups {
            let profile = &scope.plan.config.profiles[name];
            for batch in group.chunks(chunk) {
                for assignment in batch {
                    if let Some(state) = self.agents.get_mut(&assignment.id) {
                        pass.agent(profile, assignment, state)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn emit(&mut self, scope: &Scope<'_>, sounds: Vec<Sound>) -> Result<()> {
        if sounds.is_empty() {
            return Ok(());
        }
        self.stats.emitted = sounds.len();
        let mut resolved = Vec::with_capacity(sounds.len());
        for (i, event) in sounds.into_iter().enumerate() {
            if !name(&event.category)
                || !(0.0..=1_000_000.).contains(&event.intensity)
                || event.range.is_some_and(|v| !(0.001..=100_000.).contains(&v))
                || event.origin.is_some_and(|v| !coordinate(v))
            {
                return Err(format!(
                    "npc.sounds[{i}]: invalid category, intensity, range or origin"
                ));
            }
            let handle = event
                .source
                .as_deref()
                .map(|id| scope.handle(id))
                .transpose()?;
            let origin = event
                .origin
                .or_else(|| {
                    event
                        .source
                        .as_deref()
                        .and_then(|id| scope.game.poses.get(id).map(|p| p.translation))
                })
                .ok_or_else(|| format!("npc.sounds[{i}]: supply source or origin"))?
                .map(zero);
            let to = vector(origin);
            resolved.push((i as u32, event, handle, origin, to));
        }

        if self.agents.len() >= NPC_PARALLEL_THRESHOLD
            && world::parallel::configured_threads() > 1
        {
            #[cfg(test)]
            PERCEPTION_SPLITS.with(|n| n.set(n.get() + 1));

            let tick = self.tick;
            let listeners: Vec<(&String, &Profile)> = self
                .agents
                .iter()
                .map(|(id, state)| (id, &scope.plan.config.profiles[&state.view.profile]))
                .collect();
            let needs_index = listeners.iter().any(|(_, p)| p.occlusion);
            let shared_index = needs_index.then(|| scope.game.physics.query_index());
            let index_ref = shared_index.as_ref();

            let per_agent = world::parallel::par_try_map_indexed(
                &listeners,
                NPC_PARALLEL_THRESHOLD,
                |_, &(id, p)| -> Result<(Vec<Heard>, usize)> {
                    let mut out = Vec::new();
                    let mut sound_rays = 0usize;
                    if p.hearing <= 0. {
                        return Ok((out, sound_rays));
                    }
                    let Some(listener) = scope.pose(id) else {
                        return Ok((out, sound_rays));
                    };
                    let from = local(listener, p.eye);
                    for (sequence, event, handle, origin, to) in &resolved {
                        if event.source.as_ref() == Some(id) {
                            continue;
                        }
                        if !p.categories.is_empty() && !p.categories.contains(&event.category) {
                            continue;
                        }
                        let distance = projected(scope, *to - from).length();
                        let mut attenuation =
                            falloff(distance, p.hearing.min(event.range.unwrap_or(p.hearing)));
                        let minimum = f64::from(p.threshold);
                        let emitted = f64::from(event.intensity);
                        if emitted * attenuation < minimum || emitted * attenuation <= 0. {
                            continue;
                        }
                        let mut blocker = None;
                        if p.occlusion {
                            sound_rays += 1;
                            let idx = index_ref
                                .expect("shared query index constructed when sound occlusion active");
                            blocker = ray_first_indexed(
                                &scope.game.physics,
                                scope.terrain,
                                idx,
                                Line::for_actor(p, id, event.source.as_deref(), from, *to),
                            )?;
                            if blocker.is_some() {
                                attenuation *= f64::from(p.obstruction);
                            }
                        }
                        let intensity = emitted * attenuation;
                        if intensity < minimum || intensity <= 0. {
                            continue;
                        }
                        out.push(Heard {
                            tick,
                            sequence: *sequence,
                            category: event.category.clone(),
                            source: event.source.clone(),
                            generation: handle.as_ref().map(|h| h.generation),
                            origin: *origin,
                            distance: distance as f32,
                            emitted: event.intensity,
                            intensity: intensity as f32,
                            attenuation: attenuation as f32,
                            obstructed: blocker.is_some(),
                            blocker,
                        });
                    }
                    Ok((out, sound_rays))
                },
            )?;

            let ids: Vec<(String, usize)> = listeners
                .into_iter()
                .map(|(id, p)| (id.clone(), p.max_signals))
                .collect();
            for ((id, max_signals), (heard_list, sound_rays)) in ids.into_iter().zip(per_agent) {
                self.stats.sound_rays += sound_rays;
                let state = self.agents.get_mut(&id).expect("validated listener");
                for heard in heard_list {
                    state.pending.push(heard);
                    if state.pending.len() > max_signals {
                        trim_sounds(&mut state.pending, max_signals, &mut state.dropped_sounds);
                    }
                }
            }
            return Ok(());
        }

        let mut rays = Rays::new(scope);
        for (sequence, event, handle, origin, to) in resolved {
            for (id, state) in &mut self.agents {
                if event.source.as_ref() == Some(id) {
                    continue;
                }
                let p = &scope.plan.config.profiles[&state.view.profile];
                if p.hearing <= 0.
                    || (!p.categories.is_empty() && !p.categories.contains(&event.category))
                {
                    continue;
                }
                let Some(listener) = scope.pose(id) else {
                    continue;
                };
                let from = local(listener, p.eye);
                let distance = projected(scope, to - from).length();
                let mut attenuation =
                    falloff(distance, p.hearing.min(event.range.unwrap_or(p.hearing)));
                let minimum = f64::from(p.threshold);
                let emitted = f64::from(event.intensity);
                if emitted * attenuation < minimum || emitted * attenuation <= 0. {
                    continue;
                }
                let mut blocker = None;
                if p.occlusion {
                    self.stats.sound_rays += 1;
                    blocker =
                        rays.first(Line::for_actor(p, id, event.source.as_deref(), from, to))?;
                    if blocker.is_some() {
                        attenuation *= f64::from(p.obstruction)
                    }
                }
                let intensity = emitted * attenuation;
                if intensity < minimum || intensity <= 0. {
                    continue;
                }
                state.pending.push(Heard {
                    tick: self.tick,
                    sequence,
                    category: event.category.clone(),
                    source: event.source.clone(),
                    generation: handle.as_ref().map(|h| h.generation),
                    origin,
                    distance: distance as f32,
                    emitted: event.intensity,
                    intensity: intensity as f32,
                    attenuation: attenuation as f32,
                    obstructed: blocker.is_some(),
                    blocker,
                });
                if state.pending.len() > p.max_signals {
                    trim_sounds(&mut state.pending, p.max_signals, &mut state.dropped_sounds)
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod parallel_perception_tests {
    use super::*;
    use serde_json::json;
    use world::{Arcade, Stage, Terrain, fixtures};

    fn build_crowd_npc_scene(agent_count: usize, target_count: usize) -> (Stage, Arcade) {
        crate::register_sim();
        let mut p = fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.terrain = Some(Terrain::default());

        let mut entities = vec![json!({
            "id": "camera",
            "name": "Opening",
            "components": {
                "Transform": {"translation": [0, 8, 16]},
                "Camera": {"target": [0, 0, 0], "fov": 45}
            }
        })];
        let mut targets = Vec::new();
        for t in 0..target_count {
            let id = format!("target_{t:02}");
            let angle = (t as f32) * std::f32::consts::TAU / (target_count as f32);
            let r = 3.0 + (t % 3) as f32 * 1.5;
            entities.push(json!({
                "id": id,
                "name": format!("Target {t}"),
                "components": {
                    "Transform": {"translation": [angle.cos() * r, 1.0, angle.sin() * r]},
                    "Driver": {},
                    "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.3}}
                }
            }));
            targets.push(id);
        }
        for w in 0..8 {
            let angle = (w as f32) * std::f32::consts::TAU / 8.0 + 0.2;
            entities.push(json!({
                "id": format!("wall_{w:02}"),
                "name": format!("Wall {w}"),
                "components": {
                    "Transform": {"translation": [angle.cos() * 5.0, 1.0, angle.sin() * 5.0]},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.4, 1.5, 1.2]}}
                }
            }));
        }
        let mut agents = serde_json::Map::new();
        for a in 0..agent_count {
            let id = format!("npc_{a:03}");
            let angle = (a as f32) * std::f32::consts::TAU / (agent_count as f32);
            let r = 8.0 + (a % 4) as f32 * 1.2;
            // Face roughly toward the origin so targets fall inside FOV.
            let yaw = (-angle.cos()).atan2(-angle.sin());
            let q = glam::Quat::from_rotation_y(yaw).to_array();
            entities.push(json!({
                "id": id,
                "name": format!("Npc {a}"),
                "components": {
                    "Transform": {"translation": [angle.cos() * r, 1.0, angle.sin() * r], "rotation": q},
                    "Driver": {},
                    "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.25}}
                }
            }));
            agents.insert(
                id,
                json!({
                    "profile": "guard",
                    "targets": targets,
                    "team": if a % 2 == 0 { "north" } else { "south" }
                }),
            );
        }
        let npc_cfg = json!({
            "ambient": 0.15,
            "sun": {"direction": [0.4, 1.0, 0.3], "intensity": 0.9, "distance": 30.0},
            "lights": {
                "lamp_a": {"origin": [2.0, 3.0, 2.0], "intensity": 1.2, "radius": 12.0, "shadows": true},
                "lamp_b": {"origin": [-2.0, 3.0, -2.0], "intensity": 1.0, "radius": 12.0, "shadows": true}
            },
            "profiles": {
                "guard": {
                    "forward": [0.0, 0.0, 1.0],
                    "range": 20.0,
                    "fov": 160.0,
                    "hearing": 22.0,
                    "obstruction": 0.35,
                    "proximity": 4.0,
                    "occlusion": true,
                    "minExposure": 0.1
                }
            },
            "agents": agents
        });
        p.game.play = Some(serde_json::from_value(json!({"npc": npc_cfg})).unwrap());
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": entities
        }))
        .unwrap();
        p.validate().unwrap();
        let stage = Stage::from_project(&p);
        let game = Arcade::start(&p, &stage, p.game.play.as_ref().unwrap()).unwrap();
        (stage, game)
    }

    #[test]
    fn perception_splits_and_matches_bit_for_bit_across_thread_counts() {
        let (stage, template) = build_crowd_npc_scene(64, 10);
        let run_with = |threads: usize| {
            world::parallel::with_threads(threads, || {
                let mut g = template.clone();
                let before = PERCEPTION_SPLITS.with(std::cell::Cell::get);
                for tick in 1..=6u32 {
                    g.sense_npc(&stage, tick).unwrap();
                    let sounds: Vec<Sound> = (0..4)
                        .map(|s| Sound {
                            category: "step".into(),
                            source: Some(format!("target_{:02}", (tick as usize + s) % 10)),
                            origin: None,
                            intensity: 0.9,
                            range: Some(18.0),
                        })
                        .collect();
                    let raw_changes = RawChanges(
                        serde_json::to_value(NpcChanges {
                            sounds,
                            ..Default::default()
                        })
                        .unwrap(),
                    );
                    g.commit_npc(&stage, Some(raw_changes)).unwrap();
                }
                let after = PERCEPTION_SPLITS.with(std::cell::Cell::get);
                let world_storage = g.npc.as_ref().unwrap();
                let storage = downcast_storage(world_storage).unwrap();
                let bytes = serde_json::to_vec(world_storage).unwrap();
                let direct_bytes = serde_json::to_vec(storage).unwrap();
                assert_eq!(bytes, direct_bytes, "TypedJson serialization must be bit-identical");
                (bytes, storage.stats.clone(), after - before)
            })
        };

        let (base_bytes, base_stats, splits_1) = run_with(1);
        assert_eq!(splits_1, 0, "1 thread must stay serial");
        assert!(base_stats.sensed == 64);
        assert!(base_stats.sight_rays > 0);
        assert!(base_stats.light_rays > 0);
        assert!(base_stats.sound_rays > 0);

        for threads in [2, 4, 8] {
            let (bytes, stats, splits) = run_with(threads);
            assert!(splits >= 6, "{threads} threads only split {splits} times");
            assert_eq!(stats, base_stats, "NPC stats diverged at {threads} threads");
            assert_eq!(bytes, base_bytes, "NPC state diverged at {threads} threads");
        }
    }
}
