//! Measurements in corrected, fitted model metres. Estimate torso sections
//! from actual horizontal mesh intersections. Do not call an open contour a
//! circumference or measure a spread arm as a waist.
use super::*;

pub(super) fn triangles(
    data: &Imported,
    pose: &Pose,
    fine: bool,
    selected: &BTreeSet<usize>,
    mut visit: impl FnMut(usize, [Vec3; 3]),
) -> Result<()> {
    let xf = correction(&data.model);
    let mut cache = vec![
        Vec3::NAN;
        if fine && data.model.detail.is_some() {
            data.detail.vertices.len()
        } else {
            data.stream.vertices.len()
        }
    ];
    for &i in selected {
        let p = data
            .model
            .pieces
            .get(i)
            .context("character part references an unknown piece")?;
        let (mesh, list) = geometry(data, fine, i);
        for tri in list.chunks_exact(3) {
            let points = [tri[0], tri[1], tri[2]].map(|index| {
                let v = &mut cache[index as usize];
                if !v.is_finite() {
                    *v = model_point(
                        xf,
                        p,
                        pose,
                        &mesh.vertices[index as usize],
                        p.deformed(mesh, fine, index, pose).0,
                    )
                }
                *v
            });
            ensure!(
                points.iter().all(|p| p.is_finite()),
                "nonfinite character pose"
            );
            visit(i, points);
        }
        for &index in list {
            cache[index as usize] = Vec3::NAN;
        }
    }
    Ok(())
}

const RAYS: usize = 48;
struct Section {
    center: Vec3,
    label: &'static str,
    axes: [Vec2; RAYS],
    distance: [f32; RAYS],
}
impl Section {
    fn new(label: &'static str, center: Vec3) -> Self {
        Self {
            center,
            label,
            axes: std::array::from_fn(|k| {
                Vec2::from_angle(std::f32::consts::TAU * k as f32 / RAYS as f32)
            }),
            distance: [f32::INFINITY; RAYS],
        }
    }
    fn add(&mut self, points: [Vec3; 3]) {
        let h = self.center.y;
        let mut section = [Vec2::ZERO; 2];
        let mut n = 0;
        for i in 0..3 {
            let (a, b) = (points[i], points[(i + 1) % 3]);
            if (a.y > h) == (b.y > h) {
                continue;
            }
            let d = a.lerp(b, (h - a.y) / (b.y - a.y)) - self.center;
            section[n] = Vec2::new(d.x, d.z);
            n += 1;
        }
        if n != 2 {
            return;
        }
        let [a, b] = section;
        let v = b - a;
        for (ray, best) in self.axes.iter().zip(&mut self.distance) {
            let den = ray.perp_dot(v);
            if den.abs() < 1e-10 {
                continue;
            }
            let along = a.perp_dot(v) / den;
            let t = a.perp_dot(*ray) / den;
            if (-1e-5..=1.00001).contains(&t) && along > 1e-5 {
                *best = best.min(along);
            }
        }
    }
    fn finish(&self, values: &mut BTreeMap<String, f32>, rows: &mut Vec<Value>) {
        let hits = self.distance.iter().filter(|v| v.is_finite()).count();
        let complete = hits == RAYS;
        let mut row = json!({"name":self.label,"center":self.center.to_array(),"hits":hits,"rays":RAYS,"complete":complete});
        if complete {
            let at = |i: usize| self.axes[i] * self.distance[i];
            let width = self.distance[0] + self.distance[RAYS / 2];
            let depth = self.distance[RAYS / 4] + self.distance[3 * RAYS / 4];
            let length = (0..RAYS)
                .map(|i| at(i).distance(at((i + 1) % RAYS)))
                .sum::<f32>();
            for (key, v) in [
                ("Width", width),
                ("Depth", depth),
                ("Circumference", length),
            ] {
                values.insert(format!("{}{key}", self.label), v);
            }
            row["width"] = json!(width);
            row["depth"] = json!(depth);
            row["circumference"] = json!(length);
        }
        rows.push(row);
    }
}

pub(super) fn measure(
    data: &Imported,
    profile: &Profile,
    rig: &Skeleton,
    rest: &Pose,
) -> Result<Measures> {
    let pieces = profile.measure_pieces.as_ref().map_or_else(
        || (0..data.model.pieces.len()).collect::<BTreeSet<_>>(),
        |p| p.iter().copied().collect(),
    );
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = -lo;
    triangles(data, rest, true, &pieces, |_, points| {
        for p in points {
            lo = lo.min(p);
            hi = hi.max(p)
        }
    })?;
    let size = hi - lo;
    ensure!(
        size.is_finite() && size.min_element() >= 0. && size.max_element() <= 1e6,
        "invalid measured body bounds"
    );
    let mut values = BTreeMap::from([
        ("width".into(), size.x),
        ("depth".into(), size.z),
        ("height".into(), size.y),
    ]);
    let xf = correction(&data.model);
    let landmark = |role: &str| {
        rig.roles
            .get(role)
            .map(|&i| (xf * rest.world[i]).w_axis.truncate())
    };
    for (key, left, right) in [
        ("shoulderSpan", "upperArm.L", "upperArm.R"),
        ("hipSpan", "thigh.L", "thigh.R"),
        ("handSpan", "hand.L", "hand.R"),
        ("eyeSpacing", "eye.L", "eye.R"),
        ("torsoLength", "pelvis", "neck"),
    ] {
        if let (Some(a), Some(b)) = (landmark(left), landmark(right)) {
            values.insert(key.into(), a.distance(b));
        }
    }
    for role in ["pelvis", "neck", "head", "eye.L", "eye.R"] {
        if let Some(p) = landmark(role) {
            values.insert(format!("{role}Height"), p.y - lo.y);
        }
    }
    for side in ["L", "R"] {
        for (limb, names) in [
            ("leg", ["thigh", "calf", "foot"]),
            ("arm", ["upperArm", "lowerArm", "hand"]),
        ] {
            if let [Some(a), Some(b), Some(c)] = names.map(|k| landmark(&format!("{k}.{side}"))) {
                values.insert(
                    format!("{limb}Length.{side}"),
                    a.distance(b) + b.distance(c),
                );
            }
        }
    }
    let mut rows = vec![];
    let center = (lo + hi) * 0.5;
    let pelvis = landmark("pelvis");
    let upper = landmark("chest")
        .or_else(|| landmark("neck"))
        .or_else(|| landmark("spine"));
    if let (Some(p), Some(q)) = (pelvis, upper) {
        if q.y > p.y + 0.02 * size.y {
            let mut slices = [
                Section::new("hips", p.lerp(q, 0.05)),
                Section::new("waist", p.lerp(q, 0.38)),
                Section::new("chest", p.lerp(q, 0.85)),
            ];
            triangles(data, rest, true, &pieces, |_, points| {
                for s in &mut slices {
                    s.add(points)
                }
            })?;
            for s in slices {
                s.finish(&mut values, &mut rows)
            }
        }
    }
    // A controller capsule models the trunk. Arms, hair and attached items
    // are excluded by design. Keep the model's original origin intact.
    let c = if let Some(spec) = &profile.capsule {
        spec.clone()
    } else {
        let p = pelvis.unwrap_or(center);
        let width = [
            "chestWidth",
            "waistWidth",
            "hipsWidth",
            "shoulderSpan",
            "chestDepth",
            "hipsDepth",
        ]
        .into_iter()
        .filter_map(|s| values.get(s).copied())
        .fold(0f32, f32::max);
        let radius = if width > 0. {
            width * 0.5
        } else {
            size.x.min(size.z) * 0.5
        };
        let radius = radius.max(0.001).min(size.y * 0.5);
        Capsule {
            center: [p.x, center.y, p.z],
            radius,
            half_height: (0.5 * size.y - radius).max(0.),
        }
    };
    let shape = world::Shape::Capsule {
        radius: c.radius,
        half_height: c.half_height,
    };
    let capsule = if shape.validate().is_ok() && c.center.iter().all(|v| v.abs() <= 1e6) {
        json!({"shape":shape,"center":c.center,"visualOffset":c.center.map(|v|-v),
            "source":if profile.capsule.is_some(){"profile"}else{"trunkEstimate"}})
    } else {
        ensure!(
            profile.capsule.is_none(),
            "invalid capsule center or dimensions"
        );
        Value::Null
    };
    Ok(Measures {
        values,
        bounds: [lo.to_array(), hi.to_array()],
        sections: json!(rows),
        capsule,
    })
}
