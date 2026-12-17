//! Resolve input against the previous presented camera. The resulting ground
//! point is an optional observation. A game may ask physics for a closer hit.
use super::*;
use glam::{Mat4, Vec2, Vec3};

/// Unproject CSS viewport coordinates into a WebGPU ray. Depth is [0,1].
pub fn ray(matrix: [f32; 16], size: [f32; 2], point: [f32; 2]) -> Option<(Vec3, Vec3)> {
    let p = Vec3::new(
        2. * point[0] / size[0] - 1.,
        1. - 2. * point[1] / size[1],
        0.,
    );
    let inv = Mat4::from_cols_array(&matrix).inverse();
    let start = inv.project_point3(p);
    // A midpoint also works with infinite projection far planes.
    let direction = (inv.project_point3(p + Vec3::Z * 0.5) - start).try_normalize()?;
    (start.is_finite() && direction.is_finite()).then_some((start, direction))
}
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
    for _ in 0..512 {
        let next = last + (h * 0.33).clamp(0.16, 32.);
        if next > 2000. {
            break;
        }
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
            return Some(point(hi));
        }
        last = next
    }
    None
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
                    let mut obstruction = None;
                    if panel.depth.is_some() {
                        let mut nearest = distance;
                        if let Some(p) = hit.filter(|p| start.distance(*p) + 0.001 < nearest) {
                            nearest = start.distance(p);
                            obstruction = Some(
                                json!({"kind":"terrain","point":p.to_array(),"distance":nearest}),
                            );
                        }
                        if let Some(physics) =
                            physics.filter(|q| panel.mask != 0 && q.config().plane.is_none())
                        {
                            let query = world::physics::PhysicsQuery::Ray {
                                origin: start.to_array(),
                                direction: dir.to_array(),
                                distance: nearest.min(100000.),
                                filter: world::physics::QueryFilter {
                                    ignore: panel.ignore.clone(),
                                    mask: panel.mask,
                                    limit: 1,
                                    terrain: false,
                                    ..Default::default()
                                },
                            };
                            if let Some(b) = physics.query(terrain, &query)?.first()
                                && b.distance + 0.001 < nearest
                            {
                                obstruction = Some(
                                    json!({"kind":"body","id":b.id,"point":b.point,"distance":b.distance}),
                                );
                            }
                        }
                    }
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
    for proj in [
        Mat4::perspective_rh(0.9, 1.5, 0.1, 200.),
        Mat4::orthographic_rh(-10., 10., -10., 10., 0.1, 200.),
    ] {
        let (a, d) = ray((proj * view).to_cols_array(), [900., 600.], [450., 300.]).unwrap();
        let flat = world::Terrain::default();
        assert!(ground(&flat, a, d).unwrap().length() < 0.002);
    }
    assert!(ray([0.; 16], [1280., 720.], [0., 0.]).is_none());
}
