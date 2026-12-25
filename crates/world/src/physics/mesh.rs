//! Local-space acceleration for static and kinematic meshes. The immutable shape
//! and its index are shared across snapshots and staged ticks. Only the authored
//! body is serialized, compared or hashed.
use super::*;
use serde_json::value::{RawValue, to_raw_value};
use std::cell::Cell;
use std::sync::{Arc, OnceLock};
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
    solids: Option<Solids>,
    hull: Option<Box<convex::Hull>>,
    moments: V,
    orientation: Option<[f32; 4]>,
    /// The body as JSON, from the first time that [`text`] needs it.
    json: OnceLock<Box<RawValue>>,
}
thread_local! {
    static TEXT: Cell<bool> = const { Cell::new(false) };
}
/// Write `v` as compact JSON. Every body is formatted once and copied from then on. The bytes are
/// those of `serde_json::to_vec`. This is for text only: in a `Value`, a number read back from
/// text differs from the one that a float converts to.
pub(crate) fn text(v: &impl Serialize) -> serde_json::Result<Vec<u8>> {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEXT.set(self.0);
        }
    }
    let _reset = Reset(TEXT.replace(true));
    serde_json::to_vec(v)
}
impl SharedBody {
    pub fn new(mut body: Body) -> Result<Self> {
        if body.separate_sections {
            let solids = solids::split(&body)?;
            return Self::of(body, solids);
        }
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
            solids: None,
            hull,
            moments,
            orientation,
            json: OnceLock::new(),
        })))
    }
    /// This body in the shape of these solids. A body that is read back gets the same trees.
    pub fn of(mut body: Body, solids: Solids) -> Result<Self> {
        solids::fill(&mut body, &solids)?;
        body.validate_around(None)?;
        checkpoint::body(&mut body);
        Ok(Self(Arc::new(Definition {
            index: Some(MeshTree::of(solids.iter().map(|(_, s)| s.clone()).collect())),
            solids: Some(solids),
            hull: None,
            moments: motion::inertia(&body),
            orientation: body.inertia_orientation,
            json: OnceLock::new(),
            body,
        })))
    }
    pub fn solids(&self) -> Option<&Solids> {
        self.0.solids.as_ref()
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
        if !TEXT.get() {
            return self.0.body.serialize(s);
        }
        let json = match self.0.json.get() {
            Some(json) => json,
            None => {
                let json = to_raw_value(&self.0.body).map_err(serde::ser::Error::custom)?;
                self.0.json.get_or_init(|| json)
            }
        };
        json.serialize(s)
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
