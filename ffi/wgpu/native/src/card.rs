//! What the driver says about the memory of the card: DXGI on Direct3D 12, and
//! `VK_EXT_memory_budget` or the plain heap sizes on Vulkan. Reads only, through
//! wgpu's own handles. Metal is asked from Venom: see metal_vram.blood.
use crate::CardMemory;
use wgpu as w;

/// `kind` is one of `CARD_*` in raw.blood.
pub fn read(adapter: &w::Adapter, kind: u32) -> Option<CardMemory> {
    let card = vulkan(adapter);
    #[cfg(windows)]
    let card = card.or_else(|| dxgi(adapter, kind));
    card.map(|card| CardMemory { kind, ..card })
}

/// Everything that is known, with the source as in `MEM_SRC_*`.
fn card(total: u64, budget: Option<u64>, used: Option<u64>, source: u32) -> CardMemory {
    CardMemory {
        total_bytes: total,
        budget_bytes: budget.unwrap_or(0),
        used_bytes: used.unwrap_or(0),
        source,
        has_total: 1,
        has_budget: budget.is_some().into(),
        has_used: used.is_some().into(),
        ..Default::default()
    }
}

fn vulkan(adapter: &w::Adapter) -> Option<CardMemory> {
    use ash::vk;
    // SAFETY: the guard keeps the adapter and its instance alive while two
    // property queries run. Neither changes any state.
    let raw = unsafe { adapter.as_hal::<w::hal::api::Vulkan>() }?;
    let shared = raw.shared_instance();
    let (instance, device) = (shared.raw_instance(), raw.raw_physical_device());
    let extended = shared.instance_api_version() >= vk::API_VERSION_1_1
        && raw.physical_device_capabilities().properties().api_version >= vk::API_VERSION_1_1
        && raw.physical_device_capabilities().supports_extension(ash::ext::memory_budget::NAME);
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let memory = if extended {
        let mut all = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        // SAFETY: as above.
        unsafe { instance.get_physical_device_memory_properties2(device, &mut all) };
        all.memory_properties
    } else {
        // SAFETY: as above.
        unsafe { instance.get_physical_device_memory_properties(device) }
    };
    // A card without a resizable BAR lists a second small heap that the processor
    // can write. The large one is the card.
    let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
    let (index, heap) = heaps.iter().enumerate().filter(|(_, h)| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)).max_by_key(|(_, h)| h.size)?;
    Some(card(heap.size, extended.then(|| budget.heap_budget[index]), extended.then(|| budget.heap_usage[index]), if extended { 1 } else { 2 }))
}

#[cfg(windows)]
fn dxgi(adapter: &w::Adapter, kind: u32) -> Option<CardMemory> {
    use windows::Win32::Graphics::Dxgi as d;
    // SAFETY: as above, two questions while the guard is held.
    let raw = unsafe { adapter.as_hal::<w::hal::api::Dx12>() }?;
    let raw = raw.raw_adapter();
    let mut info = d::DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: as above.
    unsafe { raw.QueryVideoMemoryInfo(0, d::DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
    // An integrated card has next to no memory of its own. Its local segment is
    // the part of the computer's memory that it may use.
    // SAFETY: as above.
    let own = unsafe { raw.GetDesc1() }.map_or(0, |v| v.DedicatedVideoMemory as u64);
    Some(card(if kind == 1 && own > 0 { own } else { info.Budget }, Some(info.Budget), Some(info.CurrentUsage), 3))
}
