// Takes the noise out of one path-traced picture. Non-local means on the two
// halves of the samples: how alike two places are is judged in one half and
// used to average the other, so noise cannot vouch for itself (Rousselle,
// Knaus and Zwicker 2012). Light is averaged apart from the surface colour,
// and only between places that face the same way at a fitting distance.
// It sees this picture alone, never the one before it.
struct PathClean{size:vec4u,count:vec4f} // width, height, first row, rows; samples in the first half, second half, both
@group(0) @binding(0) var<uniform> pc:PathClean;
// The kernel's rows: sums, then the second half's sums, then guides.
@group(0) @binding(1) var<storage,read> pc_sums:array<vec4f>;
// Per pixel: light in each half over the surface colour; the error of a half
// (its variance) and the guides' distance in w.
@group(0) @binding(2) var<storage,read_write> pc_work:array<vec4f>;
@group(0) @binding(3) var<storage,read_write> pc_out:array<vec4f>;
const PC_REACH:i32=7;
const PC_PATCH:i32=2;
const PC_STRICT:f32=.5;

fn pc_luma(c:vec3f)->f32{return dot(c,vec3f(.2126,.7152,.0722));}
fn pc_index(at:vec2i)->u32{
    let q=vec2u(clamp(at,vec2i(0),vec2i(pc.size.xy)-1));
    return q.y*pc.size.x+q.x;
}
struct PathGuide{albedo:vec3f,n:vec3f,far:f32,air:f32} // light from the air before the surface
fn pc_guide(i:u32)->PathGuide{
    let g=bitcast<vec4u>(pc_sums[i+2u*pc.size.x*pc.size.y]);
    let a=unpack2x16float(g.x);let b=unpack2x16float(g.y);
    let c=unpack2x16float(g.w);
    return PathGuide(max(vec3f(a,b.x),vec3f(.02)),vec3f(unpack2x16float(g.z),c.x),b.y,c.y);
}
// How much of the light around here comes from smoke or fire. That share does
// not lie on the surface behind, so its colour is left out of it. Taken over
// some pixels, or its own noise would come back into the picture.
fn pc_air(at:vec2i)->f32{
    var air=0.;var all=0.;
    for(var y=-3;y<=3;y++){for(var x=-3;x<=3;x++){
        let j=pc_index(at+vec2i(x,y));
        air+=pc_guide(j).air;all+=pc_luma(pc_sums[j].rgb)/pc.count.z;
    }}
    return clamp(air/max(all,1e-12),0.,1.);
}
@compute @workgroup_size(8,8)
fn clean_ready(@builtin(global_invocation_id) gid:vec3u){
    let at=vec2i(i32(gid.x),i32(gid.y+pc.size.z));
    if any(vec2u(at)>=pc.size.xy)||gid.y>=pc.size.w{return;}
    let i=pc_index(at);
    let pixels=pc.size.x*pc.size.y;let n=pc.count.z;
    // The spread of the samples puts the error in the right pixels, and the
    // two halves say how large it is: well spread samples err less.
    let air=pc_air(at);
    var near=0.;var spread=0.;var apart=0.;var mean=vec3f(0.);
    for(var y=-3;y<=3;y++){for(var x=-3;x<=3;x++){
        let j=pc_index(at+vec2i(x,y));
        let row=pc_sums[j];let half=pc_sums[j+pixels].rgb;
        let albedo=mix(pc_guide(j).albedo,vec3f(1.),air);
        let l=pc_luma(row.rgb/n);
        let v=max(0.,row.w/n-l*l)/max(n-1.,1.);
        let k=1./max(pc_luma(albedo),1e-3);
        let d=pc_luma((row.rgb-half)/pc.count.x-half/pc.count.y);
        spread+=v*k*k;apart+=.25*d*d*k*k;
        mean+=row.rgb/(n*albedo);
        if max(abs(x),abs(y))<=1{near+=v*k*k/9.;}
    }}
    let l=max(pc_luma(mean),1e-12);
    let tint=dot(mean,mean)/(3.*l*l);
    let error=2.*near*clamp(apart/max(spread,1e-20),.02,1.5)*tint;
    let g=pc_guide(i);let half=pc_sums[i+pixels].rgb;
    let albedo=mix(g.albedo,vec3f(1.),air);
    pc_work[2u*i]=vec4f((pc_sums[i].rgb-half)/(pc.count.x*albedo),error);
    pc_work[2u*i+1u]=vec4f(half/(pc.count.y*albedo),g.far);
}
@compute @workgroup_size(8,8)
fn clean_picture(@builtin(global_invocation_id) gid:vec3u){
    let at=vec2i(i32(gid.x),i32(gid.y+pc.size.z));
    if any(vec2u(at)>=pc.size.xy)||gid.y>=pc.size.w{return;}
    let i=pc_index(at);let own=pc_guide(i);
    // The gentler side's slope, so that an edge does not count as a slope.
    let far=vec2f(pc_work[2u*pc_index(at+vec2i(1,0))+1u].w,pc_work[2u*pc_index(at+vec2i(0,1))+1u].w)-own.far;
    let back=own.far-vec2f(pc_work[2u*pc_index(at-vec2i(1,0))+1u].w,pc_work[2u*pc_index(at-vec2i(0,1))+1u].w);
    let slope=select(back,far,abs(far)<abs(back));
    var a=vec4f(0.);var b=vec4f(0.);
    for(var y=-PC_REACH;y<=PC_REACH;y++){for(var x=-PC_REACH;x<=PC_REACH;x++){
        let step=vec2i(x,y);let to=at+step;
        if any(to<vec2i(0))||any(to>=vec2i(pc.size.xy)){continue;}
        let j=pc_index(to);let other=pc_guide(j);
        let turn=own.n-other.n;
        let off=(other.far-own.far-dot(slope,vec2f(step)))/(.02+.5*length(slope*vec2f(step)));
        let fits=exp(-dot(turn,turn)*12.-off*off);
        if fits<.002{continue;}
        var da=0.;var db=0.;
        for(var v=-PC_PATCH;v<=PC_PATCH;v++){for(var u=-PC_PATCH;u<=PC_PATCH;u++){
            let p=2u*pc_index(at+vec2i(u,v));let q=2u*pc_index(to+vec2i(u,v));
            let pa=pc_work[p];let qa=pc_work[q];
            let ea=pa.rgb-qa.rgb;let eb=pc_work[p+1u].rgb-pc_work[q+1u].rgb;
            let expected=pa.w+min(pa.w,qa.w);
            let scale=1./(1e-12+PC_STRICT*PC_STRICT*(pa.w+qa.w));
            da+=(dot(ea,ea)/3.-expected)*scale;
            db+=(dot(eb,eb)/3.-expected)*scale;
        }}
        let share=1./f32((2*PC_PATCH+1)*(2*PC_PATCH+1));
        a+=vec4f(pc_work[2u*j].rgb,1.)*(fits*exp(-max(0.,db*share)));
        b+=vec4f(pc_work[2u*j+1u].rgb,1.)*(fits*exp(-max(0.,da*share)));
    }}
    let light=(a.rgb/a.w*pc.count.x+b.rgb/b.w*pc.count.y)/pc.count.z;
    pc_out[i]=vec4f(light*mix(own.albedo,vec3f(1.),pc_air(at)),1.);
}
