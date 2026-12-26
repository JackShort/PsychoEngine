// Puts the path tracer's average into the frame, and measures its noise.
struct PathShow{size:vec4u,scale:vec4f} // width, height; one over the samples, the samples
@group(0) @binding(1) var<storage,read> pt_sums:array<vec4f>;
@group(0) @binding(2) var<uniform> pt_show:PathShow;
@fragment fn path_picture(v:Quad)->@location(0) vec4f{
    let at=min(vec2u(v.pos.xy),pt_show.size.xy-1u);
    let c=pt_sums[at.y*pt_show.size.x+at.x].rgb*pt_show.scale.x;
    return vec4f(clamp(c,vec3f(0.),vec3f(65000.)),1.);
}
@group(0) @binding(0) var pt_frame:texture_2d<f32>;
@fragment fn path_resolve(v:Quad)->@location(0) vec4f{return textureLoad(pt_frame,vec2i(v.pos.xy),0);}
// Per 16x16 block: the sums of its pixels' squared standard errors and
// brightness, and its pixels. Squares, because most pixels of a hard scene
// have not met its rare bright paths yet and alone would read too low.
@group(0) @binding(3) var<storage,read_write> pt_noise:array<vec4f>;
var<workgroup> pt_error:array<vec2f,256>;
@compute @workgroup_size(16,16)
fn path_noise(@builtin(workgroup_id) block:vec3u,@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) lane:u32){
    var error=vec2f(-1.);
    if all(gid.xy<pt_show.size.xy){
        let row=pt_sums[gid.y*pt_show.size.x+gid.x];
        let n=pt_show.scale.y;
        let mean=luma(row.rgb)/n;
        error=vec2f(max(0.,row.w/n-mean*mean)/max(n-1.,1.),mean);
    }
    pt_error[lane]=error;
    workgroupBarrier();
    if lane!=0u{return;}
    var sum=vec4f(0.);
    for(var k=0u;k<256u;k++){if pt_error[k].x>=0.{sum+=vec4f(pt_error[k],1.,0.);}}
    pt_noise[block.y*((pt_show.size.x+15u)/16u)+block.x]=sum;
}
