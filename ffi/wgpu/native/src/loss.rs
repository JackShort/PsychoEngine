//! Why Direct3D 12 took the device away. wgpu says only that it is lost, but the
//! reason tells a driver that restarted from a card that was unplugged. Vulkan
//! and Metal have no such answer. The words for the codes are in raw.blood.
//!
//! A program has one Direct3D 12 device for each card, and no new one opens
//! while a lost one is held: ask, then close the context.
use w::hal::api::Dx12;
use wgpu as w;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Device5};
use windows_core::Interface;

fn raw(device: &w::Device) -> Option<ID3D12Device> {
    // SAFETY: the device is only counted here, and neither changed nor destroyed.
    unsafe { device.as_hal::<Dx12>() }.map(|d| d.raw_device().clone())
}

/// The code of the reason, 0 while there is none, or nothing where something
/// else draws.
pub fn reason(device: &w::Device) -> Option<u32> {
    // SAFETY: a plain question, allowed on a lost device from any thread.
    let answer = unsafe { raw(device)?.GetDeviceRemovedReason() };
    Some(answer.map_or_else(|e| e.code().0 as u32, |()| 0))
}

/// Take the device away with Direct3D's own call, for tests. It touches nothing
/// but the devices of this program. False where something else draws, or when the
/// card does not finish what it is at.
pub fn remove(device: &w::Device) -> bool {
    let Some(raw) = raw(device).and_then(|d| d.cast::<ID3D12Device5>().ok()) else { return false };
    // A removed device counts all its work as done, and its memory is freed then.
    // A card that still reads there would fail for real.
    let idle = w::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(5)) };
    if device.poll(idle).is_err() {
        return false;
    }
    // SAFETY: whatever uses the device afterwards gets errors, as after a loss
    // that nobody asked for.
    unsafe { raw.RemoveDevice() };
    true
}
