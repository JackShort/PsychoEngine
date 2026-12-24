// Copies ranges of a model index buffer into one list of plain indices.
// Packed triangles unfold as `pack_cut` in refinement.wgsl does it.
struct Job {
    first: u32, // index in the source, or within its page for packed triangles
    count: u32,
    to: u32,
    page: u32, // one more than where the page's triangles start, or 0
}
@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read> jobs: array<Job>;
@group(0) @binding(2) var<storage, read_write> list: array<u32>;
@compute @workgroup_size(64)
fn unfold(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = group.x + group.y * 65535u;
    if n >= arrayLength(&jobs) { return; }
    let job = jobs[n];
    for (var k = lane; k < job.count; k += 64u) {
        let i = job.first + k;
        if job.page == 0u {
            list[job.to + k] = source[i];
            continue;
        }
        let corner = (source[job.page - 1u + i / 3u] >> (i % 3u * 10u)) & 1023u;
        list[job.to + k] = (source[job.page - 2u - i / 768u] << 10u) | corner;
    }
}
