//! Infrequent display requests. The page can retain an immutable snapshot
//! of the renderer's choices, including those of custom player builds.
use super::{Cadence, fixed_scale, grid, relief};
use crate::{
    cadence::valid_web_limit,
    quality::AntiAliasing,
    scalability::{GraphicsSettings, QUALITY_MODES, parse_shadow_cache},
    tier::Tier,
};
use serde_json::{Map, Value, json};

pub(super) const SCALE_REASONS: [&str; 7] = [
    "",
    "memory",
    "headroom",
    "gpu far over",
    "gpu",
    "missed frames",
    "little gain",
];

fn outputs() -> Vec<String> {
    let mut values = vec!["auto".to_owned()];
    values.extend(grid::HEIGHTS.map(|height| format!("{height}p")));
    values.push("native".to_owned());
    values
}

pub(super) fn catalog() -> Value {
    let mut profiles = Map::new();
    for name in QUALITY_MODES {
        let tier = Tier::new(false, Some(name)).unwrap_or_default();
        let low = tier.compact();
        profiles.insert(
            name.into(),
            json!({
                "low":low, "mobile":tier==Tier::Mobile, "base":Cadence::base_hz(low),
                "ladder":if low { "low" } else { "standard" }
            }),
        );
    }
    json!({
        "profiles":profiles, "qualityModes":QUALITY_MODES,
        "graphicsOptions":GraphicsSettings::options(),
        "antiAliasingModes":AntiAliasing::ALL.map(AntiAliasing::name),
        "maxDimension":grid::MAX_EDGE, "outputs":outputs(),
        "refresh":Cadence::new(false,None).refresh, "history":32,
        "tiers":{"standard":relief::Relief::tiers(false),"low":relief::Relief::tiers(true)},
        "demoteRatio":relief::DEMOTE, "demoteWindows":relief::DEMOTE_WINDOWS,
        "promoteWindows":relief::PROMOTE_WINDOWS,
        "scaleReasons":SCALE_REASONS, "reliefReasons":["","gpu relief","relief headroom"],
        "cadenceReasons":["","pressure","initial headroom","sustained headroom"]
    })
}

/// A missing entry is different from a deliberate zero. A malformed value
/// in one field must not discard any of the other settings.
pub(super) fn preferences(input: &Value) -> Value {
    let choice = input["quality"]
        .as_str()
        .filter(|name| QUALITY_MODES.contains(name));
    let output = input["outputResolution"]
        .as_str()
        .filter(|name| outputs().iter().any(|v| v == name));
    let aa = input["antiAliasing"]
        .as_str()
        .filter(|name| AntiAliasing::ALL.map(AntiAliasing::name).contains(name));
    let mut scale = json!("auto");
    if let Some(n) = input["resolution"].as_f64().filter(|v| fixed_scale(*v)) {
        scale = json!(n);
    }
    let mut limit = json!("auto");
    if let Some(n) = input["frameLimit"].as_f64().filter(|v| valid_web_limit(*v)) {
        limit = json!(n);
    }
    let cache = match parse_shadow_cache(&input["shadowCacheMiB"]) {
        Ok(Some(n)) => json!(n),
        Ok(None) => json!("auto"),
        Err(_) => Value::Null,
    };
    json!({
        "quality":choice.unwrap_or("auto"), "outputResolution":output.unwrap_or("auto"),
        "antiAliasing":aa.unwrap_or(AntiAliasing::Tsr.name()), "resolution":scale,
        "frameLimit":limit, "shadowCacheMiB":cache
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn web_profiles_are_the_renderer_profiles() {
        let table = catalog();
        assert_eq!(table["tiers"]["low"][1]["disabled"], json!(["sunDetail"]));
        assert_eq!(
            table["tiers"]["standard"][3]["shading"]["localSoftShadows"],
            false
        );
        assert_eq!(table["graphicsOptions"], GraphicsSettings::options());
        let mixed = preferences(&json!({
            "quality":"mobile", "outputResolution":"2160p", "antiAliasing":"invalid",
            "resolution":0.91, "frameLimit":66, "shadowCacheMiB":"0"
        }));
        assert_eq!(mixed["quality"], "mobile");
        assert_eq!(mixed["outputResolution"], "2160p");
        assert_eq!(mixed["antiAliasing"], "tsr");
        assert_eq!(mixed["frameLimit"], "auto");
        assert_eq!(mixed["resolution"], 0.91);
        assert_eq!(mixed["shadowCacheMiB"], 0);
    }
}
