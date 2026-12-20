//! Preflight procedural or constant sky lighting without opening a renderer.
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde_json::{Value, json};
use world::climate::{
    ResolvedClouds, Weather,
    light::{self, Lookup, Quality, Source},
};

/// Uniform disk quadrature projects cosine-weighted directions. The diffuse
/// value is hemispherical irradiance / pi before occlusion by scene geometry.
fn diffuse(map: &Lookup, s: Source, n: Vec3, ground: Option<Vec3>) -> Vec3 {
    const STEPS: usize = 192;
    let tangent = n.any_orthonormal_vector();
    let bitangent = n.cross(tangent);
    let mut value = Vec3::ZERO;
    for i in 0..STEPS {
        let r = (i as f32 + 0.5) / STEPS as f32;
        let (y, x) = (i as f32 * 2.3999631).sin_cos();
        let d = n * (1. - r).sqrt() + (tangent * x + bitangent * y) * r.sqrt();
        if d.y < 0. {
            if let Some(color) = ground {
                value += color;
                continue;
            }
        }
        value += map.sample(d, s.primary).truncate();
    }
    value / STEPS as f32
}

pub(super) fn inspect(
    p: &world::Project,
    revision: &str,
    a: &Value,
    directions: &[Vec3],
    roughness: f32,
) -> Result<Value> {
    let env = &p.game.environment;
    let eye = if let Some(v) = a.get("eye") {
        serde_json::from_value::<[f32; 3]>(v.clone())?
    } else {
        [0., 1.7, 0.]
    };
    ensure!(
        eye.iter().all(|x| x.abs() <= 100000.),
        "eye expects XYZ metres within ±100 km"
    );
    let seconds = if let Some(v) = a.get("seconds") {
        v.as_f64().context("expected seconds")? as f32
    } else {
        0.
    };
    ensure!(
        (0.0..=1_000_000.).contains(&seconds),
        "seconds outside [0,1000000]"
    );
    let profile = a
        .get("profile")
        .map(|v| v.as_str().context("expected a profile name"))
        .transpose()?
        .unwrap_or("standard");
    let quality = match profile {
        "standard" => Quality::Standard,
        "compact" => Quality::Compact,
        "offline" => Quality::Offline,
        _ => anyhow::bail!("expected standard, compact or offline"),
    };
    let w = Weather::from(env);
    let o = env
        .atmosphere
        .as_ref()
        .and_then(|a| a.optics)
        .unwrap_or_default();
    let at = |y| Source::evaluate(&o, &w, y, seconds, env.day_cycle);
    let source = at(eye[1]);
    let direct = light::direct(&source, &w, 1.);
    let clouds = ResolvedClouds::resolve(env, &w);
    let mut base = json!({
        "revision":revision,"mode":"constant","asset":null,"sky":env.sky,"eye":eye,
        "profile":profile,"seconds":seconds,"roughness":roughness,"optics":o,
        "clouds":{
            "resolved":clouds,
            "overcastFactor":clouds.overcast_factor(),
            "meanTransmittance":clouds.mean_transmittance(source.primary.y)
        },
        "solar":source.sun.to_array(),"lunar":source.moon.to_array(),"phase":source.phase,
        "primary":if source.is_moon{"moon"}else{"sun"},
        "direct":direct.to_array(),"shadowDirection":source.primary.to_array(),
        "solarVisibility":source.solar_visibility,"moonVisibility":source.lunar_visibility,
        "solarOpticalDepth":source.solar_tau.to_array(),
        "solarTransmission":((-source.solar_tau).exp()*source.solar_visibility).to_array(),
        "aerial":light::aerial(&o,&w,0.).to_array(),
        "units":"Linear RGB, pre-exposure. Diffuse is irradiance divided by pi.",
        "unavailable":["Authored inputs only. No live field, occlusion, local volumes, analytic disks or weather textures."]
    });
    let gain = light::ambient_gain(&w, 1.);
    if let Some(sky) = &env.sky {
        let background = art::linear(art::to_rgb(&sky.tint)) * sky.brightness;
        let incoming = (background * gain * sky.ambient).to_array();
        let rows=directions.iter().map(|d|json!({
            "direction":d.to_array(),"background":background.to_array(),"radiance":incoming,"diffuse":incoming
        })).collect::<Vec<_>>();
        base["rows"] = Value::Array(rows);
        base["sampling"] = json!("Constant authored radiance. No second atmospheric attenuation.");
        return Ok(base);
    }
    let s = source.for_lookup(&o, quality, at);
    let map = Lookup::integrate(&o, s, quality);
    let ground = (p.game.terrain().form != world::Landform::Void).then(|| {
        Vec3::from_array(o.ground_albedo)
            * (map.ambient + direct * source.primary.y.max(0.) / std::f32::consts::PI)
    });
    let rows = directions
        .iter()
        .map(|&d| {
            let sample = map.sample(d, s.primary);
            let backdrop = sample.truncate();
            json!({
                "direction":d.to_array(),"background":backdrop.to_array(),
                "radiance":(backdrop*gain).to_array(),"transmittance":sample.w,
                "diffuse":(diffuse(&map,s,d,ground)*gain).to_array(),
            })
        })
        .collect::<Vec<_>>();
    base["mode"] = json!("procedural");
    base["rows"] = Value::Array(rows);
    base["lookup"] = json!({"size":map.size,"altitudeM":s.altitude,"orders":map.orders,
        "format":"rgba16float","bytes":map.pixels.len()*8,"wavelengthsNm":light::WAVELENGTHS_NM,
        "opticalDepth":map.optical_depth.to_array(),"multiple":map.indirect.to_array(),
        "hemisphere":map.ambient.to_array()});
    base["exposureGain"] = json!(if quality == Quality::Offline || env.grade.is_some() {
        1.
    } else {
        light::dark_exposure(&o, &source)
    });
    base["sampling"] = json!(
        "View integration at selected resolution before FP16 upload. Directions below the horizon use the horizon row. Diffuse uses 192 cosine samples and Lambertian ground when present. Roughness affects the receiving BRDF only."
    );
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use world::climate::{Atmosphere, CloudShadows, Clouds};

    #[test]
    fn sky_inspect_reports_clear_and_declarative_volumetric_clouds() {
        let mut project = world::fixtures::example();
        project.game.environment.sky = None;
        project.game.environment.clouds = 0.0;
        project.game.environment.atmosphere = None;
        let clear = inspect(&project, "rev-clear", &json!({}), &[Vec3::Y], 0.5).unwrap();
        assert_eq!(clear["clouds"]["resolved"]["active"], false);
        assert_eq!(clear["clouds"]["overcastFactor"], 0.0);
        assert!((clear["clouds"]["meanTransmittance"].as_f64().unwrap() - 1.0).abs() < 1e-6);

        project.game.environment.atmosphere = Some(Atmosphere {
            clouds: Some(Clouds {
                base_altitude: 1400.0,
                thickness: 2400.0,
                coverage: Some(0.75),
                cloud_type: 0.7,
                cirrus: 0.45,
                shadows: CloudShadows {
                    strength: 0.85,
                    reach: 3000.0,
                },
                ..Default::default()
            }),
            ..Default::default()
        });
        let cloudy = inspect(
            &project,
            "rev-cloudy",
            &json!({"eye": [0.0, 2000.0, 0.0]}),
            &[Vec3::Y],
            0.5,
        )
        .unwrap();
        assert_eq!(cloudy["clouds"]["resolved"]["active"], true);
        assert_eq!(cloudy["clouds"]["resolved"]["shadowActive"], true);
        assert_eq!(cloudy["clouds"]["resolved"]["skyCoupled"], true);
        assert_eq!(cloudy["clouds"]["resolved"]["cirrusActive"], true);
        assert!((cloudy["clouds"]["resolved"]["baseAltitude"].as_f64().unwrap() - 1400.0).abs() < 1e-4);
        assert!((cloudy["clouds"]["resolved"]["thickness"].as_f64().unwrap() - 2400.0).abs() < 1e-4);
        assert!(cloudy["clouds"]["overcastFactor"].as_f64().unwrap() > 0.3);
        assert!(cloudy["clouds"]["meanTransmittance"].as_f64().unwrap() < 0.9);
    }
}
