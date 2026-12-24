//! Import-time motion features, sampled after fitting, root extraction and
//! retargeting. Samples include both endpoints. No per-frame disk I/O.
use super::*;
use serde::Deserialize;
use world::visual::{
    Foot, Gait, GaitRig, GaitSample, GaitTrack, MAX_MOTION_SAMPLES, Motion, MotionIndex,
};

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct ClipProfile {
    kind: Option<Gait>,
    looping: Option<bool>,
    velocity: Option<[f32; 2]>,
    yaw: Option<f32>,
    path: Option<Vec<[f32; 4]>>,
    contacts: BTreeMap<String, Vec<[f32; 2]>>,
    follow_joint: BTreeMap<String, f32>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Endpoint {
    node: String,
    sole: Option<f32>,
    forward: Option<[f32; 3]>,
    toe: Option<String>,
}
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Profile {
    fps: u32,
    pelvis: Option<String>,
    feet: Option<Vec<Endpoint>>,
    features: Option<Vec<String>>,
    clips: Option<BTreeMap<String, ClipProfile>>,
    contact_height: f32,
    contact_speed: f32,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            fps: 24,
            pelvis: None,
            feet: None,
            features: None,
            clips: None,
            contact_height: 0.055,
            contact_speed: 0.42,
        }
    }
}

fn transverse(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}
fn unique(rig: &Rig, name: &str) -> Result<usize> {
    rig.node_index(name)
        .with_context(|| format!("locomotion needs a unique node {name} or its #index"))
}
fn label(rig: &Rig, i: usize) -> String {
    let name = &rig.nodes[i].name;
    if !name.is_empty() && rig.node_index(name) == Some(i) {
        name.clone()
    } else {
        format!("#{i}")
    }
}
fn anatomical(rig: &Rig, name: &str) -> Option<String> {
    let mut nodes = rig
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| prep::retarget::canonical(&n.name) == name);
    let (i, _) = nodes.next()?;
    nodes.next().is_none().then(|| label(rig, i))
}
fn id_for(rig: &Rig, name: &str) -> Result<String> {
    anatomical(rig, name).with_context(|| {
        format!(
            "no unique anatomical role {name}. Supply settings.locomotion.pelvis and feet by node"
        )
    })
}
struct Landmarks {
    rig: GaitRig,
    nodes: Vec<usize>,
}
impl Landmarks {
    fn resolve(source: &Source, matrix: Mat4, low: Vec3, config: &mut Profile) -> Result<Self> {
        let rig = &source.rig;
        let pelvis = match config.pelvis.take() {
            Some(name) => name,
            None => id_for(rig, "pelvis")?,
        };
        let hips = unique(rig, &pelvis)?;
        ensure!(
            rig.nodes[hips].matrix.is_none(),
            "locomotion needs a TRS pelvis"
        );
        let mut nodes = vec![hips];
        let mut pose = Pose::default();
        rig.sample(&source.keys, None, 0., false, &mut pose);
        let transform = |i: usize| matrix * pose.world[i];
        let point = |i: usize| transform(i).w_axis.truncate();
        let endpoints = match config.feet.take() {
            Some(v) => v,
            None => ["footl", "footr"]
                .iter()
                .map(|name| {
                    Ok(Endpoint {
                        node: id_for(rig, name)?,
                        sole: None,
                        forward: None,
                        toe: None,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        };
        ensure!(
            (1..=4).contains(&endpoints.len()),
            "select one to four feet"
        );
        let features = config.features.take().unwrap_or_else(|| {
            ["handl", "handr", "head"]
                .into_iter()
                .filter_map(|s| anatomical(rig, s))
                .collect()
        });
        ensure!(
            features.len() + endpoints.len() < 16,
            "maximum 16 locomotion landmarks including pelvis and feet"
        );
        let mut feet = vec![];
        for e in endpoints {
            let ankle = unique(rig, &e.node)?;
            let joint = rig.nodes[ankle]
                .parent
                .context("foot needs a knee parent")?;
            let root = rig.nodes[joint].parent.context("knee needs a hip parent")?;
            ensure!(
                [root, joint, ankle]
                    .iter()
                    .all(|&i| rig.nodes[i].matrix.is_none()),
                "foot chain must contain TRS nodes"
            );
            let mut parent = rig.nodes[root].parent;
            while parent.is_some() && parent != Some(hips) {
                parent = rig.nodes[parent.unwrap()].parent
            }
            ensure!(
                parent.is_some(),
                "{} chain root must descend from the pelvis",
                e.node
            );
            let to_foot = transform(ankle);
            ensure!(
                to_foot.determinant().abs() > 1e-22,
                "invalid ankle transform"
            );
            let to_local = to_foot.inverse();
            let height = e.sole.unwrap_or_else(|| (point(ankle).y - low.y).max(0.));
            ensure!(
                (0.0..=4.).contains(&height),
                "set sole height in metres, from ankle centre to floor"
            );
            let toe = match &e.toe {
                Some(name) => Some(unique(rig, name)?),
                None => rig.nodes.iter().position(|n| {
                    n.parent == Some(ankle)
                        && ["toe", "ball"]
                            .iter()
                            .any(|word| n.name.to_ascii_lowercase().contains(word))
                }),
            };
            let bend = point(joint) - point(root).lerp(point(ankle), 0.5);
            let horizontal = |v: Vec3| Vec3::new(v.x, 0., v.z);
            let forward = e
                .forward
                .map(Vec3::from_array)
                .or_else(|| toe.and_then(|t| horizontal(point(t) - point(ankle)).try_normalize()))
                .unwrap_or_else(|| {
                    if horizontal(bend).length() > 0.01 {
                        horizontal(bend)
                    } else {
                        Vec3::Z
                    }
                });
            let forward = forward
                .try_normalize()
                .context("nonzero knee direction required")?;
            let up = to_local.transform_vector3(Vec3::Y);
            ensure!(
                point(root).distance(point(joint)) > 0.0001
                    && point(joint).distance(point(ankle)) > 0.0001,
                "zero-length leg"
            );
            nodes.push(ankle);
            feet.push(Foot {
                node: e.node,
                toe: e.toe,
                root: label(rig, root),
                joint: label(rig, joint),
                sole: (-up * height).to_array(),
                up: up.normalize().to_array(),
                height,
                forward: forward.to_array(),
            })
        }
        for feature in &features {
            nodes.push(unique(rig, feature)?)
        }
        ensure!(
            nodes.iter().collect::<BTreeSet<_>>().len() == nodes.len(),
            "locomotion landmarks must be distinct"
        );
        Ok(Self {
            rig: GaitRig {
                pelvis,
                feet,
                features,
            },
            nodes,
        })
    }

    fn sample(&self, source: &Source, matrix: Mat4, i: usize, n: usize) -> Result<Vec<Vec<Vec3>>> {
        let c = &source.rig.clips[i];
        let mut pose = Pose::default();
        let mut points = Vec::with_capacity(n + 1);
        for frame in 0..=n {
            let t = c.length * frame as f32 / n as f32;
            source
                .rig
                .sample(&source.keys, Some(i), t, false, &mut pose);
            let mut row = Vec::with_capacity(self.nodes.len());
            for (j, &node) in self.nodes.iter().enumerate() {
                let offset = if j > 0 && j <= self.rig.feet.len() {
                    self.rig.feet[j - 1].sole.into()
                } else {
                    Vec3::ZERO
                };
                let p = (matrix * pose.world[node]).transform_point3(offset);
                ensure!(
                    p.is_finite() && p.abs().max_element() < 32.767,
                    "{} landmarks must fit ±32.76 m. Fit the character and strip root displacement first",
                    c.name
                );
                row.push(p);
            }
            points.push(row)
        }
        Ok(points)
    }
}

fn classify(name: &str) -> Gait {
    let s = name.to_ascii_lowercase();
    for (words, kind) in [
        (&["start", "begin"][..], Gait::Start),
        (&["stop", "brake"], Gait::Stop),
        (&["turn", "pivot"], Gait::Turn),
        (
            &[
                "walk", "run", "sprint", "trot", "gallop", "strafe", "jog", "cycle",
            ],
            Gait::Cycle,
        ),
        (&["idle", "stand", "rest"], Gait::Idle),
    ] {
        if words.iter().any(|w| s.contains(w)) {
            return kind;
        }
    }
    Gait::Action
}
fn infer_velocity(points: &[Vec<Vec3>], dt: f32, feet: usize) -> Vec2 {
    let mut hints = vec![];
    for foot in 1..=feet {
        let low = points.iter().map(|p| p[foot].y).fold(f32::MAX, f32::min);
        for pair in points.windows(2) {
            if pair[0][foot].y.max(pair[1][foot].y) < low + 0.043 {
                hints.push(transverse(pair[0][foot] - pair[1][foot]) / dt)
            }
        }
    }
    if hints.is_empty() {
        return Vec2::ZERO;
    }
    let mid = hints.len() / 2;
    hints.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
    let x = hints[mid].x;
    hints.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
    Vec2::new(x, hints[mid].y)
}

struct Stride {
    path: Vec<Vec3>,
    source: &'static str,
}
impl Stride {
    fn build(
        c: &ClipProfile,
        kind: Gait,
        length: f32,
        root: &[[f32; 3]],
        points: &[Vec<Vec3>],
        feet: usize,
    ) -> Result<Self> {
        let n = points.len() - 1;
        let dt = length / n as f32;
        if let Some(keys) = &c.path {
            ensure!(
                c.velocity.is_none()
                    && c.yaw.is_none()
                    && (2..=4097).contains(&keys.len())
                    && keys[0] == [0.; 4]
                    && (keys.last().unwrap()[0] - length).abs() < 0.001
                    && keys.windows(2).all(|v| v[0][0] < v[1][0]),
                "path must span the clip with increasing [time,x,z,yaw] keys from zero, without velocity/yaw overrides"
            );
            let path = (0..=n)
                .map(|i| {
                    let time = i as f32 * dt;
                    let j = keys
                        .partition_point(|k| k[0] <= time)
                        .clamp(1, keys.len() - 1);
                    let row = |k: usize| Vec3::new(keys[k][1], keys[k][2], keys[k][3]);
                    row(j - 1).lerp(
                        row(j),
                        ((time - keys[j - 1][0]) / (keys[j][0] - keys[j - 1][0])).clamp(0., 1.),
                    )
                })
                .collect();
            return Ok(Self {
                path,
                source: "path",
            });
        }
        let from_root = root.len() > 1 && c.velocity.is_none();
        let (velocity, source) = if from_root {
            (Vec2::ZERO, "root")
        } else if let Some(v) = c.velocity {
            (v.into(), "velocity")
        } else if matches!(kind, Gait::Start | Gait::Stop | Gait::Cycle) {
            (infer_velocity(points, dt, feet), "inferred")
        } else {
            (Vec2::ZERO, "stationary")
        };
        let path = (0..=n)
            .map(|i| {
                let u = i as f32 / n as f32;
                let p = if from_root {
                    let idx = u * (root.len() - 1) as f32;
                    let j = (idx as usize).min(root.len() - 2);
                    transverse(Vec3::from_array(root[j]).lerp(root[j + 1].into(), idx - j as f32))
                } else {
                    let elapsed = match kind {
                        Gait::Start => 0.5 * u * u,
                        Gait::Stop => u - 0.5 * u * u,
                        _ => u,
                    };
                    velocity * elapsed * length
                };
                p.extend(c.yaw.unwrap_or(0.) * u)
            })
            .collect();
        Ok(Self { path, source })
    }
    fn transformed(&self, i: usize, p: Vec3) -> Vec2 {
        let path = self.path[i];
        let (s, c) = path.z.sin_cos();
        Vec2::new(path.x + c * p.x + s * p.z, path.y + c * p.z - s * p.x)
    }
}
fn contacts(
    settings: &Profile,
    config: &ClipProfile,
    rig: &GaitRig,
    stride: &Stride,
    points: &[Vec<Vec3>],
    length: f32,
) -> Result<Vec<u8>> {
    let n = points.len() - 1;
    let dt = length / n as f32;
    let mut mask = vec![0; n + 1];
    ensure!(
        config
            .contacts
            .keys()
            .all(|name| rig.feet.iter().any(|f| &f.node == name)),
        "contacts must use declared ankle node names"
    );
    let speed = stride.path[n].truncate().length() / length;
    for (j, foot) in rig.feet.iter().enumerate() {
        if let Some(spans) = config.contacts.get(&foot.node) {
            ensure!(
                spans.len() <= 4096
                    && spans
                        .iter()
                        .all(|&[a, b]| a >= 0. && a <= b && b <= length + 1e-4),
                "foot contacts must be intervals in clip seconds"
            );
            for (i, bits) in mask.iter_mut().enumerate() {
                let t = i as f32 * dt;
                if spans.iter().any(|&[a, b]| a <= t + 1e-5 && t <= b + 1e-5) {
                    *bits |= 1 << j
                }
            }
            continue;
        }
        let floor = points.iter().map(|p| p[j + 1].y).fold(f32::MAX, f32::min);
        let at = |i: usize| stride.transformed(i, points[i][j + 1]);
        let raw = (0..=n)
            .map(|i| {
                let a = i.saturating_sub(1);
                let b = (i + 1).min(n);
                let v = at(b).distance(at(a)) / ((b - a) as f32 * dt);
                let limit = settings.contact_speed + speed * 0.19;
                points[i][j + 1].y - floor <= settings.contact_height && v <= limit
            })
            .collect::<Vec<_>>();
        // Remove single-sample glitches and bridge one-frame drop-outs.
        for i in 0..=n {
            let stance = if i == 0 || i == n {
                raw[i]
            } else {
                (raw[i - 1] as u8 + raw[i] as u8 + raw[i + 1] as u8) >= 2
            };
            if stance {
                mask[i] |= 1 << j
            }
        }
    }
    Ok(mask)
}

/// Shares in feet order, or nothing if every contact keeps its `forward`.
fn follow_joint(config: &ClipProfile, rig: &GaitRig) -> Result<Vec<f32>> {
    ensure!(
        config.follow_joint.iter().all(|(name, v)| {
            (0.0..=1.).contains(v) && rig.feet.iter().any(|f| &f.node == name)
        }),
        "followJoint maps declared ankle or wrist node names to 0..1"
    );
    if config.follow_joint.values().all(|&v| v == 0.) {
        return Ok(vec![]);
    }
    let share = |f: &Foot| config.follow_joint.get(&f.node).copied().unwrap_or(0.);
    Ok(rig.feet.iter().map(share).collect())
}

impl Source {
    pub(super) fn index_motion(
        &self,
        settings: &Value,
        correction: Mat4,
        low: Vec3,
        tracks: &mut Motion,
        inherited: &Value,
    ) -> Result<Option<Value>> {
        let inherited: Motion = if inherited.is_object() {
            serde_json::from_value(inherited.clone())?
        } else {
            Motion::new()
        };
        let mut warnings = vec![];
        let mut origins = BTreeMap::new();
        let mut requested = match settings.get("locomotion") {
            None => None,
            Some(Value::Bool(false)) => return Ok(None),
            Some(Value::Bool(true)) => Some(Profile::default()),
            Some(v) => Some(serde_json::from_value::<Profile>(v.clone())?),
        };
        if let Some(profile) = &mut requested {
            ensure!(
                (1..=60).contains(&profile.fps)
                    && (0.001..=1.).contains(&profile.contact_height)
                    && (0.01..=20.).contains(&profile.contact_speed),
                "locomotion needs fps 1..60, contactHeight 0.001..1 m and contactSpeed 0.01..20 m/s"
            );
            let landmarks = Landmarks::resolve(self, correction, low, profile)?;
            let mut clips = profile.clips.take().unwrap_or_else(|| {
                tracks
                    .keys()
                    .map(|name| (name.clone(), ClipProfile::default()))
                    .collect()
            });
            ensure!(
                !clips.is_empty() && clips.keys().all(|key| tracks.contains_key(key)),
                "locomotion.clips must name imported animations"
            );
            let mut total = 0;
            for (i, c) in self.rig.clips.iter().enumerate() {
                let Some(spec) = clips.remove(&c.name) else {
                    continue;
                };
                let kind = spec.kind.unwrap_or_else(|| classify(&c.name));
                let looping = spec.looping.unwrap_or_else(|| kind.loops());
                ensure!(
                    kind.loops() || !looping || kind == Gait::Action,
                    "starts, stops and turns must be finite"
                );
                ensure!(
                    (0.01..=1800.).contains(&c.length),
                    "locomotion clip length out of range"
                );
                let n = (c.length * profile.fps as f32).ceil().max(1.) as usize;
                total += n + 1;
                ensure!(
                    total <= MAX_MOTION_SAMPLES && total * self.rig.nodes.len() <= 8_000_000,
                    "locomotion sample budget exceeded. Choose fewer clips or lower fps"
                );
                let points = landmarks.sample(self, correction, i, n)?;
                let record = tracks.get_mut(&c.name).unwrap();
                let root = if !record.root.is_empty() {
                    &record.root[..]
                } else {
                    inherited
                        .get(&c.name)
                        .filter(|old| old.seconds == record.seconds)
                        .map_or(&[][..], |old| &old.root[..])
                };
                let stride = Stride::build(
                    &spec,
                    kind,
                    c.length,
                    root,
                    &points,
                    landmarks.rig.feet.len(),
                )?;
                let mask = contacts(profile, &spec, &landmarks.rig, &stride, &points, c.length)?;
                if kind == Gait::Cycle && stride.path[n].truncate().length() / c.length < 0.08 {
                    warnings.push(format!(
                        "{} has no measured stride. Supply velocity or path",
                        c.name
                    ))
                }
                for (j, f) in landmarks.rig.feet.iter().enumerate() {
                    if !mask.iter().any(|v| v & (1 << j) != 0) {
                        warnings.push(format!("{} has no {} contact interval", c.name, f.node))
                    }
                }
                let mut samples = Vec::with_capacity(n + 1);
                for j in 0..=n {
                    let path = stride.path[j];
                    ensure!(
                        path.is_finite() && path.abs().max_element() <= 100000.,
                        "locomotion trajectory out of range"
                    );
                    samples.push(GaitSample {
                        path: path.to_array().map(|v| (v * 1000.).round() as i32),
                        pose: points[j]
                            .iter()
                            .map(|p| p.to_array().map(|v| (v * 1000.).round() as i16))
                            .collect(),
                        contacts: mask[j],
                    })
                }
                record.locomotion = Some(GaitTrack {
                    kind,
                    looping,
                    rig: landmarks.rig.clone(),
                    follow_joint: follow_joint(&spec, &landmarks.rig)?,
                    samples,
                });
                origins.insert(c.name.clone(), stride.source);
            }
        } else if inherited.values().any(|c| c.locomotion.is_some()) {
            for (name, c) in tracks.iter_mut() {
                if let Some(old) = inherited.get(name).filter(|old| old.seconds == c.seconds) {
                    c.locomotion = old.locomotion.clone();
                    origins.insert(name.clone(), "inherited");
                }
            }
        }
        if !tracks.values().any(|c| c.locomotion.is_some()) {
            return Ok(None);
        }
        let mut summary = MotionIndex::new(tracks)
            .map_err(anyhow::Error::msg)?
            .statistics();
        let mut rows = vec![];
        let mut bytes = 0;
        for (name, c) in tracks {
            if let Some(t) = &c.locomotion {
                let n = t.samples.len() - 1;
                let fractions = (0..t.rig.feet.len())
                    .map(|j| {
                        t.samples[..n]
                            .iter()
                            .filter(|s| s.contacts & (1 << j) != 0)
                            .count() as f32
                            / n as f32
                    })
                    .collect::<Vec<_>>();
                let path = t.samples[n].path.map(|v| v as f32 * 0.001);
                let distance = path[0].hypot(path[1]);
                rows.push(json!({"clip":name,"kind":t.kind,"looping":t.looping,"pathSource":origins[name],"samples":n+1,
                    "displacement":path,"speed":distance/c.seconds,"contactFraction":fractions}));
                if rows.len() == 1 {
                    summary["rig"] = json!(t.rig)
                }
                bytes += serde_json::to_vec(t)?.len()
            }
        }
        summary["trackBytes"] = json!(bytes);
        summary["tracks"] = json!(rows);
        summary["warnings"] = json!(warnings);
        Ok(Some(summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> GaitRig {
        GaitRig {
            pelvis: "hip".into(),
            features: vec![],
            feet: vec![Foot {
                root: "thigh".into(),
                joint: "knee".into(),
                node: "ankle".into(),
                toe: None,
                sole: [0., -0.1, 0.],
                up: Vec3::Y.to_array(),
                forward: Vec3::Z.to_array(),
                height: 0.1,
            }],
        }
    }

    #[test]
    fn floor_speed_is_measured_after_restoring_trajectory() {
        let samples = (0..=10)
            .map(|i| vec![Vec3::Y, Vec3::NEG_Z * (i as f32 * 0.15)])
            .collect::<Vec<_>>();
        let profile = Profile::default();
        let spec = ClipProfile::default();
        let db = rig();
        let inferred = Stride::build(&spec, Gait::Cycle, 1., &[], &samples, 1).unwrap();
        assert_eq!(inferred.source, "inferred");
        assert!((inferred.path[10].y - 1.5).abs() < 1e-5);
        let measured = Stride::build(
            &spec,
            Gait::Cycle,
            1.,
            &[[0., 0., 0.], [0., 0., 1.5]],
            &samples,
            1,
        )
        .unwrap();
        assert_eq!(measured.source, "root");
        assert_eq!(
            contacts(&profile, &spec, &db, &measured, &samples, 1.).unwrap(),
            vec![1; 11]
        );
        let still = Stride::build(&spec, Gait::Idle, 1., &[], &samples, 1).unwrap();
        assert_eq!(
            contacts(&profile, &spec, &db, &still, &samples, 1.).unwrap(),
            vec![0; 11]
        );
    }

    #[test]
    fn intentional_intervals_override_inference_and_reject_bad_node_names() {
        let samples = vec![vec![Vec3::Y, Vec3::ZERO]; 11];
        let profile = Profile::default();
        let db = rig();
        let mut spec = ClipProfile::default();
        let still = Stride::build(&spec, Gait::Idle, 1., &[], &samples, 1).unwrap();
        spec.contacts
            .insert("ankle".into(), vec![[0.2, 0.4], [0.9, 1.]]);
        assert_eq!(
            contacts(&profile, &spec, &db, &still, &samples, 1.).unwrap(),
            [0, 0, 1, 1, 1, 0, 0, 0, 0, 1, 1]
        );
        spec.contacts.insert("ankle".into(), vec![]);
        assert_eq!(
            contacts(&profile, &spec, &db, &still, &samples, 1.).unwrap(),
            vec![0; 11]
        );
        spec.contacts.insert("typo".into(), vec![]);
        assert!(contacts(&profile, &spec, &db, &still, &samples, 1.).is_err());
        for (node, share, expected) in [("ankle", 0.5, Some(vec![0.5])), ("ankle", 0., Some(vec![])), ("ankle", 1.5, None), ("typo", 1., None)] {
            spec.follow_joint = BTreeMap::from([(node.into(), share)]);
            assert_eq!(follow_joint(&spec, &db).ok(), expected);
        }
    }

    #[test]
    fn nonlinear_keys_span_the_clip_and_have_one_authority() {
        let points = vec![vec![Vec3::Y, Vec3::X]; 9];
        let mut spec = ClipProfile {
            path: Some(vec![[0.; 4], [0.5, 1., 2., 1.4], [1., 0., 3., 1.8]]),
            ..Default::default()
        };
        let track = Stride::build(&spec, Gait::Turn, 1., &[], &points, 1).unwrap();
        assert_eq!(track.source, "path");
        assert!(track.path[2].distance(Vec3::new(0.5, 1., 0.7)) < 1e-6);
        assert!(Stride::build(&spec, Gait::Turn, 2., &[], &points, 1).is_err());
        spec.yaw = Some(1.);
        assert!(Stride::build(&spec, Gait::Turn, 1., &[], &points, 1).is_err());
    }
}
