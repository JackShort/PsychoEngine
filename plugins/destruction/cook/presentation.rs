//! Validate authored cosmetic parameters before any host-side installation.
use super::*;

pub(super) const STYLES: [&str; 6] = ["chip", "shard", "splinter", "grit", "flake", "prism"];

pub(super) fn guide() -> Value {
    json!({
        "path":"source.effects",
        "units":"World metres and seconds. Y up. Affects cosmetic lanes only.",
        "palette":{
            "key":"Material preset used by a piece or bond",
            "color":"#rrggbb in sRGB or three linear reflectances in [0,1]",
            "style":STYLES,
            "count":"0 to 1024 requested per source",
            "finish":["roughness","metallic","transmission tint","grain"]},
        "launch":["vx","vy","vz","velocity spread"],
        "physics":["radius m","spin rad/s","gravity m/s^2","restitution"],
        "cleanup":["slide drag 1/s","settling s","lifetime s","0 fade, 1 shrink, 2 sink"],
        "floor":"Landing plane height m",
        "wind":"Wind response coefficient in [0,4]",
        "cues":"First landing notices per source in [0,32]",
        "splash":"Water-entry policy flag",
        "example":{"palette":{"stone":{"color":"#ae6035","finish":[0.69,0.04,0.0,0.23]}},
            "physics":[0.046,8,9.81,0.31],"cleanup":[4.2,0.44,4.3,0]}
    })
}

pub(super) fn read<'a>(effects: &'a Value, kinds: &BTreeSet<&str>) -> Result<Option<&'a Value>> {
    check_keys(
        effects,
        &[
            "palette", "launch", "physics", "cleanup", "floor", "wind", "cues", "splash",
        ],
        "effects",
    )?;
    let Some(colors) = effects.get("palette") else {
        return Ok(None);
    };
    let colors_map = colors
        .as_object()
        .ok_or("effects.palette expects a material map")?;
    for (name, row) in colors_map {
        require(
            kinds.contains(name.as_str()),
            &format!("Unused debris material {name}"),
        )?;
        check_keys(
            row,
            &["color", "style", "count", "finish"],
            &format!("effects.palette.{name}"),
        )?;
    }
    Ok(Some(colors))
}

fn color(raw: &Value) -> Result<V> {
    if let Some(rgb) = raw.as_str() {
        require(
            rgb.len() == 7
                && rgb.starts_with('#')
                && rgb.bytes().skip(1).all(|c| c.is_ascii_hexdigit()),
            "Expected a #rrggbb palette color",
        )?;
        let mut linear = [0.; 3];
        for (i, c) in linear.iter_mut().enumerate() {
            let at = i * 2 + 1;
            let s = f64::from(u8::from_str_radix(&rgb[at..at + 2], 16).unwrap()) / 255.;
            let v = if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            };
            *c = f64::from(v as f32);
        }
        Ok(linear)
    } else {
        vector(raw, "palette.color", 0., 1.)
    }
}

fn tuple(value: &Value, name: &str, ranges: [(f64, f64); 4]) -> Result<Q> {
    let numbers = array(value, name, 4, 4)?;
    let mut values = [0.; 4];
    for (i, (lo, hi)) in ranges.into_iter().enumerate() {
        values[i] = number(&numbers[i], &format!("{name}[{i}]"), lo, hi)?;
    }
    Ok(values)
}

pub(super) fn resolve(
    row: Option<&Value>,
    preset: &Value,
    base: (V, Q),
) -> Result<(V, Q, usize, u32)> {
    let empty = json!({});
    let fields = row.unwrap_or(&empty);
    let tint = fields
        .get("color")
        .map(color)
        .transpose()?
        .unwrap_or(base.0);
    let finish = fields
        .get("finish")
        .map(|v| tuple(v, "palette.finish", [(0., 1.); 4]))
        .transpose()?
        .unwrap_or(base.1);
    let style = fields.get("style").unwrap_or(&preset["style"]);
    let index = STYLES
        .iter()
        .position(|k| style == k)
        .ok_or("Unknown palette.style")?;
    let count = uint(
        fields,
        "count",
        0,
        1024,
        preset["count"]
            .as_u64()
            .ok_or("Expected integer count preset")? as u32,
    )?;
    Ok((tint, finish, index, count))
}

pub(super) fn apply(settings: &Value, target: &mut Value) -> Result<()> {
    for (name, ranges) in [
        ("launch", [(-1e4, 1e4), (-1e4, 1e4), (-1e4, 1e4), (0., 1e4)]),
        ("physics", [(1e-4, 1e2), (-1e4, 1e4), (0.01, 1e4), (0., 1.)]),
        ("cleanup", [(0., 1e4), (0., 60.), (0.01, 60.), (0., 2.)]),
    ] {
        if let Some(value) = settings.get(name) {
            let values = tuple(value, name, ranges)?;
            if name == "cleanup" {
                require(values[3].fract() == 0., "Cleanup mode must be 0, 1 or 2")?;
            }
            target[name] = json!(values);
        }
    }
    if settings.get("wind").is_some() {
        target["wind"] = json!(field(settings, "wind", 0., 4., 0.1)?);
    }
    if settings.get("floor").is_some() {
        target["floor"] = json!(field(settings, "floor", -1e5, 1e5, 0.)?);
    }
    if settings.get("cues").is_some() {
        target["cues"] = json!(uint(settings, "cues", 0, 32, 2)?);
    }
    if settings.get("splash").is_some() {
        target["splash"] = json!(flag(settings, "splash", false)?);
    }
    Ok(())
}
