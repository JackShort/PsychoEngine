//! Read the committed rigid body and navigation state. Render coordinates are
//! metres. Body shapes already include any supported authoring scale.
use super::overlay::Sketch;
use super::*;
use world::{Landform, Pos, Shape, Terrain};

const FIXED: u32 = 0x4cefff;
const MOVING: u32 = 0xa5f779;
const SENSOR: u32 = 0xffac48;
const JOINT: u32 = 0xff83cc;

pub(super) fn project(f: &Frame, world: Vec3) -> Value {
    let q = f.clip * world.extend(1.);
    if q.w <= 0. {
        return Value::Null;
    }
    let point = q.truncate() / q.w;
    let screen =
        (point.truncate() * vec2(0.5, -0.5) + Vec2::splat(0.5)) * f.screen.truncate().truncate();
    json!({"pixel":screen.to_array(),"axialMetres":q.w,"deviceDepth":point.z,
        "inside":point.x.abs()<=1.&&point.y.abs()<=1.&&(0.0..=1.).contains(&point.z)})
}
fn circle(sketch: &mut Sketch, center: Vec3, a: Vec3, b: Vec3, color: u32, end: f32) {
    let mut from = center + a;
    for i in 1..=28 {
        let angle = end * i as f32 / 28.;
        let to = center + a * angle.cos() + b * angle.sin();
        sketch.line("colliders", from, to, color, 1.);
        from = to;
    }
}
fn sphere(sketch: &mut Sketch, center: Vec3, x: Vec3, y: Vec3, z: Vec3, color: u32) {
    for (a, b) in [(x, y), (y, z), (z, x)] {
        circle(sketch, center, a, b, color, TAU)
    }
}
fn draw_shape(sketch: &mut Sketch, model: Mat4, shape: &Shape, color: u32) {
    let center = model.w_axis.truncate();
    let axes = |r: f32| [Vec3::X, Vec3::Y, Vec3::Z].map(|u| model.transform_vector3(u * r));
    match shape {
        Shape::Box { half_extents } => {
            let h = Vec3::from_array(*half_extents);
            sketch.cube("colliders", model, -h, h, color);
        }
        Shape::Sphere { radius } => {
            let [x, y, z] = axes(*radius);
            sphere(sketch, center, x, y, z, color)
        }
        Shape::Capsule {
            half_height,
            radius,
        } => {
            let [x, y, z] = axes(*radius);
            let end = model.transform_vector3(Vec3::Y * *half_height);
            for sign in [-1., 1.] {
                let c = center + end * sign;
                circle(sketch, c, x, z, color, TAU);
                for a in [x, z] {
                    circle(sketch, c, a, y * sign, color, PI);
                    sketch.line(
                        "colliders",
                        center + end + a * sign,
                        center - end + a * sign,
                        color,
                        1.,
                    );
                }
            }
        }
        Shape::Cylinder {
            radius,
            half_height,
            center: middle,
            axis,
        }
        | Shape::Cone {
            radius,
            half_height,
            center: middle,
            axis,
        } => {
            let up = Vec3::from_array(*axis).normalize_or(Vec3::Y);
            let (u, v) = up.any_orthonormal_pair();
            let at = |p: Vec3| model.transform_point3(Vec3::from_array(*middle) + p);
            let turn = |d: Vec3| model.transform_vector3(d * *radius);
            let base = at(-up * *half_height);
            let top = at(up * *half_height);
            let cone = matches!(shape, Shape::Cone { .. });
            circle(sketch, base, turn(u), turn(v), color, TAU);
            if !cone {
                circle(sketch, top, turn(u), turn(v), color, TAU);
            }
            for d in [u, v, -u, -v] {
                let end = if cone { top } else { top + turn(d) };
                sketch.line("colliders", base + turn(d), end, color, 1.);
            }
        }
        Shape::Compound {parts} => {
            for part in parts {draw_shape(sketch,model,part,color)}
        }
        Shape::Convex {vertices,triangles} | Shape::Mesh {
            vertices,
            triangles,
        } => {
            for tri in triangles {
                let [a, b, c] =
                    tri.map(|i| model.transform_point3(Vec3::from_array(vertices[i as usize])));
                for (s, t) in [(a, b), (b, c), (c, a)] {
                    sketch.line("colliders", s, t, color, 0.75)
                }
            }
        }
    }
}
fn body_matrix(p: &world::physics::Pose) -> Mat4 {
    Mat4::from_rotation_translation(
        Quat::from_array(p.rotation).normalize(),
        Vec3::from_array(p.translation),
    )
}
pub(super) fn physics(game: &Game, sketch: &mut Sketch) -> Value {
    let wants = sketch.needs("colliders");
    let mut shapes = vec![];
    let mut constraints = vec![];
    let mut total = 0;
    let mut mesh_budget = 262_144usize;
    if let Some(arcade) = game.run.state.play.as_ref() {
        let physics = &arcade.physics;
        for (id, pose) in physics.poses() {
            let Some(body) = physics.body(id) else {
                continue;
            };
            total += 1;
            if !wants {
                continue;
            }
            let m = body_matrix(pose);
            let color = if body.sensor {
                SENSOR
            } else if body.kind == world::BodyKind::Static {
                FIXED
            } else {
                MOVING
            };
            let shape = match &body.shape {
                Shape::Compound {parts} => {
                    let (nv,nt)=body.shape.indexed_counts();
                    json!({"type":"compound","parts":parts.len(),"vertices":nv,"triangles":nt})
                }
                Shape::Convex {vertices,triangles} => json!({"type":"convex","vertices":vertices.len(),"triangles":triangles.len()}),
                Shape::Mesh {
                    vertices,
                    triangles,
                } => json!({"type":"mesh","vertices":vertices.len(),"triangles":triangles.len()}),
                shape => json!(shape),
            };
            let triangles = match &body.shape {
                Shape::Compound {..} => body.shape.indexed_counts().1,
                Shape::Convex {triangles,..} | Shape::Mesh { triangles, .. } => triangles.len(),
                _ => 0,
            };
            let included = pose.enabled && triangles <= mesh_budget;
            if included {
                mesh_budget -= triangles;
                draw_shape(sketch, m, &body.shape, color);
            }
            shapes.push(json!({"id":id,"source":"rigidBody","enabled":pose.enabled,"kind":body.kind,
                "sensor":body.sensor,"shape":shape,"matrix":m.to_cols_array(),"grounded":pose.grounded,
                "support":pose.support,"included":included,"omittedReason":(pose.enabled&&!included).then_some("mesh budget")}));
        }
        if sketch.needs("joints") {
            for c in &physics.config().joints {
                let Some((left, right)) = physics.pose(&c.a).zip(physics.pose(&c.b)) else {
                    continue;
                };
                let a = body_matrix(left).transform_point3(Vec3::from_array(c.anchor_a));
                let b = body_matrix(right).transform_point3(Vec3::from_array(c.anchor_b));
                sketch.line("joints", a, b, JOINT, 1.4);
                sketch.line("joints", a, a, JOINT, 4.);
                sketch.line("joints", b, b, JOINT, 3.);
                constraints.push(json!({"a":c.a,"b":c.b,"kind":c.kind,"anchorA":a.to_array(),"anchorB":b.to_array(),
                    "separationMetres":a.distance(b)}));
            }
        }
    }
    let nav = &game.run.nav;
    for (rows, sensor) in [(&nav.solids, false), (&nav.sensors, true)] {
        total += rows.len();
        if !wants {
            continue;
        }
        for d in rows {
            let [x, z] = d.center.xy();
            let mut p = game.project.game.terrain().position(x, z);
            let radius = d.radius as f32 * 0.01;
            p.y += 0.03;
            let tone = if sensor { SENSOR } else { FIXED };
            circle(sketch, p, Vec3::X * radius, Vec3::Z * radius, tone, TAU);
            shapes.push(
                json!({"id":d.id,"source":"navigationDisc","position":p.to_array(),
                "shape":{"type":"disc","radius":radius},"sensor":sensor,"included":true}),
            );
        }
    }
    json!({"tick":game.tick(),"shapeCount":total,"requested":wants,"colliders":shapes,"constraints":constraints})
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Grid {
    center: Option<[f32; 2]>,
    size: [f32; 2],
    samples: [u32; 2],
    radius: f32,
    path: Option<[[f32; 2]; 2]>,
}
impl Default for Grid {
    fn default() -> Self {
        Self {
            center: None,
            size: [12., 12.],
            samples: [25, 25],
            radius: 0.35,
            path: None,
        }
    }
}
fn nav_point(t: &Terrain, p: Pos) -> Vec3 {
    let [x, z] = p.xy();
    t.position(x, z) + Vec3::Y * 0.04
}
pub(super) fn navigation(
    game: &Game,
    f: &Frame,
    options: &Options,
    sketch: &mut Sketch,
) -> JsResult<Value> {
    if !sketch.needs("navigation") {
        return Ok(Value::Null);
    }
    if options.navigation.get("profile").is_some() {
        use world::navigation::walk::{Mark, Preview};
        let q: Preview = serde_json::from_value(options.navigation.clone()).map_err(err)?;
        let Some(arcade) = game.run.state.play.as_ref() else {
            return Ok(json!({"available":false,"reason":"A navigation profile needs a scripted play host"}));
        };
        let Some(stage) = game.run.nav.stage.as_ref() else {
            return Ok(json!({"available":false,"reason":"No active navigation stage"}));
        };
        let Some(mesh) = stage.walk.as_ref().map_err(err)?.as_ref() else {
            return Ok(json!({"available":false,"reason":"No navigation surfaces on the active level"}));
        };
        // A baked body that moved during the run is repaired in the game's own copy.
        let mesh = arcade.walk_mesh(stage).unwrap_or(&**mesh);
        return mesh.overlay(&stage.terrain, &arcade.physics, &q, |mark, a, b| {
            let (rgb, radius, lift) = match mark {
                Mark::Clear => (0x5de9a4, 1.1, 0.04),
                Mark::Blocked => (0xff5635, 2.8, 0.06),
                Mark::Edge => (0x29c995, 0.91, 0.04),
                Mark::Portal => (0x62dcff, 1.25, 0.05),
                Mark::Link => (0xd79cff, 1.95, 0.07),
                Mark::Closed => (0xff5635, 2.2, 0.07),
                Mark::Path => (0xffd45d, 2.65, 0.09),
            };
            let d = Vec3::Y * lift;
            sketch.line("navigation", Vec3::from_array(a) + d, Vec3::from_array(b) + d, rgb, radius);
        }).map_err(err);
    }
    let g: Grid = if options.navigation.is_null() {
        Grid::default()
    } else {
        serde_json::from_value(options.navigation.clone()).map_err(err)?
    };
    let [w, h] = g.samples;
    let center = g.center.unwrap_or([f.view.x, f.view.z]);
    if !(2..=100).contains(&w)
        || !(2..=100).contains(&h)
        || !(0.0..=5.).contains(&g.radius)
        || g.size.iter().any(|&v| !(0.1..=120.).contains(&v))
        || center.iter().any(|&v| v.abs() > 4096.)
        || g.path.iter().flatten().flatten().any(|&v| v.abs() > 52.)
    {
        return Err(err(
            "navigation needs XZ centre, 2–100 samples per axis, size 0.1–120 m, radius 0–5 m and path endpoints within ±52 m",
        ));
    }
    let nav = &game.run.nav;
    let t = game.project.game.terrain();
    if t.form == Landform::Void {
        return Ok(
            json!({"available":false,"reason":"This scene has no terrain navigation surface"}),
        );
    }
    let clearance = (g.radius * 100.).round() as i32;
    let mut cells = Vec::<(Vec3, Pos, bool)>::new();
    let mut reached = 0;
    let mut blocked = 0;
    let mut outside = 0;
    let mut links = 0;
    for j in 0..h {
        for i in 0..w {
            let p = Pos::metres(
                center[0] + (i as f32 / (w - 1) as f32 - 0.5) * g.size[0],
                center[1] + (j as f32 / (h - 1) as f32 - 0.5) * g.size[1],
            );
            let v = nav_point(t, p);
            let allowed = p.inside() && nav.valid(p, clearance);
            if !p.inside() {
                outside += 1
            } else if allowed {
                reached += 1
            } else {
                blocked += 1
            }
            let color = if !p.inside() {
                0x919caf
            } else if allowed {
                0x5de9a4
            } else {
                0xff5635
            };
            if allowed {
                for skip in [if i > 0 { 1 } else { 0 }, if j > 0 { w } else { 0 }]
                    .into_iter()
                    .filter(|&n| n > 0)
                {
                    let (other, b, ok) = cells[cells.len() - skip as usize];
                    if ok && nav.clear(p, b, clearance) {
                        links += 1;
                        sketch.line("navigation", v, other, 0x29c995, 0.73)
                    }
                }
            }
            sketch.line("navigation", v, v, color, if allowed { 1.4 } else { 2.3 });
            cells.push((v, p, allowed))
        }
    }
    let path = g.path.map(|[a, b]| {
        let from = Pos::metres(a[0], a[1]);
        let to = Pos::metres(b[0], b[1]);
        let points = nav.path(from, to, clearance);
        let mut positions = vec![nav_point(t, from).to_array()];
        if let Some(polyline) = &points {
            for &p in polyline {
                positions.push(nav_point(t, p).to_array())
            }
            for pair in positions.windows(2) {
                sketch.line(
                    "navigation",
                    Vec3::from_array(pair[0]),
                    Vec3::from_array(pair[1]),
                    0xffd45d,
                    2.4,
                )
            }
        }
        json!({"from":a,"to":b,"reachable":points.is_some(),"points":positions})
    });
    Ok(
        json!({"available":true,"source":"Navigation.valid and Navigation.clear","radius":clearance as f32*0.01,
        "samples":g.samples,"center":center,"size":g.size,"walkable":reached,"blocked":blocked,"outside":outside,
        "links":links,"path":path,"walkableRows":cells.chunks(w as usize).map(|row|row.iter()
            .map(|(_,p,v)|if !p.inside(){'-'}else if *v{'1'}else{'0'}).collect::<String>()).collect::<Vec<_>>() }),
    )
}
