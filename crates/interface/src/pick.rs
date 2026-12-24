//! Resolve input against the previous presented camera or an explicit 3D WebXR
//! aim/hand/gaze ray. The resulting ground point is an optional observation.
//! A game may ask physics for a closer hit.
use super::*;
use crate::{
    input::RoutePoint,
    panel::{DIEGETIC_ID, RaySurfaceHit},
    tree::{RayHit, Tree},
};
use glam::{Mat4, Vec2, Vec3, Vec4};

/// Unproject CSS viewport coordinates into a WebGPU ray. Supports both
/// forward-Z (near=0, far=1) and Reverse-Z (near=1, far=0) projections.
pub fn ray(matrix: [f32; 16], size: [f32; 2], point: [f32; 2]) -> Option<(Vec3, Vec3)> {
    let x = 2. * point[0] / size[0] - 1.;
    let y = 1. - 2. * point[1] / size[1];
    let inv = Mat4::from_cols_array(&matrix).inverse();
    let h0 = inv * Vec4::new(x, y, 0., 1.);
    let h1 = inv * Vec4::new(x, y, 1., 1.);
    let near_z = if h1.w.abs() > h0.w.abs() { 1. } else { 0. };
    let start = inv.project_point3(Vec3::new(x, y, near_z));
    // A midpoint also works with infinite projection far planes.
    let direction = (inv.project_point3(Vec3::new(x, y, 0.5)) - start).try_normalize()?;
    (start.is_finite() && direction.is_finite()).then_some((start, direction))
}

const MAX_RAYMARCH_DISTANCE: f32 = 100_000.;
const NEAR_RAYMARCH_DISTANCE: f32 = 2000.;

fn ground(terrain: &world::Terrain, a: Vec3, dir: Vec3) -> Option<Vec3> {
    if terrain.form == world::Landform::Void {
        return None;
    }
    let point = |t: f32| a + dir * t;
    let height = |d| {
        let p = point(d);
        p.y - terrain.height(p.x, p.z)
    };
    let mut last = 0.;
    let mut h = height(last);
    if h <= 0. {
        return None;
    }
    for _ in 0..768 {
        let step = if last <= NEAR_RAYMARCH_DISTANCE {
            (h * 0.33).clamp(0.16, 32.)
        } else {
            (h * 0.33).clamp((last * 0.01).max(4.), (last * 0.05).max(32.))
        };
        let next = (last + step).min(MAX_RAYMARCH_DISTANCE);
        h = height(next);
        if h <= 0. {
            let mut hi = next;
            for _ in 0..16 {
                let mid = (last + hi) * 0.5;
                if height(mid) > 0. {
                    last = mid
                } else {
                    hi = mid
                }
            }
            let p = point(hi);
            return (!terrain.hole(p.x, p.z)).then_some(p);
        }
        if next >= MAX_RAYMARCH_DISTANCE {
            break;
        }
        last = next
    }
    None
}

/// Resolved 3D ray hit against either a 3D UI panel (world surface or curved/planar
/// diegetic headset panel) or a `world={[x,y,z]}` billboard quad.
#[derive(Clone, Debug)]
pub enum RayTarget {
    Panel(RaySurfaceHit),
    WorldNode {
        root_id: String,
        distance: f32,
        point: Vec3,
        uv: Vec2,
        local: Vec2,
        depth_test: bool,
    },
}

impl RayTarget {
    pub fn distance(&self) -> f32 {
        match self {
            Self::Panel(h) => h.distance,
            Self::WorldNode { distance, .. } => *distance,
        }
    }
    pub fn point(&self) -> Vec3 {
        match self {
            Self::Panel(h) => h.point,
            Self::WorldNode { point, .. } => *point,
        }
    }
    pub fn surface_id(&self) -> &str {
        match self {
            Self::Panel(h) => &h.id,
            Self::WorldNode { root_id, .. } => root_id,
        }
    }
}

/// Result of casting a 3D pointer ray against the UI tree and optional scene geometry.
#[derive(Clone, Debug)]
pub enum RayPickOutcome {
    Hit(RayTarget),
    Obstructed { surface: String, blocker: Value },
    Miss,
}

fn check_obstruction(
    origin: Vec3,
    dir: Vec3,
    distance: f32,
    terrain_hit: Option<Vec3>,
    terrain: &world::Terrain,
    physics: Option<&world::Physics>,
    mask: u32,
    ignore: &Option<String>,
) -> Result<Option<Value>> {
    let mut nearest = distance;
    let mut obstruction = None;
    if let Some(p) = terrain_hit.filter(|p| origin.distance(*p) + 0.001 < nearest) {
        nearest = origin.distance(p);
        obstruction = Some(json!({"kind":"terrain","point":p.to_array(),"distance":nearest}));
    }
    if let Some(physics) = physics.filter(|q| mask != 0 && q.config().plane.is_none()) {
        let query = world::physics::PhysicsQuery::Ray {
            origin: origin.to_array(),
            direction: dir.to_array(),
            distance: nearest.min(MAX_RAYMARCH_DISTANCE),
            filter: world::physics::QueryFilter {
                ignore: ignore.clone(),
                mask,
                limit: 1,
                terrain: false,
                ..Default::default()
            },
        };
        if let Some(b) = physics.query(terrain, &query)?.first()
            && b.distance + 0.001 < nearest
        {
            obstruction = Some(json!({
                "kind": "body",
                "id": b.id,
                "point": b.point,
                "distance": b.distance,
            }));
        }
    }
    Ok(obstruction)
}

/// Deterministic 3D ray-vs-UI-quad picking against diegetic headset panels
/// (planar or curved cylindrical), world-space `surface={...}` panels, and
/// `world={[x,y,z]}` anchored billboard nodes.
pub fn pick_ray(
    tree: &Tree,
    origin: Vec3,
    dir: Vec3,
    terrain: &world::Terrain,
    physics: Option<&world::Physics>,
) -> Result<RayPickOutcome> {
    if !origin.is_finite() || !dir.is_finite() {
        return Ok(RayPickOutcome::Miss);
    }
    let Some(dir) = dir.try_normalize() else {
        return Ok(RayPickOutcome::Miss);
    };
    let mut best: Option<RayTarget> = None;
    let mut consider = |candidate: RayTarget| {
        if best
            .as_ref()
            .is_none_or(|cur| candidate.distance() < cur.distance())
        {
            best = Some(candidate);
        }
    };

    // 1. Diegetic 3D headset panel (planar or curved cylindrical).
    if let Some(diegetic) = &tree.diegetic {
        let has_live_node = tree.nodes.iter().any(|n| {
            n.visible
                && tree.in_scope(n)
                && n.panel.as_ref().is_some_and(|p| p.id == DIEGETIC_ID)
        });
        if has_live_node && let Some(hit) = diegetic.ray_hit(origin, dir) {
            consider(RayTarget::Panel(hit));
        }
    }

    // 2. Authored world-space `surface={...}` panels.
    for panel in &tree.panels {
        if panel.diegetic {
            continue;
        }
        let Some(owner) = tree.get(&panel.id) else {
            continue;
        };
        if !tree.in_scope(owner) || !owner.paint.visible || owner.alpha <= 0.001 {
            continue;
        }
        if owner
            .parent
            .is_some_and(|pi| !tree.nodes[pi].visible)
        {
            continue;
        }
        if let Some(hit) = panel.ray_hit(origin, dir) {
            consider(RayTarget::Panel(hit));
        }
    }

    // 3. `world={[x,y,z]}` anchored billboard quads.
    for n in &tree.nodes {
        let Some(anchor) = n.world_anchor else {
            continue;
        };
        if !tree.in_scope(n)
            || !n.paint.visible
            || n.alpha <= 0.001
            || !n.picking
            || n.local.area() <= 0.
        {
            continue;
        }
        let center = Vec3::from_array(anchor);
        let forward = (origin - center).try_normalize().unwrap_or(-dir);
        let up_ref = if forward.y.abs() > 0.999 {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let right_dir = up_ref.cross(forward).normalize();
        let up_dir = forward.cross(right_dir).normalize();
        let denom = dir.dot(forward);
        if denom >= -1e-6 {
            continue;
        }
        let t = (center - origin).dot(forward) / denom;
        if !t.is_finite() || t <= 1e-4 {
            continue;
        }
        let width_m = n.props["meters"]
            .as_f64()
            .filter(|v| v.is_finite() && *v > 0.001)
            .map(|v| v as f32)
            .unwrap_or_else(|| (n.local.width * 0.002).clamp(0.01, 500.0));
        let height_m = width_m * (n.local.height / n.local.width.max(1.0));
        let point = origin + dir * t;
        let rel = point - center;
        let u = 0.5 + rel.dot(right_dir) / width_m;
        let v = 0.5 - rel.dot(up_dir) / height_m;
        if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
            let local = Vec2::new(
                (u * n.local.width).min((n.local.width - 1e-4).max(0.0)),
                (v * n.local.height).min((n.local.height - 1e-4).max(0.0)),
            );
            consider(RayTarget::WorldNode {
                root_id: n.id.clone(),
                distance: t,
                point,
                uv: Vec2::new(u, v),
                local,
                depth_test: n.attr("depth") != Some("always"),
            });
        }
    }

    let Some(hit) = best else {
        return Ok(RayPickOutcome::Miss);
    };

    let (depth_test, mask, ignore) = match &hit {
        RayTarget::Panel(h) => (h.depth_test, h.mask, h.ignore.clone()),
        RayTarget::WorldNode { depth_test, .. } => (*depth_test, u32::MAX, None),
    };
    if depth_test {
        let terrain_hit = ground(terrain, origin, dir);
        if let Some(blocker) = check_obstruction(
            origin,
            dir,
            hit.distance(),
            terrain_hit,
            terrain,
            physics,
            mask,
            &ignore,
        )? {
            return Ok(RayPickOutcome::Obstructed {
                surface: hit.surface_id().to_string(),
                blocker,
            });
        }
    }
    Ok(RayPickOutcome::Hit(hit))
}

fn parse_xr_ray(value: &Value) -> Option<(Vec3, Vec3)> {
    let o = value.get("origin")?.as_array()?;
    let d = value.get("direction")?.as_array()?;
    if o.len() != 3 || d.len() != 3 {
        return None;
    }
    let origin = Vec3::new(
        o[0].as_f64()? as f32,
        o[1].as_f64()? as f32,
        o[2].as_f64()? as f32,
    );
    let direction = Vec3::new(
        d[0].as_f64()? as f32,
        d[1].as_f64()? as f32,
        d[2].as_f64()? as f32,
    );
    if !origin.is_finite() || !direction.is_finite() {
        return None;
    }
    let dir = direction.try_normalize()?;
    Some((origin, dir))
}

impl Surface {
    pub fn event_in_world(&mut self, event: &Value, terrain: &world::Terrain) -> Result<bool> {
        self.event_in_scene(event, terrain, None)
    }
    pub fn event_in_scene(
        &mut self,
        event: &Value,
        terrain: &world::Terrain,
        physics: Option<&world::Physics>,
    ) -> Result<bool> {
        let mut e = event.clone();
        // Untrusted event coordinates cannot supply their own projection.
        if let Some(fields) = e.as_object_mut() {
            fields.remove("world");
            fields.remove("ray");
            fields.remove("surface");
            fields.remove("terrainBlocked");
            fields.remove("blocker");
        }
        // Explicit 3D WebXR controller / hand / gaze laser-pointer ray picking.
        if let Some(raw_ray) = event.get("xrRay") {
            let Some((start, dir)) = parse_xr_ray(raw_ray) else {
                return Err("xrRay requires finite origin and nonzero direction".into());
            };
            e["ray"] = json!({"origin":start.to_array(),"direction":dir.to_array()});
            let device = e["device"].as_str().unwrap_or("xr-controller").to_string();
            let hand = e["hand"].as_str().unwrap_or("").to_string();
            let outcome = pick_ray(&self.tree, start, dir, terrain, physics)?;
            let route_point = match outcome {
                RayPickOutcome::Hit(RayTarget::Panel(hit)) => {
                    e["world"] = json!(hit.point.to_array());
                    e["surface"] = hit.detail();
                    self.router.input.ray_hit = Some(RayHit {
                        panel: hit.id.clone(),
                        local: hit.local.to_array(),
                        uv: hit.uv.to_array(),
                        point: hit.point.to_array(),
                        distance: hit.distance,
                        device,
                        hand,
                    });
                    RoutePoint::Panel {
                        panel_id: hit.id,
                        local: hit.local,
                    }
                }
                RayPickOutcome::Hit(RayTarget::WorldNode {
                    root_id,
                    distance,
                    point,
                    uv,
                    local,
                    ..
                }) => {
                    e["world"] = json!(point.to_array());
                    self.router.input.ray_hit = Some(RayHit {
                        panel: root_id.clone(),
                        local: local.to_array(),
                        uv: uv.to_array(),
                        point: point.to_array(),
                        distance,
                        device,
                        hand,
                    });
                    RoutePoint::WorldNode { root_id, local }
                }
                RayPickOutcome::Obstructed { surface, blocker } => {
                    self.router.input.ray_hit = None;
                    e["terrainBlocked"] = json!(true);
                    e["world"] = blocker["point"].clone();
                    e["blocker"] = json!({"surface":surface,"hit":blocker});
                    RoutePoint::Miss
                }
                RayPickOutcome::Miss => {
                    self.router.input.ray_hit = None;
                    if let Some(hit) = match self.package.config.plane.as_ref() {
                        Some(p) => p.axis.hit(start, dir),
                        None => ground(terrain, start, dir),
                    } {
                        e["world"] = json!(hit.to_array());
                    }
                    RoutePoint::Miss
                }
            };
            return self.event_with_point(&e, Some(route_point));
        }

        if let (Some(x), Some(y), Some(matrix)) =
            (e["x"].as_f64(), e["y"].as_f64(), self.last_matrix)
            && let Some((start, dir)) = ray(matrix, self.view.size, [x as f32, y as f32])
        {
            e["ray"] = json!({"origin":start.to_array(),"direction":dir.to_array()});
            let hit = match self.package.config.plane.as_ref() {
                Some(p) => p.axis.hit(start, dir),
                None => ground(terrain, start, dir),
            };
            if let Some(hit) = hit {
                e["world"] = json!(hit.to_array())
            }
            if !self.tree.panels.is_empty() {
                let point = Vec2::new(x as f32, y as f32) / self.view.scale;
                if let Some(panel) = self.tree.target(point).and_then(|n| n.panel.as_ref())
                    && let Some((detail, location)) = panel.pick(point)
                {
                    let distance = start.distance(location);
                    let obstruction = if panel.depth.is_some() {
                        check_obstruction(
                            start,
                            dir,
                            distance,
                            hit,
                            terrain,
                            physics,
                            panel.mask,
                            &panel.ignore,
                        )?
                    } else {
                        None
                    };
                    if let Some(blocker) = obstruction {
                        e["terrainBlocked"] = json!(true);
                        e["world"] = blocker["point"].clone();
                        e["blocker"] = json!({"surface":panel.id,"hit":blocker});
                    } else {
                        e["world"] = json!(location.to_array());
                        e["surface"] = detail;
                    }
                }
            }
        }
        self.event(&e)
    }
}

#[test]
fn viewport_center_picks_terrain_with_and_without_perspective() {
    let view = Mat4::look_at_rh(Vec3::new(0., 20., 20.), Vec3::ZERO, Vec3::Y);
    let reverse_z = |fov: f32, aspect: f32, near: f32, far: f32| {
        let f = (0.5 * fov).tan().recip();
        let inv = (far - near).recip();
        Mat4::from_cols(
            Vec4::new(f / aspect, 0., 0., 0.),
            Vec4::new(0., f, 0., 0.),
            Vec4::new(0., 0., near * inv, -1.),
            Vec4::new(0., 0., near * far * inv, 0.),
        )
    };
    for proj in [
        Mat4::perspective_rh(0.9, 1.5, 0.1, 200.),
        reverse_z(0.9, 1.5, 0.07, 490.),
        reverse_z(0.56, 1.5, 0.07, 2000.),
        Mat4::orthographic_rh(-10., 10., -10., 10., 0.1, 200.),
    ] {
        let (a, d) = ray((proj * view).to_cols_array(), [900., 600.], [450., 300.]).unwrap();
        let flat = world::Terrain::default();
        assert!(ground(&flat, a, d).unwrap().length() < 0.002);
    }
    assert!(ray([0.; 16], [1280., 720.], [0., 0.]).is_none());
}

#[test]
fn terrain_raymarch_reaches_100_km_with_adaptive_steps() {
    let flat = world::Terrain::default();
    for (alt, dist) in [(500., 25_000.), (1000., 90_000.)] {
        let origin = Vec3::new(0., alt, 0.);
        let dir = Vec3::new(0., -alt, -dist).normalize();
        let hit = ground(&flat, origin, dir).unwrap_or_else(|| panic!("missed at {dist} m"));
        assert!(
            (hit - Vec3::new(0., 0., -dist)).length() < 0.25,
            "inaccurate hit at {dist} m: {hit:?}"
        );
    }
    let far_origin = Vec3::new(0., 1000., 0.);
    let far_dir = Vec3::new(0., -1000., -150_000.).normalize();
    assert!(ground(&flat, far_origin, far_dir).is_none());
}
