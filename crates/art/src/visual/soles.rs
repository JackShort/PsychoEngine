//! Offline pose diagnostics on the actual deformed shoe geometry.
//! Bind only referenced vertices and inspect each piece/vertex pair once.
use super::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoleSurface {
    pub node: String,
    pub vertices: usize,
    /// Signed clearance of the lowest weighted vertex from the support plane, metres.
    pub minimum: f32,
    pub below_two_mm: usize,
    pub position: [f32; 3],
    pub piece: usize,
    pub vertex: u32,
}

pub struct SoleProbe<'a> {
    model: &'a Model,
    mesh: &'a Stream,
    high: bool,
    node: usize,
    indices: Vec<(usize, u32)>,
}
impl<'a> SoleProbe<'a> {
    /// The caller supplies verified model streams. A shoe vertex needs a
    /// majority of its packed weight on the ankle or its descendants.
    /// Also include rigid attachments parented anywhere below the ankle.
    pub fn new(
        model: &'a Model,
        base: &'a Stream,
        detail: Option<&'a Stream>,
        foot: &str,
    ) -> Option<Self> {
        let rig = &model.rig;
        let node = rig.node_index(foot)?;
        let mut inside = vec![false; rig.nodes.len()];
        for (i, n) in rig.nodes.iter().enumerate().skip(node) {
            inside[i] = i == node || n.parent.is_some_and(|j| inside[j]);
        }
        let high = detail.is_some() && model.detail.is_some();
        let mesh = if high { detail? } else { base };
        let mut seen = vec![u32::MAX; mesh.vertices.len()];
        let mut indices = vec![];
        for (k, piece) in model.pieces.iter().enumerate() {
            let skin = piece.skin.map(|i| &rig.skins[i]);
            if !skin.map_or_else(
                || piece.node.is_some_and(|n| inside[n]),
                |s| s.joints.iter().any(|&j| inside[j]),
            ) {
                continue;
            }
            let [at, n] = if high {
                model.detail.as_ref()?.ranges[k]
            } else {
                [piece.first, piece.count]
            };
            for &id in mesh.indices.get(at as usize..(at + n) as usize)? {
                let visited = &mut seen[id as usize];
                if *visited == k as u32 {
                    continue;
                }
                *visited = k as u32;
                if let Some(skin) = skin {
                    let v = &mesh.vertices[id as usize];
                    let w = v
                        .joints
                        .iter()
                        .zip(v.weights)
                        .filter_map(|(&j, w)| {
                            (w > 0 && inside[skin.joints[j as usize]]).then_some(w as u32)
                        })
                        .sum::<u32>();
                    if w < 128 {
                        continue;
                    }
                }
                indices.push((k, id));
            }
        }
        (!indices.is_empty()).then_some(Self {
            model,
            mesh,
            high,
            node,
            indices,
        })
    }

    pub fn measure(&self, matrix: Mat4, pose: &Pose) -> Option<SoleSurface> {
        let row = pose
            .footprints
            .iter()
            .find(|f| self.model.rig.node_index(&f.node) == Some(self.node))?;
        let n = Vec3::from_array(row.normal).try_normalize()?;
        let anchor = Vec3::from_array(row.anchor);
        let mut surface = SoleSurface {
            node: row.node.clone(),
            vertices: self.indices.len(),
            minimum: f32::INFINITY,
            below_two_mm: 0,
            position: [0.; 3],
            piece: 0,
            vertex: 0,
        };
        for &(i, id) in &self.indices {
            let p = &self.model.pieces[i];
            let point = p.deformed(self.mesh, self.high, id, pose).0;
            let local = if let Some(slot) = p.skin {
                let v = &self.mesh.vertices[id as usize];
                let mut result = Vec3::ZERO;
                for (&j, w) in v.joints.iter().zip(v.weights) {
                    if w == 0 {
                        continue;
                    }
                    let m = pose.joints[pose.starts[slot] + j as usize];
                    result += m.transform_point3(point) * (w as f32 / 255.);
                }
                result
            } else {
                pose.world[p.node?].transform_point3(point)
            };
            let world = matrix.transform_point3(local);
            let height = (world - anchor).dot(n);
            if !height.is_finite() {
                return None;
            }
            if height < surface.minimum {
                surface.minimum = height;
                surface.position = world.to_array();
                surface.piece = i;
                surface.vertex = id;
            }
            if height < -0.002 {
                surface.below_two_mm += 1;
            }
        }
        Some(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn majority_contact_includes_rigid_children_and_deforms_before_skinning() {
        let mut model = Model::default();
        let rig = &mut model.rig;
        for (i, name) in ["actor", "ankle", "ball"].into_iter().enumerate() {
            rig.nodes.push(Node {
                name: name.into(),
                parent: i.checked_sub(1),
                ..Default::default()
            });
        }
        rig.nodes[2].rest.translation[1] = 0.004;
        rig.skins.push(Skin {
            joints: vec![0, 1, 2],
            inverse: vec![Mat4::IDENTITY.to_cols_array(); 3],
        });
        rig.morphs.insert(
            0,
            vec![MorphTarget {
                name: "flex".into(),
                weight: 1.,
                wrinkle: [0.; 4],
            }],
        );
        let vertex = |height, weights| ModelVertex {
            weights,
            joints: [0, 1, 2, 0],
            ..ModelVertex::new(Vec3::Y * height, Vec3::Y, Vec2::ZERO)
        };
        let mesh = Stream {
            vertices: vec![
                vertex(0., [127, 64, 64, 0]),
                vertex(-0.2, [128, 63, 64, 0]),
                vertex(-0.005, [255, 0, 0, 0]),
            ],
            indices: vec![0, 0, 1, 2, 2, 2],
            deltas: vec![
                MorphDelta::pack(Vec3::NEG_Y * 0.007, Vec3::ZERO, 0.007),
                MorphDelta::default(),
            ],
            ..Default::default()
        };
        model.pieces = vec![
            Piece {
                node: Some(0),
                skin: Some(0),
                count: 3,
                morph: Some(MorphSpan {
                    first: 0,
                    vertex: 0,
                    vertices: 2,
                    scales: vec![0.007],
                    blocks: vec![],
                    ends: vec![],
                }),
                ..Default::default()
            },
            Piece {
                node: Some(2),
                first: 3,
                count: 3,
                ..Default::default()
            },
        ];
        let mut pose = Pose::default();
        rig.sample(&[], None, 0., false, &mut pose);
        let probe = SoleProbe::new(&model, &mesh, None, "ankle").unwrap();
        let matrix = Mat4::from_translation(Vec3::Y) * Mat4::from_rotation_z(0.4);
        assert!(probe.measure(matrix, &pose).is_none());
        pose.footprints.push(Footprint {
            node: "ankle".into(),
            support: "deck".into(),
            since: 0,
            contact: true,
            weight: 1.,
            solved: true,
            normal: matrix.transform_vector3(Vec3::Y).to_array(),
            anchor: Vec3::Y.to_array(),
            raw_sole: [0.; 3],
            raw_local: [0.; 3],
            world_sole: [0.; 3],
            local: [0.; 3],
            error: 0.,
            angle: 0.,
            toe: None,
        });
        let surface = probe.measure(matrix, &pose).unwrap();
        assert_eq!((surface.vertices, surface.below_two_mm), (2, 1));
        assert_eq!((surface.piece, surface.vertex), (0, 0));
        assert!((surface.minimum - (-0.007 + 0.004 * 64. / 255.)).abs() < 1e-6);
        pose.morphs.get_mut(&0).unwrap()[0] = 0.;
        let rigid = probe.measure(matrix, &pose).unwrap();
        assert_eq!((rigid.piece, rigid.vertex, rigid.below_two_mm), (1, 2, 0));
        assert!((rigid.minimum + 0.001).abs() < 1e-6);
    }
}
