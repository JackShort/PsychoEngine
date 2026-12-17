//! Accessors for the last submitted palette and mesh. These never resample
//! animation, update the LOD hysteresis, or modify the previous frame.
use super::*;

pub(crate) struct MeasuredBatch<'a> {
    pub range: Range<u32>,
    pub placements: Vec<Placement<'a>>,
}
pub(crate) struct Placement<'a> {
    pub tag: u32,
    matrix: Mat4,
    joints: &'a [Joint],
    shapes: &'a [[u32; 4]],
    pub layer: Option<u32>,
}
impl Placement<'_> {
    pub fn morph_spans(&self) -> impl Iterator<Item = Range<u32>> + '_ {
        self.shapes
            .iter()
            .skip(1)
            .map(|r| r[0]..r[0] + 3 * self.shapes[0][2])
    }
    pub fn apply(
        &self,
        vertex: &ModelVertex,
        index: u32,
        words: u32,
        deltas: &[u8],
    ) -> Result<Vec3, String> {
        let mut p = Vec3::from_array(vertex.pos);
        if let Some((header, rows)) = self.shapes.split_first() {
            let id = index
                .checked_sub(header[0])
                .filter(|&v| v < header[2])
                .ok_or("invalid observation morph vertex")?;
            for row in rows {
                let start = 4 * (row[0] - words + 3 * id) as usize;
                let d: MorphDelta = bytemuck::pod_read_unaligned(
                    deltas
                        .get(start..start + 12)
                        .ok_or("invalid observation displacement")?,
                );
                p += d.displacement(f32::from_bits(row[1])) * f32::from_bits(row[2]);
            }
        }
        if self.joints.is_empty() {
            return Ok(self.matrix.transform_point3(p));
        }
        let skin = vertex
            .joints
            .into_iter()
            .zip(vertex.weights)
            .filter(|(_, w)| *w > 0)
            .map(|(j, w)| self.joints[j as usize].current.transform_point3(p) * (w as f32 / 255.))
            .sum();
        Ok(self.matrix.transform_point3(skin))
    }
}
pub(crate) struct PosedJoint {
    pub tag: u32,
    pub part: usize,
    pub node: usize,
    pub name: String,
    pub parent: Option<usize>,
    pub world: Mat4,
    pub skin: bool,
}

impl Planner {
    fn measurements(&self, low: u32, high: u32, draws:&[(Range<u32>,Range<u32>)]) -> Vec<MeasuredBatch<'_>> {
        draws.iter()
            .filter_map(|(indices,instances)| {
                let placements = self.instances
                    [instances.start as usize..instances.end as usize]
                    .iter()
                    .filter(|v| v.meta[0] >= low && v.meta[0] <= high)
                    .map(|instance| {
                        let [a, b, c] = instance.current;
                        let joints = match instance.meta[1] {
                            0 => &[][..],
                            base => &self.joints[(base - 1) as usize..],
                        };
                        Placement {
                            tag: instance.meta[0],
                            shapes: match instance.meta[3] >> 8 {
                                0 => &[],
                                first => {
                                    let start = (first - 1) as usize;
                                    &self.morphs.rows
                                        [start..=start + self.morphs.rows[start][1] as usize]
                                }
                            },
                            joints,
                            matrix: Mat4::from_cols(a, b, c, Vec4::W).transpose(),
                            layer: (instance.meta[2] < NO_LAYER).then_some(instance.meta[2]),
                        }
                    })
                    .collect::<Vec<_>>();
                (!placements.is_empty()).then(|| MeasuredBatch {
                    range: indices.clone(),
                    placements,
                })
            })
            .collect()
    }
    fn bones(
        &self,
        catalog: &Catalog,
        low: u32,
        high: u32,
        budget: usize,
    ) -> Result<(Vec<PosedJoint>, usize), String> {
        let mut rows = vec![];
        let mut available = 0;
        for (root, mark) in self.roots.iter().zip(&self.marks) {
            if !(low..=high).contains(&root.tag) || mark["status"] == "hidden" {
                continue;
            }
            let parent = Mat4::from_cols_array(
                &serde_json::from_value::<[f32; 16]>(mark["world"].clone())
                    .map_err(|e| e.to_string())?,
            );
            for (part_index, part) in root.parts.iter().enumerate() {
                let rig = &catalog.models[part.slot].rig;
                if part.finish.color[3] <= 0. || part.pose.world.len() != rig.nodes.len() {
                    continue;
                }
                let skin = !rig.skins.is_empty();
                let mut selected = if skin {
                    rig.skins
                        .iter()
                        .flat_map(|s| s.joints.iter().copied())
                        .collect::<BTreeSet<_>>()
                } else {
                    (0..rig.nodes.len()).collect()
                };
                // Character sockets are addressable constant children, not
                // palette entries. Include them in the optional joint audit
                // so an agent can compare attachments against a native pose.
                let socket=|i:usize|rig.nodes[i].matrix.is_some() &&
                    rig.nodes[i].parent.is_some() && rig.nodes[i].name.starts_with("socket.");
                if skin {
                    selected.extend((0..rig.nodes.len()).filter(|&i|socket(i)));
                }
                available += selected.len();
                let root_matrix = parent * part.local;
                for &node in &selected {
                    if rows.len() >= budget {
                        break;
                    }
                    let data = &rig.nodes[node];
                    let mut ancestor = data.parent;
                    while let Some(i) = ancestor {
                        if selected.contains(&i) {
                            break;
                        }
                        ancestor = rig.nodes[i].parent;
                    }
                    rows.push(PosedJoint {
                        tag: root.tag,
                        part: part_index,
                        node,
                        name: data.name.clone(),
                        parent: ancestor,
                        world: root_matrix * part.pose.world[node],
                        skin: skin && !socket(node),
                    });
                }
            }
        }
        Ok((rows, available))
    }
}

impl Visuals {
    pub(crate) fn posed_batches(&self, low: u32, high: u32,draws:&[(Range<u32>,Range<u32>)]) -> Vec<MeasuredBatch<'_>> {
        self.planner.measurements(low, high,draws)
    }
    pub(crate) fn posed_joints(
        &self,
        catalog: &Catalog,
        low: u32,
        high: u32,
        budget: usize,
    ) -> Result<(Vec<PosedJoint>, usize), String> {
        self.planner.bones(catalog, low, high, budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn posed_samples_match_uploaded_rows_and_weights() {
        let matrix =
            Mat4::from_rotation_translation(Quat::from_rotation_y(FRAC_PI_2), vec3(2., 3., 4.));
        let palette = [Mat4::IDENTITY, Mat4::from_translation(Vec3::Y * 3.)].map(|current| Joint {
            current,
            previous: Mat4::IDENTITY,
        });
        let [a, b, c] = rows(matrix);
        let instance = Placement {
            tag: 20,
            layer: None,
            matrix: Mat4::from_cols(a, b, c, Vec4::W).transpose(),
            joints: &palette,
            shapes: &[],
        };
        let mut v = ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::ZERO);
        v.joints = [0, 1, 0, 0];
        v.weights = [85, 170, 0, 0];
        assert!(
            instance
                .apply(&v, 0, 0, &[])
                .unwrap()
                .abs_diff_eq(vec3(3., 5., 4.), 0.00001)
        );
        let rows = [[41, 1, 1, 0], [200, 2f32.to_bits(), 0.25f32.to_bits(), 0]];
        let d = MorphDelta::pack(Vec3::Z * 2., Vec3::ZERO, 2.);
        let shaped = Placement {
            shapes: &rows,
            ..instance
        };
        assert!(
            shaped
                .apply(&v, 41, 200, bytemuck::bytes_of(&d))
                .unwrap()
                .abs_diff_eq(vec3(3.5, 5., 4.), 0.00001)
        );
        assert!(shaped.apply(&v, 42, 200, bytemuck::bytes_of(&d)).is_err());
    }
}
