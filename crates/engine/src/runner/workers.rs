//! How many runs a sweep or playtest keeps in memory at once.
use std::thread;

/// The main thread's stack size, so a script that fits there also fits in a
/// worker, a daemon request and a background job. The default of a spawned
/// thread is 2 MiB, too small for a simulation without optimization.
pub(crate) const STACK: usize = 8 << 20;
/// Upper end of an explicit `workers`.
pub(super) const MAX: usize = 1024;
/// Assumed free when the system does not say.
const UNKNOWN: u64 = 2 << 30;

/// Worker threads for `jobs` runs of about `bytes` each. An explicit count is
/// kept. Otherwise it is one per core, as far as the memory free right now
/// allows.
pub(super) fn count(explicit: Option<usize>, jobs: usize, bytes: usize) -> usize {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    choose(explicit, jobs, bytes, cores, explicit.map_or_else(free, |_| None))
}

fn choose(explicit: Option<usize>, jobs: usize, bytes: usize, cores: usize, free: Option<u64>) -> usize {
    let target = explicit.unwrap_or_else(|| {
        // Leave a quarter for the base run and for everything else on the
        // computer. The size of a run is only an estimate.
        let usable = free.unwrap_or(UNKNOWN) / 4 * 3;
        let fit = usable / bytes.max(1) as u64;
        cores.min(usize::try_from(fit).unwrap_or(usize::MAX))
    });
    target.min(MAX).min(jobs).max(1)
}

/// Bytes that new allocations can use without pushing other programs out.
#[cfg(windows)]
fn free() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is live for the call and states its own size.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return None;
    }
    // Windows refuses an allocation past the commit limit, even with free RAM.
    Some(status.ullAvailPhys.min(status.ullAvailPageFile))
}
#[cfg(target_os = "linux")]
fn free() -> Option<u64> {
    meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}
#[cfg(target_os = "macos")]
fn free() -> Option<u64> {
    let out = std::process::Command::new("/usr/bin/vm_stat").output().ok()?;
    out.status.success().then_some(())?;
    vm_stat(std::str::from_utf8(&out.stdout).ok()?)
}
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn free() -> Option<u64> {
    None
}

/// `MemAvailable` counts the file cache that Linux gives back on demand.
#[cfg(any(test, target_os = "linux"))]
fn meminfo(text: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
}

/// Free, speculative and inactive pages, as macOS itself reuses them.
#[cfg(any(test, target_os = "macos"))]
fn vm_stat(text: &str) -> Option<u64> {
    let page: u64 = text.split_once("page size of ")?.1.split_whitespace().next()?.parse().ok()?;
    let pages = |name: &str| -> Option<u64> {
        let line = text.lines().find_map(|l| l.strip_prefix(name))?;
        line.trim().trim_end_matches('.').parse().ok()
    };
    let total = pages("Pages free:")? + pages("Pages inactive:")? + pages("Pages speculative:").unwrap_or(0);
    total.checked_mul(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1 << 30;

    #[test]
    fn free_memory_bounds_the_default_count() {
        let pick = |free, bytes: u64| choose(None, 100, bytes as usize, 16, Some(free));
        // Small runs use every core.
        assert_eq!(pick(8 * GIB, GIB / 100), 16);
        // Three quarters of what is free, in whole runs.
        assert_eq!(pick(8 * GIB, GIB), 6);
        assert_eq!(pick(16 * GIB, GIB), 12);
        assert_eq!(pick(64 * GIB, GIB), 16);
        // One worker always runs, also when nothing seems to fit.
        assert_eq!(pick(GIB / 2, GIB), 1);
        assert_eq!(pick(0, GIB), 1);
        assert_eq!(pick(8 * GIB, 0), 16);
        // Never more than there are runs.
        assert_eq!(choose(None, 3, 1, 16, Some(8 * GIB)), 3);
        // An unknown amount is taken as 2 GiB.
        assert_eq!(choose(None, 100, GIB as usize / 2, 16, None), 3);
    }

    #[test]
    fn an_explicit_count_ignores_memory_and_cores() {
        assert_eq!(choose(Some(12), 100, GIB as usize, 4, Some(GIB)), 12);
        assert_eq!(choose(Some(12), 5, GIB as usize, 4, Some(GIB)), 5);
        assert_eq!(count(Some(7), 100, usize::MAX), 7);
    }

    #[test]
    fn system_reports_are_read() {
        let linux = "MemTotal:       32594848 kB\nMemFree:          812340 kB\nMemAvailable:   20971520 kB\nBuffers: 1 kB\n";
        assert_eq!(meminfo(linux), Some(20 * GIB));
        assert_eq!(meminfo("MemTotal: 5 kB\n"), None);
        let mac = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               65536.\nPages active:                            900000.\nPages inactive:                          131072.\nPages speculative:                        65536.\n";
        assert_eq!(vm_stat(mac), Some(4 * GIB));
        assert_eq!(vm_stat("nothing"), None);
        // This computer answers too, with something plausible.
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        assert!((1 << 20..1 << 50).contains(&free().unwrap()));
    }
}
