//! Full linked WGSL validation runs during authoring. Guest code cannot
//! add unlisted bindings. Count the inlined call graph, including both
//! branches, and require all loop bounds to be expanded by the public ABI.
use super::*;
use naga::{
    AddressSpace, Binding as Io, ShaderStage as StageKind, Statement as St, TypeInner,
    valid::{Capabilities, ValidationFlags, Validator},
};

fn block(b: &naga::Block, prior: &[u64], depth: u32) -> Result<u64> {
    count_block(b, prior, depth, false)
}
fn count_block(b: &naga::Block, prior: &[u64], depth: u32, host_traversal: bool) -> Result<u64> {
    if depth > 32 {
        return Err("WGSL nesting limit exceeded".into());
    }
    let mut sum = 0u64;
    for stmt in b.iter() {
        let cost = match stmt {
            St::Loop {
                body, continuing, ..
            } if host_traversal => {
                block(body, prior, depth + 1)? + block(continuing, prior, depth + 1)?
            }
            St::Loop { .. } => {
                return Err("dynamic loops unavailable, use // oe:repeat N i and // oe:end".into());
            }
            St::If { accept, reject, .. } => {
                block(accept, prior, depth + 1)? + block(reject, prior, depth + 1)?
            }
            St::Switch { cases, .. } => cases
                .iter()
                .map(|v| block(&v.body, prior, depth + 1))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .sum(),
            St::Block(inner) => block(inner, prior, depth + 1)?,
            St::Call { function, .. } => *prior.get(function.index()).ok_or("bad call order")?,
            _ => 1,
        };
        sum = sum.saturating_add(cost);
    }
    Ok(sum)
}
impl Graph {
    pub fn compile(&self) -> Result<Vec<Checked>> {
        let mut reports = vec![];
        for pass in &self.passes {
            let src = self.wgsl(pass)?;
            let report = check_program(&src, pass).map_err(|e| format!("{}: {e}", pass.id))?;
            reports.push(report)
        }
        if let (Some(spec), Some(other)) = (&self.product_variant, self.absent_graph()?) {
            for pass in other.passes.iter().filter(|p| spec.absent.contains_key(&p.id)) {
                let src = other.wgsl(pass)?;
                check_program(&src, pass)
                    .map_err(|e| format!("productVariant absent {}: {e}", pass.id))?;
            }
        }
        Ok(reports)
    }
}
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Checked {
    pub id: String,
    pub digest: String,
    pub expanded_bytes: usize,
    pub workgroup_bytes: u64,
    pub statements: u64,
}
type Ty = naga::Handle<naga::Type>;
fn ports<'a>(m: &'a naga::Module, ty: Ty, b: &'a Option<Io>) -> Result<Vec<(&'a Io, Ty)>> {
    if let Some(b) = b {
        return Ok(vec![(b, ty)]);
    }
    match &m.types[ty].inner {
        TypeInner::Struct { members, .. } => members
            .iter()
            .map(|field| {
                Ok((
                    field
                        .binding
                        .as_ref()
                        .ok_or("entry requires explicit bindings")?,
                    field.ty,
                ))
            })
            .collect(),
        _ => Err("missing entry IO binding".into()),
    }
}
fn check_graphics(m: &naga::Module, pass: &Pass) -> Result<()> {
    use naga::BuiltIn as BI;
    let entry = |stage, name: &str| {
        m.entry_points
            .iter()
            .find(|e| e.stage == stage && e.name == name)
            .ok_or_else(|| format!("requires {name}"))
    };
    let vs = &entry(StageKind::Vertex, "vs_main")?.function;
    for arg in &vs.arguments {
        for (b, _) in ports(m, arg.ty, &arg.binding)? {
            if !matches!(b, Io::BuiltIn(BI::VertexIndex | BI::InstanceIndex)) {
                return Err("vertex input limited to index builtins".into());
            }
        }
    }
    let outputs = vs.result.as_ref().ok_or("vertex must output position")?;
    let mut varyings = Map::new();
    for (b, ty) in ports(m, outputs.ty, &outputs.binding)? {
        if let Io::Location { location, .. } = b {
            if *location >= 16 {
                return Err("varying location out of range".into());
            }
            varyings.insert(location, (ty, b));
        }
    }
    let fs = &entry(StageKind::Fragment, "fs_main")?.function;
    for arg in &fs.arguments {
        for (b, ty) in ports(m, arg.ty, &arg.binding)? {
            if let Io::Location { location, .. } = b {
                if varyings.get(location) != Some(&(ty, b)) {
                    return Err(format!(
                        "varying {location} incompatible with vertex output"
                    ));
                }
            }
        }
    }
    let outputs = fs.result.as_ref().ok_or("fragment outputs required")?;
    let mut expected = if pass.stage == Stage::Post {
        Set::from([0])
    } else {
        Set::from([0, 1])
    };
    for (b, ty) in ports(m, outputs.ty, &outputs.binding)? {
        let Io::Location { location, .. } = b else {
            return Err("fragment cannot write depth or masks".into());
        };
        if !expected.remove(location)
            || !matches!(
                m.types[ty].inner,
                TypeInner::Vector {
                    size: naga::VectorSize::Quad,
                    scalar: naga::Scalar::F32
                }
            )
        {
            return Err(
                "expected HDR output vec4f at location 0 and, for draw, motion vec4f at 1".into(),
            );
        }
    }
    if !expected.is_empty() {
        return Err(format!("missing fragment outputs {expected:?}"));
    }
    Ok(())
}

fn check_program(source: &str, pass: &Pass) -> Result<Checked> {
    let m = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&m)
        .map_err(|e| e.emit_to_string(source))?;
    if !m.overrides.is_empty() {
        return Err("use params instead of pipeline overrides".into());
    }
    let mut group_bytes = 0;
    let mut largest = (0, "");
    let mut slots = Set::new();
    let last_binding = pass.bindings.len() + pass.scene_inputs().count();
    for (handle, var) in m.global_variables.iter() {
        if let Some(b) = &var.binding {
            if b.group != 0 || b.binding as usize > last_binding || !slots.insert(b.binding) {
                return Err("undeclared or repeated resource binding".into());
            }
        } else if var.space == AddressSpace::WorkGroup {
            // Counted as WebGPU does: what an entry point uses, rounded up.
            if (0..m.entry_points.len()).all(|e| info.get_entry_point(e)[handle].is_empty()) {
                continue;
            }
            let size = (m.types[var.ty].inner.size(m.to_ctx()) as u64).next_multiple_of(16);
            group_bytes += size;
            if size > largest.0 {
                largest = (size, var.name.as_deref().unwrap_or("unnamed"));
            }
        } else if var.space != AddressSpace::Private {
            return Err("unexpected global".into());
        }
    }
    if group_bytes > WORKGROUP_BYTES {
        let shader = if pass.shader.is_empty() { &pass.id } else { &pass.shader };
        return Err(format!(
            "shader {shader} uses {group_bytes} bytes of workgroup memory. WebGPU guarantees {WORKGROUP_BYTES} on every device. Its largest variable is {} with {} bytes",
            largest.1, largest.0
        ));
    }
    if pass.compute() {
        let [e] = &m.entry_points[..] else {
            return Err("requires one compute entry".into());
        };
        if e.stage != StageKind::Compute
            || e.name != "cs_main"
            || e.workgroup_size != pass.workgroup
        {
            return Err("expected cs_main with declared workgroup size".into());
        }
    } else {
        if m.entry_points.len() != 2 {
            return Err("draw and post require exactly vs_main and fs_main".into());
        }
        check_graphics(&m, pass)?;
    }
    let mut prior = vec![];
    for (h, f) in m.functions.iter() {
        // Only the immutable host prefix may contain a loop. Require the
        // exact host body, charge its entire cost (including expressions
        // and call sites) per visit, and keep nested and guest loops banned.
        let traversal = pass.lighting.is_some_and(|l| l.local)
            && f.name.as_deref() == Some("oe_proxy_visibility")
            && m.functions
                .get_span(h)
                .to_range()
                .and_then(|r| source.get(r))
                .is_some_and(|s| !s.is_empty() && illumination::LOCAL.contains(s));
        let cost = count_block(&f.body, &prior, 0, traversal)? + f.expressions.len() as u64;
        prior.push(if traversal {
            cost * u64::from(illumination::PROXY_VISITS)
        } else {
            cost
        });
    }
    let mut statements = 0;
    for e in &m.entry_points {
        statements += block(&e.function.body, &prior, 0)? + e.function.expressions.len() as u64;
    }
    Ok(Checked {
        id: pass.id.clone(),
        digest: crate::digest(source.as_bytes()),
        expanded_bytes: source.len(),
        workgroup_bytes: group_bytes,
        statements,
    })
}
