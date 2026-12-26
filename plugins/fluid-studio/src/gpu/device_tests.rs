use super::*;
/// Work that never ran is noticed at the next look and done again.
#[test]
fn work_that_the_system_breaks_off_is_done_again() {
    card_turn::take();
    let Ok(gpu) = Gpu::open() else { return eprintln!("skipped, no graphics card") };
    let code = "@group(0) @binding(0) var<storage,read> a:array<u32>;
@group(0) @binding(1) var<storage,read_write> b:array<u32>;
@compute @workgroup_size(4) fn main(@builtin(global_invocation_id) id:vec3u){b[id.x]=a[id.x];}";
    let kernel = gpu.kernel("copy", code, "main", "rw");
    let (from, to) = (gpu.filled("from", &[7u32; 4]), gpu.buffer("to", 16));
    let mut tries = 0;
    let mut copy = |broken: u32| {
        gpu.whole(|| {
            tries += 1;
            for n in 0..3 {
                let mut w = gpu.work();
                w.run(&kernel, &[&from, &to], [1, 1, 1]);
                // The one in the middle gets lost, and the system says so.
                if tries > broken || n != 1 {
                    w.go();
                } else {
                    gpu.pretend.fetch_add(1, Relaxed);
                }
            }
            gpu.fetch(&[(&to, 16)])
        })
        .map(|out| (out, std::mem::take(&mut tries)))
    };
    let seven = 7u32.to_le_bytes().repeat(4);
    assert_eq!(copy(0), Ok((vec![seven.clone()], 1)));
    assert_eq!(copy(2), Ok((vec![seven.clone()], 3)));
    assert!(copy(99).is_err_and(|e| e.contains("other programs")));
    // One loss is told once.
    assert_eq!(gpu.fetch(&[(&to, 16)]), Ok(vec![seven]));
}
