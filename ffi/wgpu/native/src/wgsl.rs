//! Device-independent Naga interface. Shader composition, policy, costs,
//! diagnostics for authors and project state belong to the Venom caller.
use naga::{
    back::pipeline_constants::{PipelineConstantError, process_overrides},
    valid::{Capabilities, FunctionError, ValidationError, ValidationFlags, Validator},
};

// Naga omits source spans from its serialized IR. Retain the source range of
// each write, keyed by the pointer expression in its containing function.
// Only the authoring client knows how to map locations back to authored text.
fn store_spans(block: &naga::Block, rows: &mut Vec<[usize; 3]>) {
    use naga::Statement as S;
    for (statement, span) in block.span_iter() {
        match statement {
            S::Store { pointer, .. } => {
                if let Some(bytes) = span.to_range() {
                    rows.push([pointer.index(), bytes.start, bytes.end]);
                }
            }
            S::Block(child) => store_spans(child, rows),
            S::If { accept, reject, .. } => {
                store_spans(accept, rows);
                store_spans(reject, rows);
            }
            S::Switch { cases, .. } => {
                for case in cases {
                    store_spans(&case.body, rows);
                }
            }
            S::Loop { body, continuing, .. } => {
                store_spans(body, rows);
                store_spans(continuing, rows);
            }
            _ => {}
        }
    }
}

fn compile(source: &[u8]) -> Result<Vec<u8>, (u32, String)> {
    let source = std::str::from_utf8(source).map_err(|e| (1, e.to_string()))?;
    let module = naga::front::wgsl::parse_str(source).map_err(|e| (1, e.emit_to_string(source)))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .map_err(|e| (2, e.emit_to_string(source)))?;
    if !module.overrides.is_empty() {
        process_overrides(&module, &info, None, &Default::default()).map_err(|err| match err {
            PipelineConstantError::ValidationError(error) => {
                let status = match error.as_inner() {
                    ValidationError::Function {
                        source: FunctionError::ExpressionAlreadyInScope(_),
                        ..
                    } => 4,
                    _ => 3,
                };
                (status, error.emit_to_string(source))
            }
            other => (3, other.to_string()),
        })?;
    }
    // Keep the original IR, before constant propagation and entry point pruning.
    let spans: Vec<_> = module
        .functions
        .iter()
        .map(|(_, f)| {
            let mut rows = Vec::new();
            store_spans(&f.body, &mut rows);
            rows
        })
        .collect();
    serde_json::to_vec(&(&module, spans)).map_err(|e| (5, e.to_string()))
}

/// Returns the required byte count and writes up to capacity bytes of the
/// serialized module (status 0) or the compiler's UTF-8 diagnostic (nonzero).
///
/// # Safety
/// Source, output and status are live, disjoint slices for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_specialize_wgsl(
    source: *const u8,
    len: usize,
    output: *mut u8,
    capacity: usize,
    status: *mut u32,
) -> u64 {
    let src = unsafe { super::list(source, len) };
    let (code, data) = match compile(src) {
        Ok(ir) => (0, ir),
        Err((code, message)) => (code, message.into_bytes()),
    };
    let out = unsafe { super::room(output, capacity) };
    let size = out.len().min(data.len());
    out[..size].copy_from_slice(&data[..size]);
    unsafe { super::put(status, code) };
    data.len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignments_retain_their_original_byte_ranges() {
        let src = "fn put(n: u32) -> f32 { var v = vec3f(0.); if n > 1u { v[n % 3u] = 1.0; } return v.x; }";
        let data = compile(src.as_bytes()).unwrap();
        let module: serde_json::Value = serde_json::from_slice(&data).unwrap();
        let spans = module[1][0].as_array().unwrap();
        assert!(spans.iter().any(|row| {
            let start = row[1].as_u64().unwrap() as usize;
            let end = row[2].as_u64().unwrap() as usize;
            src[start..end].starts_with("v[n % 3u]")
        }));
    }

    #[test]
    fn can_check_a_shader_without_opening_an_adapter() {
        let source = b"fn add(x: f32) -> f32 { return x + 1.; }";
        let json = compile(source).unwrap();
        let module: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(module[0]["functions"][0]["name"], "add");
        assert_eq!(compile(b"invalid").unwrap_err().0, 1);
        let mut buf = [0u8; 4];
        let mut code = u32::MAX;
        let len = unsafe {
            pe_wgpu_specialize_wgsl(
                source.as_ptr(),
                source.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut code,
            )
        };
        assert_eq!(len, json.len() as u64);
        assert_eq!(code, 0);
        assert_eq!(buf, &json[..4]);
    }

    #[test]
    fn specializes_live_override_values() {
        for (kind, ok) in [("let", false), ("const", true), ("var", true)] {
            let source = format!(
                r#"
                fn sample(uv: vec2f) -> f32 {{
                    {kind} foot = vec2f(0.5, 1.0 - 0.267);
                    let q = foot + (uv - foot) * 0.4;
                    return foot.y - q.y;
                }}
                override gain: f32 = 1.;
                @fragment fn main(@location(0) uv: vec2f) -> @location(0) f32 {{
                    return sample(uv) * gain;
                }}
            "#
            );
            let outcome = compile(source.as_bytes());
            if ok {
                outcome.unwrap();
            } else {
                let (code, message) = outcome.unwrap_err();
                assert_eq!(code, 4, "{message}");
                assert!(message.contains("1.0 - 0.267"));
            }
        }
    }
}
