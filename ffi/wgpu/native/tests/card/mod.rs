//! Opens the card for tests.
use std::{path::Path, ptr::null, sync::Once};

/// A context without a window on Vulkan (1), Metal (2) or Direct3D 12 (4), or 0
/// where this computer has no card for it. `software` draws without a card. The first call of a program says where
/// compiled shaders are kept, or `off`: never in the folder of the player's games.
pub fn open(backend: u32, software: bool, cache: &Path) -> u64 {
    static CACHE: Once = Once::new();
    CACHE.call_once(|| {
        if cfg!(windows) {
            // SAFETY: Windows guards its environment itself. Nothing is set elsewhere.
            unsafe { std::env::set_var("PSYCHOENGINE_SHADER_CACHE", cache) };
        }
    });
    // SAFETY: there is no path and no window.
    unsafe { pe_wgpu::pe_wgpu_context_create(backend, 0, 0, null(), 0, 0, 0, 0, software.into(), 0, 0) }
}
