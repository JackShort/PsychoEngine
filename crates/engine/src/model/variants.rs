//! Identify coincident modules before static batching erases node identity.
//! Accessor bounds are hints in authored coordinates. No payload or external
//! resource is read and no material or geometry is dropped automatically.
use super::*;

#[derive(Clone, Copy)]
struct Box3 {
    min: Vec3,
    max: Vec3,
}
impl Box3 {
    fn size(self) -> Vec3 {
        self.max - self.min
    }
    fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
    fn values(self) -> Value {
        json!({"min":self.min.to_array(),"max":self.max.to_array(),"size":self.size().to_array()})
    }
    fn candidate(self, other: Self) -> bool {
        // Look for walls, props or buildings with aligned origins and large
        // overlap on their two non-thin axes. Reject adjacent wall sections,
        // floors and the usual nested bolt, trim or decal on a larger part.
        let long = self.size().max(other.size()).max_element();
        if long < 1e-6 {
            return false;
        }
        let shared = self.max.min(other.max) - self.min.max(other.min);
        let extent = self.size().min(other.size());
        let larger = self.size().max(other.size());
        let gap = (self.center() - other.center()).abs();
        let mut aligned = 0;
        for i in 0..3 {
            if larger[i] < long * 0.006 {
                if gap[i] > long * 0.005 {
                    return false;
                }
                continue;
            }
            if extent[i] < larger[i] * 0.15 || shared[i] < extent[i] * 0.32 {
                return false;
            }
            if shared[i] > larger[i] * 0.7 && gap[i] <= 0.19 * larger[i] {
                aligned += 1
            }
        }
        aligned >= 2
    }
}
fn transform(
    node: gltf::Node<'_>,
    parent: Mat4,
    depth: u32,
    out: &mut BTreeMap<usize, Mat4>,
) -> Result<()> {
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    ensure!(
        depth <= 96 && world.is_finite() && out.insert(node.index(), world).is_none(),
        "invalid glTF transform or node hierarchy"
    );
    for child in node.children() {
        transform(child, world, depth + 1, out)?;
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Variants {
    boxes: BTreeMap<usize, Box3>,
    matches: BTreeMap<usize, Vec<usize>>,
    pub checked: bool,
}
impl Variants {
    pub fn scene(doc: &gltf::Document, scene: gltf::Scene<'_>, settings: &Value) -> Result<Self> {
        ensure!(
            doc.nodes().len() <= MAX_NODES && doc.meshes().len() <= 4096,
            "model metadata budget exceeded"
        );
        let mut transforms = BTreeMap::new();
        for root in scene.nodes() {
            transform(root, Mat4::IDENTITY, 0, &mut transforms)?;
        }
        let mut result = Self::default();
        let mut total = 0usize;
        for node in doc.nodes() {
            let Some(mesh) = node.mesh() else { continue };
            let Some(world) = transforms.get(&node.index()) else {
                continue;
            };
            if node.skin().is_some()
                || !include_node(settings, node.name().unwrap_or(""), node.index())
            {
                continue;
            }
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = -min;
            for p in mesh.primitives() {
                total += 1;
                ensure!(total <= 65_536, "source primitive metadata budget exceeded");
                let Some(a) = p.get(&gltf::Semantic::Positions) else {
                    continue;
                };
                let read = |v: Option<Value>| {
                    let x: [f32; 3] = serde_json::from_value(v?).ok()?;
                    Some(Vec3::from_array(x)).filter(|q| q.is_finite())
                };
                let (Some(lo), Some(hi)) = (read(a.min()), read(a.max())) else {
                    continue;
                };
                if !hi.cmpge(lo).all() {
                    continue;
                }
                for x in [lo.x, hi.x] {
                    for y in [lo.y, hi.y] {
                        for z in [lo.z, hi.z] {
                            let point = world.transform_point3(Vec3::new(x, y, z));
                            min = min.min(point);
                            max = max.max(point);
                        }
                    }
                }
            }
            if min.is_finite() && max.is_finite() && (max - min).is_finite() {
                result.boxes.insert(node.index(), Box3 { min, max });
            }
        }
        result.checked = result.boxes.len() <= 256;
        if result.checked {
            for (&i, &a) in &result.boxes {
                let overlaps = result
                    .boxes
                    .iter()
                    .filter(|(j, b)| **j != i && a.candidate(**b))
                    .map(|(j, _)| *j)
                    .collect::<Vec<_>>();
                if !overlaps.is_empty() {
                    result.matches.insert(i, overlaps);
                }
            }
        }
        Ok(result)
    }
    pub fn bounds(&self, i: usize) -> Value {
        self.boxes.get(&i).map_or(Value::Null, |b| b.values())
    }
    pub fn related(&self, i: usize) -> &[usize] {
        self.matches.get(&i).map_or(&[], Vec::as_slice)
    }
    pub fn warning(&self) -> Option<String> {
        let (i, others) = self.matches.first_key_value()?;
        Some(format!(
            "Mesh node {i} overlaps node {} at rest. Check for alternative modules before merging. Use settings.nodes to import individual variants. {} nodes flagged.",
            others[0],
            self.matches.len()
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_overlapping_modules_in_parent_space() {
        let raw = serde_json::to_vec(&json!({
            "asset":{"version":"2.0"},
            "scenes":[{"nodes":[0,2,3,4]}],"scene":0,
            "nodes":[{"translation":[-1,0,0],"children":[1]},
                {"mesh":0,"translation":[1,0,0]},
                {"mesh":0,"translation":[0.01,0,0]},
                {"mesh":0,"translation":[3,0,0]},
                {"mesh":0,"translation":[0,0,0.29]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "buffers":[{"byteLength":36,"uri":"mesh.bin"}],
            "bufferViews":[{"buffer":0,"byteLength":36}],
            "accessors":[{"componentType":5126,"count":3,"type":"VEC3","bufferView":0,
                "min":[0,0,0],"max":[3,4,0.25]}]
        }))
        .unwrap();
        let g = gltf::Gltf::from_slice(&raw).unwrap();
        let run = |s: &Value| Variants::scene(&g, g.default_scene().unwrap(), s).unwrap();
        let layout = run(&json!({}));
        assert_eq!(layout.related(1), [2]);
        assert!(layout.related(3).is_empty() && layout.related(4).is_empty());
        assert_eq!(layout.bounds(1)["size"], json!([3.0, 4.0, 0.25]));
        assert!(layout.warning().unwrap().contains("settings.nodes"));
        let subset = run(&json!({"nodes":[1,3,4]}));
        assert!(subset.warning().is_none());
        assert!(subset.bounds(2).is_null())
    }
}
