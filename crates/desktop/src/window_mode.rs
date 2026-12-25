//! Window presentation belongs to the desktop host. Render resolution and
//! game state are independent of the OS window and its monitor.
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::monitor::MonitorHandle;
#[cfg(target_os = "macos")]
use winit::platform::macos::WindowExtMacOS;
use winit::window::{Fullscreen, Window};

const MODES: &[&str] = &["windowed", "borderless", "fullscreen"];
#[cfg(not(target_os = "macos"))]
const COMPOSITED: &[&str] = &["windowed", "borderless"];
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Windowed,
    Borderless,
    Fullscreen,
}

/// The pixels that a window's picture gets. They are the window's own, except where macOS shows more
/// pixels than the screen has and the window fills that screen.
pub fn drawn(window: &Window) -> PhysicalSize<u32> {
    let size = window.inner_size();
    #[cfg(target_os = "macos")]
    if Mode::observe(window) != Mode::Windowed
        && let Some(monitor) = window.current_monitor()
    {
        let share = crate::placement::panel_share(&monitor);
        return PhysicalSize::new((f64::from(size.width) * share).round() as u32, (f64::from(size.height) * share).round() as u32);
    }
    size
}

impl Mode {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "windowed" => Some(Self::Windowed),
            "borderless" => Some(Self::Borderless),
            "fullscreen" => Some(Self::Fullscreen),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Borderless => "borderless",
            Self::Fullscreen => "fullscreen",
        }
    }
    fn observe(window: &Window) -> Self {
        #[cfg(target_os = "macos")]
        if window.simple_fullscreen() {
            return Self::Borderless;
        }
        match window.fullscreen() {
            None => Self::Windowed,
            Some(Fullscreen::Borderless(_)) if !cfg!(target_os = "macos") => Self::Borderless,
            Some(_) => Self::Fullscreen,
        }
    }

    // Going directly between the two fullscreen modes overwrites normal
    // placement on Windows. On macOS they cannot even be active together.
    fn next(self, target: Self) -> Self {
        if self == Self::Windowed || self == target { target } else { Self::Windowed }
    }
}

#[cfg(not(target_os = "macos"))]
fn desktop_video_mode(window: &Window) -> Option<winit::monitor::VideoModeHandle> {
    use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    // Wayland does not support exclusive modes, even if it lists outputs.
    match window.display_handle().ok()?.as_raw() {
        RawDisplayHandle::Windows(_) | RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_) => {}
        _ => return None,
    }
    let monitor = window.current_monitor()?;
    let hz = monitor.refresh_rate_millihertz().filter(|&rate| rate > 0)?;
    let size = monitor.size();
    // Never change the desktop resolution or refresh rate on entry.
    monitor
        .video_modes()
        .filter(|m| m.size() == size && m.refresh_rate_millihertz() == hz && m.bit_depth() >= 24)
        .max_by_key(|m| m.bit_depth())
}

fn apply(window: &Window, mode: Mode) -> Result<(), &'static str> {
    #[cfg(target_os = "macos")]
    {
        if mode != Mode::Windowed && window.current_monitor().is_none() {
            return Err("No screen available");
        }
        // Simple fullscreen stays on this desktop. The ordinary AppKit
        // fullscreen command creates its own Space and keeps app switching.
        if mode == Mode::Borderless || window.simple_fullscreen() {
            if !window.set_simple_fullscreen(mode == Mode::Borderless) {
                return Err("Window change declined");
            }
        } else {
            window.set_fullscreen((mode == Mode::Fullscreen).then_some(Fullscreen::Borderless(None)));
        }
    }
    #[cfg(not(target_os = "macos"))]
    window.set_fullscreen(match mode {
        Mode::Windowed => None,
        Mode::Borderless => Some(Fullscreen::Borderless(None)),
        Mode::Fullscreen => Some(Fullscreen::Exclusive(desktop_video_mode(window).ok_or("No matching fullscreen mode")?)),
    });
    Ok(())
}

#[cfg(windows)]
fn refresh_rate(window: &Window) -> Option<f64> {
    let rate = window.current_monitor()?.refresh_rate_millihertz()?;
    Some(rate as f64 / 1000.)
}

struct Placement {
    monitor: Option<MonitorHandle>,
    position: Option<PhysicalPosition<i32>>,
    size: PhysicalSize<u32>,
    scale: f64,
    maximized: bool,
}
impl Placement {
    fn capture(window: &Window) -> Self {
        Self {
            monitor: window.current_monitor(),
            position: window.outer_position().ok(),
            size: window.inner_size(),
            scale: window.scale_factor(),
            maximized: window.is_maximized(),
        }
    }
    fn restore(self, window: &Window) {
        // Let the window manager restore placement first. Only correct
        // drift, e.g. winit's simple fullscreen saves the content rectangle
        // but restores it as the frame before putting the title bar back.
        if self.maximized {
            if !window.is_maximized() {
                window.set_maximized(true);
            }
            return;
        }
        // Never move a window onto an unplugged screen or apply stale
        // physical coordinates after a scale-factor change.
        if self.monitor.is_none() || window.current_monitor() != self.monitor || window.scale_factor() != self.scale {
            return;
        }
        if self.size.width > 0 && self.size.height > 0 && window.inner_size() != self.size {
            let _ = window.request_inner_size(self.size);
        }
        if let Some(pos) = self.position
            && window.outer_position().is_ok_and(|p| p != pos)
        {
            window.set_outer_position(pos);
        }
    }
}

struct Change {
    step: Mode,
    target: Mode,
    started: Instant,
    stable_since: Instant,
}
impl Change {
    fn new(step: Mode, target: Mode) -> Self {
        let started = Instant::now();
        Self { step, target, started, stable_since: started }
    }

    fn confirmed(&mut self, previous: Mode, observed: Mode, now: Instant, macos: bool, framed: bool) -> bool {
        // AppKit reports the destination as soon as the animation starts.
        // Requests made during a title-bar transition can be queued by
        // winit. Count only the time the destination has actually appeared.
        // A slow Spaces animation can outlast the minimum delay. AppKit
        // restores the content/frame inset as it adds the title bar back.
        // Re-entering simple fullscreen before then lets the previous
        // transition overwrite the borderless size and style.
        if observed != self.step || (macos && previous == Mode::Fullscreen && observed == Mode::Windowed && !framed) {
            self.stable_since = now;
            return false;
        }
        let native = macos && (previous == Mode::Fullscreen || self.step == Mode::Fullscreen);
        !native || now.duration_since(self.stable_since) >= Duration::from_millis(750)
    }
}

pub struct WindowMode {
    window: Arc<Window>,
    mode: Mode,
    change: Option<Change>,
    placement: Option<Placement>,
    error: Option<String>,
    #[cfg(not(target_os = "macos"))]
    exclusive: bool,
    #[cfg(not(target_os = "macos"))]
    monitor: Option<MonitorHandle>,
    #[cfg(windows)]
    refresh: (Instant, Option<f64>),
}

impl WindowMode {
    pub fn new(window: Arc<Window>) -> Self {
        Self {
            mode: Mode::observe(&window),
            change: None,
            placement: None,
            error: None,
            #[cfg(not(target_os = "macos"))]
            exclusive: desktop_video_mode(&window).is_some(),
            #[cfg(not(target_os = "macos"))]
            monitor: window.current_monitor(),
            #[cfg(windows)]
            refresh: (Instant::now(), refresh_rate(&window)),
            window,
        }
    }
    /// The display's refresh rate in hertz. The user can change it at any
    /// time and winit sends no event for that, so look once a second.
    #[cfg(windows)]
    pub fn refresh_rate(&mut self) -> Option<f64> {
        if self.refresh.0.elapsed() >= Duration::from_secs(1) {
            self.refresh = (Instant::now(), refresh_rate(&self.window));
        }
        self.refresh.1
    }
    pub fn mode(&self) -> &'static str {
        self.mode.name()
    }
    pub fn modes(&self) -> &'static [&'static str] {
        #[cfg(not(target_os = "macos"))]
        if !self.exclusive {
            return COMPOSITED;
        }
        MODES
    }
    pub fn pending(&self) -> Option<&'static str> {
        self.change.as_ref().map(|c| c.target.name())
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn request(&mut self, name: &str) -> Result<(), String> {
        let result = match Mode::parse(name) {
            Some(mode) if self.modes().contains(&name) => self.begin(mode),
            Some(_) => Err("Fullscreen unavailable on this screen"),
            None => Err("Unknown window mode"),
        };
        self.error = result.as_ref().err().map(|message| message.to_string());
        result.map_err(str::to_owned)
    }
    fn begin(&mut self, target: Mode) -> Result<(), &'static str> {
        if let Some(change) = &mut self.change {
            // Keep only the newest request, without extending the timeout.
            change.target = target;
            return Ok(());
        }
        if self.mode == target {
            return Ok(());
        }
        let step = self.mode.next(target);
        let placement = (self.mode == Mode::Windowed).then(|| Placement::capture(&self.window));
        apply(&self.window, step)?;
        if placement.is_some() {
            self.placement = placement;
        }
        self.change = Some(Change::new(step, target));
        Ok(())
    }

    /// Poll on the event thread before submitting a frame. This also
    /// picks up the title-bar controls and native keyboard shortcuts.
    pub fn update(&mut self) -> bool {
        #[cfg(not(target_os = "macos"))]
        if let monitor = self.window.current_monitor()
            && monitor != self.monitor
        {
            self.monitor = monitor;
            self.exclusive = desktop_video_mode(&self.window).is_some();
            #[cfg(windows)]
            {
                self.refresh = (Instant::now(), refresh_rate(&self.window));
            }
        }
        let observed = Mode::observe(&self.window);
        if let Some(change) = &mut self.change {
            let now = Instant::now();
            let framed = !cfg!(target_os = "macos") || self.mode != Mode::Fullscreen || observed != Mode::Windowed
                || self.window.outer_size().height > self.window.inner_size().height;
            if !change.confirmed(self.mode, observed, now, cfg!(target_os = "macos"), framed) {
                if now.duration_since(change.started) < TIMEOUT {
                    return false;
                }
                self.mode = observed;
                self.change = None;
                if observed == Mode::Windowed {
                    self.placement = None;
                }
                self.error = Some("Window change timed out".into());
                return true;
            }
        } else if observed == self.mode {
            return false;
        }
        self.mode = observed;
        self.error = None;
        if observed == Mode::Windowed
            && let Some(p) = self.placement.take()
        {
            p.restore(&self.window);
        }
        if let Some(change) = self.change.take()
            && let Err(reason) = self.begin(change.target)
        {
            self.error = Some(reason.into());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mode::*;

    #[test]
    fn public_modes_round_trip_and_reject_unknown_input() {
        for &name in MODES {
            assert_eq!(Mode::parse(name).unwrap().name(), name);
        }
        assert_eq!(Mode::parse("exclusive"), None);
        assert_eq!(Mode::parse(""), None);
    }

    #[test]
    fn switches_restore_windowed_placement_before_entering_the_next_mode() {
        for from in [Windowed, Borderless, Fullscreen] {
            for to in [Windowed, Borderless, Fullscreen] {
                let interim = from.next(to);
                if from != Windowed && from != to {
                    assert_eq!(interim, Windowed);
                }
                assert_eq!(interim.next(to), to);
            }
        }
    }

    #[test]
    fn native_exit_must_settle_even_if_the_os_reports_windowed_immediately() {
        let mut c = Change::new(Windowed, Borderless);
        let now = c.started;
        assert!(!c.confirmed(Fullscreen, Windowed, now, true, true));
        assert!(!c.confirmed(Fullscreen, Windowed, now + Duration::from_millis(920), true, false));
        assert!(!c.confirmed(Fullscreen, Fullscreen, now + Duration::from_secs(1), true, true));
        c.target = Windowed;
        assert!(!c.confirmed(Fullscreen, Windowed, now + Duration::from_millis(1300), true, true));
        assert!(c.confirmed(Fullscreen, Windowed, now + Duration::from_secs(2), true, true));
        assert!(c.confirmed(Fullscreen, Windowed, now, false, false));
        assert!(c.confirmed(Borderless, Windowed, now, true, true));
    }
}
