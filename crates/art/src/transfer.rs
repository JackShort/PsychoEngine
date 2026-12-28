//! File selection for native readers and the browser bootstrap.
//!
//! The browser reads the player itself through this policy. A separate page
//! worker never instantiates that player. Compile the finite set of responses
//! into data once, and check the installed worker against it when exporting.
//! Only explicit sidecar reads require the independent transfer decoder.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    File,
    Preferred,
    Required,
    Unsupported,
    NoDecoder,
}

/// A required standalone sidecar can never fall back to the ordinary URL.
/// For an optional sidecar the desktop prefers an existing ordinary file.
/// The browser prefers HTTP negotiation unless it observed a raw host.
pub fn source(only: bool, direct: bool, prefer: bool, decoder: bool) -> Source {
    match (only, direct, prefer, decoder) {
        (true, false, _, _) => Source::Unsupported,
        (true, _, _, false) => Source::NoDecoder,
        (true, _, _, true) => Source::Required,
        (false, true, true, _) => Source::Preferred,
        _ => Source::File,
    }
}

/// A raw world or script signals a host without Brotli negotiation.
/// Missing observations by themselves never justify importing a decoder.
fn probe(can_load: bool, startup: bool, encoded: bool, world: bool, glue: bool) -> bool {
    can_load && startup && !encoded && (world || glue)
}

// States 0 and 1 report invalid input, then each route has three commands:
// the store of a previous visit, the default HTTP cache and one reload.
const RAW: u8 = 2;
const PREFERRED: u8 = 5;
const REQUIRED: u8 = 8;

fn first(observed: u8) -> u8 {
    let flag = |mask| observed & mask != 0;
    let route = match source(flag(1), flag(2), flag(4), flag(8)) {
        Source::Unsupported => return 0,
        Source::NoDecoder => return 1,
        Source::File => RAW,
        Source::Preferred => PREFERRED,
        Source::Required => REQUIRED,
    };
    let (pending, kept) = (flag(16), flag(32));
    route + u8::from(pending || !kept)
}

fn plan(route: u8, phase: u8) -> String {
    let suffix = if route == RAW { "" } else { ".br" };
    let cache = ["keep", "default", "reload"][usize::from(phase)];
    let advance = |base: u8| if phase < 2 { base + phase + 1 } else { 0 };
    let retry = advance(route);
    let absent = advance(if route == PREFERRED { RAW } else { route });
    let load = u8::from(route == REQUIRED);
    format!(r#"["{suffix}","{cache}",{retry},{absent},{load}]"#)
}

/// Emit the exact declaration embedded in the shipped worker.
pub fn declaration() -> String {
    let mut out = String::from("const transferPolicy={\"probe\":[");
    for i in 0u8..32 {
        if i != 0 {
            out.push(',');
        }
        let flag = |mask| i & mask != 0;
        let load = probe(flag(1), flag(2), flag(4), flag(8), flag(16));
        out.push(if load { '1' } else { '0' });
    }
    out.push_str("],\"open\":[");
    for i in 0u8..64 {
        if i != 0 {
            out.push(',');
        }
        out.push_str(&first(i).to_string());
    }
    out.push_str("],\"read\":[null,null");
    for route in [RAW, PREFERRED, REQUIRED] {
        for phase in 0..3 {
            out.push(',');
            out.push_str(&plan(route, phase));
        }
    }
    out.push_str("],\"absent\":[403,404,406],\"max\":536870912,\"room\":262144,\"tail\":65536,\"overlap\":262144,\"decoder\":1048576}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_guards_and_retry_destinations() {
        assert_eq!(first(1), 0);
        assert_eq!(first(3), 1);
        assert_eq!(first(11), REQUIRED + 1);
        assert_eq!(first(11 | 32), REQUIRED);
        assert_eq!(first(11 | 32 | 16), REQUIRED + 1);
        assert_eq!(first(2 | 4), PREFERRED + 1);
        assert_eq!(first(2), RAW + 1);
        assert_eq!(plan(PREFERRED, 1), r#"[".br","default",7,4,0]"#);
        assert_eq!(plan(REQUIRED, 1), r#"[".br","default",10,10,1]"#);
        assert_eq!(plan(REQUIRED, 2), r#"[".br","reload",0,0,1]"#);
        assert!(!probe(true, true, true, true, true));
        assert!(probe(true, true, false, false, true));
    }
}
