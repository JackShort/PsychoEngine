//! Opt-in draw diagnostics. Transform the already expanded, validated fragment
//! entry only. No re-draw and no storage writes from a fragment shader. The
//! extra blend attachment sees exactly the same discard, clipping and depth
//! tests as the color output. Custom return structures remain unmodified.
use super::{Blend, Graph, Pass, Stage};
use std::ops::Range;

// Locate identifiers and punctuation, skipping WGSL's nested block comments.
// Keep source offsets instead of rebuilding tokens (including Unicode names).
fn token(s: &str, at: &mut usize) -> Option<Range<usize>> {
    let bytes = s.as_bytes();
    while *at < bytes.len() {
        let i = *at;
        let ch = s[i..].chars().next()?;
        *at += ch.len_utf8();
        if ch.is_whitespace() {
            continue;
        }
        if bytes[i..].starts_with(b"//") {
            while *at < bytes.len() && !matches!(bytes[*at], b'\n' | b'\r') {
                *at += 1
            }
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            *at += 1;
            let mut depth = 1;
            while depth != 0 {
                let pair = bytes.get(*at..*at + 2)?;
                match pair {
                    b"/*" => {
                        depth += 1;
                        *at += 2
                    }
                    b"*/" => {
                        depth -= 1;
                        *at += 2
                    }
                    _ => *at += 1,
                }
            }
            continue;
        }
        if ch == '_' || ch.is_alphanumeric() || !ch.is_ascii() {
            while *at < bytes.len() {
                let ch = s[*at..].chars().next()?;
                if ch != '_' && !ch.is_alphanumeric() && ch.is_ascii() {
                    break;
                }
                if ch.is_whitespace() {
                    break;
                }
                *at += ch.len_utf8();
            }
        }
        return Some(i..*at);
    }
    None
}

fn instrument(src: &str, blend: Blend) -> Option<String> {
    // Reserve just these names, and only when measuring.
    if src.contains("OECoverageSample") || src.contains("oe_coverage_result") {
        return None;
    }
    let mut at = 0;
    loop {
        let t = token(src, &mut at)?;
        if &src[t] == "fn" && &src[token(src, &mut at)?] == "fs_main" {
            break;
        }
    }
    // The return type must be the literal ABI type. A custom structure
    // could swap its fields, even with identical output locations.
    let mut previous = None;
    loop {
        let t = token(src, &mut at)?;
        if &src[t.clone()] == "{" {
            break;
        }
        previous = Some(t);
    }
    let result = previous?;
    if &src[result.clone()] != "OESurface" {
        return None;
    }
    let mut out = String::with_capacity(src.len() + 700);
    out.push_str(&src[..result.start]);
    out.push_str("OECoverageSample");
    let mut last = result.end;
    let mut depth = 1;
    while depth != 0 {
        let t = token(src, &mut at)?;
        match &src[t.clone()] {
            "{" => depth += 1,
            "}" => depth -= 1,
            "return" => {
                out.push_str(&src[last..t.end]);
                out.push_str(" oe_coverage_result(");
                loop {
                    let term = token(src, &mut at)?;
                    match &src[term.clone()] {
                        ";" => {
                            out.push_str(&src[t.end..term.start]);
                            last = term.start;
                            break;
                        }
                        "{" | "}" => return None,
                        _ => (),
                    }
                }
                out.push(')');
            }
            _ => (),
        }
    }
    out.push_str(&src[last..]);
    // Location 0 alpha stores distance on replace passes.
    let weight = if blend == Blend::Replace {
        "1."
    } else {
        "select(0.,1.,v.color.w>0.)"
    };
    out.push_str(&format!(
        r#"
struct OECoverageSample {{
    @location(0) color:vec4f,
    @location(1) motion:vec4f,
    @location(2) writes:vec2f,
}}
fn oe_coverage_result(v:OESurface)->OECoverageSample {{
    return OECoverageSample(v.color,v.motion,vec2f(1.,{weight}));
}}
"#
    ));
    Some(out)
}

impl Graph {
    /// Build a coverage variant using the same compiled bindings. Only surface
    /// draws are eligible. The normal rendering path never requests this text.
    pub fn coverage_wgsl(&self, p: &Pass) -> Result<String, String> {
        if p.stage != Stage::Draw {
            return Err("coverage requires a draw pass".into());
        }
        instrument(&self.wgsl(p)?, p.blend)
            .ok_or_else(|| "coverage requires fs_main returning the standard OESurface".into())
    }
}

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use super::*;
    #[test]
    fn coverage_preserves_discard_branches_and_helper_returns() {
        let source = r#"
struct OESurface { @location(0) color:vec4f,@location(1) motion:vec4f }
fn tint(x:f32)->vec4f{return vec4f(x);}
@fragment fn /* fake } fn fs_main */ fs_main(@location(0) x:f32)->OESurface{
   // return ; }
   if x<=0. {discard;}
   if x<0.5 {return/* ; /* return */ } */OESurface(tint(0.),tint(x));}
   return OESurface(tint(x),tint(1.));
}
fn another()->f32{return 2.;}
"#;
        for mode in [Blend::Alpha, Blend::Replace, Blend::Add] {
            let code = instrument(source, mode).unwrap();
            assert_eq!(code.matches("return oe_coverage_result(").count(), 2);
            assert!(code.contains("return vec4f(x);"));
            assert!(code.contains("return 2.;"));
            assert_eq!(code.contains("v.color.w>0."), mode != Blend::Replace);
            let module = naga::front::wgsl::parse_str(&code)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&code)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap();
        }
        assert!(instrument(&source.replace("->OESurface", "->Other"), Blend::Alpha).is_none());
        assert!(instrument("/* invalid", Blend::Alpha).is_none());
    }
}
