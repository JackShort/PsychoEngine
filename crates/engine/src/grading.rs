//! Predict colors from scene-linear samples without acquiring an adapter.
//! Spatial effects (bloom, sharpening, defocus) need a captured neighborhood.
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use serde::Deserialize;
use serde_json::{Value, json};
use world::grading::{Grade, MAX_HEADROOM, Optics, srgb, srgb_extended};

fn range(min: f32, max: f32) -> Value {
    json!({"type":"number","minimum":min,"maximum":max})
}
fn triplet(lo: f32, hi: f32) -> Value {
    json!({"type":"array","minItems":3,"maxItems":3,"items":range(lo,hi)})
}
pub fn grade_schema() -> Value {
    json!({"type":"object","additionalProperties":false,"default":Grade::default(),
        "description":"Camera replaces the environment grade. Scene-linear sRGB input and an sRGB display.",
        "properties":{"curve":{"enum":["film","neutral","linear"]},"stops":range(-10.,10.),
          "whiteBalance":triplet(0.05,8.),"contrast":range(0.,3.),"saturation":range(0.,3.),
          "lift":triplet(-1.,1.),"gain":triplet(0.,8.),"gamma":range(0.2,5.),
          "vignette":range(0.,4.),"bloom":range(0.,4.),"bloomThreshold":range(0.,256.),
          "sharpen":range(0.,1.),"grain":range(0.,16.)}})
}
pub fn optics_schema() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["focusMeters","aperture"],
           "description":"Real-time thin-lens approximation. Focus distance must exceed focal length.",
           "properties":{"focusMeters":range(0.05,10000.),"aperture":range(0.5,128.),
           "sensorHeightMm":range(1.,100.),"maxRadiusPx":range(0.,24.)}})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Sample {
    rgb: [f32; 3],
    uv: Option<[f32; 2]>,
    depth_meters: Option<f32>,
}
pub fn inspect(p: &world::Project, rev: &str, a: &Value) -> Result<Value> {
    let project = crate::levels::scope(p, a)?;
    let env = &project.game.environment;
    let cam = a
        .get("camera")
        .map(|id| {
            project
                .by_id(id.as_str().context("expected a camera ID")?)
                .and_then(|e| e.components.camera.as_ref())
                .context("unknown camera")
        })
        .transpose()?;
    let number = |field: &str, default: f32| -> Result<f32> {
        Ok(a.get(field)
            .map(|v| {
                v.as_f64()
                    .with_context(|| format!("{field} must be numeric"))
            })
            .transpose()?
            .map_or(default, |x| x as f32))
    };
    let grade = a
        .get("grade")
        .map(|v| serde_json::from_value::<Grade>(v.clone()))
        .transpose()?
        .or_else(|| cam.and_then(|c| c.grade))
        .or(env.grade)
        .unwrap_or_default();
    grade.validate().map_err(anyhow::Error::msg)?;
    let optics = a
        .get("optics")
        .map(|v| serde_json::from_value::<Optics>(v.clone()))
        .transpose()?
        .or_else(|| cam.and_then(|c| c.optics));
    let exposure = number("exposure", env.exposure)?;
    let fov = number("fov", cam.map_or(50., |c| c.fov))?;
    let height = number("height", 1080.)?;
    // One is SDR: the picture an SDR surface shows.
    let headroom = number("headroom", 1.)?;
    ensure!(
        (1.0..=MAX_HEADROOM).contains(&headroom),
        "headroom must be in [1,64]"
    );
    ensure!(
        (0.0..=64.).contains(&exposure),
        "exposure must be in [0,64]"
    );
    ensure!((5.0..=155.).contains(&fov), "fov must be in [5,155]");
    ensure!(
        height.fract() == 0. && (1.0..=32768.).contains(&height),
        "height must be in [1,32768] pixels"
    );
    let lens = optics
        .map(|o| o.compile(fov, height))
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let transform = grade.compile().with_headroom(headroom);
    let mut rows = vec![];
    let defaults =
        json!([{"rgb":[0,0,0]},{"rgb":[0.18,0.18,0.18]},{"rgb":[1,1,1]},{"rgb":[4,4,4]}]);
    let data = a
        .get("samples")
        .unwrap_or(&defaults)
        .as_array()
        .context("samples must be an array")?;
    ensure!(
        (1..=256).contains(&data.len()),
        "supply 1–256 {{rgb,uv?,depthMeters?}} samples"
    );
    for (i, value) in data.iter().enumerate() {
        let s: Sample =
            serde_json::from_value(value.clone()).with_context(|| format!("invalid sample {i}"))?;
        let uv = s.uv.unwrap_or([0.5; 2]);
        ensure!(
            uv.iter().all(|k| (0.0..=1.).contains(k)),
            "sample {i} needs normalized image coordinates"
        );
        ensure!(
            s.rgb.iter().all(|x| x.abs() <= 65504.),
            "sample {i} outside half-float range"
        );
        if let Some(depth) = s.depth_meters {
            ensure!(
                (0.001..=100000.).contains(&depth),
                "invalid axial depth for sample {i}"
            )
        }
        let radius = lens
            .zip(s.depth_meters)
            .map(|(l, z)| ((1. - l.x / z).abs() * l.y).min(l.z));
        let linear = transform.apply(
            Vec3::from_array(s.rgb),
            exposure,
            (Vec2::from_array(uv) - 0.5).length_squared(),
        );
        let display = linear.to_array().map(srgb);
        let mut row = json!({"index":i,"rgb":s.rgb,"uv":uv,"depthMeters":s.depth_meters,"blurRadiusPx":radius,
           "linearDisplay":linear.to_array(),"sRGB":display,"rgb8":display.map(|v|(v*255.).round()as u8),
           "atWhite":linear.to_array().map(|v|v>=1.)});
        if headroom > 1. {
            // What an extended-range surface receives, and what reaches its peak.
            row["encoded"] = json!(linear.to_array().map(srgb_extended));
            row["atPeak"] = json!(linear.to_array().map(|v| v >= headroom * 0.999));
        }
        rows.push(row);
    }
    Ok(
        json!({"revision":rev,"grade":grade,"optics":optics,"fov":fov,"height":height,
         "exposure":exposure,"exposureMultiplier":exposure*grade.stops.exp2(),"rows":rows,"headroom":headroom,
         "input":"scene-linear sRGB D65 after spatial filters",
         "output":if headroom > 1. {"extended sRGB D65, 1 at SDR white, before grain and UI"} else {"sRGB D65 before grain and UI"},
         "excluded":["sharpen","bloom","lens gather","grain","UI"]}),
    )
}
