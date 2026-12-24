//! Local-space acceleration for static and kinematic meshes. The immutable shape
//! and its index are shared across snapshots and staged ticks. Only the authored
//! body is serialized, compared or hashed.
use super::*;
use std::sync::Arc;
#[path = "mesh_tree.rs"]
mod tree;
pub(super) use tree::{MeshTree, slab};

#[derive(Clone, Debug)]
pub(super) struct SharedBody(Arc<Definition>);
#[allow(dead_code)]
pub(super) struct Identity(std::sync::Weak<Definition>);
#[derive(Debug)]
struct Definition {
    body: Body,
    index: Option<MeshTree>,
    hull: Option<Box<convex::Hull>>,
    moments: V,
    orientation: Option<[f32; 4]>,
}
impl SharedBody {
    pub fn new(mut body: Body) -> Result<Self> {
        let hull = body.validated_hull()?;
        checkpoint::body(&mut body);
        let (moments, orientation) = match &hull {
            Some(h) if body.inertia.is_none() => h.frame(body.mass, body.center_of_mass),
            _ => (motion::inertia(&body), body.inertia_orientation),
        };
        let index = if let Shape::Mesh {
            vertices,
            triangles,
        } = &body.shape
        {
            Some(MeshTree::new(vertices, triangles))
        } else {
            None
        };
        Ok(Self(Arc::new(Definition {
            body,
            index,
            hull,
            moments,
            orientation,
        })))
    }
    /// Names this definition for as long as the name is held, without keeping
    /// its geometry. Definitions never change, so one name means one shape.
    #[allow(dead_code)]
    pub fn identity(&self) -> Identity {
        Identity(Arc::downgrade(&self.0))
    }
    #[allow(dead_code)]
    pub fn is(&self, known: &Identity) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.0), known.0.as_ptr())
    }
    pub fn hull(&self) -> Option<&convex::Hull> {
        self.0.hull.as_deref()
    }
    pub fn moments(&self) -> V {
        self.0.moments
    }
    pub fn orientation(&self) -> Option<[f32; 4]> {
        self.0.orientation
    }
    pub fn tree(&self) -> Option<&MeshTree> {
        self.0.index.as_ref()
    }
}
impl std::ops::Deref for SharedBody {
    type Target = Body;
    fn deref(&self) -> &Body {
        &self.0.body
    }
}
impl PartialEq for SharedBody {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.body == other.0.body
    }
}
impl Serialize for SharedBody {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.body.serialize(s)
    }
}
impl<'de> Deserialize<'de> for SharedBody {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Self::new(Body::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
#[path = "moving_mesh_tests.rs"]
mod tests;
