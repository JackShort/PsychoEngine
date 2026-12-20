//! Upright rest-pose fitting plus explicit chain and custom templates. Geometry
//! tests work on cross sections of the mesh, independent of vertex density.
use super::*;
use art::{Mat3, vec3};
use serde::Deserialize;
use std::collections::HashMap;

#[path = "weight_copies.rs"]
pub(super) mod weight_copies;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    #[serde(rename = "type")]
    mode: String,
    forward: String,
    axis: String,
    segments: usize,
    smooth: u32,
    softness: f32,
    test_pose: bool,
    replace: bool,
    joints: Vec<Guide>,
    zones: Vec<Zone>,
    weight_copies: Vec<weight_copies::Group>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            forward: "+Z".into(),
            axis: "Y".into(),
            segments: 6,
            smooth: 3,
            softness: 0.8,
            test_pose: true,
            replace: false,
            joints: vec![],
            zones: vec![],
            weight_copies: vec![],
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Guide {
    name: String,
    parent: Option<String>,
    position: [f32; 3],
    tip: Option<[f32; 3]>,
    radius: Option<f32>,
}

/// Restrict the solver to anatomical regions or rigid mechanical pieces.
/// UV seams inside a zone are welded for weights as usual. Welding and
/// smoothing never bridge a boundary between two different zones.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Zone {
    pieces: Vec<usize>,
    joints: Vec<String>,
}

struct Zones {
    owner: Vec<usize>,
    allowed: Vec<Vec<bool>>,
    report: Vec<Value>,
}
impl Zones {
    fn new(source: &Source, bones: &[Bone], specs: &[Zone]) -> Result<Self> {
        ensure!(specs.len() <= 256, "use at most 256 rig zones");
        let mut owner = vec![0; source.pieces.len()];
        let mut allowed = vec![vec![true; bones.len()]];
        let mut report = vec![];
        for (zone, spec) in specs.iter().enumerate() {
            ensure!(
                !spec.pieces.is_empty()
                    && !spec.joints.is_empty()
                    && spec.joints.len() <= bones.len(),
                "rig zone {zone} needs pieces and unique joints"
            );
            let mut mask = vec![false; bones.len()];
            for key in &spec.joints {
                let i = key
                    .strip_prefix('#')
                    .and_then(|v| v.parse::<usize>().ok())
                    .or_else(|| bones.iter().position(|bone| bone.name == *key))
                    .filter(|&i| i < bones.len())
                    .with_context(|| format!("unknown rig joint {key} in zone {zone}"))?;
                ensure!(!mask[i], "duplicate rig joint {key} in zone {zone}");
                mask[i] = true;
            }
            let mut vertices = 0usize;
            for &i in &spec.pieces {
                let at = owner
                    .get_mut(i)
                    .with_context(|| format!("unknown piece {i} in rig zone {zone}"))?;
                ensure!(
                    *at == 0,
                    "piece {i} occurs in more than one rig zone or is duplicated"
                );
                *at = zone + 1;
                vertices += source.pieces[i].vertices.len();
            }
            let names = mask
                .iter()
                .zip(bones)
                .filter_map(|(on, b)| on.then_some(&b.name))
                .collect::<Vec<_>>();
            report.push(
                json!({"zone":zone,"pieces":spec.pieces,"joints":names,"vertices":vertices,
                "rigid":spec.joints.len()==1}),
            );
            allowed.push(mask);
        }
        Ok(Self {
            owner,
            allowed,
            report,
        })
    }
}
struct Bone {
    name: String,
    parent: Option<usize>,
    start: Vec3,
    tip: Vec3,
    radius: f32,
    turn: Vec3,
}
#[derive(Default)]
struct Template {
    bones: Vec<Bone>,
}
impl Template {
    fn add(
        &mut self,
        name: &str,
        parent: Option<usize>,
        start: Vec3,
        tip: Vec3,
        radius: f32,
        turn: Vec3,
    ) -> usize {
        let i = self.bones.len();
        self.bones.push(Bone {
            name: name.to_string(),
            parent,
            start,
            tip,
            radius,
            turn,
        });
        i
    }
    fn custom(spec: &[Guide], extent: f32) -> Result<Self> {
        ensure!(
            (1..=256).contains(&spec.len()),
            "provide 1 to 256 custom joints"
        );
        let mut rig = Template::default();
        let mut names = BTreeMap::new();
        for (i, s) in spec.iter().enumerate() {
            ensure!(
                !s.name.is_empty() && s.name.len() <= 160 && !names.contains_key(&s.name),
                "expected unique custom joint names"
            );
            let parent = s
                .parent
                .as_ref()
                .map(|n| {
                    names
                        .get(n)
                        .copied()
                        .context("list a parent joint before its child")
                })
                .transpose()?;
            ensure!(
                (i == 0) == parent.is_none(),
                "custom joints require one root"
            );
            let start = Vec3::from_array(s.position);
            let next = spec
                .iter()
                .find(|k| k.parent.as_ref() == Some(&s.name))
                .map(|k| k.position);
            let tip = Vec3::from_array(s.tip.or(next).unwrap_or(s.position));
            let radius = s
                .radius
                .unwrap_or_else(|| (start.distance(tip) * 0.45).max(extent * 0.03));
            ensure!(
                start.abs().max_element() < 1e6
                    && tip.abs().max_element() < 1e6
                    && (1e-6..=1e5).contains(&radius),
                "invalid custom joint position or radius"
            );
            let axis = (tip - start).normalize_or(Vec3::Y).any_orthonormal_vector();
            let index = rig.add(
                &s.name,
                parent,
                start,
                tip,
                radius,
                axis * if i == 0 { 0. } else { 0.25 },
            );
            names.insert(s.name.clone(), index);
        }
        Ok(rig)
    }
}

fn freeze(source: &mut Source, replace: bool) -> Result<Rig> {
    ensure!(
        replace || source.rig.skins.is_empty() && source.rig.clips.is_empty(),
        "the source already has a rig or clips. Set rig.replace to build a new rig from its bind pose"
    );
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    let m = source.basis.take().unwrap_or(Mat4::IDENTITY);
    for p in &mut source.pieces {
        if let Some(skin) = p.skin.take() {
            for (i, v) in p.vertices.iter_mut().enumerate() {
                let mut xf = Mat4::ZERO;
                for (j, w) in v.joints.into_iter().zip(v.weights) {
                    if w != 0 {
                        xf += pose.joints[pose.starts[skin] + j as usize] * (w as f32 / 255.);
                    }
                }
                let xf = m * xf;
                v.pos = xf.transform_point3(Vec3::from_array(v.pos)).to_array();
                let n = vec3(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32);
                let transform = Mat3::from_mat4(xf).inverse().transpose();
                let normal = transform * n;
                let base = normal.normalize_or(Vec3::Y);
                for target in &mut p.targets {
                    let d = &mut target[i];
                    d.position = xf.transform_vector3(d.position);
                    d.normal = (transform * (n / 127. + d.normal)).normalize_or(base) - base;
                }
                v.normal = normal
                    .normalize_or(Vec3::Y)
                    .extend(0.)
                    .to_array()
                    .map(|x| (x * 127.).round() as i8);
                art::visual::tangent::transform(v, Mat3::from_mat4(xf));
            }
        } else {
            p.bake(m * p.node.map_or(Mat4::IDENTITY, |i| pose.world[i]))?;
        }
        if p.targets.is_empty() {
            p.node = None;
        }
    }
    source.keys.clear();
    Ok(std::mem::take(&mut source.rig))
}

#[derive(Clone, Copy)]
struct Range {
    lo: Vec3,
    hi: Vec3,
}
impl Range {
    fn empty() -> Self {
        Self {
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
        }
    }
    fn add(&mut self, p: Vec3) {
        self.lo = self.lo.min(p);
        self.hi = self.hi.max(p);
    }
    fn mid(self) -> Vec3 {
        (self.lo + self.hi) * 0.5
    }
    fn extent(self) -> Vec3 {
        self.hi - self.lo
    }
    fn valid(self) -> bool {
        self.lo.is_finite() && self.hi.is_finite()
    }
}
struct Shape<'a> {
    source: &'a Source,
    bounds: Range,
    forward: f32,
}
impl Shape<'_> {
    fn sections(&self, axis: usize, at: f32, mut receive: impl FnMut(Vec3, Vec3)) {
        for piece in &self.source.pieces {
            for tri in piece.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]]
                    .map(|i| Vec3::from_array(piece.vertices[i as usize].pos));
                let mut first = None;
                for (u, v) in [(a, b), (b, c), (c, a)] {
                    if (u[axis] < at) == (v[axis] < at) {
                        continue;
                    }
                    let p = u.lerp(v, (at - u[axis]) / (v[axis] - u[axis]));
                    if let Some(other) = first {
                        receive(other, p);
                        break;
                    }
                    first = Some(p);
                }
            }
        }
    }
    fn slice(&self, axis: usize, at: f32) -> Range {
        let mut range = Range::empty();
        self.sections(axis, at, |a, b| {
            range.add(a);
            range.add(b);
        });
        range
    }
    fn y(&self, f: f32) -> f32 {
        self.bounds.lo.y + self.bounds.extent().y * f
    }
    fn feet(&self, level: f32, quadruped: bool) -> Option<[Range; 4]> {
        let mut ranges = [Range::empty(); 4];
        let mut bridge = false;
        let center = self.bounds.mid();
        self.sections(1, self.y(level), |a, b| {
            let group = |p: Vec3| {
                let left = (p.x - center.x) * self.forward > 0.;
                let rear = quadruped && (p.z - center.z) * self.forward < 0.;
                usize::from(left) + 2 * usize::from(rear)
            };
            let k = group(a);
            if k != group(b) {
                bridge = true;
            }
            ranges[k].add(a);
            ranges[k].add(b);
        });
        if bridge
            || ranges[..if quadruped { 4 } else { 2 }]
                .iter()
                .any(|r| !r.valid())
        {
            return None;
        }
        Some(ranges)
    }
    fn humanoid(&self) -> Option<Template> {
        let h = self.bounds.extent().y;
        let size = self.bounds.extent() / h;
        if !(0.32..=1.75).contains(&size.x) || size.z > 0.85 {
            return None;
        }
        let feet = self.feet(0.09, false)?;
        let knees = self.feet(0.27, false).unwrap_or(feet);
        let pelvis = self.slice(1, self.y(0.51));
        let chest = self.slice(1, self.y(0.69));
        let skull = self.slice(1, self.y(0.93));
        if !pelvis.valid() || !chest.valid() || !skull.valid() || skull.extent().x > 0.48 * h {
            return None;
        }
        let hip = pelvis.mid();
        let torso = chest.mid();
        let head = skull.mid();
        let neck = torso.lerp(head, 0.66);
        let spine = hip.lerp(torso, 0.55);
        let mut t = Template::default();
        let p = t.add("pelvis", None, hip, spine, 0.105 * h, Vec3::ZERO);
        let s = t.add("spine", Some(p), spine, torso, 0.096 * h, Vec3::Y * 0.1);
        let c = t.add("chest", Some(s), torso, neck, 0.102 * h, Vec3::Y * 0.08);
        let n = t.add("neck", Some(c), neck, head, 0.038 * h, Vec3::ZERO);
        t.add(
            "head",
            Some(n),
            head,
            head + Vec3::Y * h * 0.065,
            0.08 * h,
            Vec3::Y * 0.28,
        );
        for side in 0..2 {
            let sign = (2. * side as f32 - 1.) * self.forward;
            let suffix = if side == 1 { "l" } else { "r" };
            let ankle = feet[side].mid();
            let knee = knees[side].mid();
            let top = vec3(knee.x, self.y(0.5), hip.z);
            let toe = vec3(ankle.x, self.y(0.033), ankle.z + self.forward * h * 0.083);
            let thigh = t.add(
                &format!("thigh_{suffix}"),
                Some(p),
                top,
                knee,
                0.086 * h,
                Vec3::X * sign * 0.23,
            );
            let lower = t.add(
                &format!("calf_{suffix}"),
                Some(thigh),
                knee,
                ankle,
                0.06 * h,
                Vec3::X * self.forward * 0.18,
            );
            t.add(
                &format!("foot_{suffix}"),
                Some(lower),
                ankle,
                toe,
                0.045 * h,
                Vec3::ZERO,
            );
            let wrist_x = hip.x
                + sign
                    * if sign > 0. {
                        self.bounds.hi.x - hip.x
                    } else {
                        hip.x - self.bounds.lo.x
                    }
                    * 0.88;
            let palm = self.slice(0, wrist_x);
            if !palm.valid() || palm.mid().y < self.y(0.37) {
                return None;
            }
            let shoulder = vec3(torso.x + sign * h * 0.105, self.y(0.793), torso.z);
            let wrist = palm.mid();
            let cross = self.slice(0, (shoulder.x + wrist.x) * 0.5);
            let middle = shoulder.lerp(wrist, 0.52);
            let elbow = if cross.valid() && cross.mid().distance(middle) < h * 0.1 {
                cross.mid()
            } else {
                middle
            };
            let arm = t.add(
                &format!("upperarm_{suffix}"),
                Some(c),
                shoulder,
                elbow,
                0.055 * h,
                -Vec3::Z * sign * 0.46,
            );
            let forearm = t.add(
                &format!("lowerarm_{suffix}"),
                Some(arm),
                elbow,
                wrist,
                0.042 * h,
                -Vec3::Y * sign * 0.63,
            );
            let tip = wrist + (wrist - elbow).normalize_or(Vec3::X * sign) * h * 0.081;
            t.add(
                &format!("hand_{suffix}"),
                Some(forearm),
                wrist,
                tip,
                0.043 * h,
                Vec3::ZERO,
            );
        }
        Some(t)
    }
    fn quadruped(&self) -> Option<Template> {
        let size = self.bounds.extent();
        if size.z < size.y * 0.78 || size.z < size.x * 1.1 {
            return None;
        }
        let feet = self.feet(0.125, true)?;
        let base = self.bounds.mid();
        let back = vec3(
            base.x,
            self.y(0.59),
            (feet[2].mid().z + feet[3].mid().z) * 0.5,
        );
        let chest = vec3(
            base.x,
            self.y(0.59),
            (feet[0].mid().z + feet[1].mid().z) * 0.5,
        );
        let high = self.slice(1, self.y(0.88));
        if !high.valid() {
            return None;
        }
        let head = high.mid();
        let neck = chest.lerp(head, 0.54);
        let spine = back.lerp(chest, 0.5);
        let h = size.y;
        let mut t = Template::default();
        let root = t.add("pelvis", None, back, spine, 0.2 * h, Vec3::ZERO);
        let mid = t.add("spine", Some(root), spine, chest, 0.18 * h, Vec3::Y * 0.06);
        let front = t.add("chest", Some(mid), chest, neck, 0.2 * h, Vec3::ZERO);
        let n = t.add("neck", Some(front), neck, head, 0.135 * h, Vec3::X * 0.18);
        t.add(
            "head",
            Some(n),
            head,
            head + Vec3::Z * self.forward * 0.15 * h,
            0.115 * h,
            Vec3::Y * 0.32,
        );
        let tail = back - Vec3::Z * self.forward * h * 0.16;
        t.add(
            "tail",
            Some(root),
            tail,
            tail - Vec3::Z * self.forward * (size.z * 0.22),
            0.062 * h,
            Vec3::Y * 0.33,
        );
        for (i, foot) in feet.iter().enumerate() {
            let suffix = ["front_r", "front_l", "hind_r", "hind_l"][i];
            let sign = if i == 0 || i == 3 { 1. } else { -1. };
            let ankle = foot.mid();
            let start = vec3(ankle.x, back.y, ankle.z);
            let knee = start.lerp(ankle, 0.55)
                + Vec3::Z * h * 0.045 * self.forward * if i < 2 { -1. } else { 1. };
            let upper = t.add(
                &format!("{suffix}_upper"),
                Some(if i < 2 { front } else { root }),
                start,
                knee,
                0.1 * h,
                Vec3::X * sign * 0.32,
            );
            let lower = t.add(
                &format!("{suffix}_lower"),
                Some(upper),
                knee,
                ankle,
                0.06 * h,
                -Vec3::X * sign * 0.2,
            );
            t.add(
                &format!("{suffix}_paw"),
                Some(lower),
                ankle,
                ankle + vec3(0., -0.08, self.forward * 0.068) * h,
                0.055 * h,
                Vec3::ZERO,
            );
        }
        Some(t)
    }
    fn chain(&self, n: usize, axis: &str) -> Result<Template> {
        ensure!((2..=64).contains(&n), "chain segments must be 2 to 64");
        let dim = match axis.trim_start_matches(['-', '+']) {
            "X" => 0,
            "Y" => 1,
            "Z" => 2,
            _ => bail!("chain axis must be X, Y or Z"),
        };
        let span = self.bounds.extent()[dim];
        ensure!(span > 1e-6, "chain axis is flat");
        let mut points = vec![];
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let t = if axis.starts_with('-') { 1. - t } else { t };
            let slice = self.slice(dim, self.bounds.lo[dim] + t.clamp(0.0001, 0.9999) * span);
            let mut p = if slice.valid() {
                slice.mid()
            } else {
                self.bounds.mid()
            };
            p[dim] = self.bounds.lo[dim] + t * span;
            points.push(p);
        }
        let axis = if dim == 2 { Vec3::X } else { Vec3::Z };
        let mut t = Template::default();
        for i in 0..n {
            t.add(
                &format!("joint_{i}"),
                i.checked_sub(1),
                points[i],
                points[i + 1],
                span * 0.46 / n as f32,
                axis * if i == 0 { 0. } else { 1.2 / (n - 1) as f32 },
            );
        }
        Ok(t)
    }
}

#[derive(Clone, Copy)]
struct Mix {
    joints: [u16; 4],
    values: [u8; 4],
}
impl Mix {
    fn pack(values: &[f32]) -> Result<Self> {
        let mut v = ModelVertex::default();
        weights(
            &mut v,
            values.iter().enumerate().map(|(i, &w)| (i as u16, w)),
            values.len(),
        )?;
        Ok(Self {
            joints: v.joints,
            values: v.weights,
        })
    }
    fn add(self, dst: &mut [f32], factor: f32) {
        for (i, w) in self.joints.into_iter().zip(self.values) {
            dst[i as usize] += w as f32 * (factor / 255.);
        }
    }
}
/// Weld by position for weight computation only. UV and normal seams keep the
/// original vertex records and receive the same quantized influences.
fn bind(source: &mut Source, bones: &[Bone], bounds: Range, options: &Options) -> Result<Value> {
    let span = bounds.extent().max_element();
    let mut shared = HashMap::new();
    let mut points = vec![];
    let mut ids = vec![];
    let zones = Zones::new(source, bones, &options.zones)?;
    let mut region = vec![];
    for (p, &zone) in source.pieces.iter().zip(&zones.owner) {
        let mut list = Vec::with_capacity(p.vertices.len());
        for v in &p.vertices {
            let point = Vec3::from_array(v.pos);
            let key = ((point - bounds.lo) * (1e6 / span))
                .round()
                .as_ivec3()
                .to_array();
            let i = *shared.entry((key, zone as u16)).or_insert_with(|| {
                let i = points.len();
                points.push(point);
                region.push(zone as u16);
                i
            });
            list.push(i);
        }
        ids.push(list);
    }
    ensure!(
        points.len() * bones.len() <= 80_000_000,
        "skin weighting exceeds the vertex by joint budget. Simplify the input"
    );
    let mut scores = vec![0.; bones.len()];
    let mut skin = Vec::with_capacity(points.len());
    for (&p, &zone) in points.iter().zip(&region) {
        let mut closest = f32::MAX;
        for ((score, b), &allowed) in scores
            .iter_mut()
            .zip(bones)
            .zip(&zones.allowed[zone as usize])
        {
            if !allowed {
                *score = f32::INFINITY;
                continue;
            }
            let d = b.tip - b.start;
            let t = ((p - b.start).dot(d) / d.length_squared().max(1e-14)).clamp(0., 1.);
            *score = p.distance_squared(b.start + t * d) / (b.radius * b.radius);
            closest = closest.min(*score);
        }
        for v in &mut scores {
            *v = (-(*v - closest) / (2. * options.softness * options.softness)).exp();
        }
        skin.push(Mix::pack(&scores)?);
    }
    if options.smooth > 0 {
        let mut edges = vec![vec![]; points.len()];
        for (p, list) in source.pieces.iter().zip(&ids) {
            for triangle in p.indices.chunks_exact(3) {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]].map(|i| list[i as usize]);
                for (x, y) in [(a, b), (b, c), (c, a)] {
                    if x != y {
                        edges[x].push(y);
                        edges[y].push(x);
                    }
                }
            }
        }
        for links in &mut edges {
            links.sort_unstable();
            links.dedup();
        }
        let mut next = skin.clone();
        let scale = 1. / (span * 0.08).powi(2);
        for _ in 0..options.smooth {
            for (i, links) in edges.iter().enumerate() {
                scores.fill(0.);
                let mut sum = 0.;
                for &k in links {
                    let w = 1. / (1. + points[i].distance_squared(points[k]) * scale);
                    skin[k].add(&mut scores, w);
                    sum += w;
                }
                if sum > 0. {
                    for score in &mut scores {
                        *score *= 0.34 / sum;
                    }
                }
                skin[i].add(&mut scores, 0.66);
                next[i] = Mix::pack(&scores)?;
            }
            std::mem::swap(&mut skin, &mut next);
        }
    }
    let copies = (!options.weight_copies.is_empty())
        .then(|| weight_copies::apply(&options.weight_copies, &mut ids, &skin));
    let mut linked = vec![0usize; bones.len()];
    let mut histogram = [0usize; 4];
    for ((p, list), &zone) in source.pieces.iter_mut().zip(ids).zip(&zones.owner) {
        p.skin = Some(0);
        for (v, i) in p.vertices.iter_mut().zip(list) {
            let mix = skin[i];
            v.joints = mix.joints;
            v.weights = mix.values;
            let mut n = 0;
            for (j, w) in v.joints.into_iter().zip(v.weights) {
                if w > 0 {
                    ensure!(zones.allowed[zone][j as usize], "weight escaped rig zone");
                    linked[j as usize] += 1;
                    n += 1;
                }
            }
            ensure!(
                n > 0 && v.weights.iter().map(|&w| w as u32).sum::<u32>() == 255,
                "invalid computed vertex weight"
            );
            histogram[n - 1] += 1;
        }
    }
    let unused = bones
        .iter()
        .zip(&linked)
        .filter(|(_, count)| **count == 0)
        .map(|(b, _)| &b.name)
        .collect::<Vec<_>>();
    let mut result = json!({"positions":points.len(),"vertices":source.vertices,"byInfluenceCount":histogram,
        "unusedJoints":unused,"unweighted":0,"quantizedSum":255,"smoothPasses":options.smooth});
    if !zones.report.is_empty() {
        result["zones"] = json!(zones.report);
    }
    if let Some(report) = copies {
        result["weightCopies"] = report;
    }
    Ok(result)
}

pub(super) fn generate(source: &mut Source, value: &Value) -> Result<Value> {
    let options = if let Some(mode) = value.as_str() {
        Options {
            mode: mode.into(),
            ..Default::default()
        }
    } else if let Some(rows) = value.get("weightCopies") {
        ensure!(
            rows.as_array().is_some_and(|groups| groups.iter().all(Value::is_object)),
            "rig.weightCopies must be an array of objects"
        );
        let parsed: Options = serde_json::from_value(value.clone())
            .context("invalid rig with weightCopies. Expected groups of {piece,from,to}")?;
        weight_copies::validate(source, &parsed.weight_copies)?;
        parsed
    } else {
        ensure!(value.is_object(), "rig needs a template name or options object");
        serde_json::from_value(value.clone())?
    };
    ensure!(
        (0.05..=4.).contains(&options.softness) && options.smooth <= 8,
        "rig softness 0.05..4, smooth passes 0..8"
    );
    let forward = match options.forward.as_str() {
        "+Z" | "Z" => 1.,
        "-Z" => -1.,
        _ => bail!("choose +Z or -Z for rig.forward"),
    };
    let previous = freeze(source, options.replace)?;
    let mut bounds = Range::empty();
    for piece in &source.pieces {
        for vertex in &piece.vertices {
            bounds.add(Vec3::from_array(vertex.pos));
        }
    }
    let extent = bounds.extent().max_element();
    ensure!(bounds.valid() && extent > 1e-6, "cannot rig an empty mesh");
    let shape = Shape {
        source,
        bounds,
        forward,
    };
    let selected = match options.mode.as_str() {
        "humanoid" => shape.humanoid().map(|t| ("humanoid", t)),
        "quadruped" => shape.quadruped().map(|t| ("quadruped", t)),
        "auto" => shape
            .humanoid()
            .map(|t| ("humanoid", t))
            .or_else(|| shape.quadruped().map(|t| ("quadruped", t))),
        "chain" => Some(("chain", shape.chain(options.segments, &options.axis)?)),
        "custom" => Some(("custom", Template::custom(&options.joints, extent)?)),
        _ => bail!("rig type must be auto, humanoid, quadruped, chain or custom"),
    };
    let Some((mode, template)) = selected else {
        return fault(
            "unsupported_anatomy",
            "Could not fit the requested upright rest pose. Check Y-up orientation and separated limbs or supply a custom guide",
            json!({
            "requested":options.mode,"size":bounds.extent().to_array(),"bipedFeet":shape.feet(0.09,false).is_some(),
            "quadrupedFeet":shape.feet(0.125,true).is_some(),"supported":["humanoid","quadruped","chain","custom"]}),
        );
    };
    let bones = template.bones;
    let response = bind(source, &bones, bounds, &options)?;
    let mut skin = Skin {
        joints: vec![],
        inverse: vec![],
    };
    let mut test = Clip {
        name: "rig-check".to_string(),
        length: 1.5,
        channels: vec![],
    };
    let mut mappings = vec![];
    for (i, b) in bones.iter().enumerate() {
        let translation = b.start - b.parent.map_or(Vec3::ZERO, |n| bones[n].start);
        source.rig.nodes.push(Node {
            name: b.name.clone(),
            parent: b.parent,
            rest: Local {
                translation: translation.to_array(),
                ..Default::default()
            },
            matrix: None,
        });
        skin.joints.push(i);
        skin.inverse
            .push(Mat4::from_translation(-b.start).to_cols_array());
        mappings.push(json!({"node":i,"name":b.name,"parent":b.parent,"position":b.start.to_array(),"tip":b.tip.to_array(),"radius":b.radius}));
        if options.test_pose && b.turn.length_squared() > 1e-9 {
            test.channels.push(Channel {
                node: i,
                path: Path::Rotation,
                curve: Curve::Linear,
                first: source.keys.len() as u32,
                count: 3,
            });
            for (time, q) in [
                (0., Quat::IDENTITY),
                (0.75, Quat::from_scaled_axis(b.turn)),
                (1.5, Quat::IDENTITY),
            ] {
                source.keys.push(Key {
                    time,
                    value: q.to_array(),
                });
            }
        }
    }
    // Mesh nodes carrying targets remain independently addressable after
    // their bind-space offsets are transferred to a fitted skeleton.
    let mut nodes = BTreeMap::new();
    for (old, targets) in previous.morphs {
        let index = source.rig.nodes.len();
        source.rig.nodes.push(Node {
            name: previous.nodes[old].name.clone(),
            ..Default::default()
        });
        source.rig.morphs.insert(index, targets);
        nodes.insert(old, index);
    }
    for p in &mut source.pieces {
        if let Some(old) = p.node {
            p.node = Some(*nodes.get(&old).context("missing re-rigged morph node")?);
        }
    }
    source.rig.skins.push(skin);
    if !test.channels.is_empty() {
        source.rig.clips.push(test);
    }
    source
        .rig
        .validate(&source.keys)
        .map_err(anyhow::Error::msg)?;
    Ok(
        json!({"type":mode,"requested":options.mode,"bones":mappings,"weights":response,
        "testPose":source.rig.clips.first().map(|c|json!({"clip":c.name,"seconds":0.75}))}),
    )
}
