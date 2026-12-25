//! Where the player left the window: its size, its place on a monitor, and whether it filled that monitor.
//! A game that opens full screen does so on the same monitor.
use crate::{display::Display, storage::Store};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use winit::{
    dpi::{LogicalSize, Position},
    event_loop::ActiveEventLoop,
    monitor::MonitorHandle,
    window::{Window, WindowAttributes},
};

const KEY: &str = "game.renderer.window";
/// A window that is dragged moves many times a second.
const REST: Duration = Duration::from_millis(500);
/// A title bar in logical pixels. The size of a window is counted without it.
const TITLE: f64 = 32.;

/// Lengths are in logical pixels, so a monitor may change its scale.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    monitor: String,
    /// The window's corner, counted from the monitor's. Wayland does not tell.
    at: Option<[f64; 2]>,
    /// Without the frame. Nothing if the game was only ever full screen.
    size: Option<[f64; 2]>,
    maximized: bool,
}
impl Place {
    fn read(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let pair = |v: &Value| Some([v[0].as_f64()?, v[1].as_f64()?]);
        Some(Self { monitor: v["monitor"].as_str()?.into(), at: pair(&v["at"]), size: pair(&v["size"]), maximized: v["maximized"] == true })
    }
    fn write(&self) -> String {
        json!({"monitor":self.monitor,"at":self.at,"size":self.size,"maximized":self.maximized}).to_string()
    }
    /// The size and the corner for a new window, the corner in the units of `Monitor`. No corner leaves it to the system.
    fn open(&self, monitors: &[Monitor], usual: [f64; 2]) -> ([f64; 2], Option<[i32; 2]>) {
        let wanted = self.size.unwrap_or(usual);
        // If its monitor is unplugged the window opens in the middle of the first one.
        let same = monitors.iter().find(|m| m.name == self.monitor);
        let Some(monitor) = same.or(monitors.first()) else { return (wanted, None) };
        let [left, top, width, height] = monitor.free;
        // It may have been on a larger one.
        let size = [wanted[0].min(width).max(64.), wanted[1].min(height - TITLE).max(48.)];
        // Enough of the title bar to take hold of. A frame may reach a little past the edge.
        let reachable = |[x, y]: [f64; 2]| x > left + 100. - size[0] && x < left + width - 100. && y > top - 20. && y < top + height - 60.;
        let middle = [left + (width - size[0]) / 2., top + ((height - TITLE - size[1]) / 2.).max(0.)];
        let at = self.at.filter(|at| same.is_some() && size == wanted && reachable(*at)).unwrap_or(middle);
        (size, Some([0, 1].map(|i| monitor.corner[i] + (at[i] * monitor.scale).round() as i32)))
    }
}

struct Monitor {
    name: String,
    /// In physical pixels. A Mac counts all its monitors in logical ones, so there the scale is 1.
    corner: [i32; 2],
    /// Left, top, width and height without the task bar, counted from the corner in logical pixels.
    free: [f64; 4],
    scale: f64,
}
impl Monitor {
    fn new(handle: &MonitorHandle) -> Self {
        let (corner, size) = (handle.position(), handle.size());
        let scale = handle.scale_factor().max(0.25);
        let free = free(handle).unwrap_or([0., 0., size.width.into(), size.height.into()]);
        let (name, free) = (name(handle), free.map(|v| v / scale));
        if cfg!(target_os = "macos") {
            let corner = corner.to_logical::<i32>(scale);
            return Self { name, corner: [corner.x, corner.y], free, scale: 1. };
        }
        Self { name, corner: [corner.x, corner.y], free, scale }
    }
}
/// The part that the task bar leaves, in physical pixels. The desktops of Linux correct a new window themselves.
#[cfg(not(any(windows, target_os = "macos")))]
fn free(_: &MonitorHandle) -> Option<[f64; 4]> {
    None
}
/// Without the menu bar and the Dock.
#[cfg(target_os = "macos")]
fn free(monitor: &MonitorHandle) -> Option<[f64; 4]> {
    use objc2_app_kit::NSScreen;
    use objc2_foundation::MainThreadMarker;
    use winit::platform::macos::MonitorHandleExtMacOS;
    MainThreadMarker::new()?;
    // SAFETY: AppKit keeps the screens of this list alive, and on the main thread it does not change meanwhile.
    let screen = unsafe { monitor.ns_screen()?.cast::<NSScreen>().as_ref() }?;
    let (all, work) = (screen.frame(), screen.visibleFrame());
    // Its vertical axis points up.
    let top = all.origin.y + all.size.height - work.origin.y - work.size.height;
    Some([work.origin.x - all.origin.x, top, work.size.width, work.size.height].map(|v| v * screen.backingScaleFactor()))
}
/// How many of its own pixels a screen has for each one that macOS counts, at most 1.
///
/// With a display setting such as "More Space" macOS counts more pixels than the panel has and
/// shrinks every picture to it. A game that fills the screen draws the panel's own pixels instead,
/// which is sharper and less work.
#[cfg(target_os = "macos")]
pub fn panel_share(monitor: &MonitorHandle) -> f64 {
    use std::ffi::c_void;
    use winit::platform::macos::MonitorHandleExtMacOS;
    type Ref = *const c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGDisplayShowDuplicateLowResolutionModes: Ref;
        fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
        fn CGDisplayCopyAllDisplayModes(display: u32, options: Ref) -> Ref;
        fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
        fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
        fn CGDisplayModeGetIOFlags(mode: Ref) -> u32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: Ref;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, key: *const c_void, value: *const c_void) -> Ref;
        fn CFArrayGetCount(list: Ref) -> isize;
        fn CFArrayGetValueAtIndex(list: Ref, at: isize) -> Ref;
        fn CFRelease(object: Ref);
    }
    /// `kDisplayModeNativeFlag`
    const NATIVE: u32 = 0x0200_0000;
    let display = monitor.native_id();
    // SAFETY: The two frameworks have these functions and constants under these types. What `Copy`
    // and `Create` return is released once, and the modes of the list are read before the list is.
    unsafe {
        let size = |mode: Ref| [CGDisplayModeGetPixelWidth(mode), CGDisplayModeGetPixelHeight(mode)];
        let now = CGDisplayCopyDisplayMode(display);
        if now.is_null() {
            return 1.;
        }
        let shown = size(now);
        CFRelease(now);
        let options = CFDictionaryCreate(
            std::ptr::null(),
            &kCGDisplayShowDuplicateLowResolutionModes,
            &kCFBooleanTrue,
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        let list = CGDisplayCopyAllDisplayModes(display, options);
        if !options.is_null() {
            CFRelease(options);
        }
        if list.is_null() {
            return 1.;
        }
        let panel = (0..CFArrayGetCount(list))
            .map(|at| CFArrayGetValueAtIndex(list, at))
            .filter(|&mode| CGDisplayModeGetIOFlags(mode) & NATIVE != 0)
            .map(size)
            .max();
        CFRelease(list);
        share(shown, panel)
    }
}
/// The part of `shown` that the panel has, if it has fewer pixels of the same shape.
#[cfg(any(target_os = "macos", test))]
fn share(shown: [usize; 2], panel: Option<[usize; 2]>) -> f64 {
    let Some([w, h]) = panel.filter(|p| p[0] > 0 && p[1] > 0 && shown[0] > 0 && shown[1] > 0) else { return 1. };
    let (across, down) = (w as f64 / shown[0] as f64, h as f64 / shown[1] as f64);
    if across < 1. && (across / down - 1.).abs() < 0.01 { across.max(0.25) } else { 1. }
}
#[cfg(windows)]
fn free(monitor: &MonitorHandle) -> Option<[f64; 4]> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use winit::platform::windows::MonitorHandleExtWindows;
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: The structure is this function's own and names its size. A monitor that is gone gives an error.
    let known = unsafe { GetMonitorInfoW(monitor.hmonitor() as _, &mut info) } != 0;
    let (all, work) = (info.rcMonitor, info.rcWork);
    known.then(|| [work.left - all.left, work.top - all.top, work.right - work.left, work.bottom - work.top].map(f64::from))
}
#[cfg(not(target_os = "macos"))]
fn position([x, y]: [i32; 2]) -> Position {
    winit::dpi::PhysicalPosition::new(x, y).into()
}
/// A new window takes the corner of its content here, and tells that of its frame later.
#[cfg(target_os = "macos")]
fn position([x, y]: [i32; 2]) -> Position {
    use objc2_app_kit::{NSWindow, NSWindowStyleMask};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
    let title = MainThreadMarker::new().map_or(TITLE, |thread| {
        let content = NSRect::new(NSPoint::new(0., 0.), NSSize::new(640., 480.));
        // SAFETY: It only calculates.
        let frame = unsafe { NSWindow::frameRectForContentRect_styleMask(content, NSWindowStyleMask::Titled, thread) };
        frame.size.height - content.size.height
    });
    winit::dpi::LogicalPosition::new(f64::from(x), f64::from(y) + title).into()
}
fn name(monitor: &MonitorHandle) -> String {
    monitor.name().unwrap_or_default()
}

/// The place of this run's window, and where it is kept.
pub struct Placement {
    store: Option<Store>,
    place: Place,
    /// As it is on the disk.
    kept: Option<Place>,
    moved: Option<Instant>,
}
impl Placement {
    /// Without a store the window opens in the usual way, and nothing is kept.
    pub fn new(store: Option<Store>) -> Self {
        let kept = store.as_ref().and_then(|s| Place::read(&s.get(KEY)?));
        Self { place: kept.clone().unwrap_or_default(), kept, store, moved: None }
    }
    /// Where to open the window. `size` is for a player who has not opened the game before.
    pub fn attributes(&self, event_loop: &ActiveEventLoop, attributes: WindowAttributes, size: [f64; 2]) -> WindowAttributes {
        let sized = |attributes: WindowAttributes, [w, h]: [f64; 2]| attributes.with_inner_size(LogicalSize::new(w, h));
        let Some(place) = &self.kept else { return sized(attributes, size) };
        // The first one is where a window goes by itself.
        let first = event_loop.primary_monitor();
        let monitors: Vec<_> = first.into_iter().chain(event_loop.available_monitors()).map(|m| Monitor::new(&m)).collect();
        let (size, at) = place.open(&monitors, size);
        let attributes = sized(attributes, size).with_maximized(place.maximized);
        match at {
            Some(at) => attributes.with_position(position(at)),
            None => attributes,
        }
    }
    /// The window was moved or its size changed.
    pub fn moved(&mut self) {
        self.moved = Some(Instant::now());
    }
    pub fn update(&mut self, window: &Window, display: &Display) {
        if self.moved.is_some_and(|at| at.elapsed() >= REST) {
            self.look(window, display);
        }
    }
    /// The game ends.
    pub fn keep(&mut self, window: &Window, display: &Display) {
        if self.moved.is_some() {
            self.look(window, display);
        }
        if let Some(store) = &self.store
            && self.place != Place::default()
            && self.kept.as_ref() != Some(&self.place)
            && store.set(KEY, &self.place.write()).is_ok()
        {
            self.kept = Some(self.place.clone());
        }
    }
    fn look(&mut self, window: &Window, display: &Display) {
        // On its way into the task bar or another mode it has no place.
        if self.store.is_none() || display.pending() || window.is_minimized() == Some(true) {
            return;
        }
        self.moved = None;
        let Some(monitor) = window.current_monitor() else { return };
        self.place.monitor = name(&monitor);
        // The size and place under a full screen are those from before.
        if !display.settled_at("windowed") {
            return;
        }
        self.place.maximized = window.is_maximized();
        if self.place.maximized {
            return;
        }
        let scale = window.scale_factor().max(0.25);
        let size = window.inner_size();
        if size.width > 0 && size.height > 0 {
            self.place.size = Some([size.width, size.height].map(|v| f64::from(v) / scale));
        }
        let corner = monitor.position();
        self.place.at = window.outer_position().ok().map(|at| [at.x - corner.x, at.y - corner.y].map(|v| f64::from(v) / scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a task bar of 48 at the bottom, as Windows 11 has it.
    fn monitor(name: &str, corner: [i32; 2], size: [f64; 2], scale: f64) -> Monitor {
        Monitor { name: name.into(), corner, free: [0., 0., size[0] / scale, size[1] / scale - 48.], scale }
    }
    const USUAL: [f64; 2] = [1280., 720.];

    #[test]
    fn a_full_screen_draws_no_more_pixels_than_the_panel_has() {
        // A MacBook Pro of 16 inches with "More Space", as it comes, and with larger text.
        assert!((share([4112, 2658], Some([3456, 2234])) - 0.8405).abs() < 1e-3);
        assert_eq!(share([3456, 2234], Some([3456, 2234])), 1.);
        assert_eq!(share([2624, 1696], Some([3456, 2234])), 1.);
        // A mode of another shape has bars at the sides, and some screens tell nothing.
        assert_eq!(share([4112, 2313], Some([3456, 2234])), 1.);
        assert_eq!(share([4112, 2658], None), 1.);
        assert_eq!(share([0, 0], Some([0, 0])), 1.);
    }
    #[test]
    fn a_window_returns_to_its_monitor() {
        let monitors = [monitor("left", [0, 0], [1920., 1080.], 1.), monitor("right", [1920, -200], [3840., 2160.], 2.)];
        let place = Place { monitor: "right".into(), at: Some([100., 50.]), size: Some([800., 600.]), maximized: false };
        assert_eq!(place.open(&monitors, USUAL), ([800., 600.], Some([2120, -100])));
        assert_eq!(Place::read(&place.write()), Some(place.clone()));
        // The monitor stands elsewhere now, with another scale.
        let moved = [monitor("right", [-3840, 0], [3840., 2160.], 1.5)];
        assert_eq!(place.open(&moved, USUAL), ([800., 600.], Some([-3690, 75])));
        // Its left part and the frame may reach past the edge.
        let edge = Place { at: Some([-7., 0.]), ..place.clone() };
        assert_eq!(edge.open(&monitors, USUAL).1, Some([1906, -200]));
    }
    #[test]
    fn a_window_never_opens_out_of_reach() {
        let small = [monitor("main", [0, 0], [1366., 768.], 1.)];
        let place = Place { monitor: "gone".into(), at: Some([100., 50.]), size: Some([2560., 1440.]), maximized: false };
        // From a 4K monitor that was unplugged. All of it fits, with its title bar.
        assert_eq!(place.open(&small, USUAL), ([1366., 688.], Some([0, 0])));
        // A bar at the top and one at the left.
        let bars = [Monitor { free: [60., 40., 1306., 728.], ..monitor("main", [-1366, 0], [1366., 768.], 1.) }];
        assert_eq!(place.open(&bars, USUAL), ([1306., 696.], Some([-1306, 40])));
        // One that fits keeps its size, and opens in the middle.
        let fits = Place { size: Some([800., 600.]), ..place.clone() };
        assert_eq!(fits.open(&small, USUAL), ([800., 600.], Some([283, 44])));
        // Its own monitor shows less than before. What had to be cut does not hang over the edge either.
        let shrunk = Place { monitor: "main".into(), at: Some([300., 200.]), size: Some([1600., 900.]), maximized: false };
        assert_eq!(shrunk.open(&small, USUAL), ([1366., 688.], Some([0, 0])));
        // What it was cut to stays the same at every start after that.
        let cut = Place { monitor: "main".into(), at: Some([0., 0.]), size: Some([1366., 688.]), maximized: false };
        assert_eq!(cut.open(&small, USUAL), ([1366., 688.], Some([0, 0])));
        assert_eq!(place.open(&[], USUAL), ([2560., 1440.], None));
        // The same monitor with fewer pixels, and a title bar above its top.
        for at in [[1900., 50.], [100., -300.], [-2500., 50.], [100., 760.]] {
            let place = Place { monitor: "main".into(), at: Some(at), size: Some([966., 568.]), maximized: false };
            assert_eq!(place.open(&small, USUAL), ([966., 568.], Some([200, 60])), "{at:?}");
        }
        // Full screen from the first start on.
        let place = Place { monitor: "main".into(), ..Place::default() };
        assert_eq!(place.open(&small, USUAL), ([1280., 688.], Some([43, 0])));
        assert_eq!(Place::read("[]"), None);
    }
}
