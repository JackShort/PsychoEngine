//! Fit skinned donor material sections into the body's existing palettes.
//! A name match alone cannot establish compatibility. Check the mapped
//! hierarchy, landmarks and the bind transform of every weighted joint.
use super::*;

struct Palette {
    destination: usize,
    joints: BTreeMap<u16, u16>,
    transform: Mat4,
}

pub(super) struct Fit<'a> {
    body: &'a Rig,
    body_rest: &'a Pose,
    source: &'a Rig,
    source_rest: Pose,
    body_fit: Mat4,
    donor_fit: Mat4,
    roles: &'a BTreeMap<String, usize>,
    explicit: BTreeMap<usize, usize>,
    by_name: BTreeMap<String, Vec<usize>>,
    valid: BTreeSet<usize>,
    tolerance: f32,
    mapped: BTreeMap<usize, usize>,
    worst: f32,
    residual: f32,
}

fn ancestor(rig: &Rig, node: usize, filter: &BTreeSet<usize>) -> Option<usize> {
    let mut current = rig.nodes[node].parent;
    while let Some(i) = current {
        if filter.contains(&i) {
            return Some(i);
        }
        current = rig.nodes[i].parent;
    }
    None
}

impl<'a> Fit<'a> {
    pub(super) fn new(
        body: &'a Imported,
        rest: &'a Pose,
        kit: &'a Skeleton,
        donor: &'a Imported,
        place: Mat4,
        part: &Part,
    ) -> Result<Self> {
        let rig = &body.model.rig;
        let source = &donor.model.rig;
        let valid = rig
            .skins
            .iter()
            .flat_map(|s| s.joints.iter().copied())
            .collect::<BTreeSet<_>>();
        ensure!(!valid.is_empty(), "an outfit requires a skinned body");
        ensure!(
            part.map.len() <= MAX_NODES,
            "too many explicit joint matches"
        );
        let mut explicit = BTreeMap::new();
        for (name, dst) in &part.map {
            let a = source
                .node_index(name)
                .with_context(|| format!("unknown or ambiguous donor node {name}"))?;
            let b = if let Some(role) = dst.strip_prefix('@') {
                kit.roles.get(role).copied()
            } else {
                rig.node_index(dst)
            }
            .with_context(|| format!("unknown or ambiguous body node {dst}"))?;
            ensure!(
                explicit.insert(a, b).is_none(),
                "duplicate donor mapping {name}"
            );
        }
        let mut by_name = BTreeMap::<String, Vec<usize>>::new();
        for &i in &valid {
            by_name
                .entry(retarget::canonical(&rig.nodes[i].name))
                .or_default()
                .push(i);
        }
        let mut pose = Pose::default();
        source.sample(&donor.stream.keys, None, 0., false, &mut pose);
        let donor_fit = place * correction(&donor.model);
        Ok(Fit {
            body: rig,
            body_rest: rest,
            source,
            source_rest: pose,
            body_fit: correction(&body.model),
            donor_fit,
            roles: &kit.roles,
            explicit,
            by_name,
            valid,
            tolerance: part.tolerance,
            mapped: BTreeMap::new(),
            worst: 0.,
            residual: 0.,
        })
    }
    fn resolve(&self, src: usize) -> Result<usize> {
        if let Some(&i) = self.explicit.get(&src) {
            return Ok(i);
        }
        let name = &self.source.nodes[src].name;
        if !name.is_empty() && !name.starts_with('#') && self.source.node_index(name) == Some(src) {
            if let Some(i) = self.body.node_index(name) {
                return Ok(i);
            }
        }
        if let Some(role) = controls::anatomical(name) {
            if let Some(&i) = self.roles.get(&role) {
                return Ok(i);
            }
        }
        let canonical = retarget::canonical(name);
        if !canonical.is_empty() {
            if let Some([i]) = self.by_name.get(&canonical).map(Vec::as_slice) {
                return Ok(*i);
            }
        }
        bail!(
            "ambiguous or missing match for donor node #{src} ({name}). Provide an explicit map entry"
        )
    }
    fn joint(&mut self, src: usize) -> Result<usize> {
        if let Some(&j) = self.mapped.get(&src) {
            return Ok(j);
        }
        let node = self.resolve(src)?;
        let name = &self.source.nodes[src].name;
        ensure!(
            self.valid.contains(&node),
            "body node {} is not in a skin palette",
            self.body.nodes[node].name
        );
        ensure!(
            !self.mapped.values().any(|&v| v == node),
            "two weighted donor joints match body node #{node}"
        );
        let a = (self.donor_fit * self.source_rest.world[src])
            .w_axis
            .truncate();
        let b = (self.body_fit * self.body_rest.world[node])
            .w_axis
            .truncate();
        let error = a.distance(b);
        ensure!(
            error <= self.tolerance,
            "bind landmark {name} is {error:.6} m from the body joint, exceeding {:.6} m",
            self.tolerance
        );
        self.worst = self.worst.max(error);
        self.mapped.insert(src, node);
        Ok(node)
    }
    fn palette(&mut self, parts: &[RawPiece; 2], skin: usize) -> Result<Palette> {
        let mut used = BTreeSet::new();
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        for p in parts {
            for v in &p.vertices {
                lo = lo.min(v.pos.into());
                hi = hi.max(v.pos.into());
                for (&j, w) in v.joints.iter().zip(v.weights) {
                    if w > 0 {
                        used.insert(j);
                    }
                }
            }
        }
        ensure!(!used.is_empty(), "outfit has no weighted joints");
        let mut mapped = BTreeMap::new();
        for i in used {
            let src = self.source.skins[skin].joints[i as usize];
            mapped.insert(i, self.joint(src)?);
        }
        let (destination, joints) = self
            .body
            .skins
            .iter()
            .enumerate()
            .find_map(|(index, s)| {
                let mut map = BTreeMap::new();
                for (&src, &dst) in &mapped {
                    let offset = s.joints.iter().position(|&i| i == dst)?;
                    map.insert(src, u16::try_from(offset).ok()?);
                }
                Some((index, map))
            })
            .context("all weighted donor joints must share a body skin")?;
        let mut transform = None;
        for (&a, &b) in &joints {
            let from = self.donor_fit
                * self.source_rest.joints[self.source_rest.starts[skin] + a as usize];
            let to = self.body_fit
                * self.body_rest.joints[self.body_rest.starts[destination] + b as usize];
            ensure!(
                from.determinant().abs() > 1e-25 && to.determinant().abs() > 1e-25,
                "singular outfit bind matrix"
            );
            let m = *transform.get_or_insert_with(|| to.inverse() * from);
            // One vertex can blend several joints, so every bind transform
            // must agree across the entire material section. Check its eight
            // corners in fitted metres, including rotations and unit scale.
            for k in 0..8 {
                let corner = Vec3::new(
                    if k & 1 == 0 { lo.x } else { hi.x },
                    if k & 2 == 0 { lo.y } else { hi.y },
                    if k & 4 == 0 { lo.z } else { hi.z },
                );
                let e = from
                    .transform_point3(corner)
                    .distance((to * m).transform_point3(corner));
                ensure!(
                    e <= 0.00025,
                    "outfit skin inverse binds disagree by {e:.6} m on joint {a}"
                );
                self.residual = self.residual.max(e);
            }
        }
        Ok(Palette {
            destination,
            joints,
            transform: transform.context("empty outfit palette")?,
        })
    }
    pub(super) fn bind(&mut self, parts: &mut [RawPiece; 2]) -> Result<()> {
        let skin = parts[0]
            .skin
            .context("rigid material section needs a socket. Limit pieces for mixed donors")?;
        let palette = self.palette(parts, skin)?;
        // The body owns the animation clocks. Matching corrective blend
        // shapes may share a pre-existing morph node and target order.
        let node = if parts[0].targets.is_empty() {
            None
        } else {
            let from = parts[0].node.context("outfit morph group has no node")?;
            let to = self.resolve(from)?;
            let dst = self
                .body
                .morphs
                .get(&to)
                .context("body lacks matching outfit morph targets")?;
            ensure!(
                dst.iter()
                    .map(|t| &t.name)
                    .eq(self.source.morphs[&from].iter().map(|t| &t.name)),
                "outfit morph names or order do not match the body"
            );
            Some(to)
        };
        for p in parts {
            p.bake(palette.transform)?;
            p.node = node;
            p.skin = Some(palette.destination);
            for v in &mut p.vertices {
                for (j, w) in v.joints.iter_mut().zip(v.weights) {
                    *j = if w > 0 { palette.joints[j] } else { 0 };
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Value> {
        let from = self.mapped.keys().copied().collect::<BTreeSet<_>>();
        let to = self.mapped.values().copied().collect::<BTreeSet<_>>();
        for (&x, &y) in &self.mapped {
            let parent = ancestor(self.source, x, &from).map(|k| self.mapped[&k]);
            ensure!(
                parent == ancestor(self.body, y, &to),
                "weighted joint ancestry differs at donor node {}",
                self.source.nodes[x].name
            );
        }
        Ok(
            json!({"mode":"skin","weightedJoints":self.mapped.len(),"maxLandmarkError":self.worst,
            "maxBindResidual":self.residual,"tolerance":self.tolerance}),
        )
    }
}
