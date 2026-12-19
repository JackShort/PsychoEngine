//! Local-space acceleration for static and kinematic meshes. The immutable shape
//! and its index are shared across snapshots and staged ticks. Only the authored
//! body is serialized, compared or hashed.
use super::geometry::Bounds;
use super::*;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct SharedBody(Arc<Definition>);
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
            let mut leaves = triangles
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let [a, b, c] = t.map(|k| vec(vertices[usize::from(k)]));
                    let bounds = Bounds {
                        min: a.min(b).min(c),
                        max: a.max(b).max(c),
                    };
                    (i, bounds)
                })
                .collect::<Vec<_>>();
            let radius = vertices
                .iter()
                .map(|&v| vec(v).length_squared())
                .fold(0., f64::max)
                .sqrt();
            Some(MeshTree {
                root: Node::build(&mut leaves),
                radius,
            })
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

#[derive(Debug)]
pub(super) struct MeshTree {
    root: Node,
    /// Greatest distance of a vertex from the local origin. A turning
    /// kinematic mesh moves no point further than its spin times this.
    pub radius: f64,
}

impl MeshTree {
    pub fn bounds(&self) -> Bounds {
        self.root.bounds
    }
    pub fn visit(&self, bounds: Bounds, visit: &mut impl FnMut(usize)) {
        self.root.visit(bounds, visit)
    }
}

#[derive(Debug)]
struct Node {
    bounds: Bounds,
    contents: Contents,
}

#[derive(Debug)]
enum Contents {
    Leaf(Vec<usize>),
    Branches(Box<[Node; 2]>),
}

impl Node {
    fn build(items: &mut [(usize, Bounds)]) -> Self {
        let bounds = items.iter().fold(items[0].1, |b, (_, v)| b.union(*v));
        let contents = if items.len() <= 8 {
            Contents::Leaf(items.iter().map(|(i, _)| *i).collect())
        } else {
            let span = bounds.max - bounds.min;
            let axis = if span.y > span.x && span.y > span.z {
                1
            } else if span.z > span.x {
                2
            } else {
                0
            };
            let key = |b: Bounds| b.min[axis] + b.max[axis];
            items.sort_unstable_by(|a, b| key(a.1).total_cmp(&key(b.1)).then(a.0.cmp(&b.0)));
            let (a, b) = items.split_at_mut(items.len() / 2);
            Contents::Branches(Box::new([Self::build(a), Self::build(b)]))
        };
        Self { bounds, contents }
    }
    fn visit(&self, bounds: Bounds, visit: &mut impl FnMut(usize)) {
        if !self.bounds.intersects(bounds) {
            return;
        }
        match &self.contents {
            Contents::Leaf(indices) => indices.iter().copied().for_each(visit),
            Contents::Branches(children) => {
                children[0].visit(bounds, visit);
                children[1].visit(bounds, visit);
            }
        }
    }
}

#[cfg(test)]
#[path = "moving_mesh_tests.rs"]
mod tests;
