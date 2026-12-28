//! Keep the evaluation order of expressions with foldable component reads.
//!
//! Naga 31 remaps the endpoints of each Emit when it applies pipeline
//! constants. Reading a constant vector member can select a literal created
//! *before* the range. Remapping the entire range then evaluates unrelated
//! expressions twice, or loses evaluations at the other end. Use singleton
//! ranges at these boundaries so each handle is remapped independently.
//! The expression arena, names, source positions and runtime values stay intact.

use naga::{Arena, Block, Expression, Module, Range, Statement};

fn can_alias(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::Access { .. } | Expression::AccessIndex { .. } | Expression::Swizzle { .. }
    )
}

fn needs_split(stmt: &Statement, expressions: &Arena<Expression>) -> bool {
    if let Statement::Emit(range) = stmt
        && let Some((a, b)) = range.first_and_last()
    {
        a != b && (can_alias(&expressions[a]) || can_alias(&expressions[b]))
    } else {
        false
    }
}

fn partition(block: &mut Block, expressions: &Arena<Expression>) {
    if block.iter().any(|s| needs_split(s, expressions)) {
        let old = std::mem::replace(block, Block::with_capacity(block.len()));
        for (stmt, span) in old.span_into_iter() {
            if needs_split(&stmt, expressions)
                && let Statement::Emit(range) = stmt
            {
                for h in range {
                    block.push(Statement::Emit(Range::new_from_bounds(h, h)), span);
                }
            } else {
                block.push(stmt, span);
            }
        }
    }
    for stmt in block.iter_mut() {
        match stmt {
            Statement::Block(child) => partition(child, expressions),
            Statement::If { accept, reject, .. } => {
                partition(accept, expressions);
                partition(reject, expressions);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    partition(&mut case.body, expressions);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                partition(body, expressions);
                partition(continuing, expressions);
            }
            _ => {}
        }
    }
}

/// Parse the same module for author validation and the native device.
/// WebGPU accepts the original WGSL directly.
pub fn parse(source: &str) -> Result<Module, naga::front::wgsl::ParseError> {
    let mut module = naga::front::wgsl::parse_str(source)?;
    if !module.overrides.is_empty() {
        for (_, f) in module.functions.iter_mut() {
            partition(&mut f.body, &f.expressions);
        }
        for entry in &mut module.entry_points {
            let f = &mut entry.function;
            partition(&mut f.body, &f.expressions);
        }
    }
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    #[test]
    fn mixed_emits_specialize_across_blocks_and_entry_points() {
        let source = r#"
            override tier: u32 = 1u;
            fn inside(uv: vec2f) -> f32 {
                var sum = 0.;
                let foot = vec2f(0.5, 1.0 - 0.267);
                let q = foot + (uv - foot) * 0.4;
                if tier > 0u {
                    sum = foot.y - q.y;
                } else {
                    for (var i = 0u; i < 2u; i++) {
                        switch tier {
                            case 0u: { sum += foot.x - q.x; }
                            default: { sum += q.x - foot.x; }
                        }
                    }
                }
                return sum;
            }
            @fragment fn main(@location(0) uv:vec2f) -> @location(0) vec4f {
                let foot = vec2f(0.5, 0.7);
                let q = uv.xy * 0.5;
                let scale = foot.y - q.y;
                return vec4f(inside(uv) * scale);
            }"#;
        let module = parse(source).unwrap();
        let info = Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .unwrap();
        for value in [0., 1.] {
            let mut constants = naga::back::PipelineConstants::default();
            constants.insert("tier".into(), value);
            naga::back::pipeline_constants::process_overrides(
                &module,
                &info,
                Some((naga::ShaderStage::Fragment, "main")),
                &constants,
            )
            .unwrap();
        }
    }
}
