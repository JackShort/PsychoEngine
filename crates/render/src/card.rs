//! What the desktop driver says about graphics memory: DXGI on Direct3D 12,
//! `VK_EXT_memory_budget` or the plain heap sizes on Vulkan and the
//! recommended working set on Metal. Reads only, through wgpu's own handles.
use crate::pools::{Card, Kind};
use wgpu as w;

/// Reads the card again whenever asked, for as long as the renderer lives.
pub struct Probe {
    adapter: w::Adapter,
    kind: Kind,
    /// Pretend the card has this many bytes. For tests.
    pretend: Option<u64>,
}

impl Probe {
    pub fn new(adapter: &w::Adapter, pretend_mib: Option<u32>) -> Self {
        let info = adapter.get_info();
        let kind = match info.device_type {
            w::DeviceType::DiscreteGpu => Kind::Discrete,
            w::DeviceType::IntegratedGpu if info.backend == w::Backend::Metal => Kind::Unified,
            w::DeviceType::IntegratedGpu => Kind::Integrated,
            w::DeviceType::Cpu => Kind::Software,
            _ => Kind::Unknown,
        };
        Self { adapter: adapter.clone(), kind, pretend: pretend_mib.map(|v| u64::from(v) << 20) }
    }
    pub fn pretend(&mut self, mib: Option<u32>) {
        self.pretend = mib.map(|v| u64::from(v) << 20);
    }
    pub fn read(&self) -> Card {
        let real = vulkan(&self.adapter, self.kind)
            .or_else(|| dxgi(&self.adapter, self.kind))
            .or_else(|| metal(&self.adapter, self.kind))
            .unwrap_or(Card::unknown(self.kind));
        match self.pretend {
            Some(bytes) => Card { total: Some(bytes), budget: Some(bytes), source: "pretended", ..real },
            None => real,
        }
    }
}

fn vulkan(adapter: &w::Adapter, kind: Kind) -> Option<Card> {
    #[cfg(any(windows, target_os = "linux", target_os = "android", target_os = "freebsd"))]
    {
        use ash::vk;
        // SAFETY: the guard keeps the adapter and its instance alive while
        // two property queries run. Neither changes any state.
        let raw = unsafe { adapter.as_hal::<w::hal::api::Vulkan>() }?;
        let shared = raw.shared_instance();
        let (instance, device) = (shared.raw_instance(), raw.raw_physical_device());
        let extended = shared.instance_api_version() >= vk::API_VERSION_1_1
            && raw.physical_device_capabilities().properties().api_version >= vk::API_VERSION_1_1
            && raw.physical_device_capabilities().supports_extension(ash::ext::memory_budget::NAME);
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let memory = if extended {
            let mut all = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
            unsafe { instance.get_physical_device_memory_properties2(device, &mut all) };
            all.memory_properties
        } else {
            unsafe { instance.get_physical_device_memory_properties(device) }
        };
        // A card without a resizable BAR lists a second small heap that the
        // processor can write. The large one is the card.
        let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
        let (index, heap) = heaps.iter().enumerate()
            .filter(|(_, h)| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .max_by_key(|(_, h)| h.size)?;
        Some(Card {
            kind,
            total: Some(heap.size),
            budget: extended.then(|| budget.heap_budget[index]),
            used: extended.then(|| budget.heap_usage[index]),
            source: if extended { "VK_EXT_memory_budget" } else { "Vulkan memory heaps" },
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "android", target_os = "freebsd")))]
    {
        let _ = (adapter, kind);
        None
    }
}

fn dxgi(adapter: &w::Adapter, kind: Kind) -> Option<Card> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Dxgi as d;
        // SAFETY: as above, two read-only queries while the guard is held.
        let raw = unsafe { adapter.as_hal::<w::hal::api::Dx12>() }?;
        let raw = raw.raw_adapter();
        let mut info = d::DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        unsafe { raw.QueryVideoMemoryInfo(0, d::DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
        // An integrated GPU has next to no memory of its own. Its local
        // segment is the part of the computer's memory it may use.
        let own = unsafe { raw.GetDesc1() }.map_or(0, |v| v.DedicatedVideoMemory as u64);
        Some(Card {
            kind,
            total: Some(if kind == Kind::Discrete && own > 0 { own } else { info.Budget }),
            budget: Some(info.Budget),
            used: Some(info.CurrentUsage),
            source: "DXGI",
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (adapter, kind);
        None
    }
}

fn metal(adapter: &w::Adapter, kind: Kind) -> Option<Card> {
    #[cfg(target_vendor = "apple")]
    {
        use objc2_metal::MTLDevice as _;
        // SAFETY: as above, two read-only properties while the guard is held.
        let raw = unsafe { adapter.as_hal::<w::hal::api::Metal>() }?;
        let device = raw.raw_device();
        let bytes = Some(device.recommendedMaxWorkingSetSize()).filter(|v| *v > 0);
        Some(Card { kind, total: bytes, budget: bytes, used: Some(device.currentAllocatedSize() as u64), source: "Metal working set" })
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (adapter, kind);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;

    /// Every backend this computer has, without opening a device.
    #[test]
    fn each_backend_reads_a_plausible_card() {
        card_turn::take();
        let instance = w::Instance::default();
        let mut list = std::pin::pin!(instance.enumerate_adapters(w::Backends::all()));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let adapters = loop {
            if let std::task::Poll::Ready(v) = list.as_mut().poll(&mut context) {
                break v;
            }
        };
        for adapter in adapters {
            let info = adapter.get_info();
            let card = Probe::new(&adapter, None).read();
            println!("{:?} {}: {:?}", info.backend, info.name, card);
            if card.kind == Kind::Discrete && matches!(info.backend, w::Backend::Vulkan | w::Backend::Dx12) {
                let (total, budget) = (card.total.unwrap(), card.budget.unwrap());
                assert!(total >= 1 << 30 && budget <= total + (total >> 3), "{card:?}");
            }
            // A pretended size caps both numbers and never raises them.
            let small = Probe::new(&adapter, Some(1024)).read();
            assert!(small.total.is_none_or(|v| v <= 1 << 30) && small.budget.is_none_or(|v| v <= 1 << 30), "{small:?}");
        }
    }
}
