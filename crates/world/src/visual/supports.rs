//! Pin animation contacts to an individual collider, preserving both a local
//! anchor and the support transform. Physics has already stepped this tick.
use super::*;
use crate::physics::{PhysicsQuery, QueryFilter, QueryIndex};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plant {
    pub foot: Foot,
    pub contact: bool,
    pub since: u32,
    pub weight: f32,
    pub support: String,
    pub origin: [f32; 3],
    pub rotation: [f32; 4],
    pub local: [f32; 3],
    pub normal: [f32; 3],
    pub raw: [f32; 3],
    pub raw_drift: f32,
    pub anchor: [f32; 3],
    pub target: [f32; 3],
    pub bend: [f32; 3],
    /// Share of the animated elbow or knee direction that replaces `bend`,
    /// already mixed over the clips that are blending.
    #[serde(default, skip_serializing_if = "crate::visual::zero")]
    pub follow_joint: f32,
    /// Tick of the first contact, if the pin was renewed after it. The weight
    /// keeps rising from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<Settle>,
}
/// What is left of the way from an old anchor and normal to renewed ones, in
/// the support's frame. `normal` is the one to reach.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settle {
    pub offset: [f32; 3],
    pub normal: [f32; 3],
}
impl Plant {
    /// Where the foot is held now, which trails `local` while it settles.
    fn held(&self) -> Vec3 {
        let local = Vec3::from_array(self.local);
        self.settle
            .as_ref()
            .map_or(local, |v| local + Vec3::from_array(v.offset))
    }
    pub fn to_local(&self, world: Vec3) -> Vec3 {
        Quat::from_array(self.rotation).conjugate() * (world - Vec3::from_array(self.origin))
    }
    // Reproject the same support-local anchor during interpolation and
    // toe-off, even once the animation's contact interval has ended.
    pub(super) fn carry(&mut self, origin: Vec3, support: Quat, scale: f32) {
        let normal =
            support * (Quat::from_array(self.rotation).conjugate() * Vec3::from_array(self.normal));
        let anchor = origin + support * self.held();
        self.origin = origin.to_array();
        self.normal = normal.normalize_or(Vec3::Y).to_array();
        self.anchor = anchor.to_array();
        self.target =
            (anchor + Vec3::from_array(self.normal) * self.foot.height * scale).to_array();
        self.rotation = support.to_array();
    }
}

/// Part of a renewed pin's offset left after each tick, half of it after two.
const SETTLE: f32 = std::f32::consts::FRAC_1_SQRT_2;

struct Surface {
    id: String,
    point: Vec3,
    normal: Vec3,
    origin: Vec3,
    rotation: Quat,
}
impl Surface {
    fn local(&self, p: Vec3) -> Vec3 {
        self.rotation.conjugate() * (p - self.origin)
    }
    fn world(&self, p: Vec3) -> Vec3 {
        self.origin + self.rotation * p
    }
}
struct SupportScan<'a> {
    actor: &'a str,
    terrain: &'a crate::Terrain,
    physics: &'a crate::Physics,
    index: &'a QueryIndex<'a>,
}
impl SupportScan<'_> {
    fn cast(&self, sole: Vec3, q: &LocomotionRequest) -> Result<Option<Surface>> {
        let hits = self.index.query(
            self.terrain,
            &PhysicsQuery::Ray {
                origin: (sole + Vec3::Y * q.step_height).to_array(),
                direction: Vec3::NEG_Y.to_array(),
                distance: 2. * q.step_height,
                filter: QueryFilter {
                    ignore: Some(self.actor.into()),
                    limit: 8,
                    ..Default::default()
                },
            },
        )?;
        let Some(hit) = hits
            .iter()
            .find(|h| !h.sensor && h.normal[1] >= Vec2::from_angle(q.slope_limit).x)
        else {
            return Ok(None);
        };
        let (origin, rotation) =
            self.physics
                .pose(&hit.id)
                .map_or((Vec3::ZERO, Quat::IDENTITY), |p| {
                    (
                        Vec3::from_array(p.translation),
                        Quat::from_array(p.rotation).normalize(),
                    )
                });
        Ok(Some(Surface {
            id: hit.id.clone(),
            point: hit.point.into(),
            normal: hit.normal.into(),
            origin,
            rotation,
        }))
    }
}

impl Locomotion {
    pub(crate) fn interpolate(&mut self, previous: &Self, t: f32) {
        let xyz =
            |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array();
        self.scale = previous.scale + (self.scale - previous.scale) * t;
        for p in &mut self.feet {
            let Some(old) = previous.feet.iter().find(|a| {
                a.foot.node == p.foot.node
                    && a.support == p.support
                    && (a.since == p.since || p.landed.is_some())
            }) else {
                p.weight *= t;
                continue;
            };
            p.raw = xyz(old.raw, p.raw);
            let origin = Vec3::from_array(xyz(old.origin, p.origin));
            p.bend = Vec3::from_array(xyz(old.bend, p.bend))
                .normalize_or(Vec3::Z)
                .to_array();
            p.follow_joint = old.follow_joint + (p.follow_joint - old.follow_joint) * t;
            let support = Quat::from_array(old.rotation)
                .slerp(Quat::from_array(p.rotation), t)
                .normalize();
            let held = old.held().lerp(p.held(), t);
            if let Some(v) = &mut p.settle {
                v.offset = (held - Vec3::from_array(p.local)).to_array();
                let [from, to] = [(old.rotation, old.normal), (p.rotation, p.normal)]
                    .map(|(q, n)| Quat::from_array(q).conjugate() * Vec3::from_array(n));
                p.normal = (Quat::from_array(p.rotation) * from.lerp(to, t)).to_array();
            }
            // A point on a turning deck follows an arc. Interpolating the
            // two world endpoints would slide it through the chord instead.
            p.carry(origin, support, self.scale);
            p.weight = old.weight + (p.weight - old.weight) * t;
        }
    }
}

struct Instance<'a> {
    pose: &'a mut Presentation,
    physics: Option<&'a crate::Physics>,
    world: Mat4,
    speed: f32,
    velocity: Vec3,
    tick: u32,
    preview: bool,
}
impl MotionIndex {
    /// Stateless native pose inspection. Uses a flat support at a caller's
    /// height with full contact weight. Sequential play uses the scene casts.
    pub fn preview(
        &self,
        pose: &mut Presentation,
        world: Mat4,
        speed: f32,
        floor: f32,
    ) -> Result<()> {
        if !floor.is_finite() || floor.abs() > 10000. {
            return Err("invalid preview floor".into());
        }
        self.step(
            Instance {
                pose,
                physics: None,
                world,
                speed,
                velocity: Vec3::ZERO,
                tick: 0,
                preview: true,
            },
            |sole, q| {
                Ok(((sole.y - floor).abs() <= q.step_height).then(|| Surface {
                    id: "@preview".into(),
                    point: Vec3::new(sole.x, floor, sole.z),
                    normal: Vec3::Y,
                    origin: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                }))
            },
        )
    }

    fn step(
        &self,
        instance: Instance<'_>,
        mut cast: impl FnMut(Vec3, &LocomotionRequest) -> Result<Option<Surface>>,
    ) -> Result<()> {
        let Instance {
            pose,
            physics,
            world,
            speed,
            velocity,
            tick,
            preview,
        } = instance;
        let Some(anim) = pose.animation.as_mut() else {
            return Ok(());
        };
        let Some(gait) = anim.locomotion.as_mut() else {
            return Ok(());
        };
        if !(0.01..=32.).contains(&speed) || !world.is_finite() || world.determinant().abs() < 1e-14
        {
            return Err(
                "motion matching needs a positive model speed and nonsingular scale".into(),
            );
        }
        let q = &gait.request;
        let desired = q.velocity.map_or(velocity, Vec3::from_array);
        let old = Vec3::from_array(gait.velocity);
        let inverse = world.inverse();
        let model_xz = |v: [f32; 2]| inverse.transform_vector3(Vec3::new(v[0], 0., v[1])).xz();
        let mut local = q.clone();
        local.velocity = Some(inverse.transform_vector3(desired).to_array());
        local.facing = q
            .facing
            .map(|v| model_xz(v).normalize_or(Vec2::Y).to_array());
        local.path = q.path.map(|p| p.map(|v| model_xz(v).to_array()));
        local.normal = q
            .normal
            .or_else(|| gait.feet.iter().find(|p| p.contact).map(|p| p.normal))
            .map(|n| {
                world
                    .transpose()
                    .transform_vector3(n.into())
                    .normalize_or(Vec3::Y)
                    .to_array()
            })
            .filter(|n| n[1] > 0.001);
        let moving = |v: Vec3| inverse.transform_vector3(v).xz().length() > 0.08;
        let changed = gait.decision.as_ref().is_none_or(|prior| {
            prior.mode != q.mode
                || Some(&prior.clip) != pose.clip.as_ref()
                || q.action.as_ref().is_some_and(|s| s != &prior.clip)
                || prior.kind == Gait::Action && q.action.is_none() && q.mode != SearchMode::Manual
        });
        if changed || moving(desired) != moving(old) || tick.saturating_sub(gait.tick) >= q.interval
        {
            let selected = self.select(
                &local,
                pose.clip.as_deref(),
                pose.seconds * speed,
                anim.rate * speed,
            )?;
            let clip = &self.clips[&selected.clip];
            if selected.jump {
                let previous_looping = gait.previous_looping;
                gait.previous_looping = pose
                    .clip
                    .as_ref()
                    .and_then(|c| self.clips.get(c))
                    .map_or(gait.looping, |c| c.looping);
                let next_rate = if q.mode != SearchMode::Manual {
                    (selected.rate / speed).clamp(0., 32.)
                } else {
                    anim.rate
                };
                if q.transition_mode == TransitionMode::Inertialize
                    && q.fade > 0.
                    && !preview
                    && pose.clip.is_some()
                {
                    let serial = anim
                        .inertialize
                        .as_deref()
                        .map_or(1, |i| i.serial.wrapping_add(1));
                    let from = vec![CutSample {
                        clip: pose.clip.clone(),
                        seconds: pose.seconds,
                        rate: anim.rate,
                        looping: gait.previous_looping,
                        weight: 1.,
                        scaled: true,
                    }];
                    let to = vec![CutSample {
                        clip: Some(selected.clip.clone()),
                        seconds: selected.seconds / speed,
                        rate: next_rate,
                        looping: clip.looping,
                        weight: 1.,
                        scaled: true,
                    }];
                    let prior = anim.inertialize.take();
                    anim.inertialize = Some(Inertialize::chain(prior, serial, q.fade, from, to));
                    anim.transition = None;
                    anim.history.clear();
                } else {
                    let next =
                        (q.fade > 0. && !preview && pose.clip.is_some()).then(|| Transition {
                            clip: pose.clip.clone(),
                            seconds: pose.seconds,
                            rate: anim.rate,
                            elapsed: 0.,
                            duration: q.fade,
                        });
                    anim.history.replace(&mut anim.transition, next, Some(previous_looping));
                    anim.inertialize = None;
                }
                pose.clip = Some(selected.clip.clone());
                pose.seconds = selected.seconds / speed;
                gait.jumped = true;
            }
            gait.looping = clip.looping;
            if q.mode != SearchMode::Manual {
                anim.rate = (selected.rate / speed).clamp(0., 32.);
            }
            gait.tick = tick;
            gait.decision = Some(selected);
        }
        gait.velocity = desired.to_array();
        gait.pelvis.clone_from(&self.rig.pelvis);
        gait.forward = world
            .transform_vector3(Vec3::Z)
            .normalize_or(Vec3::Z)
            .to_array();
        gait.scale = world.transform_vector3(Vec3::Y).length();
        let clip = pose
            .clip
            .as_ref()
            .and_then(|s| self.clips.get(s))
            .ok_or("no selected motion clip")?;
        let previous = anim.transition.as_ref().and_then(|t| {
            Some((
                self.clips.get(t.clip.as_ref()?)?,
                t.seconds * speed,
                t.weight(),
            ))
        });
        let mut feet = Vec::with_capacity(self.rig.feet.len());
        for (i, foot) in self.rig.feet.iter().enumerate() {
            let old = gait.feet.iter().find(|p| p.foot.node == foot.node);
            let (mut point, mut contact) = clip.sole(i, pose.seconds * speed);
            if let Some((prior, time, w)) = previous {
                let (start, was) = anim.history.carry(prior.sole(i, time), |source| {
                    let from = &source.clip;
                    Some(self.clips.get(from.clip.as_ref()?)?.sole(i, from.seconds * speed))
                }, |(a, left), (b, right), t| (a.lerp(b, t), if t < 0.5 { left } else { right }));
                point = start.lerp(point, w);
                if w < 0.5 {
                    contact = was
                }
            }
            // The same weights as the pose, so no joint jumps with the clip.
            let share = |name: &Option<String>| Some(self.clips.get(name.as_ref()?)?.follow_joint(i));
            let mut follow_joint = clip.follow_joint(i);
            if let Some(cut) = anim.inertialize.as_deref() {
                follow_joint = cut.carry(follow_joint, &|s| share(&s.clip));
            } else if let Some(t) = anim.transition.as_ref() {
                let from = anim.history.carry(share(&t.clip).unwrap_or(follow_joint), |s| share(&s.clip.clip),
                    |a, b, w| a + (b - a) * w);
                follow_joint = from + (follow_joint - from) * t.weight();
            }
            let sole = world.transform_point3(point);
            let surface = if contact && q.grounded {
                cast(sole, q)?
            } else {
                None
            };
            if let Some(s) = surface {
                let same = old.filter(|p| p.contact && p.support == s.id);
                let apart = same.map_or(Vec3::ZERO, |p| sole - s.world(p.local.into()));
                let continuing = same.filter(|_| {
                    apart.length() <= q.max_pin
                        && q.max_slide.is_none_or(|v| apart.xz().length() <= v)
                });
                // Past the limit the pin moves under the sole. The foot keeps
                // its weight and slides there, unless the actor was moved away.
                let renewed = same.filter(|_| {
                    continuing.is_none() && apart.length() <= q.max_pin + q.step_height
                });
                let raw = s.local(sole);
                let since = continuing.map_or(tick, |p| p.since);
                let local = continuing.map_or_else(|| s.local(s.point), |p| p.local.into());
                let mut anchor = continuing.map_or(s.point, |_| s.world(local));
                let mut normal = s.normal;
                let mut settle = None;
                if let Some(p) = continuing.or(renewed) {
                    let held =
                        Quat::from_array(p.rotation).conjugate() * Vec3::from_array(p.normal);
                    let goal = match &p.settle {
                        _ if renewed.is_some() => s.rotation.conjugate() * s.normal,
                        Some(v) => v.normal.into(),
                        None => held,
                    };
                    normal = (s.rotation * goal).normalize_or(Vec3::Y);
                    if renewed.is_some() || p.settle.is_some() {
                        // While the animated foot slides on, the held one
                        // trails it by no more than twice the limits.
                        let mut offset = s.rotation * (p.held() - local);
                        if let Some(v) = q.max_slide {
                            let flat = offset.xz().clamp_length_max(2. * v);
                            offset = Vec3::new(flat.x, offset.y, flat.y);
                        }
                        let offset = offset.clamp_length_max(2. * q.max_pin) * SETTLE;
                        let eased = goal.lerp(held, SETTLE).normalize_or(goal);
                        if offset.length() > 1e-4 || eased.distance(goal) > 1e-3 {
                            anchor += offset;
                            normal = (s.rotation * eased).normalize_or(Vec3::Y);
                            settle = Some(Settle {
                                offset: (s.rotation.conjugate() * offset).to_array(),
                                normal: goal.to_array(),
                            });
                        }
                    }
                }
                let landed = continuing
                    .or(renewed)
                    .map_or(tick, |p| p.landed.unwrap_or(p.since));
                let w = if preview {
                    1.
                } else {
                    ((tick.saturating_sub(landed) + 1) as f32 / 3.).min(1.)
                };
                feet.push(Plant {
                    foot: foot.clone(),
                    contact: true,
                    since,
                    weight: q.plant * w,
                    origin: s.origin.to_array(),
                    rotation: s.rotation.to_array(),
                    local: local.to_array(),
                    normal: normal.to_array(),
                    raw: raw.to_array(),
                    support: s.id,
                    raw_drift: continuing.map_or(0., |p| raw.distance(p.raw.into())),
                    anchor: anchor.to_array(),
                    target: (anchor + normal * foot.height * gait.scale).to_array(),
                    bend: world
                        .transform_vector3(foot.forward.into())
                        .normalize_or(Vec3::Z)
                        .to_array(),
                    follow_joint,
                    landed: (landed != since).then_some(landed),
                    settle,
                })
            } else if let Some(p) = old.filter(|p| p.weight > 0.001 && q.grounded) {
                let mut p = p.clone();
                p.contact = false;
                p.follow_joint = follow_joint;
                p.weight = (p.weight - 1. / 4.).clamp(0., q.plant);
                if let Some(physics) = physics.filter(|_| p.support != crate::physics::GROUND_ID) {
                    let Some(body) = physics.pose(&p.support).filter(|b| b.enabled) else {
                        continue;
                    };
                    p.carry(
                        body.translation.into(),
                        Quat::from_array(body.rotation).normalize(),
                        gait.scale,
                    );
                }
                p.raw = p.to_local(sole).to_array();
                p.raw_drift = 0.;
                feet.push(p)
            }
        }
        gait.feet = feet;
        Ok(())
    }
}

impl Timelines {
    pub(crate) fn require_locomotion(&self, id: &str) -> Result<()> {
        let binding = self
            .actors
            .get(id)
            .ok_or_else(|| format!("actor {id} needs an indexed root visual"))?;
        if !self.indexes.contains_key(&binding.asset) {
            return Err(format!("model {} needs settings.locomotion", binding.asset));
        }
        Ok(())
    }
    pub(crate) fn locomote(
        &self,
        game: &mut crate::Arcade,
        terrain: &crate::Terrain,
        tick: u32,
        locks: &crate::Locks,
    ) -> Result<()> {
        self.drive_graphs(game, tick, locks)?;
        if self.indexes.is_empty() {
            return Ok(());
        }
        let scans = std::cell::OnceCell::new();
        let physics = &game.physics;
        for (id, pose) in &mut game.poses {
            let Some(request) = pose.animation.as_ref().and_then(|a| a.locomotion.as_ref()) else {
                continue;
            };
            if locks.actors.contains(id) {
                continue;
            }
            let binding = self
                .actors
                .get(id)
                .ok_or_else(|| format!("actor {id} needs an indexed root visual"))?;
            let index = self
                .indexes
                .get(&binding.asset)
                .ok_or_else(|| format!("model {} needs settings.locomotion", binding.asset))?;
            let scan = SupportScan {
                actor: id,
                terrain,
                physics,
                index: scans.get_or_init(|| physics.query_index()),
            };
            let position = Vec3::from_array(pose.translation);
            let previous = game
                .previous
                .get(id)
                .map_or(position, |p| p.translation.into());
            let world = Mat4::from_scale_rotation_translation(
                pose.scale.into(),
                Quat::from_array(pose.rotation).normalize(),
                position,
            ) * Mat4::from_scale_rotation_translation(
                binding.scale,
                binding.rotation,
                binding.offset,
            );
            // Infer actual support-relative velocity when the controller did
            // not supply a desired one. Track rotation as well as translation.
            let support = physics
                .pose(id)
                .and_then(|p| p.support.as_deref())
                .or_else(|| {
                    request
                        .feet
                        .iter()
                        .find(|p| p.contact)
                        .map(|p| p.support.as_str())
                });
            // A driver has no rigid-body contact manifold. Both soles can
            // leave the floor during a run, although the controller still
            // travels in the platform frame. Verify the surface under the
            // fitted model origin during that gap before deriving velocity.
            let below = if support.is_none()
                && request.request.grounded
                && request.request.velocity.is_none()
            {
                scan.cast(world.transform_point3(Vec3::ZERO), &request.request)?
            } else {
                None
            };
            let support = support.or_else(|| below.as_ref().map(|p| p.id.as_str()));
            let carried = support
                .and_then(|s| {
                    let body = physics.pose(s)?;
                    if let Some(old) = game.previous.get(s) {
                        let local = Quat::from_array(old.rotation).conjugate()
                            * (previous - Vec3::from_array(old.translation));
                        Some(
                            Vec3::from_array(body.translation)
                                + Quat::from_array(body.rotation) * local,
                        )
                    } else {
                        let offset = previous - Vec3::from_array(body.translation);
                        Some(
                            previous
                                + (Vec3::from_array(body.velocity)
                                    + Vec3::from_array(body.angular_velocity).cross(offset))
                                    / crate::HZ as f32,
                        )
                    }
                })
                .unwrap_or(previous);
            let velocity = (position - carried) * crate::HZ as f32;
            index
                .step(
                    Instance {
                        pose,
                        physics: Some(physics),
                        world,
                        speed: binding.speed,
                        velocity,
                        tick,
                        preview: false,
                    },
                    |p, q| scan.cast(p, q),
                )
                .map_err(|e| format!("actors.{id}.animation.locomotion: {e}"))?;
        }
        Ok(())
    }
}
