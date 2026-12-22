//! Size checks on saved game state, with advice for the author when one fails.
use serde_json::Value;

/// `state` must be an object of at most `kib` KiB of JSON. The error names the
/// largest top-level keys.
pub fn check(name: &str, state: &Value, kib: usize) -> crate::Result<()> {
    let Some(keys) = state.as_object() else {
        return Err(format!("{name} must be an object"));
    };
    let bytes = state.to_string().len();
    let limit = kib * 1024;
    if bytes <= limit {
        return Ok(());
    }
    let size = |n: usize| match n {
        0..1024 => format!("{n} bytes"),
        _ => format!("{:.1} KiB", n as f64 / 1024.),
    };
    let mut rows = keys.iter().map(|(k, v)| (v.to_string().len(), k)).collect::<Vec<_>>();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let top = rows
        .iter()
        .take(5)
        .map(|(n, k)| format!("{} ({})", k.chars().take(64).collect::<String>(), size(*n)))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "{name} must be an object up to {kib} KiB. It is {} ({} bytes over). Largest keys: {top}. Every save and checkpoint copies this state, so keep only values that change in it. Put fixed data such as animation samples or tables in a script registered in game.play.sdk.libraries and read it with useLibrary(id). See docs/libraries.md",
        size(bytes),
        bytes - limit
    ))
}
