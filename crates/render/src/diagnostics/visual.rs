//! Accessors for the last submitted palette and mesh. These never resample
//! animation, update the LOD hysteresis, or modify the previous frame.
use super::*;
#[path = "vertex_payload.rs"]
mod payload;
pub(crate) use payload::VertexPayload;
use payload::{Stream, descriptors, displaced, shape_span};

pub(crate) struct MeasuredBatch<'a> {
    pub range: Range<u32>,
    pub placements: Vec<Placement<'a>>,
}
pub(crate) struct Placement<'a> {
    pub tag: u32,
    matrix: Mat4,
    joints: &'a [Joint],
    shapes: &'a [[u32; 4]],
    stream: Option<Stream>,
    pub layer: Option<u32>,
}
impl Placement<'_> {
    /// Words the vertices `first..=last` need from a delta buffer of `words`.
    pub fn spans(
        &self,
        first: u32,
        last: u32,
        words: u32,
        into: &mut Vec<Range<u32>>,
    ) -> Result<(), String> {
        if let Some((head, rows)) = self.shapes.split_first() {
            if last.checked_sub(head[0]).is_none_or(|v| v >= head[2]) {
                return Err("invalid observation morph vertex".into());
            }
            for row in rows {
                into.push(shape_span(row[0], head, first..=last, words)?);
            }
        }
        if let Some(stream) = self.stream {
            into.push(stream.span(first, last)?);
        }
        Ok(())
    }

    pub fn apply(
        &self,
        vertex: &ModelVertex,
        index: u32,
        payload: &VertexPayload,
    ) -> Result<Vec3, String> {
        let mut p = Vec3::from_array(vertex.pos);
        if let Some((header, rows)) = self.shapes.split_first() {
            if index.checked_sub(header[0]).is_none_or(|v| v >= header[2]) {
                return Err("invalid observation morph vertex".into());
            }
            for row in rows {
                let Some(at) = displaced(payload, row[0], header[0], index)? else {
                    continue;
                };
                let d: MorphDelta = payload.read(at)?;
                p += d.displacement(f32::from_bits(row[1])) * f32::from_bits(row[2]);
            }
        }
        if !self.joints.is_empty() {
            let mut skin = Vec3::ZERO;
            for (joint, w) in vertex.joints.into_iter().zip(vertex.weights) {
                if w > 0 {
                    let j = self
                        .joints
                        .get(joint as usize)
                        .ok_or("invalid observation joint")?;
                    skin += j.current.transform_point3(p) * (w as f32 / 255.);
                }
            }
            p = skin;
        }
        let world = self.matrix.transform_point3(p);
        match self.stream {
            Some(stream) => stream.position(payload, index, world),
            None => Ok(world),
        }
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
    pub(super) fn measurements(
        &self,
        low: u32,
        high: u32,
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Result<Vec<MeasuredBatch<'_>>, String> {
        let mut batches = Vec::new();
        for (indices, instances) in draws {
            let selected = self
                .instances
                .get(instances.start as usize..instances.end as usize)
                .ok_or("invalid observation instance range")?;
            let mut placements = Vec::new();
            for instance in selected
                .iter()
                .filter(|v| (low..=high).contains(&(v.meta[0] & TAG_MASK)))
            {
                let [a, b, c] = instance.current;
                let joints = match instance.meta[1] & JOINT_MASK {
                    0 => &[][..],
                    base => self
                        .joints
                        .get((base - 1) as usize..)
                        .filter(|palette| !palette.is_empty())
                        .ok_or("missing observation palette")?,
                };
                let (shapes, stream) =
                    descriptors(&self.morphs.rows, instance.meta[3], self.pres_sim.active_draws() > 0)?;
                let layer = instance.meta[2] & 255;
                placements.push(Placement {
                    tag: instance.meta[0] & TAG_MASK,
                    shapes,
                    stream,
                    joints,
                    matrix: Mat4::from_cols(a, b, c, Vec4::W).transpose(),
                    layer: (layer < NO_LAYER).then_some(layer),
                });
            }
            if !placements.is_empty() {
                batches.push(MeasuredBatch {
                    range: indices.clone(),
                    placements,
                });
            }
        }
        Ok(batches)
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
                let socket = |i: usize| {
                    rig.nodes[i].matrix.is_some()
                        && rig.nodes[i].parent.is_some()
                        && rig.nodes[i].name.starts_with("socket.")
                };
                if skin {
                    selected.extend((0..rig.nodes.len()).filter(|&i| socket(i)));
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
    pub(crate) fn posed_batches(
        &self,
        low: u32,
        high: u32,
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Result<Vec<MeasuredBatch<'_>>, String> {
        self.planner.measurements(low, high, draws)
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
    use super::payload::address;
    #[test]
    fn deformation_follows_skin_morph_and_instance_translation() {
        // A shape at descriptor 1 and a tick stream at descriptor 3.
        // The previous presentation address deliberately points elsewhere.
        let rows = [
            [41, 1, 1, 0],
            [9000, 2f32.to_bits(), 0.5f32.to_bits(), 0],
            [40, 80, 4480, 0x100],
            [3, 0.25f32.to_bits(), 0.75f32.to_bits(), 8f32.to_bits()],
        ];
        let (shapes, stream) = descriptors(&rows, 0x8000_0380, true).unwrap();
        let palette = [Joint {
            current: Mat4::from_translation(Vec3::Y * 2.),
            previous: Mat4::IDENTITY,
        }];
        let instance = Placement {
            tag: 7,
            layer: None,
            matrix: Mat4::from_translation(Vec3::X * 3.),
            joints: &palette,
            shapes,
            stream,
        };
        let mut vertex = ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::ZERO);
        vertex.joints = [0; 4];
        vertex.weights = [255, 0, 0, 0];
        let mut spans = Vec::new();
        for _ in 0..2 {
            instance.spans(41, 41, 20_000, &mut spans).unwrap();
        }
        VertexPayload::merge(&mut spans);
        assert_eq!(spans, [96..112, 9000..9003]);
        let pair = [
            [4f32, 0., 0., 1.],
            [0., 1., 0., 1.],
            [0., 0., 2., 0.5],
            [0., 1., 0., 1.],
        ];
        let mut data: Vec<u8> = bytemuck::cast_slice(&pair).to_vec();
        let d = MorphDelta::pack(2. * Vec3::Z, Vec3::ZERO, 2.);
        data.extend_from_slice(bytemuck::bytes_of(&d));
        let payload = VertexPayload::new(spans, data).unwrap();
        let solved = instance.apply(&vertex, 41, &payload).unwrap();
        assert!(solved.abs_diff_eq(vec3(4., 2., 2.75), 1e-5));
        assert!(payload.read::<[f32; 4]>(110).is_err());
        assert!(payload.read::<u32>(4480).is_err());
    }

    #[test]
    fn a_packed_shape_moves_only_the_vertices_in_its_masks() {
        // 65 vertices from 7 on. The shape moves the vertices 1, 33 and 64
        // of them, after a table of two groups at word 30.
        let rows = [
            [7, 1, 65, 0],
            [0x8000_0000 | 30, 1f32.to_bits(), 0.5f32.to_bits(), 0],
        ];
        let instance = Placement {
            tag: 7,
            layer: None,
            matrix: Mat4::IDENTITY,
            joints: &[],
            shapes: &rows,
            stream: None,
        };
        let mut words = vec![2u32, 1 << 1, 1 << 1, 4, 1, 0];
        for step in 1..=3 {
            let d = MorphDelta::pack(Vec3::Y * step as f32 * 0.25, Vec3::ZERO, 1.);
            words.extend(bytemuck::cast::<_, [u32; 3]>(d));
        }
        // The buffer ends with this shape, well before a dense one would.
        let end = 30 + words.len() as u32;
        let mut spans = Vec::new();
        instance.spans(7, 71, end, &mut spans).unwrap();
        assert_eq!(spans, [30..end]);
        let payload = VertexPayload::new(spans, bytemuck::cast_slice(&words).to_vec()).unwrap();
        let vertex = ModelVertex::new(Vec3::X, Vec3::Y, Vec2::ZERO);
        for i in 0..65 {
            let y = [(1, 0.125), (33, 0.25), (64, 0.375)]
                .into_iter()
                .find_map(|(moved, y)| (moved == i).then_some(y));
            let p = instance.apply(&vertex, 7 + i, &payload).unwrap();
            assert!(p.abs_diff_eq(vec3(1., y.unwrap_or(0.), 0.), 1e-4), "{i} {p}");
        }
        assert!(instance.apply(&vertex, 72, &payload).is_err());
        assert!(instance.spans(7, 71, 29, &mut vec![]).is_err());
    }

    #[test]
    fn invalid_descriptor_rejects_the_measurement_without_indexing_past_the_table() {
        let rows = [[7, 640, 0, 0], [0, 1f32.to_bits(), 0, 1f32.to_bits()]];
        for packed in [0x8000_0000, 0x8000_0200, 0xffff_ff80, 0x100] {
            assert!(descriptors(&rows, packed, true).is_err());
        }
        assert!(address(u32::MAX, 1, 16, 2).is_err());
        assert!(address(4, 1, 16, 0).is_err());
        let (plain, _) = descriptors(&rows, 128, true).unwrap();
        assert!(plain.is_empty());
        let (shapes, stream) = descriptors(&rows, 0x8000_0102, true).unwrap();
        assert!(shapes.is_empty());
        let stream = stream.unwrap();
        let base = vec3(3., 4., 0.);
        let sample = |v: [f32; 4]| {
            let bytes = bytemuck::bytes_of(&v).to_vec();
            let data = VertexPayload::new(vec![640..644], bytes).unwrap();
            stream.position(&data, 7, base).unwrap()
        };
        assert_eq!(sample([0., 4., 0., 0.5]), vec3(2.5, 4., 0.));
        assert_eq!(sample([0., 4., 0., 2.]), vec3(2., 4., 0.));
        assert_eq!(sample([f32::NAN, 4., 0., 1.]), base);
        assert_eq!(sample([0., 4., 0., 0.]), base);
        assert_eq!(sample([200001., 4., 0., 1.]), base);
    }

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
            stream: None,
        };
        let mut v = ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::ZERO);
        v.joints = [0, 1, 0, 0];
        v.weights = [85, 170, 0, 0];
        assert!(
            instance
                .apply(&v, 0, &VertexPayload::new(vec![], vec![]).unwrap())
                .unwrap()
                .abs_diff_eq(vec3(3., 5., 4.), 0.00001)
        );
        let rows = [[41, 1, 1, 0], [200, 2f32.to_bits(), 0.25f32.to_bits(), 0]];
        let d = MorphDelta::pack(Vec3::Z * 2., Vec3::ZERO, 2.);
        let data = VertexPayload::new(vec![200..203], bytemuck::bytes_of(&d).to_vec()).unwrap();
        let shaped = Placement {
            shapes: &rows,
            ..instance
        };
        assert!(
            shaped
                .apply(&v, 41, &data)
                .unwrap()
                .abs_diff_eq(vec3(3.5, 5., 4.), 0.00001)
        );
        assert!(shaped.apply(&v, 42, &data).is_err());
    }
}
