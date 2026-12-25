//! Numbers and names as an agent reads them.
use glam::DVec3;

/// Three significant digits without trailing zeros.
pub fn short(x: f64) -> String {
    if x == 0. || !x.is_finite() {
        return "0".into();
    }
    let digits = (2 - x.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let s = format!("{x:.digits$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').into() } else { s }
}
/// `12.5 mm` or `1.2 m`.
pub fn length(x: f64) -> String {
    if x.abs() < 0.9995 { format!("{} mm", short(x * 1000.)) } else { format!("{} m", short(x)) }
}
pub fn volume(x: f64) -> String {
    match x.abs() {
        v if v >= 1e-2 => format!("{} m\u{b3}", short(x)),
        v if v >= 1e-7 => format!("{} cm\u{b3}", short(x * 1e6)),
        _ => format!("{} mm\u{b3}", short(x * 1e9)),
    }
}
pub fn area(x: f64) -> String {
    if x >= 0.1 { format!("{} m\u{b2}", short(x)) } else { format!("{} cm\u{b2}", short(x * 1e4)) }
}
/// Metres to a tenth of a millimetre, as recipe code.
pub fn point(p: DVec3) -> String {
    let n = |x: f64| {
        let s = format!("{:.4}", x + 0.);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".to_string() } else { s.into() }
    };
    format!("[{}, {}, {}]", n(p.x), n(p.y), n(p.z))
}
pub fn size(p: DVec3) -> String {
    format!("{} x {} x {} m", short(p.x), short(p.y), short(p.z))
}
/// `` `a`, `b` and `c` ``. Long lists end in a count.
pub fn names<S: AsRef<str>>(all: &[S]) -> String {
    let quoted = |s: &S| format!("`{}`", s.as_ref());
    match all {
        [] => String::new(),
        [a] => quoted(a),
        _ if all.len() > 5 => {
            format!("{} and {} more", all[..4].iter().map(quoted).collect::<Vec<_>>().join(", "), all.len() - 4)
        }
        [head @ .., last] => {
            format!("{} and {}", head.iter().map(quoted).collect::<Vec<_>>().join(", "), quoted(last))
        }
    }
}
/// `a, b and c`.
pub fn listed(all: &[String]) -> String {
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}
/// One length, or the range when a group differs.
pub fn range(all: impl Iterator<Item = f64> + Clone) -> String {
    let (lo, hi) = all.fold((f64::INFINITY, 0f64), |(a, b), x| (a.min(x), b.max(x)));
    let (a, b) = (length(lo), length(hi));
    if a == b { a } else { format!("{a} to {b}") }
}
pub fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

const SIDES: [&str; 18] = [
    "left", "right", "l", "r", "front", "back", "rear", "f", "b", "fl", "fr", "bl", "br", "rl", "rr", "top", "bottom",
    "mid",
];
/// The name a family of parts shares: `leg` for `leg.0`, `leg_left` and
/// `leg.fl`. A lone word such as `top` stays itself.
pub fn stem(name: &str) -> String {
    let words: Vec<&str> = name.split(['.', '_', '-', ' ']).filter(|w| !w.is_empty()).collect();
    let plain = |w: &&&str| {
        let w = w.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
        !w.is_empty() && !SIDES.contains(&w.as_str())
    };
    let kept: Vec<&str> =
        words.iter().filter(plain).map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit())).collect();
    if kept.is_empty() { name.into() } else { kept.join(".") }
}
/// Gather items with equal keys, in order of first appearance.
pub fn group<T, K: PartialEq>(items: Vec<T>, key: impl Fn(&T) -> K) -> Vec<Vec<T>> {
    let mut out: Vec<(K, Vec<T>)> = vec![];
    for item in items {
        let k = key(&item);
        match out.iter_mut().find(|(other, _)| *other == k) {
            Some((_, list)) => list.push(item),
            None => out.push((k, vec![item])),
        }
    }
    out.into_iter().map(|(_, list)| list).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_read_well() {
        assert_eq!(length(0.0032), "3.2 mm");
        assert_eq!(length(0.12345), "123 mm");
        assert_eq!(length(1.), "1 m");
        assert_eq!(length(0.00004), "0.04 mm");
        assert_eq!(short(1234.5), "1234");
        assert_eq!(volume(1.25e-5), "12.5 cm\u{b3}");
        assert_eq!(point(DVec3::new(0., -0.00001, 0.0032)), "[0, 0, 0.0032]");
    }
    #[test]
    fn families_share_a_stem() {
        for name in ["leg.0", "leg_left", "leg.fl", "leg3", "leg"] {
            assert_eq!(stem(name), "leg");
        }
        assert_eq!(stem("top"), "top");
        assert_eq!(stem("door.handle"), "door.handle");
        assert_eq!(names(&["a", "b", "c"]), "`a`, `b` and `c`");
    }
}
