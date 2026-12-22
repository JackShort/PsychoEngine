//! Give the main thread the stack it has on macOS and Linux.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows reserves 1 MiB for the main thread, where macOS and Linux give 8.
    // The MSVC linker and the GNU ones, which Zig follows, spell it differently.
    let of = |name: &str| std::env::var(name).unwrap_or_default();
    if of("CARGO_CFG_TARGET_OS") == "windows" {
        let stack = if of("CARGO_CFG_TARGET_ENV") == "msvc" { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
        println!("cargo:rustc-link-arg-bins={stack}");
    }
}
