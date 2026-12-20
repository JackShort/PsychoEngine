//! Pinned geometric panels with optional offline cloth simulation. A drape
//! emits an ordinary model + weight track, so animated attachments work in
//! gameplay, native pose inspection, film rendering and both geometry LODs.
use super::*;
use art::cloth::Pattern;
use serde::{Deserialize, Serialize};

mod simulation;
#[cfg(test)]
mod tests;
mod textile;

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Fabric {
    Silk,
    #[default]
    Linen,
    Wool,
    Leather,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    #[default]
    Drape,
}

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Drape {
    kind: Kind,
    width: f32,
    hem: f32,
    length: f32,
    wrap: f32,
    trail: f32,
    depth: f32,
    pleats: f32,
    segments: [usize; 2],
    color: String,
    fabric: Fabric,
    trim: Option<Trim>,
    motion: Option<Cycle>,
    supports: Vec<Support>,
}
impl Default for Drape {
    fn default() -> Self {
        Self {
            kind: Kind::Drape,
            width: 0.48,
            hem: 0.76,
            length: 0.94,
            wrap: 0.035,
            trail: 0.24,
            depth: 0.025,
            pleats: 3.5,
            segments: [24, 16],
            color: "#ffffff".into(),
            fabric: Fabric::Linen,
            trim: None,
            motion: None,
            supports: vec![],
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Trim {
    color: String,
    width: f32,
}

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Cycle {
    name: String,
    seconds: f32,
    samples: usize,
    wind: [f32; 3],
    gust: [f32; 3],
    gravity: f32,
}
impl Default for Cycle {
    fn default() -> Self {
        Self {
            name: "flutter".into(),
            seconds: 2.4,
            samples: 16,
            wind: [0., 0., -2.6],
            gust: [2.2, 0.32, -2.5],
            gravity: 9.81,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Support {
    a: [f32; 3],
    b: [f32; 3],
    radius: f32,
}
impl Drape {
    fn check(&self) -> Result<Pattern> {
        let [cols, rows] = self.segments;
        ensure!(
            (4..=48).contains(&cols) && (4..=32).contains(&rows),
            "drape.segments needs 4..48 columns and 4..32 rows"
        );
        ensure!(
            world::valid_color(&self.color),
            "invalid drape color. Use #RRGGBB"
        );
        let m = self.width.min(self.hem).min(self.length);
        ensure!(
            [self.width, self.hem, self.length]
                .into_iter()
                .all(|x| (0.04..=10.).contains(&x))
                && (0.0..=self.length).contains(&self.trail)
                && (0.0..=self.width * 0.48).contains(&self.wrap)
                && (0.0..=m * 0.2).contains(&self.depth)
                && (0.0..=cols as f32 * 0.5).contains(&self.pleats),
            "invalid panel. Use 0.04..10 metres for width, hem and length. Trail cannot exceed length, wrap <= 48% of width, depth <= 20% of smallest dimension and pleats <= columns / 2"
        );
        if let Some(trim) = &self.trim {
            ensure!(
                world::valid_color(&trim.color) && (0.001..=m * 0.23).contains(&trim.width),
                "trim needs a #RRGGBB color and width between 1 mm and 23% of the smallest dimension"
            );
        }
        ensure!(
            self.supports.len() <= 8,
            "at most eight capsule supports per panel"
        );
        for s in &self.supports {
            ensure!(
                s.a.into_iter().chain(s.b).all(|v| v.abs() <= 25.)
                    && (0.001..=10.).contains(&s.radius),
                "invalid support. Endpoints must be within 25 m, radius 0.001..10 m"
            );
        }
        if let Some(motion) = &self.motion {
            id(&motion.name)?;
            ensure!(
                (0.5..=8.).contains(&motion.seconds)
                    && (4..=32).contains(&motion.samples)
                    && (0.0..=39.24).contains(&motion.gravity)
                    && motion
                        .wind
                        .into_iter()
                        .chain(motion.gust)
                        .all(|v| v.abs() <= 32.),
                "motion accepts 0.5..8 seconds, 4..32 samples, gravity 0..39.24 and accelerations within 32 m/s² per axis"
            );
        }
        Ok(Pattern {
            width: self.width,
            hem: self.hem,
            length: self.length,
            wrap: self.wrap,
            trail: self.trail,
            depth: self.depth,
            pleats: self.pleats,
        })
    }
}

fn normals(points: &[Vec3], cols: usize, rows: usize) -> Vec<Vec3> {
    let w = cols + 1;
    points
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let (x, y) = (i % w, i / w);
            let dx =
                points[if x < cols { i + 1 } else { i }] - points[if x == 0 { i } else { i - 1 }];
            let dy =
                points[if y < rows { i + w } else { i }] - points[if y == 0 { i } else { i - w }];
            dx.cross(dy).normalize_or(Vec3::NEG_Z)
        })
        .collect()
}

/// A periodic uniform cubic B-spline over solved shapes. A segment
/// references four neighbours. The keys at both ends have the same value
/// and the same derivative, in units of weight per second.
fn append_clip(source: &mut Source, cycle: &Cycle) -> Result<()> {
    let n = cycle.samples;
    let dt = cycle.seconds / n as f32;
    let mut times = Vec::with_capacity(n + 1);
    let mut values = vec![0.; 3 * n * (n + 1)];
    for i in 0..=n {
        times.push(if i == n { cycle.seconds } else { dt * i as f32 });
        let row = &mut values[3 * i * n..][..3 * n];
        let (a, b, c) = ((i + n - 1) % n, i % n, (i + 1) % n);
        row[n + a] = 1. / 6.;
        row[n + b] = 2. / 3.;
        row[n + c] = 1. / 6.;
        for offset in [0, 2 * n] {
            row[offset + a] = -0.5 / dt;
            row[offset + c] = 0.5 / dt;
        }
    }
    source.rig.nodes.push(Node {
        name: "panel".into(),
        ..Node::default()
    });
    source.rig.morphs.insert(
        0,
        (0..n)
            .map(|i| MorphTarget {
                name: format!("fold-{i:02}"),
                weight: 0.,
                wrinkle: [0.; 4],
            })
            .collect(),
    );
    let mut clip = Clip {
        name: cycle.name.clone(),
        length: cycle.seconds,
        channels: vec![],
    };
    source.weight_track(&mut clip, 0, Curve::Cubic, &times, &values)?;
    source.rig.clips.push(clip);
    Ok(())
}

pub(super) fn create(
    geometry: &Value,
    surface: Option<(&DiskPath, &Asset)>,
) -> Result<(Source, Value)> {
    let spec: Drape = serde_json::from_value(geometry.clone())?;
    let shape = spec.check()?;
    let [cols, rows] = spec.segments;
    let w = cols + 1;
    let mut source = Source::default();
    let solved = simulation::solve(&spec, shape)?;
    let normal = normals(&solved.base, cols, rows);
    let mut panel = RawPiece::default();
    for (i, &point) in solved.base.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        let uv = Vec2::new(x as f32 / cols as f32, y as f32 / rows as f32);
        panel.vertices.push(ModelVertex::new(point, normal[i], uv));
        if x > 0 && y > 0 {
            let (k, s) = (i as u32, w as u32);
            if (x + y) % 2 == 0 {
                panel
                    .indices
                    .extend_from_slice(&[k - s - 1, k - s, k, k - s - 1, k, k - 1]);
            } else {
                panel
                    .indices
                    .extend_from_slice(&[k - s - 1, k - s, k - 1, k - s, k, k - 1]);
            }
        }
    }
    if let Some(cycle) = &spec.motion {
        panel.node = Some(0);
        for points in &solved.phases {
            let n = normals(points, cols, rows);
            panel.targets.push(
                points
                    .iter()
                    .enumerate()
                    .map(|(i, p)| RawDelta {
                        position: *p - solved.base[i],
                        normal: n[i] - normal[i],
                    })
                    .collect(),
            );
        }
        append_clip(&mut source, cycle)?;
    }
    source.add(panel)?;
    if let Some((root, asset)) = surface {
        source.use_surface(root, asset)?;
    }
    textile::finish(&spec, &mut source)?;
    let report = json!({"panel":spec,"quality":solved.quality,
        "samples":solved.phases.len(),"vertices":solved.base.len(),
        "sourceMorphBytes":solved.phases.len()*solved.base.len()*std::mem::size_of::<MorphDelta>()});
    Ok((source, report))
}
