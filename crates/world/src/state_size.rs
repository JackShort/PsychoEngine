//! Size checks on saved game state, with advice for the author when one fails.
use serde_json::{Map, Value};

fn size(n: usize) -> String {
    match n {
        0..1024 => format!("{n} bytes"),
        _ => format!("{:.1} KiB", n as f64 / 1024.),
    }
}
/// How many bytes of JSON a value takes, without writing them anywhere.
fn length(value: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).expect("a value is always JSON");
    count.0
}
/// No less than [`length`]. Try the lengths alone first: even the longest
/// escape, a control byte written as `\u0000`, uses at most six bytes.
/// Scan the text for escapes only near the limit. Numbers need no formatting
/// until the tighter bound also fails. Saturate before a 32-bit sum can wrap.
fn bound<const SCAN: bool>(value: &Value) -> usize {
    let text = |s: &str| {
        let escapes = if SCAN {
            s.bytes().filter(|b| *b < 0x20 || matches!(b, b'"' | b'\\')).count()
        } else {
            s.len()
        };
        (s.len() + 2).saturating_add(escapes.saturating_mul(5))
    };
    match value {
        Value::Null | Value::Bool(_) => 5,
        Value::Number(_) => 25,
        Value::String(s) => text(s),
        Value::Array(list) => list.iter().fold(2 + list.len(), |n, v| n.saturating_add(bound::<SCAN>(v))),
        Value::Object(rows) => rows.iter().fold(2 + 2 * rows.len(), |n, (k, v)| {
            n.saturating_add(text(k)).saturating_add(bound::<SCAN>(v))
        }),
    }
}
/// The `count` entries with the longest JSON, with their sizes.
fn largest(entries: &Map<String, Value>, count: usize) -> String {
    let mut rows = entries.iter().map(|(k, v)| (length(v), k)).collect::<Vec<_>>();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    rows.iter()
        .take(count)
        .map(|(n, k)| format!("{} ({})", k.chars().take(64).collect::<String>(), size(*n)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `state` must be a JSON object (no byte ceiling).
pub fn check_object(name: &str, state: &Value) -> crate::Result<()> {
    if state.is_object() {
        Ok(())
    } else {
        Err(format!("{name} must be an object"))
    }
}

/// `state` must be an object of at most `kib` KiB of JSON. The error names the
/// largest top-level keys.
pub fn check(name: &str, state: &Value, kib: usize) -> crate::Result<()> {
    let Some(keys) = state.as_object() else {
        return Err(format!("{name} must be an object"));
    };
    let limit = kib.saturating_mul(1024);
    if bound::<false>(state) <= limit || bound::<true>(state) <= limit {
        return Ok(());
    }
    let bytes = length(state);
    if bytes <= limit {
        return Ok(());
    }
    let top = largest(keys, 5);
    Err(format!(
        "{name} must be an object up to {kib} KiB. It is {} ({} bytes over). Largest keys: {top}. Every save and checkpoint copies this state, so keep only values that change in it. Put fixed data such as animation samples or tables in a script registered in game.play.sdk.libraries and read it with useLibrary(id). See docs/libraries.md",
        size(bytes),
        bytes - limit
    ))
}

/// Enforce `web_kib` KiB (scaled by `vm_scale`) when simulation budgets are
/// constrained (e.g. `profile: "web"`), and allow arbitrary JSON objects when
/// simulation budgets are unconstrained.
pub fn check_for_budgets(
    name: &str,
    state: &Value,
    web_kib: usize,
    budgets: &crate::ResolvedBudgets,
) -> crate::Result<()> {
    if budgets.simulation.is_unconstrained() {
        check_object(name, state)
    } else {
        let kib = web_kib.saturating_mul(budgets.simulation.vm_scale() as usize);
        check(name, state, kib)
    }
}

/// `play.audio` may take 32 KiB of JSON, or 128 KiB with sound graphs. The
/// error names the largest sections and what is largest inside them.
pub fn check_audio(audio: &Value) -> crate::Result<()> {
    let Some(keys) = audio.as_object() else {
        return Err("play.audio must be an object".into());
    };
    let graphs = keys.contains_key("graphs");
    let kib = if graphs { 128 } else { 32 };
    let (bytes, limit) = (length(audio), kib * 1024);
    if bytes <= limit {
        return Ok(());
    }
    let mut sections = keys.iter().map(|(k, v)| (length(v), k, v)).collect::<Vec<_>>();
    sections.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let top = sections
        .iter()
        .take(3)
        .map(|(n, k, v)| {
            let k = k.chars().take(64).collect::<String>();
            match v.as_object().filter(|m| !m.is_empty()) {
                Some(m) => format!("{k} ({}, {} {}, largest {})", size(*n), m.len(), if m.len() == 1 { "entry" } else { "entries" }, largest(m, 3)),
                None => format!("{k} ({})", size(*n)),
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    let advice = if graphs {
        " Graphs that differ only in playback rate, gain, bus, range, priority or spatial settings can be one graph with an entry each in play.audio.cues, such as {\"graph\":\"growl\",\"pitch\":0.94}. Remove graphs that no cue or script plays. See docs/audio.md"
    } else {
        ""
    };
    Err(format!(
        "play.audio must be an object up to {kib} KiB. It is {bytes} bytes against a limit of {limit} ({} over). Largest parts: {top}.{advice}",
        bytes - limit
    ))
}

/// Enforce `check_audio` when simulation budgets are constrained (e.g.
/// `profile: "web"`), and allow arbitrary JSON objects when unconstrained.
pub fn check_audio_for_budgets(
    audio: &Value,
    budgets: &crate::ResolvedBudgets,
) -> crate::Result<()> {
    if budgets.simulation.is_unconstrained() {
        check_object("play.audio", audio)
    } else {
        check_audio(audio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_length_is_that_of_the_text() {
        let v = json!({"a\"b\n": [1, -2.5, 1e-9, 0.1, null, true], "ü": {"\u{1}": "tab\t and \\"}, "empty": {}});
        assert_eq!(length(&v), v.to_string().len());
    }
    #[test]
    fn a_state_is_never_longer_than_its_bound() {
        let numbers = [f64::MAX, f64::MIN_POSITIVE, -f64::EPSILON, -1.2345678901234567e-300, 0.1 + 0.2, -0.0, 1e15];
        let whole = [json!(u64::MAX), json!(i64::MIN), json!(0), json!(null), json!(false), json!([]), json!({}), json!("")];
        let text = [json!("a\"b\n\u{1}\u{7f}\\"), json!({"ü\t": {"\"": "é"}, "": [[], {}]})];
        for v in numbers.map(|x| json!(x)).into_iter().chain(whole).chain(text) {
            let rows = json!({"one": v, "more": [v, v, v]});
            for v in [v, rows] {
                assert!(bound::<false>(&v) >= bound::<true>(&v));
                assert!(bound::<true>(&v) >= length(&v), "{v}: {} < {}", bound::<true>(&v), length(&v));
            }
        }
    }

    #[test]
    fn both_bounds_agree_with_the_writer_at_the_byte_limit() {
        // Some strings cost six bytes per byte. Others need no escapes at all.
        // Only the exact count can settle the last byte in these examples.
        for text in ["\u{0}".repeat(160), "\"\\\t".repeat(150), "星🌘".repeat(120), "q".repeat(950)] {
            let mut value = json!({"\u{0}": [null, true, {"\n": text}], "pad": ""});
            let missing = 1024 - length(&value);
            value["pad"] = json!("a".repeat(missing));
            assert_eq!(length(&value), 1024);
            assert!(bound::<false>(&value) >= bound::<true>(&value));
            assert!(bound::<true>(&value) >= 1024);
            check("state", &value, 1).unwrap();
            value["pad"] = json!("a".repeat(missing + 1));
            let message = check("state", &value, 1).unwrap_err();
            assert!(message.contains("1 bytes over") && message.contains("Largest keys:"), "{message}");
        }
    }
    #[test]
    fn a_refused_sound_config_reports_its_size_and_largest_parts() {
        let graph = |n: usize| json!({"duration": 1, "nodes": [{"id": "x".repeat(n), "type": "noise"}]});
        let mut graphs = (0..300).map(|i| (format!("g{i}"), graph(40))).collect::<Map<_, _>>();
        let mut audio = json!({"graphs": graphs, "cues": {"é": {"graph": "g0"}}});
        assert!(check_audio(&audio).is_ok());
        // Exactly at the limit passes. One byte more does not.
        let room = 128 * 1024 - audio.to_string().len();
        graphs.insert("g299".into(), graph(40 + room));
        audio["graphs"] = graphs.clone().into();
        assert_eq!(audio.to_string().len(), 128 * 1024);
        assert!(check_audio(&audio).is_ok());
        graphs.insert("g299".into(), graph(41 + room));
        audio["graphs"] = graphs.into();
        let error = check_audio(&audio).unwrap_err();
        for part in ["It is 131073 bytes against a limit of 131072 (1 over)", "graphs (", ", 300 entries, largest g299 (", "cues (21 bytes, 1 entry", "\"pitch\":0.94"] {
            assert!(error.contains(part), "{part}: {error}");
        }
        let flat = check_audio(&json!({"music": {"preset": "x".repeat(33000)}})).unwrap_err();
        assert!(flat.contains("up to 32 KiB") && flat.contains("music (32.2 KiB") && !flat.contains("play.audio.cues"), "{flat}");
        assert!(check_audio(&json!([])).is_err());
    }

    #[test]
    fn unconstrained_budgets_lift_state_and_audio_byte_ceilings_while_web_enforces_them() {
        let big = json!({"payload": "x".repeat(96 * 1024)});
        let unconstrained = crate::ResolvedBudgets::default();
        let web = crate::ResolvedBudgets::web();

        assert!(check_for_budgets("state", &big, 64, &unconstrained).is_ok());
        assert!(check_for_budgets("state", &json!([]), 64, &unconstrained).is_err());
        let err = check_for_budgets("state", &big, 64, &web).unwrap_err();
        assert!(err.contains("up to 64 KiB"), "{err}");

        let big_audio = json!({"music": {"preset": "x".repeat(160 * 1024)}});
        assert!(check_audio_for_budgets(&big_audio, &unconstrained).is_ok());
        assert!(check_audio_for_budgets(&json!([]), &unconstrained).is_err());
        let aerr = check_audio_for_budgets(&big_audio, &web).unwrap_err();
        assert!(aerr.contains("up to 32 KiB"), "{aerr}");
    }
}
