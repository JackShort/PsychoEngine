//! Bodies that belong to an entity without being one: what broke off it, and the shape of what
//! is left. A simulation plugin puts them in and takes them away while the game runs. They
//! collide, get hit and rest like any other body, and have no actor of their own.
use super::*;
use std::collections::BTreeSet;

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
        if self.body(entity).is_some() {
            self.remove(entity)?;
        }
        if let Some(body) = body {
            self.insert(entity, body, translation, rotation)?;
            self.0.aside().piece_owners.insert(entity.into(), entity.into());
        }
        self.0
            .shape_versions
            .entry(entity.into())
            .and_modify(|v| *v = v.wrapping_add(1))
            .or_insert(1);
        Ok(true)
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
