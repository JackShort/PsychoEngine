//! Which graphics backend the desktop player draws with.
//!
//! wgpu picks the best adapter among the backends it is given. If that
//! backend then cannot open the device or compile the game's shaders, the
//! player opens again on the backends that are left, and stops with every
//! reason once none is. `WGPU_BACKEND` names the backends to start with. A
//! backend that failed is not tried again while the program runs, so a later
//! reconnect goes straight to the one that works.
//!
//! `PSYCHOENGINE_BACKEND_FAIL`, a list like `WGPU_BACKEND`, breaks a shader on
//! those backends on purpose, for tests.
use serde_json::{json, Value};
use std::{cell::Cell, sync::Mutex};
use w::{Backend, Backends};
use wgpu as w;

/// Backends that failed in this program, and why.
static FAILED: Mutex<Vec<(Backends, String)>> = Mutex::new(Vec::new());

pub fn name(backends: Backends) -> String {
    let known = [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Direct3D 12"), (Backends::METAL, "Metal"), (Backends::GL, "OpenGL")];
    let names: Vec<_> = known.iter().filter(|(b, _)| backends.contains(*b)).map(|(_, n)| *n).collect();
    names.join(" and ")
}

/// One try at opening a renderer.
pub struct Attempt {
    /// The backends to choose an adapter from.
    pub backends: Backends,
    /// The chosen adapter's, or `backends` while there is none.
    used: Cell<Backends>,
    blamed: Cell<bool>,
}
impl Attempt {
    fn new(backends: Backends) -> Self {
        Self { backends, used: Cell::new(backends), blamed: Cell::new(false) }
    }
    /// The attempt that opened a device on `backend`, once `open` has returned.
    pub fn resumed(backend: Backend) -> Self {
        Self::new(backend.into())
    }
    pub fn chose(&self, backend: Backend) {
        self.used.set(backend.into());
    }
    /// Mark a failure as the backend's, so another one is worth trying. An
    /// unmarked failure lies in the game's files, which no backend changes.
    pub fn blame(&self, reason: impl std::fmt::Display) -> String {
        self.blamed.set(true);
        reason.to_string()
    }
    /// Whether a test asks for this attempt's shaders to fail.
    pub fn sabotaged(&self) -> bool {
        std::env::var("PSYCHOENGINE_BACKEND_FAIL").is_ok_and(|list| Backends::from_comma_list(&list).contains(self.used.get()))
    }
}

/// The start of a compiler's message. The whole of it goes to stderr.
fn brief(reason: &str) -> String {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(300) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}
fn next(first: Backends, all: Backends, failed: Backends) -> Backends {
    let preferred = (first & all) - failed;
    if preferred.is_empty() { all - failed } else { preferred }
}
fn verdict(failed: &[(Backends, String)]) -> String {
    let mut text = "The graphics could not start.".to_string();
    for (backends, reason) in failed {
        text += &format!("\n{}: {}", name(*backends), brief(reason));
    }
    text + "\nInstalling the newest driver for the graphics card usually fixes this."
}

fn attempts<T>(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, open: impl Fn(&Attempt) -> Result<T, String>) -> Result<T, String> {
    loop {
        let known = failed.lock().unwrap().iter().fold(Backends::empty(), |sum, (b, _)| sum | *b);
        let left = next(first, all, known);
        if left.is_empty() {
            return Err(verdict(&failed.lock().unwrap()));
        }
        let attempt = Attempt::new(left);
        let reason = match open(&attempt) {
            Err(reason) if attempt.blamed.get() => reason,
            done => return done,
        };
        record(first, all, failed, attempt.used.get(), reason);
    }
}
fn record(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, used: Backends, reason: String) {
    eprintln!("{} could not start: {reason}", name(used));
    let mut failed = failed.lock().unwrap();
    failed.push((used, reason));
    let rest = next(first, all, failed.iter().fold(Backends::empty(), |sum, (b, _)| sum | *b));
    if !rest.is_empty() {
        eprintln!("Trying {}", name(rest));
    }
}
/// The backends to start with, and all there are.
fn allowed() -> (Backends, Backends) {
    let all = w::Instance::enabled_backend_features();
    (Backends::from_env().unwrap_or(all), all)
}
/// Open on the preferred backend, then on the others.
pub fn open<T>(open: impl Fn(&Attempt) -> Result<T, String>) -> Result<T, String> {
    let (first, all) = allowed();
    attempts(first, all, &FAILED, open)
}
/// Finish what `open` began, such as pipelines that compiled on another thread
/// meanwhile. `Ok(None)` when the backend failed: the next `open` avoids it.
pub fn finish<T>(attempt: &Attempt, result: Result<T, String>) -> Result<Option<T>, String> {
    let (first, all) = allowed();
    finished(first, all, &FAILED, attempt, result)
}
fn finished<T>(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, attempt: &Attempt, result: Result<T, String>) -> Result<Option<T>, String> {
    match result {
        Err(reason) if attempt.blamed.get() => {
            record(first, all, failed, attempt.used.get(), reason);
            Ok(None)
        }
        other => other.map(Some),
    }
}

/// The backends that failed before this one, for the renderer's report.
pub fn failures() -> Value {
    FAILED.lock().unwrap().iter().map(|(b, reason)| json!({"backend":name(*b),"reason":brief(reason)})).collect()
}

/// How wgpu compiles for Direct3D 12: with DXC through the cache in
/// dxil_cache.rs. `WGPU_DX12_COMPILER` chooses for itself.
pub fn options() -> w::BackendOptions {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut options = w::BackendOptions::from_env_or_default();
    #[cfg(windows)]
    if w::Dx12Compiler::from_env().is_none() {
        if crate::dxil_cache::missing().is_some() {
            // It is enough for a planar game. wgpu would stop at a DXC it cannot use.
            options.dx12.shader_compiler = w::Dx12Compiler::Fxc;
        } else if let Some(path) = crate::dxil_cache::library() {
            options.dx12.shader_compiler = w::Dx12Compiler::DynamicDxc { dxc_path: path.to_string_lossy().into_owned() };
        }
    }
    options
}
/// Why the game's shaders cannot be compiled for this backend, known without
/// trying. FXC, which Windows has, refuses some and takes minutes on others.
pub fn unfit(backend: Backend) -> Option<String> {
    let _ = backend;
    #[cfg(windows)]
    if backend == Backend::Dx12 {
        return crate::dxil_cache::missing().map(|reason| format!("{reason}, so its shaders cannot be compiled"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const BOTH: Backends = Backends::VULKAN.union(Backends::DX12);

    /// Which backends each attempt was given, with `broken` ones failing. An
    /// adapter comes from Vulkan where that is allowed, as wgpu sorts them.
    fn run(first: Backends, broken: Backends, failed: &Mutex<Vec<(Backends, String)>>) -> (Vec<Backends>, Result<Backends, String>) {
        let tried = std::cell::RefCell::new(vec![]);
        let result = attempts(first, BOTH, failed, |a| {
            tried.borrow_mut().push(a.backends);
            let used = if a.backends.contains(Backends::VULKAN) { Backend::Vulkan } else { Backend::Dx12 };
            a.chose(used);
            if broken.contains(used.into()) { Err(a.blame("no\n  shaders")) } else { Ok(used.into()) }
        });
        (tried.into_inner(), result)
    }
    #[test]
    fn a_failed_backend_gives_way_to_the_next_in_either_order() {
        let failed = Default::default();
        assert_eq!(run(BOTH, Backends::empty(), &failed), (vec![BOTH], Ok(Backends::VULKAN)));
        assert_eq!(run(BOTH, Backends::VULKAN, &failed), (vec![BOTH, Backends::DX12], Ok(Backends::DX12)));
        // A reconnect does not go back to the one that failed.
        assert_eq!(run(BOTH, Backends::VULKAN, &failed), (vec![Backends::DX12], Ok(Backends::DX12)));
        let failed = Default::default();
        assert_eq!(run(Backends::DX12, Backends::DX12, &failed), (vec![Backends::DX12, Backends::VULKAN], Ok(Backends::VULKAN)));
    }
    #[test]
    fn it_stops_with_every_reason_once_no_backend_is_left() {
        let (tried, result) = run(Backends::DX12, BOTH, &Default::default());
        assert_eq!(tried, [Backends::DX12, Backends::VULKAN]);
        let text = result.unwrap_err();
        assert!(text.contains("\nDirect3D 12: no shaders\nVulkan: no shaders\n"), "{text}");
    }
    #[test]
    fn a_failure_after_opening_leaves_the_next_open_the_other_backends() {
        let failed = Default::default();
        let end = |a: &Attempt, result| finished(BOTH, BOTH, &failed, a, result);
        let vulkan = Attempt::resumed(Backend::Vulkan);
        assert_eq!(end(&vulkan, Ok(1)), Ok(Some(1)));
        assert_eq!(end(&vulkan, Err("bad manifest".into())), Err("bad manifest".into()));
        assert_eq!(end(&vulkan, Err(vulkan.blame("no shaders"))), Ok(None));
        assert_eq!(run(BOTH, Backends::empty(), &failed), (vec![Backends::DX12], Ok(Backends::DX12)));
        let dx12 = Attempt::resumed(Backend::Dx12);
        assert_eq!(end(&dx12, Err(dx12.blame("none here either"))), Ok(None));
        let (tried, result) = run(BOTH, Backends::empty(), &failed);
        assert!(tried.is_empty() && result.unwrap_err().contains("Vulkan: no shaders\nDirect3D 12: none here either"));
    }
    #[test]
    fn a_fault_in_the_game_is_not_tried_on_another_backend() {
        let failed = Default::default();
        let tried = Cell::new(0);
        let result = attempts(BOTH, BOTH, &failed, |a| {
            tried.set(tried.get() + 1);
            a.chose(Backend::Vulkan);
            Err::<(), _>("bad manifest".to_string())
        });
        assert_eq!((tried.get(), result), (1, Err("bad manifest".into())));
        assert!(failed.lock().unwrap().is_empty());
    }
}
