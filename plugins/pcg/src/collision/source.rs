//! Build collision points from the ordinary Visual catalog. This applies the
//! same nested transforms, model correction and bind-pose skinning as play.
use super::*;
use art::visual::{Catalog, Pose, Stream};
use glam::{Mat4, Quat, Vec3};
use std::collections::BTreeMap;
use world::geometry::{MAX_INDICES, MAX_VERTICES};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Source {
    #[serde(default)]
    mesh: Option<Mesh>,
    #[serde(default)]
    visual: Option<Visual>,
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    pub entity: Option<String>,
    #[serde(default)]
    transform: Option<Transform>,
    #[serde(default)]
    coarse: bool,
    #[serde(default)]
    pub settings: FitSettings,
    #[serde(default)]
    #[serde(deserialize_with = "static_body")]
    pub body: Option<Body>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional per-section surface map (`{"0": "wood", "1": "metal"}`)
    /// applied when fitting an exact `mesh` collider.
    #[serde(default)]
    pub section_surfaces: BTreeMap<u16, String>,
}

fn static_body<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Body>, D::Error> {
    use serde::de::Error;
    let mut v = Value::deserialize(d)?;
    if v.is_null() {
        return Ok(None);
    }
    let m = v
        .as_object_mut()
        .ok_or_else(|| D::Error::custom("Expected Body surface and collision settings"))?;
    if m.contains_key("shape") {
        return Err(D::Error::custom("The fit supplies the shape"));
    }
    m.entry("kind").or_insert(json!("static"));
    serde_json::from_value(v)
        .map(Some)
        .map_err(D::Error::custom)
}

fn matrix(t: &Transform) -> Result<Mat4> {
    let q = Quat::from_array(t.rotation);
    let scale = Vec3::from_array(t.scale);
    ensure!(
        (0.999..=1.001).contains(&q.length_squared())
            && scale.is_finite()
            && scale.abs().min_element() > 1e-6
            && scale.abs().max_element() <= 4096.,
        "Invalid collision scale or rotation"
    );
    Ok(Mat4::from_scale_rotation_translation(
        scale,
        q.normalize(),
        Vec3::from_array(t.translation),
    ))
}

fn single(visual: &Visual) -> Entity {
    Entity {
        id: "source".into(),
        name: "source".into(),
        parent: None,
        tags: vec![],
        components: Components {
            visual: Some(visual.clone()),
            ..Default::default()
        },
    }
}

struct Reader {
    catalog: Catalog,
    stream: Stream,
    details: BTreeMap<u32, Stream>,
    ordinal: usize,
    section: u16,
    mesh: Mesh,
    triangle_sections: Vec<u16>,
    coarse: bool,
}
impl Reader {
    fn visit(&mut self, v: &Visual, parent: Mat4) -> Result<()> {
        let local = parent
            * Mat4::from_scale_rotation_translation(
                Vec3::from_array(v.scale),
                Quat::from_array(v.rotation).normalize(),
                Vec3::from_array(v.translation),
            );
        if v.kind != "group" {
            let slot = self.catalog.slots[self.ordinal] as usize;
            self.ordinal += 1;
            let m = &self.catalog.models[slot];
            let correction = m
                .correction
                .as_ref()
                .map_or(Mat4::IDENTITY, Mat4::from_cols_array);
            let model = local * Mat4::from_scale(Vec3::from_array(v.size)) * correction;
            let mut pose = Pose::default();
            m.rig.sample(&self.stream.keys, None, 0., false, &mut pose);
            for (i, part) in m.pieces.iter().enumerate() {
                let section = self.section;
                self.section = self.section.saturating_add(1);
                let (g, [base, count]) = match &m.detail {
                    Some(detail) if !self.coarse => (&self.details[&detail.page], detail.ranges[i]),
                    _ => (&self.stream, [part.first, part.count]),
                };
                ensure!(
                    self.mesh.indices.len() + count as usize <= MAX_INDICES,
                    "Model exceeds the collision source budget. Try coarse geometry"
                );
                let mut mapped = BTreeMap::new();
                for &j in &g.indices[base as usize..][..count as usize] {
                    let index = if let Some(&pos) = mapped.get(&j) {
                        pos
                    } else {
                        let vertex = &g.vertices[j as usize];
                        let p = part.deformed(g, !self.coarse, j, &pose).0;
                        let point = if let Some(skin) = part.skin {
                            vertex
                                .joints
                                .iter()
                                .zip(vertex.weights)
                                .filter(|(_, w)| *w > 0)
                                .map(|(&joint, w)| {
                                    pose.joints[pose.starts[skin] + joint as usize]
                                        .transform_point3(p)
                                        * (w as f32 / 255.)
                                })
                                .sum()
                        } else {
                            part.node.map_or(p, |n| pose.world[n].transform_point3(p))
                        };
                        let index = self.mesh.positions.len();
                        ensure!(
                            index < MAX_VERTICES,
                            "Model exceeds the collision point budget. Try coarse geometry"
                        );
                        self.mesh
                            .positions
                            .push(model.transform_point3(point).to_array());
                        self.mesh.uv.push(vertex.uv);
                        mapped.insert(j, index as u32);
                        index as u32
                    };
                    self.mesh.indices.push(index);
                }
                self.triangle_sections
                    .extend(std::iter::repeat_n(section, (count as usize) / 3));
            }
        }
        for part in &v.parts {
            self.visit(part, local)?;
        }
        Ok(())
    }
}

impl Source {
    pub fn build(&self, root: Option<&Path>, p: &Project) -> Result<(Mesh, Vec<u16>, Value)> {
        let origin = self
            .transform
            .as_ref()
            .map(matrix)
            .transpose()?
            .unwrap_or(Mat4::IDENTITY);
        let (visual, m) = match (&self.mesh, &self.visual, &self.asset, &self.entity) {
            (Some(mesh), None, None, None) => {
                let mut out = mesh.clone();
                for v in &mut out.positions {
                    *v = origin.transform_point3(Vec3::from_array(*v)).to_array()
                }
                return Ok((out, vec![], json!({"type":"mesh","assets":[]})));
            }
            (None, Some(visual), None, None) => (visual.clone(), origin),
            (None, None, Some(asset), None) => (
                Visual {
                    kind: "model".into(),
                    asset: Some(asset.clone()),
                    ..Default::default()
                },
                origin,
            ),
            (None, None, None, Some(id)) => {
                ensure!(
                    self.transform.is_none(),
                    "An entity already has a world transform"
                );
                let e = p.by_id(id).context("Unknown collision source entity")?;
                let visual = e
                    .components
                    .visual
                    .as_ref()
                    .context("Collision source entity has no Visual")?
                    .clone();
                (visual, art::scene::entity_matrix(p, e))
            }
            _ => bail!("Choose one collision source among mesh, entity, asset or visual"),
        };
        checked(visual.validate(p))?;
        let mut project = engine::project::template("blank")?;
        project.scene.entities = vec![single(&visual)];
        project.assets = p
            .assets
            .iter()
            .filter(|(k, _)| visual.uses(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut assets = vec![];
        for (name, asset) in &project.assets {
            if asset.format != "surface" {
                assets.push(json!({
                    "id": name,
                    "digest": asset.digest,
                    "format": asset.format,
                    "author": asset.author,
                    "license": asset.license,
                    "distribute": asset.distribute,
                    "credits": engine::provenance::collision_credits(asset)
                }));
            }
        }
        let mut info = json!({
            "type": "visual",
            "visual": world::fingerprint(&visual),
            "pose": "bind",
            "coarse": self.coarse,
            "assets": assets
        });
        if let Some(id) = &self.entity {
            info["type"] = json!("entity");
            info["entity"] = json!(id);
            info["matrix"] = json!(m.to_cols_array());
        } else if let Some(id) = &self.asset {
            info["type"] = json!("asset");
            info["asset"] = json!(id);
        }
        let mut reader = Reader {
            catalog: Default::default(),
            stream: Default::default(),
            details: Default::default(),
            ordinal: 0,
            section: 0,
            mesh: Default::default(),
            triangle_sections: vec![],
            coarse: self.coarse,
        };
        let (models, prototypes) = if assets.is_empty() {
            (Default::default(), Default::default())
        } else {
            let root = root.context("Regenerate asset collisions with geometry.fit")?;
            let mut prototypes = engine::assets::meshes(root, &project)?;
            if self.coarse {
                for (key, _) in project
                    .assets
                    .iter()
                    .filter(|(_, a)| a.format == "prototype")
                {
                    let low = prototypes
                        .remove(&format!("{key}~base"))
                        .context("Missing base model")?;
                    prototypes.insert(key.clone(), low);
                }
            }
            (
                engine::model::pipeline::for_project(root, &project)?.models,
                prototypes,
            )
        };
        reader.details = checked(art::visual::compile(
            &project,
            &prototypes,
            models,
            &mut reader.catalog,
            &mut reader.stream,
        ))?;
        reader.visit(&visual, m)?;
        Ok((reader.mesh, reader.triangle_sections, info))
    }
}
