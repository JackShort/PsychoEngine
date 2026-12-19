//! Reuse a local shadow only with the current projection and casters.
//! A missing or stale face always falls back to proxy visibility.
use art::{scene::Radiance, *};
use serde_json::{Value, json};
use world::illumination::Shadow;
use crate::lighting::clusters::MAX_LAMPS;

pub const CAPACITY: usize = 12;
pub const UPDATES: usize = 3;
#[derive(Clone, Copy)]
pub struct Caster {
    pub center: Vec3,
    pub radius: f32,
    pub stamp: u64,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Key {
    pub lamp: usize,
    pub face: u32,
    pub clip: Mat4,
    pub group: u64,
}
#[derive(Clone, Copy)]
pub struct Entry {
    pub key: Key,
    pub axis: Vec3,
    pub range: f32,
    pub half: f32,
    pub importance: f32,
    pub slot: usize,
    pub age: u32,
    pub valid: bool,
}
pub struct Plan {
    pub ids: Vec<(String, Shadow)>,
    pub capacity: usize,
    pub budget: usize,
    pub resolution: u32,
    pub entries: Vec<Entry>,
    pub updates: Vec<Entry>,
    pub slots: [[u32; 4]; MAX_LAMPS],
    pub matrices: [Mat4; CAPACITY],
    pub requested: usize,
    pub hits: usize,
    pub generation: u64,
    previous: Vec<Entry>,
    pool: Vec<Entry>,
}
fn face_axis(k: u32) -> Vec3 {
    [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ][k as usize]
}
// A sphere can touch a 90-degree cube face only if its center
// lies within one radius of all four inward planes. The padded
// rejection is conservative at edges shared by two or three faces.
fn touches_face(q: Vec3, r: f32, face: usize) -> bool {
    let i = face / 2;
    let along = if face % 2 == 0 { q[i] } else { -q[i] };
    let across = q[(i + 1) % 3].abs().max(q[(i + 2) % 3].abs());
    along + std::f32::consts::SQRT_2 * r >= across
}
fn projection(origin: Vec3, axis: Vec3, half: f32, range: f32) -> Mat4 {
    let up = if axis.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let near = (range * 0.0007).clamp(0.012, 0.055);
    Mat4::perspective_rh(2. * half, 1., near, range) * Mat4::look_to_rh(origin, axis, up)
}
impl Plan {
    pub fn new(ids: Vec<(String, Shadow)>, compact: bool) -> Self {
        let count = ids.iter().filter(|v| v.1 == Shadow::Map).count();
        let capacity = (6 * count).min(if compact { 6 } else { CAPACITY });
        let budget = capacity.min(if compact { 2 } else { UPDATES });
        Self {
            ids,
            capacity,
            budget,
            resolution: if capacity == 0 {
                1
            } else if compact {
                128
            } else {
                256
            },
            entries: vec![],
            updates: vec![],
            previous: vec![],
            pool: vec![],
            slots: [[0; 4]; MAX_LAMPS],
            matrices: [Mat4::IDENTITY; CAPACITY],
            requested: 0,
            hits: 0,
            generation: 0,
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.previous.clear();
        self.updates.clear()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        &mut self,
        lamps: &[Radiance],
        eye: Vec3,
        forward: Vec3,
        casters: &[Caster],
        dynamic: bool,
        overrides: bool,
        skip: bool,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.slots.fill([0; 4]);
        self.requested = 0;
        self.hits = 0;
        self.updates.clear();
        self.pool.clear();
        if overrides || skip {
            self.clear();
            return;
        }
        std::mem::swap(&mut self.entries, &mut self.previous);
        self.entries.clear();
        for (k, ((_, mode), light)) in self.ids.iter().zip(lamps).take(MAX_LAMPS).enumerate() {
            if *mode == Shadow::None {
                self.slots[k][2] = 2;
                continue;
            }
            if *mode != Shadow::Map || light.color_watts[3] <= 0. {
                continue;
            }
            self.slots[k][2] = 1;
            let pos = Vec4::from_array(light.pos_radius);
            let range = pos.w;
            let origin = pos.truncate();
            let delta = origin - eye;
            let distance = delta.length();
            let spot = light.cone[0] > 0.;
            let power = (1. + light.color_watts[3]).ln();
            let coverage = (range / (distance + range * 0.25)).min(2.);
            let importance =
                power * coverage * coverage * (1.2 + delta.normalize_or_zero().dot(forward));
            let mut stamps = [if dynamic { self.generation } else { 0 }; 6];
            for c in casters {
                let offset = c.center - origin;
                let r = c.radius + 0.001;
                if offset.length_squared() > (r + range).powi(2) {
                    continue;
                }
                if spot {
                    stamps[0] = stamps[0].wrapping_mul(1099511628211) ^ c.stamp;
                } else {
                    for (face, group) in stamps.iter_mut().enumerate() {
                        if touches_face(offset, r, face) {
                            *group = group.wrapping_mul(1099511628211) ^ c.stamp;
                        }
                    }
                }
            }
            for face in 0..if spot { 1 } else { 6 } {
                let (axis, half) = if spot {
                    let axis = Vec4::from_array(light.direction);
                    (
                        axis.truncate().normalize_or_zero(),
                        axis.w.clamp(0., 1.).acos().clamp(0.001, 1.557),
                    )
                } else {
                    (face_axis(face), std::f32::consts::FRAC_PI_4)
                };
                if axis.length_squared() < 0.5 || range <= 0.055 {
                    continue;
                }
                let clip = projection(origin, axis, half, range);
                let key = Key {
                    lamp: k,
                    face,
                    clip,
                    group: stamps[face as usize],
                };
                let prev = self
                    .previous
                    .iter()
                    .find(|e| e.key.lamp == k && e.key.face == face);
                let face_direction = (forward * (distance + range * 0.5) - delta).normalize_or_zero();
                let starved = prev.is_some_and(|e| !e.valid);
                let score = importance
                    * (1.3 + axis.dot(face_direction))
                    * if starved { 1.18 } else if prev.is_some() { 1.1 } else { 1. };
                let valid = prev.is_some_and(|e| e.valid && e.key == key);
                self.pool.push(Entry {
                    key,
                    axis,
                    range,
                    half,
                    importance: score,
                    slot: prev.map_or(CAPACITY, |e| e.slot),
                    age: if valid {
                        prev.unwrap().age.saturating_add(1)
                    } else {
                        0
                    },
                    valid,
                });
            }
        }
        self.requested = self.pool.len();
        self.pool
            .sort_by(|l, r| r.importance.total_cmp(&l.importance));
        // Keep physical face assignment stable even when the ranking changes.
        let mut used = [false; CAPACITY];
        self.entries
            .extend(self.pool.iter().copied().take(self.capacity));
        for e in &self.entries {
            if e.slot < self.capacity {
                used[e.slot] = true;
            }
        }
        for e in &mut self.entries {
            if e.slot >= self.capacity {
                e.slot = used.iter().position(|taken| !*taken).unwrap();
                used[e.slot] = true;
            }
            if e.valid {
                self.hits += 1;
            } else if self.updates.len() < self.budget {
                e.valid = true;
                self.updates.push(*e);
            } else {
                continue;
            }
            let face = e.key.face as usize;
            self.slots[e.key.lamp][face / 4] |= (e.slot as u32 + 1) << (8 * (face % 4));
            self.matrices[e.slot] = e.key.clip;
        }
    }
    pub fn report(&self) -> Value {
        let assigned=self.entries.iter().map(|e|json!({
       "source":self.ids[e.key.lamp].0,"index":e.key.lamp,"face":e.key.face,"layer":e.slot,
       "direction":e.axis.to_array(),"metresPerTexelAtOneMetre":2.*e.half.tan()/self.resolution as f32,
       "range":e.range,"importance":e.importance,"ageFrames":e.age,
       "state":if !e.valid{"proxy"}else if e.age==0{"updated"}else{"cached"}
   })).collect::<Vec<_>>();
        json!({"resolution":self.resolution,"capacity":self.capacity,"updateBudget":self.budget,"requests":self.requested,
       "cached":self.hits,"updated":self.updates.len(),"fallback":self.requested-self.hits-self.updates.len(),
       "assignments":assigned,"depthFormat":"Depth32Float","filter":"bilinear comparison","bias":"world normal and source offsets proportional to texel width"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lamp(x: f32) -> Radiance {
        Radiance {
            pos_radius: [x, 1., 0., 3.],
            color_watts: [1., 1., 1., 20.],
            ..Default::default()
        }
    }
    fn run(p: &mut Plan, lights: &[Radiance], casters: &[Caster]) {
        p.plan(lights, Vec3::Z, Vec3::NEG_Z, casters, false, false, false);
        let mut marked = [false; CAPACITY];
        for e in &p.entries {
            assert!(!marked[e.slot]);
            marked[e.slot] = true;
            let face = e.key.face as usize;
            let index = (p.slots[e.key.lamp][face / 4] >> (8 * (face % 4))) & 255;
            assert_eq!(index, if e.valid { e.slot as u32 + 1 } else { 0 });
            let origin = Vec4::from_array(lights[e.key.lamp].pos_radius).truncate();
            let projected = e.key.clip.project_point3(origin + e.axis);
            assert!(projected.truncate().length() < 1e-5 && (0.0..1.).contains(&projected.z));
        }
    }
    #[test]
    fn retain_depth_for_color_changes_and_discard_moving_casters() {
        let mut p = Plan::new(vec![("entry".into(), Shadow::Map)], false);
        let mut lights = [lamp(0.)];
        let mut objects = [Caster {
            center: Vec3::Y,
            radius: 0.5,
            stamp: 3,
        }];
        run(&mut p, &lights, &objects);
        assert_eq!((p.updates.len(), p.hits), (3, 0));
        run(&mut p, &lights, &objects);
        assert_eq!((p.updates.len(), p.hits), (3, 3));
        lights[0].color_watts = [1., 0., 0., 1.];
        run(&mut p, &lights, &objects);
        assert_eq!((p.updates.len(), p.hits), (0, 6));
        objects[0].stamp = 4;
        run(&mut p, &lights, &objects);
        assert_eq!((p.updates.len(), p.hits), (3, 0));
        lights[0].pos_radius[0] = 0.05;
        run(&mut p, &lights, &objects);
        assert_eq!(p.hits, 0);
    }
    #[test]
    fn compact_prioritizes_visible_lights_and_never_shows_stale_faces() {
        let mut p = Plan::new(
            vec![
                ("a".into(), Shadow::Map),
                ("b".into(), Shadow::Map),
                ("c".into(), Shadow::None),
            ],
            true,
        );
        let mut lights = [lamp(22.), lamp(0.), lamp(0.)];
        let mut objects = [Caster {
            center: vec3(22., 0., 0.),
            radius: 1.,
            stamp: 1,
        }];
        for _ in 0..4 {
            run(&mut p, &lights, &objects)
        }
        assert!(p.entries.iter().all(|e| e.key.lamp == 1 && e.valid));
        assert_eq!((p.hits, p.requested), (6, 12));
        assert_eq!(p.slots[2][2], 2);
        objects[0].center = Vec3::Y;
        run(&mut p, &lights, &objects);
        assert_eq!((p.hits, p.updates.len()), (0, 2));
        lights[1].color_watts[3] = 0.;
        run(&mut p, &lights, &objects);
        assert!(p.entries.iter().all(|e| e.key.lamp == 0));
        assert_eq!(p.slots[1], [0; 4]);
    }
    #[test]
    fn animating_one_view_preserves_other_views_including_after_motion() {
        let mut p = Plan::new(vec![("bulb".into(), Shadow::Map)], false);
        let lights = [lamp(0.)];
        let mut objects = [Caster { center: vec3(1.,1.,0.), radius: 0.2, stamp: 12 }];
        for _ in 0..3 { run(&mut p, &lights, &objects); }
        assert_eq!(p.hits, 6);
        objects[0].stamp = 41;
        run(&mut p, &lights, &objects);
        assert_eq!(p.hits, 5);
        assert_eq!(p.updates[0].key.face, 0);
        objects[0].center = vec3(-1.,1.,1.);
        objects[0].stamp = 45;
        run(&mut p, &lights, &objects);
        let mut faces = p.updates.iter().map(|e|e.key.face).collect::<Vec<_>>();
        faces.sort();
        assert_eq!(faces, [0,1,4]);
    }
    #[test]
    fn spot_uses_one_face_and_mask_override_bypasses_maps() {
        let mut p = Plan::new(vec![("a".into(), Shadow::Map)], true);
        let mut l = lamp(0.);
        l.direction = [0., -1., 0., 0.7];
        l.cone[0] = 0.92;
        run(&mut p, &[l], &[]);
        assert_eq!(p.requested, 1);
        run(&mut p, &[l], &[]);
        assert_eq!(p.hits, 1);
        p.plan(&[l], Vec3::ZERO, Vec3::Z, &[], false, true, false);
        assert!(p.entries.is_empty() && p.slots[0] == [0; 4]);
        run(&mut p, &[l], &[]);
        assert_eq!(p.updates.len(), 1);
    }
}
