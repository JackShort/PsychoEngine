//! What differs between two builds, part by part, in a few words each.
use super::record::{Part, Record, turns};
use crate::kernel::follow::Way;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Three significant digits, or millimetres for something small.
pub fn metres(x: f64) -> String {
    let digits = if x.abs() >= 10. { 1 } else if x.abs() >= 1. { 2 } else { 3 };
    let text = format!("{x:.digits$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if matches!(text, "-0" | "") { "0".into() } else { text.into() }
}
/// Four significant digits.
fn digits(x: f64) -> String {
    let places = (3 - x.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let text = format!("{x:.places$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').into() } else { text }
}
fn far(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    (0..3).any(|i| (a[i] - b[i]).abs() > tolerance)
}
/// `hinge -90..0°`, for tables and reasons.
pub fn joint(p: &Part) -> String {
    let Some(j) = &p.joint else { return String::new() };
    let kind = serde_json::to_value(j.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let unit = if turns(j.kind) { "°" } else { " m" };
    let pitch = j.pitch.map_or(String::new(), |p| format!(", {} m a turn", metres(p)));
    let follows = j.follows.as_ref().map_or(String::new(), |f| {
        let how = match &f.way {
            // As the recipe counts, in degrees and metres.
            Way::Times(k) => match k * if f.slides == turns(j.kind) { if f.slides { 57.29577951308232 } else { 0.017453292519943295 } } else { 1. } {
                k if (k - 1.).abs() < 1e-9 => String::new(),
                k => format!(" {} times", digits(k)),
            },
            Way::Values(p) => format!(" by {} pairs", p.len()),
            Way::Curve(_) => f.keeps.as_ref().map_or(String::new(), |k| format!(" and keeps {k}")),
        };
        format!(", follows {}{how}", f.joint)
    });
    match j.range() {
        Some([lo, hi]) => format!("{kind} {}..{}{unit}{pitch}{follows}", metres(lo), metres(hi)),
        None => kind + &pitch + &follows,
    }
}

/// `boom to stick, in 4 pieces`.
pub fn reach(p: &Part) -> Option<String> {
    let r = p.reach.as_ref()?;
    let pieces = r.pieces.map_or(String::new(), |[n, _]| format!(", stretches over {n} pieces"));
    Some(format!("{} to {}{pieces}", p.parent.as_deref().unwrap_or_default(), r.to))
}

/// How the shape differs: which sizes, and by how much.
fn reshaped(a: &Part, b: &Part) -> String {
    let mut out = vec![];
    let (from, to) = (a.size(), b.size());
    let axes: Vec<usize> = (0..3).filter(|&i| (from[i] - to[i]).abs() > 5e-5).collect();
    // As many digits as it takes to see a difference.
    let alike = axes.iter().any(|&i| metres(from[i]) == metres(to[i]));
    let show = |x: f64| if alike { format!("{x:.4}") } else { metres(x) };
    let all = |v: [f64; 3]| v.map(show).join(" × ");
    match axes[..] {
        [] => {}
        [i] => out.push(format!("size in {} {} → {} m", ["x", "y", "z"][i], show(from[i]), show(to[i]))),
        _ => out.push(format!("size {} → {} m", all(from), all(to))),
    }
    let share = |name: &str, x: f64, y: f64| {
        let percent = if x.abs() > 1e-12 { (y / x - 1.) * 100. } else { 0. };
        (percent.abs() >= 0.05).then(|| format!("{name} {percent:+.1}%"))
    };
    out.extend(share("volume", a.volume, b.volume));
    out.extend(share("surface", a.area, b.area));
    if a.triangles != b.triangles {
        out.push(format!("{} → {} triangles", a.triangles, b.triangles));
    }
    if out.is_empty() { "reshaped: details moved within the same size".into() } else { format!("reshaped: {}", out.join(", ")) }
}

/// Why a part differs, with what matters most first. Empty when nothing
/// visible or physical did.
pub fn reasons(a: &Part, b: &Part) -> Vec<String> {
    let mut out = vec![];
    if !a.same_shape(b) {
        out.push(reshaped(a, b));
    }
    let shift: [f64; 3] = std::array::from_fn(|i| b.center()[i] - a.center()[i]);
    if far(a.center(), b.center(), 5e-5) {
        out.push(format!("moved ({}, {}, {}) m", metres(shift[0]), metres(shift[1]), metres(shift[2])));
    }
    if a.parent != b.parent {
        let name = |p: &Part| p.parent.clone().unwrap_or_else(|| "nothing".into());
        out.push(format!("parent {} → {}", name(a), name(b)));
    }
    if a.joint != b.joint {
        let name = |p: &Part| if p.joint.is_some() { joint(p) } else { "fixed".into() };
        let (from, to) = (name(a), name(b));
        out.push(if from == to { format!("{to} settings") } else { format!("joint {from} → {to}") });
    } else if a.joint.is_some() && far(a.origin, b.origin, 5e-5) {
        out.push("pivot moved".into());
    }
    if a.reach != b.reach {
        let name = |p: &Part| p.reach.as_ref().map_or("nothing".into(), |r| format!("`{}`", r.to));
        let (from, to) = (name(a), name(b));
        out.push(if from == to { "the places it reaches between moved".into() } else { format!("reaches to {from} → {to}") });
    }
    if a.materials != b.materials {
        out.push(format!("material {} → {}", a.materials.join("+"), b.materials.join("+")));
    }
    if a.mass != b.mass {
        let name = |p: &Part| p.mass.map_or("by its material".into(), |m| format!("{m} kg"));
        out.push(format!("mass {} → {}", name(a), name(b)));
    }
    for (differs, name) in [
        (a.colliders != b.colliders, "colliders"),
        (a.sockets != b.sockets, "sockets"),
        (a.touches != b.touches, "touches"),
        (a.decals != b.decals, "decals"),
        (a.coats != b.coats, "coat"),
    ] {
        if differs {
            out.push(name.into());
        }
    }
    out
}

pub fn compare(before: &Record, after: &Record) -> Value {
    let mut changed = serde_json::Map::new();
    let mut same = 0;
    for b in &after.parts {
        let Some(a) = before.find(&b.name) else { continue };
        let why = reasons(a, b);
        if why.is_empty() {
            same += 1;
        } else {
            changed.insert(b.name.clone(), json!(why.join("; ")));
        }
    }
    let missing = |from: &Record, of: &Record| -> Vec<String> {
        from.parts.iter().filter(|p| of.find(&p.name).is_none()).map(|p| p.name.clone()).collect()
    };
    let mut out = json!({"added":missing(after,before),"removed":missing(before,after),"changed":changed,"unchanged":same});
    let mut shades = vec![];
    for name in before.materials.keys().chain(after.materials.keys()).collect::<BTreeSet<_>>() {
        shades.push(match (before.materials.get(name), after.materials.get(name)) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(_), Some(_)) => format!("{name} changed"),
            (None, _) => format!("{name} added"),
            _ => format!("{name} removed"),
        });
    }
    if !shades.is_empty() {
        out["materials"] = json!(shades);
    }
    // Only a size that nobody asked for. Another quality is a request.
    let edge = |r: &Record| Some(r.texture?.min(super::build::quality(&r.quality).ok()?.texture));
    if before.quality == after.quality
        && let (Some(a), Some(b)) = (edge(before), edge(after))
        && a != b
    {
        out["texture"] = json!(format!(
            "size {a} → {b}, from the area to cover and the finest decal. To hold one size, set atlas in the recipe: finish({{ atlas: {a} }})."
        ));
    }
    if before.clips != after.clips {
        out["clips"] = json!(format!("{} → {}", before.clips.join(", "), after.clips.join(", ")));
    }
    out
}
