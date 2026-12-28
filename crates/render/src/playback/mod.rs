//! Device-independent playback shared by the native audio thread and the web audio worker.
//! Only sealed file retrieval, wakeups and the output device depend on the platform.
pub mod captions;
pub mod desk;
pub mod dsp;
pub mod engine;
mod film;
pub mod graphs;
pub mod mixer;
mod output;
pub use output::SoundPlayer;
pub mod streamed;
pub mod tables;
pub mod ticks;
#[cfg(target_arch="wasm32")]
fn fault(e: crate::Fault) -> String {
    e.as_string().unwrap_or_else(|| "Audio graph error".into())
}
#[cfg(not(target_arch="wasm32"))]
fn fault(e: crate::Fault) -> String { e }

/// In the web player the host is already a dedicated worker and has no OS threads.
fn prepare(f: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_arch="wasm32"))]
    std::thread::spawn(f);
    #[cfg(target_arch="wasm32")]
    f();
}
