//! Enforce the portable ABI and cap compilation work before Wasmi allocates
//! guest memories, translates functions or resolves imports.
use super::*;
use wasmparser::{Encoding, Parser, Payload, TypeRef};

fn checked<T>(v: wasmparser::Result<T>) -> Result<T> {
    v.map_err(|e| format!("invalid WebAssembly: {e}"))
}

pub(super) fn version(m: &Manifest) -> Result<()> {
    let mut parts = m.version.split('.');
    if m.version.len() > 32
        || !(0..3).all(|_| {
            parts
                .next()
                .is_some_and(|n| n.parse::<u32>().is_ok_and(|v| v.to_string() == n))
        })
        || parts.next().is_some()
    {
        return Err("plugin version must be major.minor.patch".into());
    }
    if m.targets.len() != 2 || !m.targets.contains("web") || !m.targets.contains("headless") {
        return Err("target mismatch, declare both web and headless".into());
    }
    Ok(())
}

pub(super) fn module(plugin: &Plugin) -> Result<Vec<u8>> {
    let m = &plugin.manifest;
    if m.abi != ABI || m.profile != PROFILE || m.simulation.is_some() || m.gpu.is_some() || m.dsp.is_some() {
        return Err(format!(
            "unsupported ABI or profile, expected {ABI} and {PROFILE}"
        ));
    }
    version(m)?;
    let limits = &m.limits;
    if !(1..=MAX_FUEL).contains(&limits.fuel)
        || limits.host_calls > MAX_HOST_CALLS
        || limits.memory_pages > MAX_PAGES
        || limits.outputs > MAX_OUTPUTS
    {
        return Err("limits exceed 1–250000 fuel, 16 pages, 1024 host calls or 256 outputs".into());
    }
    for cap in m.capabilities.iter().chain(&plugin.grants) {
        if !IMPORTS.iter().any(|(_, c, _)| *c == cap) {
            return Err(format!("unsupported capability {cap}"));
        }
    }
    let mut required = Set::new();
    for import in &m.imports {
        let (_, cap, _) = IMPORTS
            .iter()
            .find(|(name, _, _)| *name == import)
            .ok_or_else(|| format!("unsupported import {import}"))?;
        if !m.capabilities.contains(*cap) {
            return Err(format!("undeclared capability {cap} required by {import}"));
        }
        if !plugin.grants.contains(*cap) {
            return Err(format!("capability denied: {cap} required by {import}"));
        }
        required.insert(cap.to_string());
    }
    if required != m.capabilities || required != plugin.grants {
        return Err(
            "unused capabilities or grants. Grant only what the declared imports need".into(),
        );
    }
    scan(plugin, false)
}

pub(super) fn scan(plugin: &Plugin, simulation: bool) -> Result<Vec<u8>> {
    let m = &plugin.manifest;
    let limits = &m.limits;
    let max = if simulation {
        simulation::MAX_CODE
    } else {
        MAX_MODULE_BYTES
    };
    let host = if simulation { simulation::HOST } else { HOST };
    if plugin.wasm.len() > max.div_ceil(3) * 4 {
        return Err(format!("plugin binary exceeds {} KiB", max / 1024));
    }
    let bytes = STANDARD
        .decode(&plugin.wasm)
        .map_err(|_| "expected base64 WebAssembly bytes")?;
    if bytes.len() > max || digest(&bytes) != plugin.digest {
        return Err("plugin size or digest mismatch".into());
    }
    if simulation && bytes.is_empty() {
        return Ok(bytes);
    }
    let mut imports = Set::new();
    let mut locals = 0_u64;
    for part in Parser::new(0).parse_all(&bytes) {
        match checked(part)? {
            Payload::Version {
                encoding: Encoding::Module,
                ..
            } => {}
            Payload::Version { .. } => return Err("expected a core WebAssembly module".into()),
            Payload::StartSection { .. } => return Err("start functions are forbidden".into()),
            Payload::TableSection(t) if t.count() > 0 => {
                if !simulation {
                    return Err("tables are outside the integer profile".into());
                }
                if t.count() != 1 {
                    return Err("only one private funcref table is permitted".into());
                }
                for table in t {
                    let ty = checked(table)?.ty;
                    if ty.table64
                        || ty.shared
                        || ty.element_type != wasmparser::RefType::FUNCREF
                        || ty.initial > 512
                        || ty.maximum.is_some_and(|n| n > 512)
                    {
                        return Err("expected private funcref table of at most 512 elements".into());
                    }
                }
            }
            Payload::TypeSection(t) if t.count() > 512 => {
                return Err("module has over 512 types".into());
            }
            Payload::FunctionSection(f) if f.count() > 512 => {
                return Err("module has over 512 functions".into());
            }
            Payload::GlobalSection(g) if g.count() > 256 => {
                return Err("module has over 256 globals".into());
            }
            Payload::ExportSection(e) if e.count() > 128 => {
                return Err("module has over 128 exports".into());
            }
            Payload::DataSection(d) if d.count() > 256 => {
                return Err("module has over 256 data segments".into());
            }
            Payload::ImportSection(list) => {
                for item in list {
                    let import = checked(item)?;
                    let name = format!("{}.{}", import.module, import.name);
                    if import.module != host
                        || !matches!(import.ty, TypeRef::Func(_))
                        || !m.imports.contains(&name)
                    {
                        return Err(format!("undeclared or incompatible import {name}"));
                    }
                    if !imports.insert(name) {
                        return Err("duplicate import".into());
                    }
                }
            }
            Payload::MemorySection(memories) => {
                if memories.count() > 1 {
                    return Err("only one linear memory is permitted".into());
                }
                for mem in memories {
                    let mem = checked(mem)?;
                    let pages = limits.memory_pages as u64;
                    if mem.memory64
                        || mem.shared
                        || mem.page_size_log2.is_some()
                        || mem.initial > pages
                        || mem.maximum.is_some_and(|n| n > pages)
                    {
                        return Err("expected private wasm32 memory within memoryPages".into());
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let mut in_func = 0_u64;
                for local in checked(body.get_locals_reader())? {
                    let (n, _) = checked(local)?;
                    in_func += u64::from(n);
                    locals += u64::from(n);
                    if in_func > 2048 || locals > 16384 {
                        return Err("too many WebAssembly locals".into());
                    }
                }
            }
            _ => {}
        }
    }
    if imports != m.imports {
        return Err("import declarations differ from plugin imports".into());
    }
    Ok(bytes)
}
