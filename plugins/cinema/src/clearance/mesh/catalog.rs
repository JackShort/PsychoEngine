//! Read the highest available authored topology. Streamed detail replaces
//! the complete coarse range. Refinement hierarchies contribute leaves only,
//! never parent simplifications or temporary fallback faces.
use super::*;
use art::{
    refinement,
    scene::{Geometry, Manifest},
};
use world::visual::evaluator;

const MAX_PAGES: usize = usize::MAX / 2;
const MAX_FACES: usize = usize::MAX / 2;
type Pages = BTreeMap<u32, Geometry>;

fn pages(dir: &Path, scene: &Manifest) -> Result<Pages> {
    let total = scene
        .pages
        .iter()
        .map(|p| p.size())
        .fold(0usize, usize::saturating_add);
    ensure!(
        total <= MAX_PAGES,
        "meshClearance exceeds the 256 MiB page budget, use clearance for bounds only"
    );
    let mut pages = Pages::new();
    // Baked light has a page as well, and nothing in it to collide with.
    let light = scene.visuals.light.as_ref().map(|l| l.page);
    for page in scene.pages.iter().filter(|p| Some(p.id) != light) {
        let bytes = page.read(|name| anyhow::Ok(fs::read(project::local(dir, &format!("scenery/{name}.mesh"))?)?))?;
        let data = Geometry::decode_for(page, &bytes, true).map_err(anyhow::Error::msg)?;
        if page.id == 0 {
            scene
                .visuals
                .validate_for(&data.visuals, true)
                .map_err(anyhow::Error::msg)?;
            refinement::validate_prototypes(scene, &data).map_err(anyhow::Error::msg)?;
            refinement::validate_models(scene, &data.visuals).map_err(anyhow::Error::msg)?;
        } else {
            refinement::verify_prototype_page(&scene.prototype_hierarchy, page.id, &data)
                .map_err(anyhow::Error::msg)?;
            refinement::verify(
                &scene.visuals.hierarchy,
                page.id,
                &data.visuals.vertices,
                &data.visuals.indices,
            )
            .map_err(anyhow::Error::msg)?;
        }
        ensure!(
            pages.insert(page.id, data).is_none(),
            "duplicate scenery page"
        );
    }
    ensure!(pages.contains_key(&0), "missing sealed foundation");
    for model in &scene.visuals.models {
        if let Some(detail) = &model.detail {
            model
                .validate_detail(
                    &pages
                        .get(&detail.page)
                        .context("missing model detail page")?
                        .visuals,
                )
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(pages)
}

struct Source<'a> {
    data: &'a Pages,
    used: usize,
    scratch: Vec<[Vec3; 3]>,
}
impl Source<'_> {
    fn extend(&mut self, range: [u32; 3], visual: bool, transform: Mat4) -> Result<()> {
        let [page, first, count] = range;
        let page = self.data.get(&page).context("missing fine triangle page")?;
        let list = if visual {
            &page.visuals.indices
        } else {
            &page.mesh.indices
        };
        let indices = list
            .get(first as usize..first as usize + count as usize)
            .context("invalid triangle range")?;
        ensure!(
            indices.len() % 3 == 0 && self.used.saturating_add(indices.len() / 3) <= MAX_FACES,
            "meshClearance has an invalid triangle range"
        );
        self.used += indices.len() / 3;
        self.scratch.reserve(indices.len() / 3);
        let point = |index: u32| -> Result<Vec3> {
            let i = index as usize;
            let point = if visual {
                page.visuals.vertices.get(i).map(|v| v.pos)
            } else {
                page.mesh.verts.get(i).map(|v| v.pos)
            }
            .context("triangle index outside sealed stream")?;
            let p = transform.transform_point3(Vec3::from_array(point));
            ensure!(p.is_finite(), "nonfinite authored triangle");
            Ok(p)
        };
        for ix in indices.chunks_exact(3) {
            let [a, b, c] = [point(ix[0])?, point(ix[1])?, point(ix[2])?];
            if (b - a).cross(c - a).length_squared() > 1e-24 {
                self.scratch.push([a, b, c]);
            }
        }
        Ok(())
    }
    fn leaves(&mut self, g: &refinement::Group, visual: bool, world: Mat4) -> Result<()> {
        for n in g.nodes.iter().filter(|n| n.children[1] == 0) {
            self.extend(n.geometry, visual, world)?;
        }
        Ok(())
    }
    fn commit(&mut self, out: &mut Survey) -> Result<usize> {
        ensure!(
            !self.scratch.is_empty(),
            "meshClearance requires nondegenerate sealed triangles"
        );
        let index = out.trees.len();
        out.trees
            .push(tree::Tree::build(std::mem::take(&mut self.scratch)));
        Ok(index)
    }
}

fn sensor(e: &world::Entity) -> bool {
    e.components.body.as_ref().is_some_and(|b| b.sensor)
        || e.components.collider.as_ref().is_some_and(|b| b.sensor)
}
fn tag(p: &Project, id: u32) -> Result<&str> {
    let index = id.checked_sub(2000).context("invalid prop object tag")? as usize;
    Ok(&p
        .scene
        .entities
        .get(index)
        .context("unknown prop object tag")?
        .id)
}

impl Survey {
    fn place(&mut self, id: &str, model: Mat4, tree: usize) -> Result<()> {
        ensure!(
            model.determinant().abs() > 1e-18 && model.is_finite(),
            "singular object matrix for {id}"
        );
        self.replaced.insert(id.into());
        self.placements.push(Placement {
            id: id.into(),
            world: model.as_dmat4(),
            tree,
        });
        Ok(())
    }
    pub fn load(p: &Project, file: &Path, scene: &Manifest) -> Result<Self> {
        let data = pages(file.parent().context("scenery folder")?, scene)?;
        let base = &data[&0];
        let mut source = Source {
            data: &data,
            used: 0,
            scratch: vec![],
        };
        let mut result = Self::default();
        let mut fallback = BTreeMap::<String, &str>::new();
        let mut omitted = BTreeSet::<String>::new();
        let mut foliage = 0;
        let mut alpha = 0;
        for c in &base.clusters {
            let [first, count, id, page] = c.coarse;
            let owners = if c.fine[2] & art::scene::INSTANCE != 0 {
                let proto = scene
                    .prototypes
                    .iter()
                    .find(|s| s.id == id)
                    .context("missing authored prototype")?;
                proto
                    .instances
                    .iter()
                    .map(|place| -> Result<_> {
                        Ok((tag(p, place.tag)?, Mat4::from_cols_array(&place.matrix)))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                vec![(tag(p, id)?, Mat4::IDENTITY)]
            };
            if owners.is_empty() {
                continue;
            }
            if let Some(g) = scene.prototype_hierarchy.iter().find(|g| g.slot == id) {
                source.leaves(g, false, Mat4::IDENTITY)?;
            } else {
                let range = if page == 0 {
                    [0, first, count]
                } else {
                    let high = data
                        .get(&page)
                        .and_then(|page| page.clusters.iter().find(|c| c.coarse[2] == id))
                        .context("unresolved prop detail cluster")?;
                    [page, high.coarse[0], high.coarse[1]]
                };
                source.extend(range, false, Mat4::IDENTITY)?;
            }
            let index = source.commit(&mut result)?;
            for (name, placement) in owners {
                let entity = p.by_id(name).context("unresolved authored prop")?;
                let kind = entity
                    .components
                    .prop
                    .as_ref()
                    .context("prop binding mismatch")?
                    .kind
                    .as_str();
                if sensor(entity) || kind == "water" {
                    omitted.insert(name.into());
                    continue;
                }
                if matches!(kind, "pine" | "tree" | "shrub" | "banner" | "windmill") {
                    foliage += 1;
                }
                result.place(name, placement, index)?;
            }
        }
        let mut visual_trees = BTreeMap::new();
        acting::instances(p, &scene.visuals, |v| {
            let e = p.by_id(v.entity).context("unknown authored Visual")?;
            let m = &scene.visuals.models[v.slot];
            if sensor(e) || !v.anchor.visible || v.opacity <= 0. {
                omitted.insert(v.entity.into());
                return Ok(());
            }
            let reason = if v.anchor.controller.is_some() && p.game.play.is_some() {
                Some("driven")
            } else if v.visual.clip.is_some() {
                Some("animated")
            } else if m
                .pieces
                .iter()
                .any(|piece| piece.skin.is_some() || piece.morph.is_some())
            {
                Some("skinOrMorph")
            } else {
                None
            };
            if let Some(reason) = reason {
                fallback.insert(v.entity.into(), reason);
                return Ok(());
            }
            if v.visual.material.is_some()
                || v.opacity < 1.
                || m.pieces
                    .iter()
                    .any(|piece| piece.material.blend || piece.material.cutoff > 0.)
            {
                alpha += 1;
            }
            let index = if let Some(index) = visual_trees.get(&v.slot) {
                *index
            } else {
                let mut rest = evaluator::Pose::default();
                m.rig.sample(&base.visuals.keys, None, 0., false, &mut rest);
                for (i, piece) in m.pieces.iter().enumerate() {
                    let local = piece.node.map_or(Mat4::IDENTITY, |i| rest.world[i]);
                    if let Some(g) = scene
                        .visuals
                        .hierarchy
                        .iter()
                        .find(|g| g.slot == v.slot as u32 && g.piece == i as u32)
                    {
                        source.leaves(g, true, local)?;
                    } else {
                        let range = if let Some(detail) = &m.detail {
                            let [first, count] = detail.ranges[i];
                            [detail.page, first, count]
                        } else {
                            [0, piece.first, piece.count]
                        };
                        source.extend(range, true, local)?;
                    }
                }
                let index = source.commit(&mut result)?;
                visual_trees.insert(v.slot, index);
                index
            };
            result.place(v.entity, v.anchor.fallback * v.local, index)
        })?;

        // All-or-nothing replacement per entity. Never combine an exact
        // opening with a second, overlapping proxy for its original bounds.
        result.replaced.extend(omitted.iter().cloned());
        result.replaced.retain(|id| !fallback.contains_key(id));
        result
            .placements
            .retain(|p| result.replaced.contains(&p.id));
        let indexed = result
            .placements
            .iter()
            .map(|p| &p.id)
            .collect::<BTreeSet<_>>();
        let mut reasons = BTreeMap::new();
        for reason in fallback.values() {
            *reasons.entry(*reason).or_insert(0_usize) += 1;
        }
        result.summary = json!({"source":"sealed finest authored triangles","pages":data.len(),
            "sealedBytes":scene.pages.iter().map(|s|s.size()).sum::<usize>(),
            "instances":result.placements.len(),"entities":indexed.len(),"uniqueMeshes":result.trees.len(),
            "closedMeshes":result.trees.iter().filter(|m|m.solid()).count(),
            "uniqueTriangles":result.trees.iter().map(|m|m.len()).sum::<usize>(),
            "placedTriangles":result.placements.iter().map(|p|result.trees[p.tree].len()).sum::<usize>(),
            "animatedSceneryAtRest":foliage,"materialOrAlphaOverrides":alpha,
            "fallbackCounts":reasons,"fallbackExamples":fallback.iter().take(12).collect::<BTreeMap<_,_>>(),
            "hiddenSensorOrWaterEntities":omitted.len(),
            "opacity":"two-sided surface, no texture alpha test"});
        Ok(result)
    }
}
