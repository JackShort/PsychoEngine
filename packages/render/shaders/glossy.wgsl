// Reflections of glossy surfaces, one ray per two by two pixels. A ray
// marches through the opaque scene on screen first, and through the traced
// scene where the screen has no answer. A filter then lets neighbours share
// their hits, each weighed by the lobe of the pixel that takes it, and a
// last pass puts the result in place of the sky and probe reflection that
// the forward pass wrote. Smooth surfaces keep a ray per pixel there.
@group(1) @binding(0) var scene_depth:texture_depth_2d;
@group(1) @binding(1) var scene_color:texture_2d<f32>;
/*NOTES*/
@group(1) @binding(3) var hits_out:texture_storage_2d<rgba16float,write>;
@group(1) @binding(4) var rays_out:texture_storage_2d<rgba16float,write>;
@group(1) @binding(5) var hits:texture_2d<f32>;
@group(1) @binding(6) var rays:texture_2d<f32>;
@group(1) @binding(8) var velocity:texture_2d<f32>;
@group(1) @binding(9) var earlier:texture_2d<f32>;
@group(1) @binding(10) var smooth_filter:sampler;
// GI-1.0 World-Space Spatial-Hash Radiance Cache for off-screen glossy multi-bounce
// (5/8 storage buffers in glossy_trace, 0 in glossy_filter/settle/apply, 100% portable).
const GRC_WAYS:u32=16u;
const GRC_MAX_LOD:u32=10u;
const GRC_FIXED_SCALE:f32=1024.;
const GRC_MAX_RAD:f32=64.;
const GRC_MAX_SAMPLES:u32=32768u;
struct GlossyRcCell{
    key_lo:atomic<u32>,
    key_hi:atomic<u32>,
    accum_r:atomic<u32>,
    accum_g:atomic<u32>,
    accum_b:atomic<u32>,
    accum_n:atomic<u32>,
    rad_rg:u32,
    rad_bh:u32,
    last_frame:atomic<u32>,
    cell_info:atomic<u32>,
}
struct GlossyRcBuf{
    table_mask:u32,
    min_cell_bits:u32,
    lod_scale_bits:u32,
    ema_alpha_bits:u32,
    frame:u32,
    evict_frames:u32,
    flags:u32,
    stat_active:atomic<u32>,
    stat_evicted:atomic<u32>,
    stat_hits:atomic<u32>,
    stat_misses:atomic<u32>,
    stat_inserts:atomic<u32>,
    cells:array<GlossyRcCell>,
}
@group(1) @binding(11) var<storage,read_write> glossy_rc:GlossyRcBuf;
struct GlossyRcKey{bucket_hash:u32,key_lo:u32,key_hi:u32,normal_id:u32,lod:u32}
struct GlossyRcQuery{rgb:vec3f,history:f32,valid:bool}
fn grc_mix32(v_in:u32)->u32{
    var x=v_in;
    x=x^(x>>16u);
    x=x*0x7feb352du;
    x=x^(x>>15u);
    x=x*0x846ca68bu;
    x=x^(x>>16u);
    return x;
}
fn grc_quantize_normal(n_in:vec3f)->u32{
    let len2=dot(n_in,n_in);
    if len2<1e-12{return 49u;}
    let n=n_in*inverseSqrt(len2);
    if n.z<-.96{return 49u;}
    let inv_l1=1./max(abs(n.x)+abs(n.y)+abs(n.z),1e-12);
    var p=n.xy*inv_l1;
    if n.z<0.{
        let sx=select(-1.,1.,p.x>=0.);
        let sy=select(-1.,1.,p.y>=0.);
        p=vec2f((1.-abs(p.y))*sx,(1.-abs(p.x))*sy);
    }
    let q=clamp(vec2i(round(p*3.))+vec2i(3,3),vec2i(0,0),vec2i(6,6));
    return u32((q.y*7)+q.x);
}
fn grc_make_key(p:vec3f,n:vec3f,cam:vec3f,min_cell:f32,lod_scale:f32)->GlossyRcKey{
    let dist_cam=length(p-cam);
    let safe_min=max(min_cell,1e-4);
    let raw=max(safe_min,dist_cam*max(lod_scale,0.));
    let lod=min(u32(max(0.,ceil(log2(max(1.,raw/safe_min))))),GRC_MAX_LOD);
    let sz=safe_min*exp2(f32(lod));
    let c=vec3i(floor(p/sz));
    let nid=grc_quantize_normal(n);
    let ux=bitcast<u32>(c.x);
    let uy=bitcast<u32>(c.y);
    let uz=bitcast<u32>(c.z);
    let nl=(nid&63u)|((lod&15u)<<6u);
    let s0=grc_mix32(ux^0x9e3779b9u);
    let s1=grc_mix32(uy^0x85ebca6bu);
    let s2=grc_mix32(uz^0xc2b2ae35u);
    let s3=grc_mix32(nl^0x27d4eb2fu);
    let b_hash=grc_mix32(((s0*0x9e3779b1u)^(s1*0x85ebca77u))^((s2*0xc2b2ae3du)^s3));
    let raw_lo=grc_mix32(((ux*0x27d4eb2du)^(uy*0x165667b1u))^((uz*0x9e3779b9u)^(s3*0x85ebca6bu)));
    let key_lo=select(raw_lo,0xa5a55a5au,raw_lo==0u);
    let raw_hi=grc_mix32((((uz*0x85ebca6bu)^(ux*0xc2b2ae35u))^((uy*0x27d4eb2fu)^(nl*0x165667b1u)))^0x517cc1b7u);
    let key_hi=select(raw_hi,0x5a5aa5a5u,raw_hi==0u);
    return GlossyRcKey(b_hash,key_lo,key_hi,nid,lod);
}
fn grc_query(p:vec3f,n:vec3f,cam:vec3f)->GlossyRcQuery{
    if ((glossy_rc.flags&1u)==0u)||(glossy_rc.table_mask==0u){return GlossyRcQuery(vec3f(0.),0.,false);}
    let key=grc_make_key(p,n,cam,bitcast<f32>(glossy_rc.min_cell_bits),bitcast<f32>(glossy_rc.lod_scale_bits));
    let base=(key.bucket_hash&glossy_rc.table_mask)*GRC_WAYS;
    let frame_now=max(glossy_rc.frame,f.counts.w+1u);
    for(var w:u32=0u;w<GRC_WAYS;w=w+1u){
        let slot=base+w;
        if atomicLoad(&glossy_rc.cells[slot].key_lo)==key.key_lo{
            if atomicLoad(&glossy_rc.cells[slot].key_hi)==key.key_hi{
                atomicMax(&glossy_rc.cells[slot].last_frame,frame_now);
                let rg=unpack2x16float(glossy_rc.cells[slot].rad_rg);
                let bh=unpack2x16float(glossy_rc.cells[slot].rad_bh);
                if bh.y>0.{return GlossyRcQuery(max(vec3f(rg.x,rg.y,bh.x),vec3f(0.)),bh.y,true);}
                let an=atomicLoad(&glossy_rc.cells[slot].accum_n);
                if an>0u{
                    let inv=1./(f32(an)*GRC_FIXED_SCALE);
                    let fresh=vec3f(f32(atomicLoad(&glossy_rc.cells[slot].accum_r)),f32(atomicLoad(&glossy_rc.cells[slot].accum_g)),f32(atomicLoad(&glossy_rc.cells[slot].accum_b)))*inv;
                    return GlossyRcQuery(clamp(fresh,vec3f(0.),vec3f(GRC_MAX_RAD)),.5,true);
                }
            }
        }
    }
    return GlossyRcQuery(vec3f(0.),0.,false);
}
fn grc_accum_slot(slot:u32,rad_clean:vec3f,frame_now:u32){
    if atomicLoad(&glossy_rc.cells[slot].accum_n)<GRC_MAX_SAMPLES{
        atomicAdd(&glossy_rc.cells[slot].accum_r,u32(round(rad_clean.x*GRC_FIXED_SCALE)));
        atomicAdd(&glossy_rc.cells[slot].accum_g,u32(round(rad_clean.y*GRC_FIXED_SCALE)));
        atomicAdd(&glossy_rc.cells[slot].accum_b,u32(round(rad_clean.z*GRC_FIXED_SCALE)));
        atomicAdd(&glossy_rc.cells[slot].accum_n,1u);
    }
    atomicMax(&glossy_rc.cells[slot].last_frame,frame_now);
}
fn grc_accumulate(p:vec3f,n:vec3f,cam:vec3f,rad:vec3f){
    if ((glossy_rc.flags&1u)==0u)||(glossy_rc.table_mask==0u){return;}
    let sr=select(0.,clamp(rad.x,0.,GRC_MAX_RAD),(rad.x>=0.)&&(rad.x<=1e6));
    let sg=select(0.,clamp(rad.y,0.,GRC_MAX_RAD),(rad.y>=0.)&&(rad.y<=1e6));
    let sb=select(0.,clamp(rad.z,0.,GRC_MAX_RAD),(rad.z>=0.)&&(rad.z<=1e6));
    let clean=vec3f(sr,sg,sb);
    let key=grc_make_key(p,n,cam,bitcast<f32>(glossy_rc.min_cell_bits),bitcast<f32>(glossy_rc.lod_scale_bits));
    let base=(key.bucket_hash&glossy_rc.table_mask)*GRC_WAYS;
    let frame_now=max(glossy_rc.frame,f.counts.w+1u);
    var first_empty:u32=GRC_WAYS;
    for(var w:u32=0u;w<GRC_WAYS;w=w+1u){
        let slot=base+w;
        let lo=atomicLoad(&glossy_rc.cells[slot].key_lo);
        if lo==key.key_lo{
            let hi=atomicLoad(&glossy_rc.cells[slot].key_hi);
            if hi==key.key_hi{grc_accum_slot(slot,clean,frame_now);return;}
            if hi==0u{
                let ch=atomicCompareExchangeWeak(&glossy_rc.cells[slot].key_hi,0u,key.key_hi);
                if ch.exchanged||(ch.old_value==key.key_hi){grc_accum_slot(slot,clean,frame_now);return;}
            }
        }else if (lo==0u)&&(first_empty==GRC_WAYS){
            first_empty=w;
        }
    }
    for(var w:u32=first_empty;w<GRC_WAYS;w=w+1u){
        let slot=base+w;
        let claim=atomicCompareExchangeWeak(&glossy_rc.cells[slot].key_lo,0u,key.key_lo);
        if claim.exchanged{
            atomicStore(&glossy_rc.cells[slot].key_hi,key.key_hi);
            atomicStore(&glossy_rc.cells[slot].cell_info,(key.lod&15u)|((key.normal_id&63u)<<4u));
            grc_accum_slot(slot,clean,frame_now);
            return;
        }
        if claim.old_value==key.key_lo{
            let ch=atomicCompareExchangeWeak(&glossy_rc.cells[slot].key_hi,0u,key.key_hi);
            if ch.exchanged||(ch.old_value==key.key_hi){grc_accum_slot(slot,clean,frame_now);return;}
        }
    }
}
fn grc_clear_cell(slot:u32){
    atomicStore(&glossy_rc.cells[slot].key_lo,0u);
    atomicStore(&glossy_rc.cells[slot].key_hi,0u);
    atomicStore(&glossy_rc.cells[slot].accum_r,0u);
    atomicStore(&glossy_rc.cells[slot].accum_g,0u);
    atomicStore(&glossy_rc.cells[slot].accum_b,0u);
    atomicStore(&glossy_rc.cells[slot].accum_n,0u);
    glossy_rc.cells[slot].rad_rg=0u;
    glossy_rc.cells[slot].rad_bh=0u;
    atomicStore(&glossy_rc.cells[slot].last_frame,0u);
    atomicStore(&glossy_rc.cells[slot].cell_info,0u);
}
var<workgroup> grc_wg_occ:array<u32,64>;
var<workgroup> grc_wg_lf:array<u32,64>;
var<workgroup> grc_wg_key:array<u32,64>;
@compute @workgroup_size(64) fn glossy_rc_resolve(
    @builtin(global_invocation_id) gid:vec3u,
    @builtin(local_invocation_index) local_idx:u32,
){
    let total=(glossy_rc.table_mask+1u)*GRC_WAYS;
    let slot=gid.x;
    let frame_now=max(glossy_rc.frame,f.counts.w+1u);
    let max_age=max(glossy_rc.evict_frames,1u);
    let base_alpha=clamp(bitcast<f32>(glossy_rc.ema_alpha_bits),.05,1.);
    let do_clear=(f.settings.y!=0u)||(f.trace.w!=0u);
    let fast_dyn=(glossy_rc.flags&2u)!=0u;
    var occ:u32=0u;
    var lf_val:u32=0xffffffffu;
    var key_val:u32=0xffffffffu;
    if (slot<total)&&(glossy_rc.table_mask!=0u){
        if do_clear{
            grc_clear_cell(slot);
        }else{
            let lo=atomicLoad(&glossy_rc.cells[slot].key_lo);
            if lo!=0u{
                let n_samples=atomicLoad(&glossy_rc.cells[slot].accum_n);
                if n_samples>0u{
                    let inv=1./(f32(n_samples)*GRC_FIXED_SCALE);
                    let fresh=clamp(vec3f(f32(atomicLoad(&glossy_rc.cells[slot].accum_r)),f32(atomicLoad(&glossy_rc.cells[slot].accum_g)),f32(atomicLoad(&glossy_rc.cells[slot].accum_b)))*inv,vec3f(0.),vec3f(GRC_MAX_RAD));
                    let prev_rg=unpack2x16float(glossy_rc.cells[slot].rad_rg);
                    let prev_bh=unpack2x16float(glossy_rc.cells[slot].rad_bh);
                    let prev=max(vec3f(prev_rg.x,prev_rg.y,prev_bh.x),vec3f(0.));
                    let prev_h=max(prev_bh.y,0.);
                    let next_h=min(prev_h+1.,64.);
                    var alpha=max(base_alpha,1./next_h);
                    if fast_dyn&&(prev_h>.5){
                        let l_p=luma(prev);
                        let l_f=luma(fresh);
                        let rel_l=abs(l_f-l_p)/max(max(l_p,l_f),.05);
                        let rel_c=length(fresh-prev)/max(max(length(prev),length(fresh)),.05);
                        let change=max(rel_l,rel_c);
                        if change>.05{
                            alpha=max(alpha,clamp(.45+(.40*smoothstep(.05,.55,change)),base_alpha,.85));
                        }
                    }
                    let blended=select(fresh,mix(prev,fresh,alpha),prev_h>.5);
                    glossy_rc.cells[slot].rad_rg=pack2x16float(blended.xy);
                    glossy_rc.cells[slot].rad_bh=pack2x16float(vec2f(blended.z,next_h));
                    atomicStore(&glossy_rc.cells[slot].accum_r,0u);
                    atomicStore(&glossy_rc.cells[slot].accum_g,0u);
                    atomicStore(&glossy_rc.cells[slot].accum_b,0u);
                    atomicStore(&glossy_rc.cells[slot].accum_n,0u);
                    atomicMax(&glossy_rc.cells[slot].last_frame,frame_now);
                }
                let lf=atomicLoad(&glossy_rc.cells[slot].last_frame);
                let age=select(0u,frame_now-lf,frame_now>=lf);
                if age>max_age{
                    grc_clear_cell(slot);
                }else{
                    occ=1u;
                    lf_val=lf;
                    key_val=lo;
                }
            }
        }
    }
    grc_wg_occ[local_idx]=occ;
    grc_wg_lf[local_idx]=lf_val;
    grc_wg_key[local_idx]=key_val;
    workgroupBarrier();
    if ((local_idx&15u)==0u)&&(slot<total)&&(glossy_rc.table_mask!=0u)&&!do_clear{
        var occ_sum:u32=0u;
        var lru_way:u32=GRC_WAYS;
        var lru_frame:u32=0xffffffffu;
        var lru_key:u32=0xffffffffu;
        for(var w:u32=0u;w<GRC_WAYS;w=w+1u){
            let lane=local_idx+w;
            let o=grc_wg_occ[lane];
            occ_sum=occ_sum+o;
            if o!=0u{
                let lf_w=grc_wg_lf[lane];
                let k_w=grc_wg_key[lane];
                if (lf_w<lru_frame)||((lf_w==lru_frame)&&(k_w<lru_key)){lru_frame=lf_w;lru_key=k_w;lru_way=w;}
            }
        }
        if (occ_sum>=15u)&&(lru_way<GRC_WAYS){
            grc_clear_cell(slot+lru_way);
        }
    }
}

// Roughness from which the pass's share starts to give way to the probes.
// It is gone where forward rays end too, f.mesh_reach.z.
const GLOSSY_FADE=.3;
// Whether this is the run for what is held in first person. Its depth holds
// nothing else, and its history shares the world's targets.
fn held_run()->bool{return (f.shading.y&2u)!=0u;}
// Pixel of the full picture that a half-resolution pixel stands for.
fn full_pixel(half:vec2i)->vec2i{return min(half*2,vec2i(f.screen.xy)-1);}
fn depth_at(px:vec2i)->f32{return textureLoad(scene_depth,clamp(px,vec2i(0),vec2i(f.screen.xy)-1),0);}
fn place(px:vec2i,z:f32)->vec3f{return point((vec2f(px)+.5)/f.screen.xy,z);}
// Geometric normal from the nearer neighbour on each axis.
fn plane_normal(px:vec2i,p:vec3f,fallback:vec3f)->vec3f{
    let e=place(px+vec2i(1,0),depth_at(px+vec2i(1,0)))-p;
    let w=p-place(px-vec2i(1,0),depth_at(px-vec2i(1,0)));
    let s=place(px+vec2i(0,1),depth_at(px+vec2i(0,1)))-p;
    let n=p-place(px-vec2i(0,1),depth_at(px-vec2i(0,1)));
    let raw=cross(select(n,s,dot(s,s)<dot(n,n)),select(w,e,dot(e,e)<dot(w,w)));
    let size=dot(raw,raw);
    if size<1e-14{return fallback;}
    let g=raw*inverseSqrt(size);
    return select(-g,g,dot(g,f.eye.xyz-p)>0.);
}
// Two numbers that differ between neighbours, and from frame to frame
// while the camera's jitter runs.
fn glossy_noise(px:vec2f)->vec2f{
    let turn=select(0.,f32(f.counts.w&63u),any(f.lens.yz!=vec2f(0.)));
    let a=fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715))));
    let b=fract(52.9829189*fract(dot(px+vec2f(47.,17.),vec2f(.00583715,.06711056))));
    return fract(vec2f(a,b)+turn*vec2f(.754877669,.569840296));
}
fn lobe_frame(n:vec3f)->mat3x3f{
    let s=select(-1.,1.,n.z>=0.);
    let a=-1./(s+n.z);
    let b=n.x*n.y*a;
    return mat3x3f(vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x),vec3f(b,s+n.y*n.y*a,-n.y),n);
}
fn lobe_spread(h_z:f32,a2:f32)->f32{
    let k=h_z*h_z*(a2-1.)+1.;
    return a2/max(PI*k*k,1e-12);
}
// Half vector of a GGX lobe seen from `v`, among the visible ones whose
// mirror directions mostly stay above the surface (Eto and Tokuyoshi 2023),
// with the density of the mirrored direction.
fn lobe_half(v:vec3f,a:f32,u:vec2f)->vec4f{
    let stretched=vec3f(a*v.xy,v.z);
    let size=length(stretched);
    let s=1.+length(v.xy);
    let a2=a*a;let s2=s*s;
    let k=(1.-a2)*s2/(s2+a2*v.z*v.z);
    let i=stretched/size;
    let b=k*i.z;
    let phi=TAU*u.x;
    let z=1.-u.y*(1.+b);
    let r=sqrt(sat(1.-z*z));
    let h=vec3f(r*cos(phi),r*sin(phi),z)+i;
    let m=normalize(vec3f(a*h.xy,max(1e-6,h.z)));
    return vec4f(m,lobe_spread(m.z,a2)/(2.*(k*v.z+size)));
}
// What the lobe reflects from `l` to `v` per unit of light, cosine
// included and Fresnel left out, for unit vectors about the normal z.
fn lobe_response(v:vec3f,l:vec3f,a:f32)->f32{
    if l.z<=0.||v.z<=0.{return 0.;}
    let h=normalize(v+l);
    let a2=a*a;
    let sv=l.z*sqrt(v.z*v.z*(1.-a2)+a2);
    let sl=v.z*sqrt(l.z*l.z*(1.-a2)+a2);
    return lobe_spread(h.z,a2)*.5*l.z/max(1e-7,sv+sl);
}
// The share of the reflection that the box probes give, as `local_environment`
// in main.wgsl weighs them.
fn boxes_cover(p:vec3f)->f32{
    var total=0.;
    if f.settings.w==3u{return total;}
    for(var j=0u;j<f.reflection_counts.x;j++){
        let b=f.reflections[j];
        let border=b.extent_gain.xyz-abs(p-b.center_fade.xyz);
        let wall=min(border.x,min(border.y,border.z));
        if wall>0.{total+=smoothstep(0.,b.center_fade.w,wall)*b.extent_gain.w;}
    }
    return min(1.,total);
}
struct ScreenHit{rgb:vec3f,sure:f32,t:f32}
fn march_screen(p:vec3f,dir:vec3f,jitter:f32)->ScreenHit{
    var before=0.;
    var t=.12*(.45+.55*jitter);
    let near_z=max(.12,camera_near());let far_z=camera_far();
    for(var i=0u;i<22u;i++){
        let u=f.clip*vec4f(p+dir*t,1.);
        let at=uv_for(u);
        if u.w<=near_z||u.w>far_z||any(abs(at-.5)>vec2f(.499)){break;}
        let z=depth_at(vec2i(at*f.screen.xy));
        let gap=u.w-camera_axial(z);
        let thick=.145+t*.21;
        if z>0.&&gap>=0.&&gap<thick{
            var lo=before;var hi=t;var found=at;var left=gap;
            for(var b=0u;b<4u;b++){
                let mid=.5*(lo+hi);
                let mu=f.clip*vec4f(p+dir*mid,1.);
                let muv=uv_for(mu);
                let mz=depth_at(vec2i(muv*f.screen.xy));
                let mg=mu.w-camera_axial(mz);
                if mu.w>near_z&&mz>0.&&mg>=0.{hi=mid;found=muv;left=mg;}else{lo=mid;}
            }
            let edge=sat((.5-max(abs(found.x-.5),abs(found.y-.5)))*9.);
            let sure=edge*(1.-smoothstep(thick*.6,thick,left));
            let c=textureLoad(scene_color,min(vec2i(found*f.screen.xy),vec2i(f.screen.xy)-1),0);
            return ScreenHit(min(max(c.rgb,vec3f(0.)),vec3f(16.)),sure,hi);
        }
        before=t;
        t=t*1.26+.115;
    }
    return ScreenHit(vec3f(0.),0.,0.);
}
@compute @workgroup_size(8,8)
fn glossy_trace(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(hits_out);
    if any(id.xy>=size){return;}
    let half=vec2i(id.xy);
    let px=full_pixel(half);
    let note=noted(px);
    let z=depth_at(px);
    if note==0u||z<=0.{
        textureStore(hits_out,half,vec4f(0.));
        textureStore(rays_out,half,vec4f(0.));
        return;
    }
    let p=place(px,z);
    let away=p-f.eye.xyz;
    let d=max(.001,length(away));
    let r=noted_roughness(note);
    let n=noted_normal(note);
    let ground=plane_normal(px,p,n);
    let basis=lobe_frame(n);
    var v=-away/d*basis;
    v=normalize(vec3f(v.xy,max(.02,v.z)));
    let u=glossy_noise(vec2f(half));
    let picked=lobe_half(v,max(.0016,r*r),u);
    var way=basis*reflect(-v,picked.xyz);
    // A direction below the surface leaves along it instead.
    let sink=dot(way,ground);
    if sink<.01{way=normalize(way+ground*(.011-sink));}
    let far_fade=1.-smoothstep(50.,72.,d);
    var screen=ScreenHit(vec3f(0.),0.,0.);
    if far_fade>0.&&!held_run(){screen=march_screen(p+ground*.048,way,fract(u.x+u.y));screen.sure*=far_fade;}
    var rgb=screen.rgb*screen.sure;
    var cover=screen.sure;
    var t=screen.t;
    let reach=f.mesh_reach.x;
    if screen.sure<.95&&mesh_enabled(MESH_REFLECTIONS){
        let left=1.-screen.sure;
        let mh=mirrored_hit(p+ground*.03,way,reach);
        var met_rgb=vec3f(0.);
        if mh.front&&(mh.share>0.){
            let cached=grc_query(mh.p,mh.n,f.eye.xyz);
            let refresh=(((f.counts.w+(u32(half.x)*7u)+(u32(half.y)*13u))&3u)==0u);
            if cached.valid&&!refresh{
                met_rgb=max(cached.rgb,mh.emissive_rgb)*mh.share;
            }else{
                let fresh=mesh_radiance_rich(mh.p,mh.n,mh.albedo,mh.emission,mh.emissive_rgb);
                grc_accumulate(mh.p,mh.n,f.eye.xyz,fresh);
                let out_rad=select(fresh,mix(cached.rgb,fresh,.5),cached.valid);
                met_rgb=out_rad*mh.share;
            }
        }
        rgb+=met_rgb*left;
        cover+=mh.share*left;
        if screen.sure<.5{t=min(mh.t,reach);}
        // Box probes have a picture of what lies past that.
        let past=left*(1.-mh.share)*(1.-boxes_cover(p));
        if past>0.{
            let held=specular_at(px);
            rgb+=open_light(way,0.,held.light/max(held.weight,vec3f(.004)))*past;
            cover+=past;
        }
    }
    if t<=0.{t=max(1.,reach);}
    textureStore(hits_out,half,vec4f(rgb,cover));
    textureStore(rays_out,half,vec4f(way*t,min(picked.w,60000.)));
}
const GLOSSY_TAPS=12u;
const GLOSSY_PRESS=.25;
@compute @workgroup_size(8,8)
fn glossy_filter(@builtin(global_invocation_id) id:vec3u){
    let size=vec2i(textureDimensions(hits_out));
    let half=vec2i(id.xy);
    if any(half>=size){return;}
    let px=full_pixel(half);
    let note=noted(px);
    let z=depth_at(px);
    if note==0u||z<=0.{textureStore(hits_out,half,vec4f(0.));return;}
    let p=place(px,z);
    let away=p-f.eye.xyz;
    let d=max(.001,length(away));
    let n=noted_normal(note);
    let r=noted_roughness(note);
    let a=max(.0016,r*r);
    let basis=lobe_frame(n);
    var v=-away/d*basis;
    v=normalize(vec3f(v.xy,max(.02,v.z)));
    // The picture in the surface sits at the hit's distance behind it. The
    // lobe blurs it over this many half-resolution pixels.
    var t=0.;var seen=0.;
    for(var k=0u;k<5u;k++){
        let o=select(vec2i(0),vec2i(select(-2,2,(k&1u)!=0u),0),k>0u);
        let across=select(o,o.yx,k>2u);
        let ray=textureLoad(rays,clamp(half+across,vec2i(0),size-1),0);
        if ray.w>0.{t+=length(ray.xyz);seen+=1.;}
    }
    t/=max(1.,seen);
    let radius=clamp(a*t/(d+t)*f.lens.x*.5,1.,20.);
    let turn=TAU*glossy_noise(vec2f(half)+vec2f(5.,59.)).x;
    let plane=60./d;
    var sum=vec4f(0.);var total=0.;
    for(var k=0u;k<=GLOSSY_TAPS;k++){
        // The pixel's own ray, then a spiral around it.
        let far=radius*sqrt(f32(k)/f32(GLOSSY_TAPS));
        let angle=turn+f32(k)*2.39996323;
        let q=half+vec2i(round(vec2f(cos(angle),sin(angle))*far));
        if any(q<vec2i(0))||any(q>=size){continue;}
        let qx=full_pixel(q);
        let other=noted(qx);
        if other==0u{continue;}
        let ray=textureLoad(rays,q,0);
        if ray.w<=0.{continue;}
        let at=place(qx,depth_at(qx));
        let level=exp(-abs(dot(n,at-p))*plane)*pow(sat(dot(n,noted_normal(other))),32.);
        let l=normalize(at+ray.xyz-p)*basis;
        // A hit that another surface found by luck must not fill this one.
        let w=level*min(4.,lobe_response(v,l,a)/ray.w);
        // A lamp that one ray in many meets would leave a bright dot, so hits
        // average with their brightness pressed together.
        let hit=textureLoad(hits,q,0);
        sum+=vec4f(hit.rgb/(1.+GLOSSY_PRESS*luma(hit.rgb)),hit.a)*w;
        total+=w;
    }
    if total<=1e-6{textureStore(hits_out,half,textureLoad(hits,half,0));return;}
    let mean=sum/total;
    textureStore(hits_out,half,vec4f(mean.rgb/max(.05,1.-GLOSSY_PRESS*luma(mean.rgb)),mean.a));
}
// Where a half-resolution pixel of the last frame showed `uv`.
fn earlier_light(uv:vec2f,size:vec2f)->vec4f{
    return textureSampleLevel(earlier,smooth_filter,((uv*f.screen.xy-.5)*.5+.5)/size,0.);
}
// Blend with the last frames. The picture in a surface moves with the
// point it shows behind the surface, and a rough one's more with the
// surface itself: take whichever of the two looks more like this frame.
@compute @workgroup_size(8,8)
fn glossy_settle(@builtin(global_invocation_id) id:vec3u){
    let size=vec2i(textureDimensions(hits_out));
    let half=vec2i(id.xy);
    if any(half>=size){return;}
    let now=textureLoad(hits,half,0);
    let px=full_pixel(half);
    let note=noted(px);
    if note==0u&&held_run(){return;}
    if f.settings.y!=0u||note==0u{textureStore(hits_out,half,now);return;}
    var mean=vec4f(0.);var square=vec4f(0.);var n=0.;
    for(var y=-1;y<=1;y++){for(var x=-1;x<=1;x++){
        let q=clamp(half+vec2i(x,y)*2,vec2i(0),size-1);
        if noted(full_pixel(q))==0u{continue;}
        let c=textureLoad(hits,q,0);
        mean+=c;square+=c*c;n+=1.;
    }}
    mean/=n;
    let spread=sqrt(max(vec4f(0.),square/n-mean*mean))*1.5+.02*mean;
    let uv=(vec2f(px)+.5)/f.screen.xy;
    let away=camera_ray(uv)*camera_axial(depth_at(px));
    let d=max(.001,length(away));
    let shown=f.eye.xyz+away*(1.+length(textureLoad(rays,half,0).xyz)/d);
    let extent=vec2f(size);
    let by_surface=uv-textureLoad(velocity,px,0).xy;
    let by_picture=uv_for(f.previous*vec4f(shown,1.));
    var old=now;var best=1e9;
    for(var k=0u;k<2u;k++){
        let at=select(by_surface,by_picture,k==1u);
        if any(abs(at-.5)>vec2f(.5)){continue;}
        let c=earlier_light(at,extent);
        let gap=dot(abs(c-mean),vec4f(1.));
        if gap<best{best=gap;old=c;}
    }
    old=clamp(old,mean-spread,mean+spread);
    textureStore(hits_out,half,mix(old,now,max(.1,f.motion_ctrl.w)));
}
@vertex fn glossy_screen(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(f32((i<<1u)&2u)*2.-1.,1.-f32(i&2u)*2.,0.,1.);
}
// What the hits change about the pixel's colour. Where they cover nothing,
// the probes stay.
@fragment fn glossy_apply(@builtin(position) pos:vec4f)->@location(0) vec4f{
    let px=vec2i(pos.xy);
    let note=noted(px);
    if note==0u{discard;}
    let z=depth_at(px);
    let p=place(px,z);
    let d=max(.001,distance(p,f.eye.xyz));
    let n=noted_normal(note);
    let r=noted_roughness(note);
    let size=vec2i(textureDimensions(hits));
    let base=px/2;
    let part=vec2f(px-base*2)*.5;
    let plane=60./d;
    var sum=vec4f(0.);var total=0.;
    for(var k=0;k<4;k++){
        let o=vec2i(k&1,k>>1u);
        let q=min(base+o,size-1);
        let qx=full_pixel(q);
        let other=noted(qx);
        if other==0u{continue;}
        let bi=mix(1.-part,part,vec2f(o));
        let at=place(qx,depth_at(qx));
        let w=(bi.x*bi.y+1e-3)*(exp(-abs(dot(n,at-p))*plane)*pow(sat(dot(n,noted_normal(other))),16.)+1e-4)
            /(1.+40.*abs(r-noted_roughness(other)));
        sum+=textureLoad(hits,q,0)*w;
        total+=w;
    }
    if total<=0.{return vec4f(0.);}
    let held=specular_at(px);
    let share=max(held.weight.r,max(held.weight.g,held.weight.b));
    let fade=(1.-smoothstep(GLOSSY_FADE,f.mesh_reach.z,r))*smoothstep(.02,.08,share);
    let got=sum/total*fade;
    return vec4f(held.weight*got.rgb-held.light*got.a,0.);
}
