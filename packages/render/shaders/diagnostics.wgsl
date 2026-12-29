// Diagnostic-only entry points use the player vertex stages, maps and opacity
// tests. All targets, uniforms and counters are private to this observation.
// One instance per cluster from the actual software queue. Like
// vis_raster.wgsl::corners, the first word points either at a foundation
// index or at a packed triangle on a page with a preceding vertex table.
@group(0) @binding(27) var<storage,read> diagnostic_indices:array<u32>;
const DIAGNOSTIC_NO_CORNER:u32=0xffffffffu;
// Where the picture finds this corner, or none behind the last triangle.
fn diagnostic_cluster_corner(cluster:vec4u,corner:u32)->u32{
    let tri=corner/3u;
    if tri>=(cluster.y&1023u){return DIAGNOSTIC_NO_CORNER;}
    if (cluster.w&(1u<<25u))!=0u{return diagnostic_indices[cluster.x+corner];}
    let before=cluster.y>>10u;
    let block=diagnostic_indices[cluster.x-before-1u-((before+tri)>>8u)]<<10u;
    let word=diagnostic_indices[cluster.x+tri];
    return block|((word>>((corner%3u)*10u))&1023u);
}
fn diagnostic_cluster_vertex(cluster:vec4u,corner:u32)->Varying{
    let index=diagnostic_cluster_corner(cluster,corner);
    if index==DIAGNOSTIC_NO_CORNER{
        var empty:Varying;
        empty.pos=vec4f(-2.,0.,0.,1.);
        return empty;
    }
    return model_varying(cluster.z,index);
}
@vertex fn diagnostic_cluster(@location(6) cluster:vec4u,@builtin(vertex_index) corner:u32)->Varying{
    return diagnostic_cluster_vertex(cluster,corner);
}
@vertex fn diagnostic_cluster_line(@location(6) cluster:vec4u,@builtin(vertex_index) corner:u32)->Varying{
    let ends=array<u32,6>(0u,1u,1u,2u,2u,0u);
    return diagnostic_cluster_vertex(cluster,(corner/6u)*3u+ends[corner%6u]);
}

fn diagnostic_selected(v:Varying)->bool{
    let tag=u32(v.data.x);
    return f.mask.x==0u || (tag>=f.mask.x&&tag<=f.mask.y
        &&(f.mask.z==0u||v.props.z==9u||v.props.z==25u));
}

@fragment fn diagnostic_sight(v:Varying)->@location(0) vec4u{
    coverage_test(v);
    if !diagnostic_selected(v){discard;}
    return vec4u(u32(v.data.x),v.props.z+1u,bitcast<u32>(1./v.pos.w),bitcast<u32>(v.pos.z));
}

@fragment fn diagnostic_shaded(v:Varying)->@location(0) vec4f{
    coverage_test(v);
    if !diagnostic_selected(v){discard;}
    /*OE_BAKED_READ*/
    let shaded=shade_surface(v,v.props.z>=64u,v.props.z>=64u,v.props.z>=64u,v.props.z>=64u,true);
    if f.settings.z==16u{return vec4f(shaded.motion.xy*f.screen.xy,0.,1.);}
    return shaded.color;
}

@group(0) @binding(24) var observation_depth:texture_depth_2d;
struct DiagnosticWork{
    raster:atomic<u32>,covered:atomic<u32>,front:atomic<u32>,mapped:atomic<u32>,
}
@group(0) @binding(25) var<storage,read_write> diagnostic_work:array<DiagnosticWork>;

// Count real triangle fragments. No depth rejection is enabled on this pass.
// Compare against a separate target with identical alpha tests to record front
// fragments. These are workload counters, never an estimate of elapsed time.
@fragment fn diagnostic_cost(v:Varying)->@location(0) vec4f{
    let pixel=vec2u(v.pos.xy);
    let i=pixel.y*u32(f.screen.x)+pixel.x;
    if !diagnostic_selected(v){discard;}
    atomicAdd(&diagnostic_work[i].raster,1u);
    coverage_test(v);
    atomicAdd(&diagnostic_work[i].covered,1u);
    let front=textureLoad(observation_depth,pixel,0);
    // The fixed depth interpolator and a fragment's reported device Z can
    // differ by one last bit even for the very same triangle on Metal.
    if bitcast<u32>(v.pos.z)+2u>=bitcast<u32>(front){atomicAdd(&diagnostic_work[i].front,1u);}
    if v.props.z>=32u&&v.props.z<MODEL_LAYER_END{atomicAdd(&diagnostic_work[i].mapped,1u);}
    return vec4f(0.);
}

@fragment fn diagnostic_wire(v:Varying)->@location(0) vec4f{
    coverage_test(v);
    if !diagnostic_selected(v){discard;}
    let front=textureLoad(observation_depth,vec2u(v.pos.xy),0);
    // Lines and filled triangles can cover slightly different sample centres.
    // Use a small tolerance on the overlay only, leaving the depth pass exact.
    if f.mask.w==0u&&v.pos.z<front-max(0.000001,0.003*front){discard;}
    return vec4f(.33,.93,1.,1.);
}
