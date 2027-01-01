// Paints new stains into the tiles that hold them. Each group owns a block of ten texels a side of one
// tile, so no two of them write to the same texel. See stain_tiles.blood.
@group(0) @binding(0) var<storage,read_write> words:array<u32>;
@group(0) @binding(1) var<storage,read> work:array<vec4f>;
@group(0) @binding(2) var surfaces:texture_2d_array<f32>;
@group(0) @binding(3) var smooth_tile:sampler;
const ROW=130u;
const FULL=8.;
fn unit_color(x:vec3f)->vec3f{return x*x;}
@compute @workgroup_size(10,10,1)
fn paint(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) own:vec3u){
    let block=bitcast<vec4u>(work[bitcast<u32>(work[2].w)+group.x/4u])[group.x&3u];
    let number=block&255u;
    let id=vec3u(vec2u(number%13u,number/13u)*10u+own.xy,block>>8u);
    let head=bitcast<vec4u>(work[id.z*3u]);      // first word of the tile, first mark, marks, start anew
    let frame=work[id.z*3u+1u];                  // centre of the first texel, texel, unused
    let depth=work[id.z*3u+2u];                  // start and height of the cell, how far paint reaches past it, first row of blocks (in the first tile)
    let at=head.x+id.y*ROW+id.x;
    let uv=frame.xy+vec2f(id.xy)*frame.z;
    let old=select(words[at],0u,head.w!=0u);
    let root=f32(old&255u)/255.;
    var mass=FULL*root*root;
    var rough=f32(extractBits(old,8u,3u))/7.;
    var height=(f32(extractBits(old,11u,5u))+.5)/32.*depth.y;
    var color=unit_color(vec3f(f32(extractBits(old,16u,5u))/31.,f32(extractBits(old,21u,6u))/63.,f32(old>>27u)/31.));
    for(var i=0u;i<head.z;i++){
        let m=head.y+i*5u;
        let rect=work[m];
        if any(abs(uv-rect.xy)>rect.zw){continue;}
        // Where the middle of the mark's box crosses this texel
        let along=work[m+2u];
        let w=-(along.x*uv.x+along.y*uv.y+along.w)/along.z;
        let rise=w-depth.x;
        if rise<-depth.z||rise>depth.y+depth.z{continue;}
        let p=vec4f(uv,w,1.);
        let across=work[m+1u];
        let ahead=work[m+3u];
        let q=vec2f(dot(across,p),dot(ahead,p));
        if any(abs(q)>vec2f(1.)){continue;}
        let look=bitcast<vec4u>(work[m+4u]);     // colour and opacity, surface + 1 and disc, edge, roughness
        let rim=select(max(abs(q.x),abs(q.y)),length(q),(look.y&0x80000000u)!=0u);
        let paint=unpack4x8unorm(look.x);
        var a=paint.w*(1.-smoothstep(1.-max(bitcast<f32>(look.z),.001),1.,rim));
        var c=paint.xyz;
        let slot=look.y&0xffffu;
        if slot!=0u{
            let span=.5*frame.z*max(length(across.xyz),length(ahead.xyz));
            let side=f32(textureDimensions(surfaces).x);
            let s=textureSampleLevel(surfaces,smooth_tile,q*.5+.5,i32(slot)-1,max(0.,log2(max(.001,span*side))-.36));
            a*=s.w;
            c*=unit_color(s.xyz);
        }
        let more=a*(.27+.73*a);
        if more<.002{continue;}
        let level=clamp(rise,0.,depth.y);
        // Two floors over each other in one cell: the one with more paint keeps the texel.
        if mass>0.&&abs(level-height)>max(.06,depth.y*.07){
            if more<mass{continue;}
            mass=0.;
        }
        let share=more/(mass+more);
        color=mix(color,c,share);
        rough=mix(rough,bitcast<f32>(look.w),share);
        height=mix(height,level,share);
        mass+=more;
    }
    if mass<=0.{
        words[at]=0u;
        return;
    }
    let ink=sqrt(clamp(color,vec3f(0.),vec3f(1.)));
    words[at]=u32(max(1.,round(255.*sqrt(min(mass,FULL)/FULL))))
        |(u32(round(clamp(rough,0.,1.)*7.))<<8u)
        |(min(31u,u32(height/depth.y*32.))<<11u)
        |(u32(round(ink.x*31.))<<16u)|(u32(round(ink.y*63.))<<21u)|(u32(round(ink.z*31.))<<27u);
}
