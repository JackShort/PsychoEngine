//! Bodies that belong to an entity without being one: what broke off it, and the shape of what
//! is left. A simulation plugin puts them in and takes them away while the game runs. They
//! collide, get hit and rest like any other body, and have no actor of their own.
use super::*;
use glam::{Quat, Vec3};
use std::collections::BTreeSet;

/// How many versions of a shape are remembered for `reshaped`.
const REMEMBERED: usize = 4;

/// The version of a shape and the world bounds of every section in which it differs from the
/// version before.
pub(super) type Change = (u64, Vec<[[f32; 3]; 2]>);

/// What `replace_own_solids` puts in the place of an entity's own body. Its shape is the solids and
/// not the one that `body` has.
pub struct Remains<'a> {
    pub entity: &'a str,
    pub body: Option<(Body, Solids)>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
}

/// The sections in which two versions of a mesh differ, in world space. None when the two can't be
/// compared piece by piece.
fn difference(old: &SharedBody, new: &SharedBody, at: Vec3, turn: Quat) -> Option<Vec<[[f32; 3]; 2]>> {
    let alike = |b: &Body| (b.kind, b.sensor, b.layer, b.mask);
    if alike(old) != alike(new) {
        return None;
    }
    let world = |l: Vec3, h: Vec3| {
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for k in 0..8 {
            let p = at + turn * Vec3::new([l.x, h.x][k & 1], [l.y, h.y][k >> 1 & 1], [l.z, h.z][k >> 2]);
            (lo, hi) = (lo.min(p), hi.max(p));
        }
        [lo.to_array(), hi.to_array()]
    };
    if let (Some(old), Some(new)) = (old.solids(), new.solids()) {
        return Some(solids::difference(old, new).into_iter().map(|b| world(b.min.as_vec3(), b.max.as_vec3())).collect());
    }
    let sections = |b: &Body| {
        let Shape::Mesh { vertices, triangles } = &b.shape else { return None };
        if triangles.is_empty() || b.triangle_sections.len() != triangles.len() {
            return None;
        }
        let mut out = BTreeMap::<u16, (blake3::Hasher, Vec3, Vec3)>::new();
        for (t, s) in triangles.iter().zip(&b.triangle_sections) {
            let (hash, lo, hi) =
                out.entry(*s).or_insert_with(|| (blake3::Hasher::new(), Vec3::INFINITY, Vec3::NEG_INFINITY));
            for &v in t {
                let p = vertices[usize::from(v)];
                hash.update(bytemuck::bytes_of(&p));
                (*lo, *hi) = (lo.min(p.into()), hi.max(p.into()));
            }
        }
        Some(out.into_iter().map(|(s, (hash, lo, hi))| (s, (*hash.finalize().as_bytes(), lo, hi))).collect::<BTreeMap<_, _>>())
    };
    let (old, new) = (sections(old)?, sections(new)?);
    let mut out = vec![];
    for s in old.keys().chain(new.keys().filter(|s| !old.contains_key(s))) {
        let (a, b) = (old.get(s), new.get(s));
        if a.map(|v| v.0) == b.map(|v| v.0) {
            continue;
        }
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (_, l, h) in [a, b].into_iter().flatten() {
            (lo, hi) = (lo.min(*l), hi.max(*h));
        }
        out.push(world(lo, hi));
    }
    Some(out)
}

impl Physics {
    /// The entity that a body came off. An entity whose own body was replaced owns itself.
    pub fn piece_owner(&self, id: &str) -> Option<&str> {
        self.0.piece_owners.get(id).map(String::as_str)
    }
    /// Monotonic shape revision incremented whenever `replace_own` or `return_own` swaps this
    /// body's collider geometry in place (`0` while the original authored body stands unchanged).
    pub fn shape_version(&self, id: &str) -> u64 {
        self.0.shape_versions.get(id).copied().unwrap_or(0)
    }
    /// The world bounds of all that changed about this body's shape after its version `since`: a
    /// wall that lost three stones says where these were. None when that isn't known, and then
    /// anything about the body may have changed.
    pub fn reshaped(&self, id: &str, since: u64) -> Option<Vec<[[f32; 3]; 2]>> {
        let now = self.shape_version(id);
        let known = self.0.shape_changes.get(id).map_or(&[][..], |v| v);
        let later = known.iter().filter(|(v, _)| *v > since).collect::<Vec<_>>();
        (now >= since && later.len() as u64 == now - since)
            .then(|| later.into_iter().flat_map(|(_, b)| b.iter().copied()).collect())
    }
    /// Add a body that came off `owner`.
    pub fn insert_piece(&mut self, owner: &str, id: &str, body: &Body, translation: [f32; 3], rotation: [f32; 4]) -> Result<()> {
        if !valid_id(owner) || owner == id {
            return Err(format!("{id}: a piece needs another entity as its owner"));
        }
        self.insert(id, body, translation, rotation)?;
        self.0.aside().piece_owners.insert(id.into(), owner.into());
        Ok(())
    }
    /// Take pieces away. Bodies that rested on them wake.
    pub fn remove_pieces(&mut self, ids: &BTreeSet<String>) -> Result<()> {
        if let Some(id) = ids.iter().find(|id| self.piece_owner(id).is_none()) {
            return Err(format!("{id} is no piece"));
        }
        self.remove_many(ids)
    }
    /// Give an entity another body in the place of its own, or none, until `return_own`.
    /// One that a joint holds keeps the body it has, and false comes back.
    pub fn replace_own(&mut self, entity: &str, body: Option<&Body>, translation: [f32; 3], rotation: [f32; 4]) -> Result<bool> {
        if self.held(entity) || self.cell_owner(entity).is_some() {
            return Ok(false);
        }
        let body = body.map(|b| SharedBody::new(b.clone())).transpose()?;
        self.replace_all(vec![(entity, body, translation, rotation)])?;
        Ok(true)
    }
    /// `replace_own` for several entities at once. A solid that was there before costs next to
    /// nothing.
    pub fn replace_own_solids(&mut self, all: Vec<Remains<'_>>) -> Result<()> {
        let all = all.into_iter().filter(|r| !self.held(r.entity) && self.cell_owner(r.entity).is_none()).collect::<Vec<_>>();
        let made = crate::parallel::par_try_map_indexed(&all, 2, |_, r| {
            r.body.as_ref().map(|(body, solids)| SharedBody::of(body.clone(), solids.clone())).transpose()
        })?;
        self.replace_all(all.into_iter().zip(made).map(|(r, body)| (r.entity, body, r.translation, r.rotation)).collect())
    }
    /// The solid with this number in the body that `replace_own_solids` gave the entity.
    pub fn own_solid(&self, entity: &str, section: u16) -> Option<&std::sync::Arc<Solid>> {
        let solids = self.0.bodies.get(entity)?.body.solids()?;
        Some(&solids[solids.binary_search_by_key(&section, |s| s.0).ok()?].1)
    }
    fn replace_all(&mut self, all: Vec<(&str, Option<SharedBody>, [f32; 3], [f32; 4])>) -> Result<()> {
        let changes = crate::parallel::par_map_indexed(&all, 2, |_, (entity, body, translation, rotation)| {
            let Entry { body: old, pose, .. } = self.0.bodies.get(*entity)?;
            let new = body.as_ref()?;
            let still = pose.enabled && (pose.translation, pose.rotation) == (*translation, *rotation);
            still.then(|| difference(old, new, (*translation).into(), Quat::from_array(*rotation).normalize()))?
        });
        let gone: BTreeSet<_> = all.iter().map(|a| a.0).filter(|id| self.0.bodies.contains_key(*id)).map(str::to_owned).collect();
        // What can go wrong does so before any body is gone.
        let (mut seen, mut count) = (BTreeSet::new(), self.len() - gone.len());
        for (entity, body, translation, rotation) in &all {
            if !valid_id(entity) || !seen.insert(*entity) {
                return Err(format!("{entity:?} is no body of its own"));
            }
            if let Some(body) = body {
                self.check_place(body, *translation, *rotation)?;
                count += 1;
            }
        }
        if count > self.max_bodies() {
            return Err(format!("Expected at most {} bodies, not {count}", self.max_bodies()));
        }
        self.remove_many(&gone)?;
        for ((entity, body, translation, rotation), change) in all.into_iter().zip(changes) {
            if let Some(body) = body {
                self.insert_made(entity, &body, translation, rotation)?;
                self.0.aside().piece_owners.insert(entity.into(), entity.into());
            }
            // The calls above woke what this concerns. No tick reads the notes below.
            let version = self.shape_version(entity) + 1;
            self.0.aside().shape_versions.insert(entity.into(), version);
            if let Some(change) = change {
                let known = self.0.aside().shape_changes.entry(entity.into()).or_default();
                known.push((version, change));
                if known.len() > REMEMBERED {
                    known.remove(0);
                }
            } else {
                self.0.aside().shape_changes.remove(entity);
            }
        }
        // Removing and reinserting the fractured bodies invalidated the
        // lookup hints. The rest of the tick still has to visit the actors.
        self.0.aside().bodies.prepare_reads();
        Ok(())
    }
    /// Undo `replace_own` with the body that the entity had.
    pub fn return_own(&mut self, entity: &str, body: Option<&Body>, translation: [f32; 3], rotation: [f32; 4]) -> Result<()> {
        if self.replace_own(entity, body, translation, rotation)? {
            self.0.aside().piece_owners.remove(entity);
        }
        Ok(())
    }
    fn held(&self, id: &str) -> bool {
        self.0.config.joints.iter().any(|j| j.a == id || j.b == id)
    }
    pub(super) fn validate_pieces(&self) -> Result<()> {
        match self.0.piece_owners.iter().find(|(id, owner)| !self.0.bodies.contains_key(*id) || !valid_id(owner)) {
            Some((id, _)) => Err(format!("{id}: a piece needs a body and an owner")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terrain;

    fn floor() -> Body {
        Body { kind: BodyKind::Static, shape: Shape::Box { half_extents: [5., 0.5, 5.] }, ..Default::default() }
    }
    fn crate_() -> Body {
        Body { shape: Shape::Box { half_extents: [0.5; 3] }, mass: 100., ..Default::default() }
    }
    #[test]
    fn a_replacement_that_fails_leaves_every_body_where_it_was() {
        let mut p = Physics::new(PhysicsConfig::default()).unwrap();
        let still = [0., 0., 0., 1.];
        for (id, x) in [("a", 0.), ("b", 9.)] {
            p.insert(id, &floor(), [x, 0., 0.], still).unwrap();
        }
        let before = serde_json::to_string(&p).unwrap();
        let made = || Some(SharedBody::new(crate_()).unwrap());
        for (second, place) in [("b", [f32::NAN, 0., 0.]), ("a", [0.; 3]), ("", [0.; 3])] {
            assert!(p.replace_all(vec![("a", made(), [0.; 3], still), (second, made(), place, still)]).is_err());
            assert_eq!(serde_json::to_string(&p).unwrap(), before, "{second:?}");
        }
        p.replace_all(vec![("a", made(), [0.; 3], still), ("b", None, [0.; 3], still)]).unwrap();
        assert_eq!(p.len(), 1);
    }
    #[test]
    fn pieces_come_and_go_and_what_lay_on_them_falls() {
        let mut p = Physics::new(PhysicsConfig::default()).unwrap();
        let still = [0., 0., 0., 1.];
        p.insert("house", &floor(), [0., 10., 0.], still).unwrap();
        p.insert_piece("house", "house.loose1", &crate_(), [0., 11.1, 0.], still).unwrap();
        assert!(p.insert_piece("house", "house", &crate_(), [0.; 3], still).is_err());
        assert_eq!((p.piece_owner("house.loose1"), p.piece_owner("house")), (Some("house"), None));
        let ground = Terrain::default();
        for _ in 0..180 {
            p.step(&ground, -100.).unwrap();
        }
        let rests = p.pose("house.loose1").unwrap();
        assert!((rests.translation[1] - 11.).abs() < 0.05 && rests.sleeping, "{rests:?}");
        // A save knows them, and the entity can lose its own body and get it back.
        let copy: Physics = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(copy, p);
        assert!(p.replace_own("house", None, [0.; 3], still).unwrap());
        for _ in 0..30 {
            p.step(&ground, -100.).unwrap();
        }
        assert!(p.pose("house.loose1").unwrap().translation[1] < 10.5);
        p.replace_own("house", Some(&floor()), [0., 10., 0.], still).unwrap();
        assert_eq!(p.piece_owner("house"), Some("house"));
        p.return_own("house", Some(&floor()), [0., 10., 0.], still).unwrap();
        assert_eq!(p.piece_owner("house"), None);
        let all = BTreeSet::from(["house.loose1".to_owned()]);
        p.remove_pieces(&all).unwrap();
        assert!(p.remove_pieces(&all).is_err() && p.body("house").is_some());
    }
}
