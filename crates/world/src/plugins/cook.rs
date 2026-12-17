//! Build-time tools. This module is absent from the browser player. No
//! imports, shared memory, live engine objects or host paths are available.
use super::*;
pub const MAX_PACKET: usize = 32 * 1024 * 1024;
pub const MAX_FUEL: u64 = 4_000_000_000;
pub struct Product {
    pub packet: Vec<u8>,
    pub fuel_used: u64,
    pub memory_bytes: usize,
}
pub fn run(code: &[u8], packet: &[u8], pages: u32, fuel: u64) -> Result<Product> {
    if !(1..=4096).contains(&pages)
        || !(1..=MAX_FUEL).contains(&fuel)
        || !(4..=MAX_PACKET).contains(&packet.len())
        || !(8..=2097152).contains(&code.len())
    {
        return Err("authoring module, packet, memory or fuel outside limits".into());
    }
    let mut cfg = Config::default();
    cfg.compilation_mode(wasmi::CompilationMode::Eager)
        .consume_fuel(true)
        .floats(true)
        .allow_start_fn(false)
        .ignore_custom_sections(true)
        .set_min_stack_height(4096)
        .set_max_stack_height(256 * 1024)
        .set_max_recursion_depth(256)
        .set_max_cached_stacks(0)
        .wasm_multi_memory(false)
        .wasm_tail_call(false)
        .enforced_limits(EnforcedLimits::strict());
    let engine = Engine::new(&cfg);
    let module = Module::new(&engine, code).map_err(vm_error)?;
    if module.imports().len() != 0 {
        return Err("authoring modules cannot import host functions or memory".into());
    }
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .memories(1)
        .tables(1)
        .table_elements(4096)
        .memory_size(pages as usize * 65536)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|l| l);
    store.set_fuel(fuel).map_err(vm_error)?;
    let instance = wasmi::Instance::new(&mut store, &module, &[]).map_err(vm_error)?;
    let mem = instance
        .get_memory(&store, "memory")
        .ok_or("export memory")?;
    let alloc = instance
        .get_typed_func::<u32, u32>(&store, "alloc")
        .map_err(vm_error)?;
    let cook = instance
        .get_typed_func::<(u32, u32), u64>(&store, "cook")
        .map_err(vm_error)?;
    let size = packet.len() as u32;
    let ptr = alloc.call(&mut store, size).map_err(vm_error)?;
    mem.write(&mut store, ptr as usize, packet)
        .map_err(|_| "authoring input outside guest memory")?;
    let packed = cook.call(&mut store, (ptr, size)).map_err(vm_error)?;
    let count = (packed >> 32) as usize;
    let offset = packed as u32 as usize;
    if !(4..=MAX_PACKET).contains(&count) {
        return Err("authoring product must be 4 bytes to 32 MiB".into());
    }
    let bytes = mem.data(&store);
    let packet = bytes
        .get(offset..offset.saturating_add(count))
        .ok_or("authoring product outside guest memory")?
        .to_vec();
    Ok(Product {
        packet,
        fuel_used: fuel - store.get_fuel().map_err(vm_error)?,
        memory_bytes: bytes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn module(body: &str) -> Vec<u8> {
        wat::parse_str(format!(
            r#"(module (memory (export "memory") 1)
            (func (export "alloc") (param i32)(result i32) i32.const 8)
            (func (export "cook") (param i32 i32)(result i64) {body}))"#
        ))
        .unwrap()
    }
    #[test]
    fn private_cooker_has_bounded_output_no_imports_and_finite_fuel() {
        let echo = module("i64.const 17179869192");
        assert_eq!(run(&echo, b"abcd", 1, 200).unwrap().packet, b"abcd");
        for source in [
            "i64.const 17179934719",
            "i64.const -1",
            "loop br 0 end unreachable",
            "i32.const 1 memory.grow drop i64.const 17179869192",
        ] {
            assert!(run(&module(source), b"abcd", 1, 200).is_err(), "{source}");
        }
        let bad = wat::parse_str("(module (import \"arbitrary\" \"function\" (func)))").unwrap();
        assert!(run(&bad, b"abcd", 1, 200).is_err());
    }
}
