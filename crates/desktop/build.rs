//! Give the main thread the stack it has on macOS and Linux, and the program its Windows manifest.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows reserves 1 MiB for the main thread, where macOS and Linux give 8.
    // scripts/release_env.py checks the finished file.
    let of = |name: &str| std::env::var(name).unwrap_or_default();
    if of("CARGO_CFG_TARGET_OS") == "windows" {
        // The MSVC linker and the GNU ones, which Zig follows, spell it differently.
        let msvc = of("CARGO_CFG_TARGET_ENV") == "msvc";
        println!("cargo:rustc-link-arg-bins={}", if msvc { "/STACK:8388608" } else { "-Wl,--stack,8388608" });
        if msvc {
            // wgpu loads its shader compiler from this program: see the player's dxil_cache.rs.
            println!("cargo:rustc-link-arg-bins=/EXPORT:DxcCreateInstance");
            // The heap that many threads share faster. An export gives the manifest to a player
            // of another linker.
            println!("cargo:rerun-if-changed=player.manifest");
            let manifest = std::path::Path::new(&of("CARGO_MANIFEST_DIR")).join("player.manifest");
            for arg in ["/MANIFEST:EMBED", "/MANIFESTUAC:NO", &format!("/MANIFESTINPUT:{}", manifest.display())] {
                println!("cargo:rustc-link-arg-bins={arg}");
            }
        }
    }
}
