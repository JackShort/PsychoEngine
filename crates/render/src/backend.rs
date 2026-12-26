//! Which graphics backend the desktop player draws with.
//!
//! wgpu picks the best adapter among the backends it is given. If that
//! backend then cannot open the device or compile the game's shaders, the
//! player opens again on the backends that are left, and stops with every
//! reason once none is. `WGPU_BACKEND` names the backends to start with. A
//! backend that failed is not tried again while the program runs, so a later
//! reconnect goes straight to the one that works. The same holds for a backend
//! that fails while the game runs.
//!
//! `PSYCHOENGINE_BACKEND_FAIL`, a list like `WGPU_BACKEND`, breaks a shader on
//! those backends on purpose, for tests.
use serde_json::{json, Value};
use std::{cell::Cell, sync::Mutex};
use w::{Backend, Backends};
use wgpu as w;

/// Hardware backends that failed in this program, and why.
static FAILED: Mutex<Vec<(Backends, String)>> = Mutex::new(Vec::new());
/// Software fallback backends that failed in this program, and why.
static FAILED_SOFTWARE: Mutex<Vec<(Backends, String)>> = Mutex::new(Vec::new());

fn parse_software_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim();
        v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
    })
}

/// Whether `PSYCHOENGINE_SOFTWARE_GPU` asks to try software fallback adapters first.
pub fn force_software() -> bool {
    parse_software_env(std::env::var("PSYCHOENGINE_SOFTWARE_GPU").ok().as_deref())
}

pub fn name(backends: Backends) -> String {
    let known = [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Direct3D 12"), (Backends::METAL, "Metal"), (Backends::GL, "OpenGL")];
    let names: Vec<_> = known.iter().filter(|(b, _)| backends.contains(*b)).map(|(_, n)| *n).collect();
    names.join(" and ")
}

/// One try at opening a renderer.
pub struct Attempt {
    /// The backends to choose an adapter from.
    pub backends: Backends,
    /// Whether this attempt requests a software fallback adapter.
    pub software: bool,
    /// The chosen adapter's, or `backends` while there is none.
    used: Cell<Backends>,
    blamed: Cell<bool>,
}
impl Attempt {
    fn new(backends: Backends) -> Self {
        Self::with_software(backends, false)
    }
    fn with_software(backends: Backends, software: bool) -> Self {
        Self { backends, software, used: Cell::new(backends), blamed: Cell::new(false) }
    }
    /// The attempt that opened a device on `backend`, once `open` has returned.
    pub fn resumed(backend: Backend) -> Self {
        Self::new(backend.into())
    }
    /// The attempt that opened a device on `backend` with its software fallback flag.
    pub fn resumed_with(backend: Backend, software: bool) -> Self {
        Self::with_software(backend.into(), software)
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
fn verdict(hw: &[(Backends, String)], sw: &[(Backends, String)]) -> String {
    let mut text = "The graphics could not start.".to_string();
    for (backends, reason) in hw {
        text += &format!("\n{}: {}", name(*backends), brief(reason));
    }
    for (backends, reason) in sw {
        text += &format!("\n{} (software): {}", name(*backends), brief(reason));
    }
    text + "\nInstalling the newest driver for the graphics card usually fixes this."
}

enum Phase<T> {
    Done(Result<T, String>),
    Exhausted,
}

fn try_phase<T>(
    first: Backends,
    all: Backends,
    software: bool,
    failed: &Mutex<Vec<(Backends, String)>>,
    open: &impl Fn(&Attempt) -> Result<T, String>,
) -> Phase<T> {
    loop {
        let known = failed.lock().unwrap().iter().fold(Backends::empty(), |sum, (b, _)| sum | *b);
        let left = next(first, all, known);
        if left.is_empty() {
            return Phase::Exhausted;
        }
        let attempt = Attempt::with_software(left, software);
        let reason = match open(&attempt) {
            Err(reason) if attempt.blamed.get() => reason,
            done => return Phase::Done(done),
        };
        record(first, all, failed, attempt.used.get(), software, reason);
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn attempts<T>(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, open: impl Fn(&Attempt) -> Result<T, String>) -> Result<T, String> {
    match try_phase(first, all, false, failed, &open) {
        Phase::Done(result) => result,
        Phase::Exhausted => Err(verdict(&failed.lock().unwrap(), &[])),
    }
}

fn attempts_with_fallback<T>(
    first: Backends,
    all: Backends,
    software_first: bool,
    hw_failed: &Mutex<Vec<(Backends, String)>>,
    sw_failed: &Mutex<Vec<(Backends, String)>>,
    open: impl Fn(&Attempt) -> Result<T, String>,
) -> Result<T, String> {
    let order = if software_first {
        [(true, sw_failed), (false, hw_failed)]
    } else {
        [(false, hw_failed), (true, sw_failed)]
    };
    for (software, failed) in order {
        if let Phase::Done(result) = try_phase(first, all, software, failed, &open) {
            return result;
        }
    }
    Err(verdict(&hw_failed.lock().unwrap(), &sw_failed.lock().unwrap()))
}

fn record(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, used: Backends, software: bool, reason: String) {
    note(first, all, failed, used, software, reason, "could not start");
}
fn note(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, used: Backends, software: bool, reason: String, what: &str) {
    let mut failed = failed.lock().unwrap();
    if failed.iter().any(|(b, _)| *b == used) {
        return;
    }
    let label = if software { format!("{} (software)", name(used)) } else { name(used) };
    crate::journal::say(&format!("{label} {what}: {reason}"));
    failed.push((used, reason));
    let rest = next(first, all, failed.iter().fold(Backends::empty(), |sum, (b, _)| sum | *b));
    if !rest.is_empty() {
        let next_label = if software { format!("{} (software)", name(rest)) } else { name(rest) };
        crate::journal::say(&format!("Trying {next_label}"));
    }
}
/// The backends to start with, and all there are.
fn allowed() -> (Backends, Backends) {
    let all = w::Instance::enabled_backend_features();
    (Backends::from_env().unwrap_or(all), all)
}
/// Open on the preferred backend, then on the others, falling back to software
/// adapters only if all hardware backends fail (or first when
/// `PSYCHOENGINE_SOFTWARE_GPU=1` is set).
pub fn open<T>(open: impl Fn(&Attempt) -> Result<T, String>) -> Result<T, String> {
    #[cfg(test)]
    card_turn::take();
    let (first, all) = allowed();
    attempts_with_fallback(first, all, force_software(), &FAILED, &FAILED_SOFTWARE, open)
}
/// Headless counterpart to [`open`], sharing the same hardware-then-software
/// fallback policy and `PSYCHOENGINE_SOFTWARE_GPU` override.
pub fn open_headless<T>(open: impl Fn(&Attempt) -> Result<T, String>) -> Result<T, String> {
    #[cfg(test)]
    card_turn::take();
    let (first, all) = allowed();
    attempts_with_fallback(first, all, force_software(), &FAILED, &FAILED_SOFTWARE, open)
}
/// The adapter, its device and its queue.
pub type ComputeDevice = (w::AdapterInfo, w::Device, w::Queue);
/// A device for computing without a renderer or a window, for authoring tools.
/// It has every limit of its adapter, and is chosen as a renderer's is.
pub fn compute_device() -> Result<ComputeDevice, String> {
    use crate::render::native::wait;
    open_headless(|attempt| {
        let instance = w::Instance::new(w::InstanceDescriptor { backends: attempt.backends, flags: flags(attempt.backends), backend_options: options(), ..w::InstanceDescriptor::new_without_display_handle() });
        let wanted = w::RequestAdapterOptions { power_preference: w::PowerPreference::HighPerformance, force_fallback_adapter: attempt.software, compatible_surface: None, ..Default::default() };
        let adapter = wait(None, instance.request_adapter(&wanted)).map_err(|e| attempt.blame(e))?;
        let info = adapter.get_info();
        attempt.chose(info.backend);
        let device = w::DeviceDescriptor { label: Some("compute"), required_limits: adapter.limits(), ..Default::default() };
        let (device, queue) = wait(None, crate::broken_off::request_device(&adapter, &device)).map_err(|e| attempt.blame(e))?;
        Ok((info, device, queue))
    })
}
/// Finish what `open` began, such as pipelines that compiled on another thread
/// meanwhile. `Ok(None)` when the backend failed: the next `open` avoids it.
pub fn finish<T>(attempt: &Attempt, result: Result<T, String>) -> Result<Option<T>, String> {
    let (first, all) = allowed();
    let failed = if attempt.software { &FAILED_SOFTWARE } else { &FAILED };
    finished(first, all, failed, attempt, result)
}
fn finished<T>(first: Backends, all: Backends, failed: &Mutex<Vec<(Backends, String)>>, attempt: &Attempt, result: Result<T, String>) -> Result<Option<T>, String> {
    match result {
        Err(reason) if attempt.blamed.get() => {
            record(first, all, failed, attempt.used.get(), attempt.software, reason);
            Ok(None)
        }
        other => other.map(Some),
    }
}

/// What a renderer's error begins with once `gave_out` has written its backend
/// off. The host then opens a renderer again.
pub const GAVE_OUT: &str = "backend_failed: ";
/// Write a backend off that failed after its renderer had opened, such as over
/// a pipeline that only a later frame needs. Returns the renderer's error.
pub fn gave_out(backend: Backend, software: bool, reason: String) -> String {
    let (first, all) = allowed();
    let text = format!("{GAVE_OUT}{reason}");
    note(first, all, if software { &FAILED_SOFTWARE } else { &FAILED }, backend.into(), software, reason, "could not go on");
    text
}

/// The backends that failed before this one, for the renderer's report.
pub fn failures() -> Value {
    let hw = FAILED.lock().unwrap();
    let sw = FAILED_SOFTWARE.lock().unwrap();
    hw.iter()
        .map(|(b, reason)| json!({"backend":name(*b),"reason":brief(reason)}))
        .chain(sw.iter().map(|(b, reason)| json!({"backend":format!("{} (software)", name(*b)),"software":true,"reason":brief(reason)})))
        .collect()
}

/// How wgpu compiles for Direct3D 12: with DXC through the cache in
/// dxil_cache.rs. `WGPU_DX12_COMPILER` chooses for itself.
/// DXC gets no level, so it compiles with its default. A lower one does not pay:
/// with `-O1` a first start took the same 72 s of processor time and 32 lamps cost
/// 9 % more in the forward pass, with `-O0` 80 s and 6 % (one round). The driver is
/// probably left with more to do.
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
/// wgpu's checks. Those of Direct3D 12 hold for the whole program, and NVIDIA's
/// Vulkan driver shows its frames with a Direct3D 12 of its own. Letting go of
/// a Vulkan device then ends the program with exit code 2173 (0x87d) over the
/// driver's queue. So a debug build checks Direct3D 12 only where it was asked
/// for alone, or with `WGPU_VALIDATION`.
pub fn flags(backends: Backends) -> w::InstanceFlags {
    let flags = w::InstanceFlags::from_env_or_default();
    let shared = cfg!(windows) && backends.contains(Backends::DX12) && Backends::from_env() != Some(Backends::DX12);
    let flags = if shared && std::env::var_os("WGPU_VALIDATION").is_none() { flags - w::InstanceFlags::VALIDATION } else { flags };
    // wgpu can read the arguments of every indirect draw in a pass of its own before
    // the draw, which keeps the card waiting between the passes of a frame. All of
    // ours are written by the engine's own shaders, so a release only does this for
    // Direct3D 12, where wgpu needs it to hand the first vertex and instance over.
    let trusted = !cfg!(debug_assertions) && !(cfg!(windows) && backends.contains(Backends::DX12)) && std::env::var_os("WGPU_VALIDATION_INDIRECT_CALL").is_none();
    if trusted { flags - w::InstanceFlags::VALIDATION_INDIRECT_CALL } else { flags }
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
    #[test]
    fn parse_software_env_recognizes_truthy_values() {
        for truthy in ["1", "true", "TRUE", "True", "yes", "YES", " yes "] {
            assert!(parse_software_env(Some(truthy)), "expected truthy: {truthy:?}");
        }
        for falsy in [None, Some(""), Some("0"), Some("false"), Some("no"), Some("2")] {
            assert!(!parse_software_env(falsy), "expected falsy: {falsy:?}");
        }
    }
    #[test]
    fn software_fallback_runs_after_all_hardware_backends_fail() {
        let hw = Mutex::new(Vec::new());
        let sw = Mutex::new(Vec::new());
        let seen = std::cell::RefCell::new(Vec::new());
        let res = attempts_with_fallback(BOTH, BOTH, false, &hw, &sw, |a| {
            let used = if a.backends.contains(Backends::VULKAN) { Backend::Vulkan } else { Backend::Dx12 };
            a.chose(used);
            seen.borrow_mut().push((used, a.software));
            if !a.software {
                Err(a.blame("no hardware adapter"))
            } else {
                Ok((used, a.software))
            }
        });
        assert_eq!(res, Ok((Backend::Vulkan, true)));
        assert_eq!(
            seen.into_inner(),
            vec![(Backend::Vulkan, false), (Backend::Dx12, false), (Backend::Vulkan, true)]
        );
        assert_eq!(hw.lock().unwrap().len(), 2);
        assert!(sw.lock().unwrap().is_empty());
        // A second open skips already-failed hardware backends and goes straight to software.
        let res2 = attempts_with_fallback(BOTH, BOTH, false, &hw, &sw, |a| {
            assert!(a.software);
            a.chose(Backend::Vulkan);
            Ok(a.software)
        });
        assert_eq!(res2, Ok(true));
    }
    #[test]
    fn software_first_override_tries_software_before_hardware() {
        let hw = Mutex::new(Vec::new());
        let sw = Mutex::new(Vec::new());
        let seen = std::cell::RefCell::new(Vec::new());
        let res = attempts_with_fallback(BOTH, BOTH, true, &hw, &sw, |a| {
            a.chose(Backend::Vulkan);
            seen.borrow_mut().push(a.software);
            Ok(a.software)
        });
        assert_eq!(res, Ok(true));
        assert_eq!(seen.into_inner(), vec![true]);
        assert!(hw.lock().unwrap().is_empty());
        assert!(sw.lock().unwrap().is_empty());

        // If software fails on all backends while software_first is set, fall back to hardware.
        let seen2 = std::cell::RefCell::new(Vec::new());
        let res2 = attempts_with_fallback(BOTH, BOTH, true, &hw, &sw, |a| {
            let used = if a.backends.contains(Backends::VULKAN) { Backend::Vulkan } else { Backend::Dx12 };
            a.chose(used);
            seen2.borrow_mut().push((used, a.software));
            if a.software { Err(a.blame("no software adapter")) } else { Ok((used, a.software)) }
        });
        assert_eq!(res2, Ok((Backend::Vulkan, false)));
        assert_eq!(
            seen2.into_inner(),
            vec![(Backend::Vulkan, true), (Backend::Dx12, true), (Backend::Vulkan, false)]
        );
    }
    #[test]
    fn game_fault_does_not_trigger_software_fallback_and_software_finish_tracks_separately() {
        let hw = Mutex::new(Vec::new());
        let sw = Mutex::new(Vec::new());
        let calls = Cell::new(0);
        let res = attempts_with_fallback(BOTH, BOTH, false, &hw, &sw, |a| {
            calls.set(calls.get() + 1);
            a.chose(Backend::Vulkan);
            Err::<(), _>("corrupt level".into())
        });
        assert_eq!((calls.get(), res), (1, Err("corrupt level".into())));
        assert!(hw.lock().unwrap().is_empty() && sw.lock().unwrap().is_empty());

        // Software failure in finish records into sw_failed without polluting hw_failed.
        let sw_attempt = Attempt::resumed_with(Backend::Vulkan, true);
        assert_eq!(finished::<()>(BOTH, BOTH, &sw, &sw_attempt, Err(sw_attempt.blame("sw shader failed"))), Ok(None));
        assert!(hw.lock().unwrap().is_empty());
        assert_eq!(sw.lock().unwrap().len(), 1);
        // Full exhaustion verdict includes both hardware and software failure reasons.
        let err = attempts_with_fallback(BOTH, BOTH, false, &hw, &sw, |a| {
            let used = if a.backends.contains(Backends::VULKAN) { Backend::Vulkan } else { Backend::Dx12 };
            a.chose(used);
            Err::<(), _>(a.blame(if a.software { "sw broken" } else { "hw broken" }))
        }).unwrap_err();
        assert!(err.contains("Vulkan: hw broken"), "{err}");
        assert!(err.contains("Vulkan (software): sw shader failed"), "{err}");
        assert!(err.contains("Direct3D 12 (software): sw broken"), "{err}");
    }
}
