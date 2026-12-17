//! Compile a package's editable recipes using the public host contract.
pub mod host;
#[path = "cook/tool.rs"]
mod tool;

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
/// # Safety
/// The host supplies a packet allocated by this fresh Wasm instance.
pub unsafe extern "C" fn cook(ptr: u32, size: u32) -> u64 {
    unsafe { host::run(ptr, size, tool::handle) }
}
