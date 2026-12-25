//! Why Direct3D 12 took the graphics device away. wgpu says only that it is
//! lost, but the reason tells a driver that restarted from a card that was
//! unplugged. Vulkan and Metal have no such answer.
use wgpu as w;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Device5};
use windows_core::Interface;

/// The device itself, to ask once it is lost. Let go of it then: a program has
/// one Direct3D 12 device for each card, and no new one opens while a lost one
/// is held.
pub(crate) struct Witness(Option<ID3D12Device>);
impl Witness {
    pub fn of(device: &w::Device) -> Self {
        // SAFETY: the device is only counted here, and neither changed nor
        // destroyed.
        Self(unsafe { device.as_hal::<w::hal::api::Dx12>() }.map(|d| d.raw_device().clone()))
    }
    /// `None` when Direct3D 12 knows of nothing, or something else draws.
    pub fn reason(&self) -> Option<String> {
        // SAFETY: a plain question, allowed on a lost device from any thread.
        let code = unsafe { self.0.as_ref()?.GetDeviceRemovedReason() }.err()?.code().0;
        Some(match words(code as u32) {
            Some((name, what)) => format!("Direct3D 12 gives the reason {name} ({code:#010x}): {what}"),
            None => format!("Direct3D 12 gives the reason {code:#010x}"),
        })
    }
}
/// The name of a code and what it means for whoever reads a report.
fn words(code: u32) -> Option<(&'static str, &'static str)> {
    Some(match code {
        0x887a_0005 => ("removed", "the graphics card was taken out or switched off, or its driver was replaced"),
        0x887a_0006 => ("hung", "the graphics card did not finish the game's work in time, or got a command it could not run"),
        0x887a_0007 => ("reset", "the driver restarted the graphics card"),
        0x887a_0020 => ("driver error", "the driver stopped on an error of its own"),
        0x887a_0001 => ("invalid call", "the game used Direct3D 12 in a way it does not allow"),
        0x8007_000e => ("out of memory", "there was no memory left"),
        _ => return None,
    })
}
/// Take the device away with Direct3D's own call, which touches nothing but the
/// devices of this program. Returns false when something else draws, or when
/// the graphics card does not finish what it is at.
pub(crate) fn remove(device: &w::Device) -> bool {
    // A removed device counts all its work as done, and its memory is freed
    // then. A card that still reads there would fail for real.
    let idle = w::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(5)) };
    if device.poll(idle).is_err() {
        return false;
    }
    // SAFETY: as in `of`. Whatever uses the device afterwards gets errors, as
    // after a loss that nobody asked for.
    let raw = unsafe { device.as_hal::<w::hal::api::Dx12>() }.map(|d| d.raw_device().clone());
    let Some(raw) = raw.and_then(|d| d.cast::<ID3D12Device5>().ok()) else { return false };
    unsafe { raw.RemoveDevice() };
    true
}

#[test]
fn a_loss_has_a_reason_that_people_can_read() {
    for (code, name) in [(0x887a_0005, "removed"), (0x887a_0006, "hung"), (0x887a_0007, "reset")] {
        assert_eq!(words(code).unwrap().0, name);
    }
    assert_eq!(words(0x887a_0002), None);
}
/// On Windows' own renderer, so that no graphics card takes part. A program has only one device for each
/// adapter, and this takes it from every test in it. Where a card is, no other test uses this renderer. On a
/// PC without one they all would, and then this test needs a program of its own.
#[test]
fn a_removed_device_says_so() {
    card_turn::take();
    let instance = w::Instance::new(w::InstanceDescriptor { backends: w::Backends::DX12, ..w::InstanceDescriptor::new_without_display_handle() });
    let options = w::RequestAdapterOptions { force_fallback_adapter: true, ..Default::default() };
    let adapter = crate::render::native::wait(None, instance.request_adapter(&options)).unwrap();
    let (device, _queue) = crate::render::native::wait(None, crate::broken_off::request_device(&adapter, &Default::default())).unwrap();
    let witness = Witness::of(&device);
    assert_eq!(witness.reason(), None);
    assert!(remove(&device));
    let reason = witness.reason().unwrap();
    assert!(reason.starts_with("Direct3D 12 gives the reason removed (0x887a0005): "), "{reason}");
}
