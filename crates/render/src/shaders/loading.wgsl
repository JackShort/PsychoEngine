// The picture of loading.rs, over the whole window. All sizes are in its pixels.
struct Look{card:vec4f,line:vec4f,filled:f32,fade:f32,white:f32,spare:f32}
@group(0) @binding(0) var<uniform> look:Look;
@group(0) @binding(1) var card:texture_2d<f32>;
@vertex fn cover(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(f32(i&1u)*4.-1.,f32(i>>1u)*4.-1.,0.,1.);
}
@fragment fn picture(@builtin(position) at:vec4f)->@location(0) vec4f{
    var c=vec3f(0.);
    let p=at.xy-look.card.xy;
    if(all(p>=vec2f(0.))&&all(p<look.card.zw)){
        let texel=textureLoad(card,vec2i(p),0);
        c=texel.rgb*texel.a;
    }
    // A thin bar with round ends, bright up to where the work is.
    let half=look.line.zw*.5;
    let q=at.xy-look.line.xy-half;
    let round=length(vec2f(max(abs(q.x)-half.x+half.y,0.),q.y));
    let inside=clamp(half.y+.5-round,0.,1.);
    let reached=clamp(look.line.x+look.line.z*look.filled-at.x+.5,0.,1.);
    c=mix(c,mix(vec3f(.16),vec3f(.88,.87,.84),reached),inside);
    c*=look.fade;
    if(look.white>0.){c=select(c/12.92,pow((c+.055)/1.055,vec3f(2.4)),c>vec3f(.04045))*look.white;}
    return vec4f(c,1.);
}
