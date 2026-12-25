//! Ground without plants, where a `Clearing` component asks for it.
use super::*;

/// The areas of a scene, each in the space of its entity.
#[derive(Default)]
pub(crate) struct Clearings(Vec<Area>);
struct Area {
    at: Vec3,
    turn: Quat,
    center: Vec2,
    half: Vec2,
}
impl Area {
    fn has(&self, p: Vec3) -> bool {
        let p = self.turn.inverse() * (p - self.at);
        (vec2(p.x, p.z) - self.center).abs().cmple(self.half).all()
    }
    /// The middle and the radius of the circle around it.
    fn around(&self) -> (Vec3, f32) {
        (self.at + self.turn * vec3(self.center.x, 0., self.center.y), self.half.length())
    }
}
impl Clearings {
    pub(crate) fn of(p: &world::Project) -> Self {
        let mut all = vec![];
        for e in &p.scene.entities {
            let Some(c) = &e.components.clearing else { continue };
            let mut turn = Quat::from_array(e.components.transform.rotation).normalize();
            let mut up = e;
            // No way up is longer than the scene, unless it is a loop.
            for _ in 0..p.scene.entities.len() {
                let Some(parent) = up.parent.as_ref().and_then(|id| p.by_id(id)) else { break };
                turn = Quat::from_array(parent.components.transform.rotation).normalize() * turn;
                up = parent;
            }
            let at = Vec3::from(p.position(e));
            all.extend(c.areas.iter().map(|a| Area { at, turn, center: a.center.into(), half: Vec2::from(a.size) / 2. }));
        }
        Self(all)
    }
    /// Take out each plant that has a corner in one of the areas. The others
    /// stay as they are, also those right at the edge.
    pub(crate) fn mow(&self, m: &mut Mesh) {
        if self.0.is_empty() || m.verts.is_empty() {
            return;
        }
        let at = |i: u32| Vec3::from(m.verts[i as usize].pos);
        let (lo, hi) = m.verts.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), v| (lo.min(v.pos.into()), hi.max(v.pos.into())));
        let near: Vec<&Area> = self.0.iter().filter(|a| {
            let (c, r) = a.around();
            c.x + r >= lo.x && c.x - r <= hi.x && c.z + r >= lo.z && c.z - r <= hi.z
        }).collect();
        if near.is_empty() {
            return;
        }
        // A plant brings its own corners, all behind those of the one before.
        let (mut kept, mut from, mut last) = (vec![], 0, None::<u32>);
        let mut end = |from: usize, to: usize| {
            let plant = &m.indices[from..to];
            if !plant.iter().any(|&i| near.iter().any(|a| a.has(at(i)))) {
                kept.extend_from_slice(plant);
            }
        };
        for (k, t) in m.indices.chunks_exact(3).enumerate() {
            let (least, most) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            if last.is_some_and(|l| least > l) {
                end(from, k * 3);
                from = k * 3;
            }
            last = last.max(Some(most));
        }
        end(from, m.indices.len());
        if kept.len() == m.indices.len() {
            return;
        }
        let mut place = vec![u32::MAX; m.verts.len()];
        let mut verts = vec![];
        for i in &mut kept {
            let to = &mut place[*i as usize];
            if *to == u32::MAX {
                *to = verts.len() as u32;
                verts.push(m.verts[*i as usize]);
            }
            *i = *to;
        }
        m.verts = verts;
        m.indices = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tips. The ground is flat at 0.
    fn plants(p: &world::Project) -> Vec<Vec3> {
        let g = crate::landscape::valley(p, false);
        g.mesh.verts.iter().map(|v| Vec3::from(v.pos)).filter(|p| p.y > 0.02).collect()
    }
    #[test]
    fn no_plant_stands_in_a_clearing_and_the_others_stay_where_they_were() {
        let mut p = world::fixtures::example();
        p.game.terrain = Some(world::Terrain::default());
        p.game.environment.vegetation = 1.;
        p.scene.entities.retain(|e| e.components.camera.is_some());
        let before = plants(&p);
        let house: world::Entity = serde_json::from_value(serde_json::json!({
            "id": "house", "name": "House", "components": {
                "Transform": {"translation": [5., 0., -3.], "rotation": [0., 0.5f32.sin(), 0., 0.5f32.cos()]},
                "Clearing": {"areas": [{"size": [6., 4.]}, {"center": [4., 0.], "size": [2., 1.]}]}}
        })).unwrap();
        p.scene.entities.push(house);
        let after = plants(&p);
        let inside = |q: &Vec3| {
            let q = Quat::from_rotation_y(-1.) * (*q - vec3(5., 0., -3.));
            q.x.abs() < 3. && q.z.abs() < 2. || (q.x - 4.).abs() < 1. && q.z.abs() < 0.5
        };
        assert!(before.iter().filter(|q| inside(q)).count() > 100);
        assert_eq!(after.iter().filter(|q| inside(q)).count(), 0);
        // Whole plants go, so a few corners outside go with them.
        let key = |q: &Vec3| q.to_array().map(f32::to_bits);
        let old: std::collections::BTreeSet<_> = before.iter().map(key).collect();
        assert!(after.iter().all(|q| old.contains(&key(q))));
        let outside = before.iter().filter(|q| !inside(q)).count();
        assert!(outside - after.len() < before.len() - outside, "{outside} {}", after.len());
    }
}
