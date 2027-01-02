// The light that a bake left on a still part. Linked into the surface programs
// of a world that has any (baked.rs), and into no other.
// First vertex, vertices and layers, then where each vertex lies.
@group(0) @binding(61) var<storage,read> baked_uv:array<u32>;
@group(0) @binding(62) var baked_atlas:texture_2d_array<f32>;
// The light towards the side it comes from, and for each colour along x, y
// and z how far it leans there.
struct BakedLight{most:vec3f,x:vec3f,y:vec3f,z:vec3f,lean:vec3f}
var<private> baked_light:BakedLight;
var<private> baked_here:bool;
fn baked_vertex(o:ptr<function,Varying>,inst:u32,index:u32){
    let custom=model_instances[inst].custom_mat;
    // Materials that move vertices and pieces that are moved before all passes keep another number here.
    if custom.w==0u||(custom.z&16u)!=0u||row_moved(model_instances[inst]){return;}
    let at=index-baked_uv[0];
    if at>=baked_uv[1]{return;}
    let c=baked_uv[4u+at];
    if c==0xffffffffu{return;}
    let uv=vec2f(vec2u(custom.w,custom.w>>14u)&vec2u(16383u))+vec2f(vec2u(c&65535u,c>>16u))/16.;
    (*o).blend_light=vec3f((*o).blend_light.x,uv);
    (*o).custom_mat.w=(((custom.w>>28u)-1u)*baked_uv[2])|(baked_uv[2]<<16u);
}
fn baked_read(v:Varying){
    // The back of a thin wall has other light than its front.
    if v.blend_light.yz.x<.25||dot(normalize(v.n+vec3f(1e-15)),normalize(f.eye.xyz-v.p))<-.2{return;}
    let at=v.blend_light.yz/vec2f(textureDimensions(baked_atlas));
    let layer=i32(v.custom_mat.w&65535u);
    baked_here=true;
    baked_light.most=textureSampleLevel(baked_atlas,tile_sampler,at,layer,0.).rgb;
    let one=textureSampleLevel(baked_atlas,tile_sampler,at,layer+1,0.).rgb*2.-1.;
    if (v.custom_mat.w>>16u)==2u{
        baked_light.x=one.xxx;baked_light.y=one.yyy;baked_light.z=one.zzz;
    }else{
        baked_light.x=one;
        baked_light.y=textureSampleLevel(baked_atlas,tile_sampler,at,layer+2,0.).rgb*2.-1.;
        baked_light.z=textureSampleLevel(baked_atlas,tile_sampler,at,layer+3,0.).rgb*2.-1.;
    }
    baked_light.lean=sqrt(baked_light.x*baked_light.x+baked_light.y*baked_light.y+baked_light.z*baked_light.z);
}
fn baked_towards(n:vec3f)->vec3f{
    let l=baked_light;
    return max(vec3f(0.),l.most*(1.-l.lean+l.x*n.x+l.y*n.y+l.z*n.z));
}

// Probes that the bake left through the air, as those of light.wgsl. What has
// no light of its own reads them, and past their box the live ones. The first
// record says where they stand, and with a count of 0 that they do not hold.
@group(0) @binding(63) var<storage,read> baked_probes:array<Probe>;
fn baked_air(p:vec3f,n:vec3f,r:vec3f)->LightPair{
    let none=LightPair(vec3f(0.),vec3f(0.),0.);
    let head=baked_probes[0];
    if head.pos.w==0u{return none;}
    let size=bitcast<vec3f>(head.sh1.xyz);
    let biased=p+n*min(.179,.118*size.x);
    let at=(biased-bitcast<vec3f>(head.pos.xyz))/size;
    let most=vec3f(head.sh0.xyz-vec3u(1u));
    let past=max(-at,at-most);
    let share=sat(1.-2.*max(past.x,max(past.y,past.z)));
    if share<=0.{return none;}
    let inner=clamp(at,vec3f(0.),most-.001);
    let low=vec3u(inner);
    let w=fract(inner);
    var along_n=vec4f(0.);
    var along_r=vec3f(0.);
    for(var j=0u;j<8u;j++){
        let k=(vec3u(j)&vec3u(1u,2u,4u))!=vec3u(0u);
        let t=select(1.-w,w,k);
        let cell=low+select(vec3u(0u),vec3u(1u),k);
        let probe=baked_probes[1u+cell.x+head.sh0.x*(cell.z+head.sh0.z*cell.y)];
        let weight=tap_weight(biased,n,probe,t.x*t.y*t.z);
        along_n+=vec4f(baked_dir(probe,n)*weight,weight);
        along_r+=baked_dir(probe,r)*weight;
    }
    let inv=1./max(.0001,along_n.w);
    // Where none of them sees the point, the live ones answer.
    return LightPair(along_n.xyz*inv,along_r*inv,share*sat(along_n.w*1000.));
}

// The pictures that the bake took from reflection volumes stand in the place
// of the live ones, which have one level. Match path_tracer/bake/mirror.rs.
fn baked_mirror(index:u32,ray:vec3f,r:f32)->vec4f{
    let lod=min(r/.7,1.)*f32(textureNumLevels(local_radiance)-1u);
    return vec4f(textureSampleLevel(local_radiance,sky_sampler,ray,i32(index),lod).rgb,1.);
}
