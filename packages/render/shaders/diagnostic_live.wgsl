// Real-time live-inspector diagnostic entry points. Reuses player vertex
// stages, material maps and opacity tests, adding multi-tag isolation.
struct LiveFilter{
    params:vec4u, // x=isolate (0/1), y=tagCount (0..64), z=xray (0/1), w=reserved
    tags:array<vec4u,16>,
}
@group(0) @binding(38) var<uniform> live_filter:LiveFilter;

fn live_tag_match(tag:u32)->bool{
    let n=min(live_filter.params.y,64u);
    for(var i=0u;i<n;i+=1u){
        if live_filter.tags[i>>2u][i&3u]==tag{return true;}
    }
    return false;
}
fn live_selected(v:Varying)->bool{
    if live_filter.params.x==0u{return true;}
    return live_tag_match(u32(v.data.x));
}

@fragment fn live_sight(v:Varying)->@location(0) vec4u{
    coverage_test(v);
    if !live_selected(v){discard;}
    return vec4u(u32(v.data.x),v.props.z+1u,bitcast<u32>(1./v.pos.w),bitcast<u32>(v.pos.z));
}

@fragment fn live_shaded(v:Varying)->@location(0) vec4f{
    coverage_test(v);
    if !live_selected(v){discard;}
    let shaded=shade_surface(v,v.props.z>=64u,v.props.z>=64u,v.props.z>=64u,v.props.z>=64u,true);
    if f.settings.z==16u{return vec4f(shaded.motion.xy*f.screen.xy,0.,1.);}
    return shaded.color;
}

@group(0) @binding(24) var observation_depth:texture_depth_2d;
struct DiagnosticWork{
    raster:atomic<u32>,covered:atomic<u32>,front:atomic<u32>,mapped:atomic<u32>,
}
@group(0) @binding(25) var<storage,read_write> diagnostic_work:array<DiagnosticWork>;

@fragment fn live_cost(v:Varying)->@location(0) vec4f{
    let pixel=vec2u(v.pos.xy);
    let i=pixel.y*u32(f.screen.x)+pixel.x;
    if !live_selected(v){discard;}
    atomicAdd(&diagnostic_work[i].raster,1u);
    coverage_test(v);
    atomicAdd(&diagnostic_work[i].covered,1u);
    let front=textureLoad(observation_depth,pixel,0);
    if bitcast<u32>(v.pos.z)+2u>=bitcast<u32>(front){atomicAdd(&diagnostic_work[i].front,1u);}
    if v.props.z>=32u&&v.props.z<MODEL_LAYER_END{atomicAdd(&diagnostic_work[i].mapped,1u);}
    return vec4f(0.);
}

// Keep entry point name "diagnostic_wire" so gpu::raster selects LineList topology.
@fragment fn diagnostic_wire(v:Varying)->@location(0) vec4f{
    coverage_test(v);
    if !live_selected(v){discard;}
    let front=textureLoad(observation_depth,vec2u(v.pos.xy),0);
    if live_filter.params.z==0u&&v.pos.z<front-max(0.000001,0.003*front){discard;}
    return vec4f(.33,.93,1.,1.);
}
