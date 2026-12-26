//! A program that one context compiled for Direct3D 12 comes from the disk for the
//! next one. wgpu has to go through the cache for that. If it stopped, everything
//! would still draw, only slowly. The same program with shared memory that is not
//! cleared is another shader, and must not come back for the first.
#![cfg(windows)]
mod card;

use pe_wgpu::*;
use std::path::Path;
use windows::Win32::System::LibraryLoader::LoadLibraryW;

/// Hits, misses and shaders without a signature, over all contexts, and the files.
fn count(folder: &Path) -> [u64; 4] {
    let mut all = [0u64; 5];
    // SAFETY: the statistics are five numbers of 64 bits.
    unsafe { pe_wgpu_dxil_global_stats(all.as_mut_ptr().cast()) };
    [all[0], all[1], all[2], std::fs::read_dir(folder).into_iter().flatten().count() as u64]
}

#[test]
fn the_second_context_finds_what_the_first_one_compiled() {
    // SAFETY: loading the compiler runs only its own start.
    if unsafe { LoadLibraryW(windows_core::w!("dxcompiler.dll")) }.is_err() {
        println!("skipped: dxcompiler.dll is not on the search path");
        return;
    }
    if std::env::var_os("WGPU_DX12_COMPILER").is_some() {
        println!("skipped: WGPU_DX12_COMPILER chooses the compiler");
        return;
    }
    let folder = std::env::temp_dir().join(format!("psychoengine-dxil-contexts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let code = "@group(0) @binding(0) var<storage,read_write> x:array<u32>;var<workgroup> y:array<u32,4>;@compute @workgroup_size(1) fn main(){x[0]=y[1]+7u;}main";
    let text = code.len() as u32 - 4;
    let mut counted = vec![];
    for _ in 0..2 {
        let context = card::open(4, false, &folder);
        if context == 0 {
            println!("skipped: no card for Direct3D 12");
            return;
        }
        assert_eq!(pe_wgpu_dxil_is_available(), 1, "the compiler is here, so this program does not export DxcCreateInstance");
        // Shared memory is cleared before the program, or keeps what was in it.
        for how in [0, 2] {
            // A shader, and a compute pipeline of it that finds its layout itself.
            let words = [6 << 16 | 5, 1, 0, text, 0, 0, 7 << 16 | 10, 2, 0, 1, text, 4, how];
            // wgpu has compiled shaders of its own by now.
            let before = count(&folder);
            let mut report = [0u32; 16];
            // SAFETY: the pointers and lengths are of these arrays, and a report is 16 words.
            let done = unsafe { pe_wgpu_execute_stream(context, words.as_ptr(), words.len(), code.as_ptr(), code.len(), report.as_mut_ptr().cast()) };
            assert_eq!((done, report[5], report[14]), (0, 1, 0));
            let after = count(&folder);
            counted.push([0, 1, 2, 3].map(|i| after[i] - before[i]));
        }
        pe_wgpu_context_destroy(context);
    }
    std::fs::remove_dir_all(&folder).unwrap();
    println!("hits, misses, unsigned, files: {counted:?}");
    if counted[0][2] > 0 {
        println!("skipped: without dxil.dll nothing is signed, and nothing is kept");
        return;
    }
    let (compiled, read) = ([0, 1, 0, 1], [1, 0, 0, 0]);
    assert_eq!(counted, [compiled, compiled, read, read], "the first context compiles both, the second one reads them");
}
