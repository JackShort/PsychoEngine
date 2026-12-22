//! Give the main thread the stack it has on macOS and Linux.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows reserves 1 MiB for the main thread, where macOS and Linux give 8.
    // This spelling is for the MSVC linker. The cross build uses Zig's.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
        // wgpu loads its shader compiler from this program: see the player's dxil_cache.rs.
        println!("cargo:rustc-link-arg-bins=/EXPORT:DxcCreateInstance");
    }
}
