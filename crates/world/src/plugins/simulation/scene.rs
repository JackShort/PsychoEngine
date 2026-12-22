use super::*;
use crate::{
    BodyAction, BodyKind, Shape,
    physics::{ContactPhase, PhysicsQuery, QueryFilter},
};
use contract::Op;
use guest::Call;
use memory::Window;
use wire as w;

fn vec_ok(p: &[f32]) -> Result<()> {
    if p.iter().all(|v| v.abs() <= 100000.) {
        Ok(())
    } else {
        Err("expected finite coordinates within ±100 km".into())
    }
}
fn collision_shape(q: &w::Query, source: Option<&Shape>) -> Result<Shape> {
    let d = q.dimensions;
    match q.shape {
        w::SPHERE => Ok(Shape::Sphere { radius: d[0] }),
        w::CAPSULE => Ok(Shape::Capsule {
            radius: d[0],
            half_height: d[1],
        }),
        w::BOX => Ok(Shape::Box { half_extents: d }),
        w::CYLINDER => Ok(Shape::Cylinder {
            radius: d[0],
            half_height: d[1],
            center: [0.; 3],
            axis: [0., 1., 0.],
        }),
        w::CONE => Ok(Shape::Cone {
            radius: d[0],
            half_height: d[1],
            center: [0.; 3],
            axis: [0., 1., 0.],
        }),
        w::CONVEX => match source {
            Some(shape @ Shape::Convex { .. }) => Ok(shape.clone()),
            _ => Err("convex cast needs Query.ignore set to a component-bound convex body".into()),
        },
        w::COMPOUND => match source {
            Some(shape @ Shape::Compound { .. }) => Ok(shape.clone()),
            _ => Err("compound cast needs Query.ignore set to a component-bound compound body".into()),
        },
        _ => Err("expected a sphere, box, capsule, cylinder, cone, or a bound convex or compound body".into()),
    }
}
fn weather(view: guest::View<'_>, point: [f32; 3]) -> w::Weather {
    let a = view.weather;
    let mut mist = 0.;
    let mut clouds = 0.;
    let mut drift = glam::Vec3::ZERO;
    for v in &view.stage.atmosphere.volumes {
        let density = v.sample(point.into(), view.tick as f32 / crate::HZ as f32, a.wind);
        match v.kind {
            crate::climate::Medium::Mist => mist += density,
            crate::climate::Medium::Cloud => clouds += density,
        }
        drift += glam::Vec3::from(v.velocity) * density;
    }
    let sum = mist + clouds;
    if sum > 0. {
        drift /= sum;
    }
    w::Weather {
        wind: a.wind,
        rain: a.rain,
        snow: a.snow,
        clouds: a.clouds,
        lightning: a.lightning,
        fog: a.fog,
        wetness: a.wetness.unwrap_or(a.rain),
        snow_cover: a.snow_cover.unwrap_or(a.snow),
        sun: a.sun,
        sun_strength: a.sun_strength,
        cloud_density: clouds,
        mist_density: mist,
        volume_velocity: drift.to_array(),
    }
}
impl Call<'_> {
    pub(super) fn scene(
        &mut self,
        op: Op,
        [a, b, c, d, e]: [u32; 5],
        mem: &mut Window<'_>,
    ) -> Result<i32> {
        let p = self.view.physics;
        match op {
            Op::Body => {
                let actor = self.entity(a)?;
                let (Some(body), Some(pose)) = (p.body(actor), p.pose(actor)) else {
                    return Ok(0);
                };
                let mut flags = 0;
                for (test, bit) in [
                    (pose.enabled, w::ENABLED),
                    (body.sensor, w::SENSOR),
                    (pose.sleeping, w::SLEEPING),
                    (pose.grounded, w::GROUNDED),
                    (body.ccd, w::CONTINUOUS),
                ] {
                    if test {
                        flags |= bit
                    }
                }
                let kind = match body.kind {
                    BodyKind::Static => w::STATIC,
                    BodyKind::Kinematic => w::KINEMATIC,
                    BodyKind::Dynamic => w::DYNAMIC,
                };
                let (shape, dimensions, vertices, triangles) = match &body.shape {
                    Shape::Sphere { radius } => (w::SPHERE, [*radius, 0., 0.], 0, 0),
                    Shape::Capsule {
                        radius,
                        half_height,
                    } => (w::CAPSULE, [*radius, *half_height, 0.], 0, 0),
                    Shape::Box { half_extents } => (w::BOX, *half_extents, 0, 0),
                    Shape::Cylinder {
                        radius,
                        half_height,
                        ..
                    } => (w::CYLINDER, [*radius, *half_height, 0.], 0, 0),
                    Shape::Cone {
                        radius,
                        half_height,
                        ..
                    } => (w::CONE, [*radius, *half_height, 0.], 0, 0),
                    Shape::Compound {parts} => {
                        let (nv,nt)=body.shape.indexed_counts();
                        (w::COMPOUND,[parts.len() as f32,0.,0.],nv as u32,nt as u32)
                    }
                    Shape::Convex {vertices,triangles} => (
                        w::CONVEX, [0.; 3], vertices.len() as u32, triangles.len() as u32,
                    ),
                    Shape::Mesh {
                        vertices,
                        triangles,
                    } => (
                        w::MESH,
                        [0.; 3],
                        vertices.len() as u32,
                        triangles.len() as u32,
                    ),
                };
                mem.one(
                    b,
                    w::Body {
                        id: a,
                        kind,
                        flags,
                        layer: body.layer,
                        mask: body.mask,
                        translation: pose.translation,
                        rotation: pose.rotation,
                        velocity: pose.velocity,
                        angular_velocity: pose.angular_velocity,
                        mass: body.mass,
                        inertia: p.axis_inertia(actor).expect("checked body"),
                        gravity_scale: body.gravity_scale,
                        friction: body.friction,
                        restitution: body.restitution,
                        support: pose.support.as_deref().map_or(0, w::key),
                        shape,
                        dimensions,
                        vertices,
                        triangles,
                    },
                )
            }
            Op::Mass | Op::MassFrame => {
                let actor = self.entity(a)?;
                let Some(body) = p.body(actor) else {
                    return Ok(0);
                };
                if op == Op::MassFrame {
                    return mem.one(
                        b,
                        w::MassFrame {
                            mass: body.mass,
                            inertia: p.principal_inertia(actor).expect("checked body"),
                            center_of_mass: body.center_of_mass,
                            flags: if body.inertia.is_none() { w::AUTO_INERTIA } else { 0 },
                            inertia_orientation: p.principal_orientation(actor).expect("checked body"),
                        },
                    );
                }
                mem.one(
                    b,
                    w::MassProperties {
                        mass: body.mass,
                        inertia: p.axis_inertia(actor).expect("checked body"),
                        center_of_mass: body.center_of_mass,
                        flags: if body.inertia.is_none() {
                            w::AUTO_INERTIA
                        } else {
                            0
                        },
                    },
                )
            }
            Op::SetMass | Op::SetMassFrame => {
                self.mutable()?;
                if self.method.is_some() || self.token != w::PRE_PHYSICS {
                    return Err("mass changes require prePhysics".into());
                }
                let id = self.entity(a)?.to_owned();
                if !self.instance.components.contains_key(&id) {
                    return Err(format!("{id}: no component binding for mass change"));
                }
                if !p.body(&id).is_some_and(|x| x.kind == BodyKind::Dynamic)
                    || !p.pose(&id).is_some_and(|q| q.enabled)
                {
                    return Err(format!(
                        "{id}: changing mass requires an enabled dynamic body"
                    ));
                }
                let (data, frame) = if op == Op::SetMassFrame {
                    let value: w::MassFrame = mem.get(b)?;
                    (w::MassProperties {
                        mass: value.mass,
                        inertia: value.inertia,
                        center_of_mass: value.center_of_mass,
                        flags: value.flags,
                    }, Some(value.inertia_orientation))
                } else {
                    (mem.get::<w::MassProperties>(b)?, None)
                };
                if data.flags & !(w::AUTO_INERTIA | w::KEEP_MOMENTUM) != 0
                    || !data.inertia.iter().all(|x| x.is_finite())
                {
                    return Err("invalid mass properties flags or nonfinite inertia".into());
                }
                let auto = data.flags & w::AUTO_INERTIA != 0;
                let change = crate::physics::MassProperties {
                    mass: Some(data.mass),
                    inertia: (!auto).then_some(data.inertia),
                    inertia_orientation: frame.filter(|q| !auto
                        || !matches!(*q, [0., 0., 0., 1.] | [0., 0., 0., -1.])
                            && !(p.body(&id).is_some_and(|b|b.inertia.is_none() && b.shape.solid())
                                && p.principal_orientation(&id)==Some(*q))),
                    center_of_mass: Some(data.center_of_mass),
                    auto_inertia: auto,
                    keep: if data.flags & w::KEEP_MOMENTUM != 0 {
                        crate::physics::Keep::Momentum
                    } else {
                        crate::physics::Keep::Velocity
                    },
                };
                change.validate()?;
                self.effects
                    .actions
                    .push((id, BodyAction::MassProperties(change)));
                Ok(1)
            }
            Op::Bodies => {
                self.visit(p.len())?;
                let ids = p
                    .poses()
                    .filter(|(id, _)| p.body(id).is_some_and(|body| body.layer & d != 0))
                    .skip(c as usize)
                    .take(b as usize)
                    .map(|(id, _)| w::key(id))
                    .collect::<Vec<_>>();
                mem.put(a, &ids)
            }
            Op::Mesh => {
                let id = self.entity(a)?;
                if let Some(body) = p.body(id).filter(|v| matches!(v.shape, Shape::Compound{..})) {
                    let mut vertex=0u32;
                    let mut triangle=0u32;
                    let page=body.shape.indexed_parts();
                    return match b {
                        0=>mem.put(c,&page.flat_map(|(v,_)|v.iter().copied()).skip(e as usize)
                            .take(d as usize).collect::<Vec<_>>()),
                        1=>mem.put(c,&page.flat_map(|(v,t)|{
                            let first=vertex;
                            vertex+=v.len() as u32;
                            t.iter().map(move |tri|tri.map(|i|first+u32::from(i)))
                        }).skip(e as usize).take(d as usize).collect::<Vec<_>>()),
                        2=>mem.put(c,&page.map(|(v,t)|{
                            let row=[vertex,v.len() as u32,triangle,t.len() as u32];
                            vertex+=row[1];
                            triangle+=row[3];
                            row
                        }).skip(e as usize).take(d as usize).collect::<Vec<_>>()),
                        _=>Err("compound mesh kind 0=vertices, 1=triangles or 2=part ranges".into()),
                    }
                }
                if b==2 {return Ok(0)}
                let Some(Shape::Convex {vertices,triangles} | Shape::Mesh {
                    vertices,
                    triangles,
                }) = p.body(id).map(|x| &x.shape)
                else {
                    return Ok(0);
                };
                let start = e as usize;
                let end = start.saturating_add(d as usize);
                match b {
                    0 => mem.put(
                        c,
                        vertices
                            .get(start..end.min(vertices.len()))
                            .unwrap_or_default(),
                    ),
                    1 => {
                        let triples = triangles
                            .get(start..end.min(triangles.len()))
                            .unwrap_or_default()
                            .iter()
                            .map(|tri| tri.map(u32::from))
                            .collect::<Vec<_>>();
                        mem.put(c, &triples)
                    }
                    _ => Err("mesh kind 0=vertices or 1=triangles".into()),
                }
            }
            Op::Contacts => {
                self.visit(p.events().len())?;
                let id = if a != 0 { Some(self.entity(a)?) } else { None };
                let cs = p
                    .events()
                    .iter()
                    .filter(|h| id.is_none_or(|s| h.a == s || h.b == s))
                    .skip(d as usize)
                    .take(c as usize)
                    .map(|h| w::Contact {
                        a: w::key(&h.a),
                        b: w::key(&h.b),
                        phase: match h.phase {
                            ContactPhase::Begin => w::BEGIN,
                            ContactPhase::Stay => w::STAY,
                            ContactPhase::End => w::END,
                        },
                        sensor: u32::from(h.sensor),
                        point: h.point,
                        normal: h.normal,
                        impulse: h.impulse,
                        penetration: h.penetration,
                    })
                    .collect::<Vec<_>>();
                mem.put(b, &cs)
            }
            Op::Apply => {
                self.mutable()?;
                let id = self.entity(a)?.to_owned();
                if self.method.is_some() || self.token == w::ANIMATION {
                    return Err("actuation requires a physics hook".into());
                }
                if !self.instance.components.contains_key(&id) {
                    return Err(format!("{id}: no component binding for actuation"));
                }
                if !p.body(&id).is_some_and(|x| x.kind == BodyKind::Dynamic)
                    || !p.pose(&id).is_some_and(|q| q.enabled)
                {
                    return Err(format!("{id}: actuating requires an enabled dynamic body"));
                }
                let w::Action { vector: v, point } = mem.get(c)?;
                let action = match b {
                    w::IMPULSE => BodyAction::Impulse(v),
                    w::IMPULSE_AT => BodyAction::ImpulseAt { impulse: v, point },
                    w::ANGULAR_IMPULSE => BodyAction::AngularImpulse(v),
                    _ if self.token != w::PRE_PHYSICS => {
                        return Err("continuous forces require prePhysics".into());
                    }
                    w::TORQUE => BodyAction::Torque(v),
                    w::FORCE => BodyAction::Force(v),
                    w::FORCE_AT => BodyAction::ForceAt { force: v, point },
                    _ => return Err("unknown force/impulse action".into()),
                };
                self.effects.actions.push((id, action));
                Ok(1)
            }
            Op::Surface | Op::Weather => {
                if c > 16384 - self.effects.cost.samples {
                    return Err("extension sample budget exceeded".into());
                }
                self.effects.cost.samples += c;
                if op == Op::Surface {
                    let coords = mem.take::<[f32; 2]>(a, c as usize)?;
                    let terrain = &self.view.stage.terrain;
                    let mut out = Vec::with_capacity(coords.len());
                    for [x, z] in coords {
                        vec_ok(&[x, z])?;
                        out.push(w::Surface {
                            ground: u32::from(terrain.has_ground()),
                            height: terrain.height(x, z),
                            normal: terrain.normal(x, z).to_array(),
                        });
                    }
                    mem.put(b, &out)
                } else {
                    let coords = mem.take::<[f32; 3]>(a, c as usize)?;
                    let mut out = Vec::with_capacity(coords.len());
                    for point in coords {
                        vec_ok(&point)?;
                        out.push(weather(self.view, point));
                    }
                    mem.put(b, &out)
                }
            }
            Op::Cast => {
                if self.effects.cost.queries >= 128 || self.effects.cost.candidates >= 131072 {
                    return Err("extension scene query budget exceeded".into());
                }
                if !(1..=128).contains(&c) {
                    return Err("cast capacity must be 1–128".into());
                }
                self.effects.cost.queries += 1;
                let q = mem.get::<w::Query>(a)?;
                let filter = QueryFilter {
                    layer: q.layer,
                    mask: q.mask,
                    ignore: if q.ignore == 0 {
                        None
                    } else {
                        Some(self.entity(q.ignore)?.into())
                    },
                    terrain: q.flags & w::QUERY_TERRAIN != 0,
                    sensors: q.flags & w::QUERY_SENSORS != 0,
                    limit: c as usize,
                    hit_regions: false,
                };
                // This shape is the caller's own body at a proposed transform.
                // It stays excluded from the results as usual. No guest memory
                // is interpreted as topology and no wire layout changes.
                let source = if matches!(q.shape,w::CONVEX | w::COMPOUND) && q.kind != w::RAY {
                    filter.ignore.as_deref()
                        .filter(|id| self.instance.components.contains_key(*id))
                        .and_then(|id| p.body(id))
                        .map(|body| &body.shape)
                } else { None };
                let query = match q.kind {
                    w::RAY => PhysicsQuery::Ray {
                        origin: q.position,
                        direction: q.displacement,
                        distance: glam::Vec3::from(q.displacement).length(),
                        filter,
                    },
                    w::OVERLAP => PhysicsQuery::Overlap {
                        translation: q.position,
                        rotation: q.rotation,
                        shape: collision_shape(&q, source)?,
                        filter,
                    },
                    w::SWEEP => PhysicsQuery::Sweep {
                        translation: q.position,
                        rotation: q.rotation,
                        shape: collision_shape(&q, source)?,
                        displacement: q.displacement,
                        filter,
                    },
                    _ => return Err("unknown scene cast kind".into()),
                };
                let raw = self.cache.cast(p, &self.view.stage.terrain, &query)?;
                self.effects.cost.candidates = self.cache.stats().candidates as u32;
                let hits = raw
                    .into_iter()
                    .map(|h| w::Hit {
                        id: w::key(&h.id),
                        sensor: u32::from(h.sensor),
                        point: h.point,
                        normal: h.normal,
                        distance: h.distance,
                        fraction: h.fraction,
                        penetration: h.penetration,
                    })
                    .collect::<Vec<_>>();
                mem.put(b, &hits)
            }
            _ => Err("unknown scene operation".into()),
        }
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    #[test]
    fn cylinder_and_cone_codes_build_upright_solids() {
        let query = |shape| w::Query {
            kind: w::OVERLAP,
            shape,
            dimensions: [0.4, 0.9, 0.],
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            displacement: [0.; 3],
            layer: 1,
            mask: u32::MAX,
            ignore: 0,
            flags: 0,
        };
        let upright = |radius, half_height| (radius, half_height, [0.; 3], [0., 1., 0.]);
        match collision_shape(&query(w::CYLINDER), None).unwrap() {
            Shape::Cylinder { radius, half_height, center, axis } => {
                assert_eq!((radius, half_height, center, axis), upright(0.4, 0.9))
            }
            other => panic!("{other:?}"),
        }
        match collision_shape(&query(w::CONE), None).unwrap() {
            Shape::Cone { radius, half_height, center, axis } => {
                assert_eq!((radius, half_height, center, axis), upright(0.4, 0.9))
            }
            other => panic!("{other:?}"),
        }
        assert!(collision_shape(&query(9), None).unwrap_err().contains("cylinder, cone"));
    }
}
