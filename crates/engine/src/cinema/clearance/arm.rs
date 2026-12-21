//! Read-only sampled boom planning on one sealed, authored scene.
//! Corrections are offline suggestions. No gameplay camera or world is mutated.
use super::*;
use world::physics::{PhysicsQuery, QueryFilter, QueryIndex, Shape};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    seconds: f64,
    eye: [f64; 3],
    target: [f64; 3],
    #[serde(default)]
    cut: bool,
}

impl Sample {
    fn target(&self) -> DVec3 {
        self.target.into()
    }
    fn eye(&self) -> DVec3 {
        self.eye.into()
    }
    fn length(&self) -> f64 {
        self.target().distance(self.eye())
    }
    fn adjusted(&self, pull: f64) -> DVec3 {
        if pull == 0. {
            self.eye()
        } else {
            self.eye().lerp(self.target(), pull / self.length())
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Hit<'a> {
    entity: &'a str,
    source: &'static str,
    distance: f64,
}

struct Probe<'a> {
    scene: &'a Scene,
    physics: QueryIndex<'a>,
    terrain: &'a world::Terrain,
    ignore: Option<&'a str>,
    radius: f64,
    budget: usize,
}

impl Probe<'_> {
    fn cast(&mut self, a: DVec3, b: DVec3) -> Result<Option<Value>> {
        let r = self.radius;
        let mut hit = None;
        let mut distance = f64::INFINITY;
        let mut record = |entity: &str, source: &'static str, d: f64| {
            if d < distance {
                distance = d;
                hit = Some(json!(Hit {
                    entity,
                    source,
                    distance
                }));
            }
        };
        let filter = QueryFilter {
            ignore: self.ignore.map(str::to_owned),
            limit: 1,
            ..Default::default()
        };
        let query = PhysicsQuery::Sweep {
            shape: Shape::Sphere { radius: r as f32 },
            translation: a.as_vec3().to_array(),
            rotation: [0., 0., 0., 1.],
            displacement: (b - a).as_vec3().to_array(),
            filter,
        };
        let physical = self
            .physics
            .query(self.terrain, &query)
            .map_err(anyhow::Error::msg)?;
        if let Some(h) = physical.first() {
            record(
                &h.id,
                if h.id == "@terrain" {
                    "terrain"
                } else {
                    "physics"
                },
                h.distance as f64,
            );
        }
        let length = a.distance(b);
        for (id, bb) in &self.scene.boxes {
            if Some(id.as_str()) != self.ignore {
                let fraction = sweep(a, b, *bb, *bb, r).contact;
                if fraction.is_finite() {
                    record(id, "bounds", fraction * length)
                }
            }
        }
        let mesh = self
            .scene
            .mesh
            .as_ref()
            .context("camera arm needs a sealed scene")?;
        if let Some((id, t)) = mesh.contact(a, b, r, self.ignore, &mut self.budget)? {
            record(id, "triangles", t * length);
        }
        Ok(hit)
    }
}

// Each obstruction contributes a smooth anticipation/recovery pulse with a
// peak sufficient to clear that probe. The cubic has slope <= 1.5, so taking
// their maximum preserves the rate limit without filtering through a wall.
// A cut starts a fresh envelope. The caller reports minimum-length conflicts.
fn envelope(samples: &[Sample], required: &[f64], rate: f64) -> Vec<f64> {
    let mut pull = required.to_vec();
    let mut begin = 0;
    while begin < samples.len() {
        let mut end = begin + 1;
        while end < samples.len() && !samples[end].cut {
            end += 1
        }
        for i in begin..end {
            let peak = required[i];
            if peak == 0. {
                continue;
            }
            let span = 1.5 * peak / rate;
            for j in begin..end {
                let x = ((samples[i].seconds - samples[j].seconds).abs() / span).min(1.);
                pull[j] = pull[j].max(peak * (1. - x * x * (3. - 2. * x)));
            }
        }
        begin = end;
    }
    pull
}

pub(crate) fn camera_arm(db: &Db, a: &Value) -> Result<Value> {
    let build = a.text("build")?;
    let number = |k: &str, default: f64, lo: f64, hi: f64| -> Result<f64> {
        let x = match a.get(k) {
            None => default,
            Some(v) => v.as_f64().with_context(|| format!("{k} must be numeric"))?,
        };
        ensure!((lo..=hi).contains(&x), "{k} must be between {lo} and {hi}");
        Ok(x)
    };
    let radius = number("radius", 0.45, 0.02, 2.)?;
    let padding = number("padding", 0.08, 0.001, 2.)?;
    let minimum = number("minimum", 1., 0.05, 100.)?;
    let rate = number("rate", 5., 0.05, 100.)?;
    let inputs = a["samples"].as_array().context("expected samples array")?;
    ensure!((1..=256).contains(&inputs.len()), "expected 1–256 samples");
    let mut samples = Vec::new();
    let mut last = -1.;
    for (i, row) in inputs.iter().enumerate() {
        let s: Sample =
            serde_json::from_value(row.clone()).with_context(|| format!("samples[{i}]"))?;
        ensure!(
            (0.0..=86400.).contains(&s.seconds) && s.seconds > last,
            "samples[{i}].seconds must increase within 0–86400"
        );
        ensure!(
            s.eye().abs().max_element() <= 10000.
                && s.target().abs().max_element() <= 10000.
                && (minimum..=1000.).contains(&s.length()),
            "samples[{i}] needs coordinates within ±10000 and length {minimum}–1000 m"
        );
        last = s.seconds;
        samples.push(s);
    }
    let (dir, project, _, digest) = plan::app(db, build)?;
    let scope = crate::levels::scope(&project, a)?;
    let p = scope.as_ref();
    let level = world::levels::config(&project).map(|c| a.opt("level").unwrap_or(&c.initial));
    let prefix = match (world::levels::config(&project), level) {
        (Some(config), Some(id)) => crate::levels::prefix(config, id),
        _ => String::new(),
    };
    let file = project::local(&dir, &format!("app-{build}/{prefix}scenery.json"))?;
    let ignore = a.opt("ignore");
    if let Some(id) = ignore {
        ensure!(p.by_id(id).is_some(), "unknown subject to ignore: {id}")
    }
    let physical = world::geometry::AuthoredSpace::new(p).map_err(anyhow::Error::msg)?;
    ensure!(
        physical.physics.config().plane.is_none(),
        "camera arm requires a spatial world"
    );
    let scene = Scene::new(p, Some(&file), true, true)?;
    let mut probe = Probe {
        scene: &scene,
        physics: physical.physics.query_index(),
        terrain: p.game.terrain(),
        radius,
        ignore,
        budget: usize::MAX / 2,
    };
    let hits = samples
        .iter()
        .map(|s| probe.cast(s.target(), s.eye()))
        .collect::<Result<Vec<_>>>()?;
    let required = samples
        .iter()
        .zip(&hits)
        .map(|(s, h)| {
            h.as_ref().map_or(0., |v| {
                (s.length() + padding - v["distance"].as_f64().unwrap()).max(0.)
            })
        })
        .collect::<Vec<_>>();
    let pull = envelope(&samples, &required, rate);
    let mut rows = Vec::new();
    let mut previous = None;
    let mut blocked = 0;
    let mut adjusted = 0;
    let mut unresolved = 0;
    let mut crossings = 0;
    let mut limited = 0;
    for (i, s) in samples.iter().enumerate() {
        let cap = s.length() - minimum;
        let applied = pull[i].min(cap);
        let eye = s.adjusted(applied);
        let after = if applied == 0. {
            hits[i].clone()
        } else {
            probe.cast(s.target(), eye)?
        };
        let travel = if let Some(start) = previous.filter(|_| !s.cut) {
            probe.cast(start, eye)?
        } else {
            None
        };
        previous = Some(eye);
        let failed = required[i] > cap || after.is_some();
        blocked += usize::from(hits[i].is_some());
        adjusted += usize::from(applied > 0.);
        limited += usize::from(pull[i] > cap);
        unresolved += usize::from(failed);
        crossings += usize::from(travel.is_some());
        rows.push(
            json!({"seconds":s.seconds,"cut":s.cut,"target":s.target,"requestedEye":s.eye,
            "eye":eye.to_array(),"length":s.length()-applied,"retraction":applied,
            "requestedHit":hits[i],"remainingHit":after,"unresolved":failed,
            "travelHit":travel,"minimumLimited":pull[i]>cap}),
        );
    }
    Ok(
        json!({"build":build,"manifestSha256":digest,"scene":p.scene.scene,"level":level,"ignore":ignore,
        "radius":radius,"padding":padding,"rate":rate,"minimum":minimum,"rows":rows,
        "summary":{"blocked":blocked,"adjusted":adjusted,"unresolved":unresolved,"travelConflicts":crossings,
            "minimumLimited":limited,"samples":samples.len(),"geometry":"authored poses, no simulation or alpha sampling"},
        "mesh":scene.mesh.as_ref().unwrap().summary()}),
    )
}
