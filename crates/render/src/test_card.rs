//! The graphics card for tests that open a device of their own.

use wgpu as w;

use crate::render::native::wait;

/// Says what a test left out. The test runner hides what a passing test
/// prints, so this writes past it.
pub(crate) fn left_out(why: impl std::fmt::Display) {
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("test");
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{test}: skipped {why}\n").as_bytes());
}

/// The card, or `None` with a note on a machine without one.
/// `PSYCHOENGINE_TESTS_NEED_GPU=1` makes the missing card a failure, and
/// `WGPU_BACKEND` picks the graphics interface.
pub(crate) fn adapter() -> Option<w::Adapter> {
    card_turn::take();
    let mut instance = w::InstanceDescriptor::new_without_display_handle();
    instance.backends = w::Backends::from_env().unwrap_or(instance.backends);
    let options = w::RequestAdapterOptions { power_preference: w::PowerPreference::HighPerformance, ..Default::default() };
    match wait(None, w::Instance::new(instance).request_adapter(&options)) {
        Ok(adapter) => Some(adapter),
        Err(why) => {
            let need = std::env::var("PSYCHOENGINE_TESTS_NEED_GPU").is_ok_and(|v| v == "1");
            assert!(!need, "no graphics card for this test, and PSYCHOENGINE_TESTS_NEED_GPU=1 asks for one: {why}");
            left_out(format_args!("without a graphics card: {why}"));
            None
        }
    }
}

/// A device with the limits that `limits` picks. A card that does not open
/// fails the test.
pub(crate) fn open(limits: impl FnOnce(&w::Adapter) -> w::Limits) -> Option<(w::Device, w::Queue)> {
    let adapter = adapter()?;
    let descriptor = w::DeviceDescriptor { required_limits: limits(&adapter), ..Default::default() };
    Some(wait(None, crate::broken_off::request_device(&adapter, &descriptor)).unwrap_or_else(|e| panic!("the graphics card did not open: {e}")))
}

/// A device with the limits that every card has.
pub(crate) fn device() -> Option<(w::Device, w::Queue)> {
    open(|_| w::Limits::default())
}
