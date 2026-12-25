//! Naga runs on the authoring host. Validate both the isolated function
//! body and the complete linked program without optional device features.
use super::*;
use naga::{
    Expression as E, Statement as S,
    valid::{Capabilities, ValidationFlags, Validator},
};
use serde_json::{Value, json};
fn block(b: &naga::Block, level: usize) -> Result<u32> {
    if level > 8 {
        return Err("GPU body exceeds eight nesting levels".into());
    }
    let mut cost = 0;
    for s in b.iter() {
        cost+=match s{
            S::Return{..}|S::Store{..}=>1,
            S::Emit(_)=>0,
            S::If{accept,reject,..}=>1+block(accept,level+1)?+block(reject,level+1)?,
            S::Block(inner)=>block(inner,level+1)?,
            _=>return Err("GPU body permits arithmetic, assignments, conditionals and return. Loops, discard, external calls, barriers and storage writes are unavailable".into()),
        }
    }
    Ok(cost)
}
fn compile(source: &str) -> Result<naga::Module> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
    Ok(module)
}
fn isolated(material: bool, src: &str) -> String {
    let (types, input, result) = if material {
        (SURFACE, "SurfaceInput", "SurfaceOutput")
    } else {
        (PIXEL, "PixelInput", "vec3f")
    };
    format!("{types}\nfn custom(p:{input})->{result}{{\n{src}\n}}\n")
}
fn body(material: bool, src: &str) -> Result<u32> {
    let module = compile(&isolated(material, src))?;
    if !module.global_variables.is_empty()
        || !module.constants.is_empty()
        || !module.overrides.is_empty()
        || !module.entry_points.is_empty()
        || module.functions.len() != 1
    {
        return Err("Only the supplied function body is allowed, with no extra resources, constants or entry points".into());
    }
    for (_, ty) in module.types.iter() {
        use naga::TypeInner as T;
        match &ty.inner {
            T::Scalar(_)
            | T::Vector { .. }
            | T::Matrix { .. }
            | T::Pointer { .. }
            | T::ValuePointer { .. } => {}
            T::Struct { .. }
                if matches!(
                    ty.name.as_deref(),
                    Some("SurfaceInput" | "SurfaceOutput" | "PixelInput")
                ) => {}
            _ => {
                return Err(
                    "GPU locals require scalar, vector, matrix or declared input/output types"
                        .into(),
                );
            }
        }
    }
    let function = module.functions.iter().next().unwrap().1;
    if function.local_variables.len() > 32 {
        return Err("GPU body exceeds 32 mutable locals".into());
    }
    let mut cost = block(&function.body, 0)?;
    for (_, e) in function.expressions.iter() {
        cost+=match e{
            E::Literal(_)|E::ZeroValue(_)|E::FunctionArgument(_)|E::LocalVariable(_)=>0,
            E::Compose{..}|E::AccessIndex{..}|E::Splat{..}|E::Swizzle{..}|E::Load{..}|E::Unary{..}|E::As{..}=>1,
            E::Access{..}|E::Binary{..}|E::Select{..}|E::Relational{..}=>2,
            E::Math{..}=>8,
            _=>return Err("Use portable GPU arithmetic without external bindings, bitcasts, derivatives or atomics".into()),
        };
    }
    Ok(cost)
}
impl Graph {
    pub(super) fn analyze(&self) -> Result<Value> {
        let mut stages = vec![];
        let mut total = 0u32;
        for m in &self.materials {
            let estimate =
                body(true, &m.source).map_err(|e| format!("material {}: {e}", m.id))? + 8;
            total += estimate;
            stages.push(json!({"id":m.id,"stage":"material","targets":m.entities,"terrain":m.terrain,
               "output":"surface","scratchBytes":0,"operationsPerPixel":estimate,"timing":"shared forward pass"}));
        }
        let b = &self.budget;
        let pixels = u64::from(b.width) * u64::from(b.height);
        for p in &self.passes {
            let estimate = body(false, &p.source).map_err(|e| format!("{}: {e}", p.id))? + 40;
            total += estimate;
            let geometry = if p.stage == Stage::Compute {
                json!([b.width.div_ceil(8), b.height.div_ceil(8), 1])
            } else {
                Value::Null
            };
            stages.push(json!({"id":p.id,"stage":p.stage,"inputs":p.inputs,"output":p.output,
                "format":"rgba16float","dispatch":geometry,"scratchBytes":pixels*8,"operationsPerPixel":estimate}));
        }
        if total > b.operations_per_pixel {
            return Err(format!(
                "Estimated GPU cost {total} exceeds budget {} operations per pixel",
                b.operations_per_pixel
            ));
        }
        let common = include_str!("../../../render/src/shaders/global.wgsl");
        if !self.materials.is_empty() {
            use crate::graphics::illumination::{NATIVE_LOCAL, NATIVE_SUN};
            let trace = include_str!("../../../render/src/shaders/trace.wgsl");
            let material =
                self.apply_materials(include_str!("../../../render/src/shaders/main.wgsl"));
            compile(&[common, NATIVE_LOCAL, NATIVE_SUN, trace, &material].join("\n"))?;
        }
        for (i, p) in self.passes.iter().enumerate() {
            compile(&[common, &p.wgsl(i)].join("\n")).map_err(|e| format!("{}: {e}", p.id))?;
        }
        Ok(
            json!({"valid":true,"version":1,"stages":stages,"budget":b,"scratchBytes":self.storage_bytes(b.width,b.height),"allocationPlan":self.schedule(b.width,b.height),
           "operationsPerPixel":total,"operationsAtBudget":pixels*u64::from(total),
           "limits":{"materials":MAX_MATERIALS,"passes":MAX_SCREEN_PASSES,"maxScratchBytes":268435456,"requiredDeviceFeatures":[]},
           "timing":{"gpuMs":null,"reason":"Static weighted IR cost model. Use captured pass timestamps on a device."}}),
        )
    }
    pub fn report(&self) -> Result<Value> {
        self.structure()?;
        let mut report = self.analyze()?;
        let warnings = self.warnings();
        if !warnings.is_empty() {
            report["warnings"] = json!(warnings);
        }
        Ok(report)
    }
    /// What the bodies may do wrong on some computers.
    pub(crate) fn warnings(&self) -> Vec<Value> {
        let materials = self.materials.iter().map(|m| (true, &m.source, format!("game.gpu.materials.{}.source", m.id)));
        let passes = self.passes.iter().map(|p| (false, &p.source, format!("game.gpu.passes.{}.source", p.id)));
        let mut out = vec![];
        for (material, source, path) in materials.chain(passes).filter(|(_, source, _)| source.contains('[')) {
            let text = isolated(material, source);
            if let Ok(module) = compile(&text) {
                out.extend(crate::lost_stores::warnings(&module, &text, "custom", source, &path));
            }
        }
        out
    }
}
