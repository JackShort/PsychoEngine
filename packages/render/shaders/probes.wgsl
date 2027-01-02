// Stackless BVH. Interior nodes store their escape index, leaves carry material and emission.
@group(0) @binding(7) var<storage,read_write> next_field:array<Probe>;
@group(0) @binding(10) var<storage,read_write> updates:array<u32>;
@group(0) @binding(32) var local_radiance:texture_storage_2d_array<rgba16float,write>;
// GI-1.0 World-Space Spatial-Hash Radiance Cache (1 storage buffer at @binding(56):
// probes web = 7/8 storage, probes+rays native = 8/8 storage, 100% WebGPU-portable).
const PRC_WAYS:u32=16u;
const PRC_MAX_LOD:u32=10u;
const PRC_FIXED_SCALE:f32=1024.;
const PRC_MAX_RAD:f32=64.;
const PRC_MAX_SAMPLES:u32=32768u;
struct ProbeRcCell{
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
struct ProbeRcBuf{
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
    cells:array<ProbeRcCell>,
}
@group(0) @binding(56) var<storage,read_write> rc_buf:ProbeRcBuf;
struct ProbeRcKey{bucket_hash:u32,key_lo:u32,key_hi:u32,normal_id:u32,lod:u32}
struct ProbeRcQuery{rgb:vec3f,history:f32,valid:bool}
fn prc_mix32(v_in:u32)->u32{
    var x=v_in;
    x=x^(x>>16u);
    x=x*0x7feb352du;
    x=x^(x>>15u);
    x=x*0x846ca68bu;
    x=x^(x>>16u);
    return x;
}
fn prc_quantize_normal(n_in:vec3f)->u32{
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
fn prc_make_key(p:vec3f,n:vec3f,cam:vec3f,min_cell:f32,lod_scale:f32)->ProbeRcKey{
    let dist_cam=length(p-cam);
    let safe_min=max(min_cell,1e-4);
    let raw=max(safe_min,dist_cam*max(lod_scale,0.));
    let lod=min(u32(max(0.,ceil(log2(max(1.,raw/safe_min))))),PRC_MAX_LOD);
    let sz=safe_min*exp2(f32(lod));
    let c=vec3i(floor(p/sz));
    let nid=prc_quantize_normal(n);
    let ux=bitcast<u32>(c.x);
    let uy=bitcast<u32>(c.y);
    let uz=bitcast<u32>(c.z);
    let nl=(nid&63u)|((lod&15u)<<6u);
    let s0=prc_mix32(ux^0x9e3779b9u);
    let s1=prc_mix32(uy^0x85ebca6bu);
    let s2=prc_mix32(uz^0xc2b2ae35u);
    let s3=prc_mix32(nl^0x27d4eb2fu);
    let b_hash=prc_mix32(((s0*0x9e3779b1u)^(s1*0x85ebca77u))^((s2*0xc2b2ae3du)^s3));
    let raw_lo=prc_mix32(((ux*0x27d4eb2du)^(uy*0x165667b1u))^((uz*0x9e3779b9u)^(s3*0x85ebca6bu)));
    let key_lo=select(raw_lo,0xa5a55a5au,raw_lo==0u);
    let raw_hi=prc_mix32((((uz*0x85ebca6bu)^(ux*0xc2b2ae35u))^((uy*0x27d4eb2fu)^(nl*0x165667b1u)))^0x517cc1b7u);
    let key_hi=select(raw_hi,0x5a5aa5a5u,raw_hi==0u);
    return ProbeRcKey(b_hash,key_lo,key_hi,nid,lod);
}
fn prc_query(p:vec3f,n:vec3f,cam:vec3f)->ProbeRcQuery{
    if ((rc_buf.flags&1u)==0u)||(rc_buf.table_mask==0u){return ProbeRcQuery(vec3f(0.),0.,false);}
    let key=prc_make_key(p,n,cam,bitcast<f32>(rc_buf.min_cell_bits),bitcast<f32>(rc_buf.lod_scale_bits));
    let base=(key.bucket_hash&rc_buf.table_mask)*PRC_WAYS;
    let frame_now=max(rc_buf.frame,f.counts.w+1u);
    for(var w:u32=0u;w<PRC_WAYS;w=w+1u){
        let slot=base+w;
        if atomicLoad(&rc_buf.cells[slot].key_lo)==key.key_lo{
            if atomicLoad(&rc_buf.cells[slot].key_hi)==key.key_hi{
                atomicMax(&rc_buf.cells[slot].last_frame,frame_now);
                let rg=unpack2x16float(rc_buf.cells[slot].rad_rg);
                let bh=unpack2x16float(rc_buf.cells[slot].rad_bh);
                if bh.y>0.{
                    return ProbeRcQuery(max(vec3f(rg.x,rg.y,bh.x),vec3f(0.)),bh.y,true);
                }
                let an=atomicLoad(&rc_buf.cells[slot].accum_n);
                if an>0u{
                    let inv=1./(f32(an)*PRC_FIXED_SCALE);
                    let fresh=vec3f(f32(atomicLoad(&rc_buf.cells[slot].accum_r)),f32(atomicLoad(&rc_buf.cells[slot].accum_g)),f32(atomicLoad(&rc_buf.cells[slot].accum_b)))*inv;
                    return ProbeRcQuery(clamp(fresh,vec3f(0.),vec3f(PRC_MAX_RAD)),.5,true);
                }
            }
        }
    }
    return ProbeRcQuery(vec3f(0.),0.,false);
}
fn prc_accum_slot(slot:u32,rad_clean:vec3f,frame_now:u32){
    if atomicLoad(&rc_buf.cells[slot].accum_n)<PRC_MAX_SAMPLES{
        atomicAdd(&rc_buf.cells[slot].accum_r,u32(round(rad_clean.x*PRC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_g,u32(round(rad_clean.y*PRC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_b,u32(round(rad_clean.z*PRC_FIXED_SCALE)));
        atomicAdd(&rc_buf.cells[slot].accum_n,1u);
    }
    atomicMax(&rc_buf.cells[slot].last_frame,frame_now);
}
fn prc_accumulate(p:vec3f,n:vec3f,cam:vec3f,rad:vec3f){
    if ((rc_buf.flags&1u)==0u)||(rc_buf.table_mask==0u){return;}
    let sr=select(0.,clamp(rad.x,0.,PRC_MAX_RAD),(rad.x>=0.)&&(rad.x<=1e6));
    let sg=select(0.,clamp(rad.y,0.,PRC_MAX_RAD),(rad.y>=0.)&&(rad.y<=1e6));
    let sb=select(0.,clamp(rad.z,0.,PRC_MAX_RAD),(rad.z>=0.)&&(rad.z<=1e6));
    let clean=vec3f(sr,sg,sb);
    let key=prc_make_key(p,n,cam,bitcast<f32>(rc_buf.min_cell_bits),bitcast<f32>(rc_buf.lod_scale_bits));
    let base=(key.bucket_hash&rc_buf.table_mask)*PRC_WAYS;
    let frame_now=max(rc_buf.frame,f.counts.w+1u);
    var first_empty:u32=PRC_WAYS;
    for(var w:u32=0u;w<PRC_WAYS;w=w+1u){
        let slot=base+w;
        let lo=atomicLoad(&rc_buf.cells[slot].key_lo);
        if lo==key.key_lo{
            let hi=atomicLoad(&rc_buf.cells[slot].key_hi);
            if hi==key.key_hi{prc_accum_slot(slot,clean,frame_now);return;}
            if hi==0u{
                let ch=atomicCompareExchangeWeak(&rc_buf.cells[slot].key_hi,0u,key.key_hi);
                if ch.exchanged||(ch.old_value==key.key_hi){prc_accum_slot(slot,clean,frame_now);return;}
            }
        }else if (lo==0u)&&(first_empty==PRC_WAYS){
            first_empty=w;
        }
    }
    for(var w:u32=first_empty;w<PRC_WAYS;w=w+1u){
        let slot=base+w;
        let claim=atomicCompareExchangeWeak(&rc_buf.cells[slot].key_lo,0u,key.key_lo);
        if claim.exchanged{
            atomicStore(&rc_buf.cells[slot].key_hi,key.key_hi);
            atomicStore(&rc_buf.cells[slot].cell_info,(key.lod&15u)|((key.normal_id&63u)<<4u));
            prc_accum_slot(slot,clean,frame_now);
            return;
        }
        if claim.old_value==key.key_lo{
            let ch=atomicCompareExchangeWeak(&rc_buf.cells[slot].key_hi,0u,key.key_hi);
            if ch.exchanged||(ch.old_value==key.key_hi){prc_accum_slot(slot,clean,frame_now);return;}
        }
    }
}
fn prc_clear_cell(slot:u32){
    atomicStore(&rc_buf.cells[slot].key_lo,0u);
    atomicStore(&rc_buf.cells[slot].key_hi,0u);
    atomicStore(&rc_buf.cells[slot].accum_r,0u);
    atomicStore(&rc_buf.cells[slot].accum_g,0u);
    atomicStore(&rc_buf.cells[slot].accum_b,0u);
    atomicStore(&rc_buf.cells[slot].accum_n,0u);
    rc_buf.cells[slot].rad_rg=0u;
    rc_buf.cells[slot].rad_bh=0u;
    atomicStore(&rc_buf.cells[slot].last_frame,0u);
    atomicStore(&rc_buf.cells[slot].cell_info,0u);
}
var<workgroup> prc_wg_occ:array<u32,64>;
var<workgroup> prc_wg_lf:array<u32,64>;
var<workgroup> prc_wg_key:array<u32,64>;
@compute @workgroup_size(64) fn resolve_radiance_cache(
    @builtin(global_invocation_id) gid:vec3u,
    @builtin(local_invocation_index) local_idx:u32,
){
    let total=(rc_buf.table_mask+1u)*PRC_WAYS;
    let slot=gid.x;
    let frame_now=max(rc_buf.frame,f.counts.w+1u);
    let max_age=max(rc_buf.evict_frames,1u);
    let base_alpha=clamp(bitcast<f32>(rc_buf.ema_alpha_bits),.05,1.);
    let do_clear=(f.settings.y!=0u)||(f.trace.w!=0u);
    let fast_dyn=(rc_buf.flags&2u)!=0u;
    var occ:u32=0u;
    var lf_val:u32=0xffffffffu;
    var key_val:u32=0xffffffffu;
    if (slot<total)&&(rc_buf.table_mask!=0u){
        if do_clear{
            prc_clear_cell(slot);
        }else{
            let lo=atomicLoad(&rc_buf.cells[slot].key_lo);
            if lo!=0u{
                let n_samples=atomicLoad(&rc_buf.cells[slot].accum_n);
                if n_samples>0u{
                    let inv=1./(f32(n_samples)*PRC_FIXED_SCALE);
                    let fresh=clamp(vec3f(f32(atomicLoad(&rc_buf.cells[slot].accum_r)),f32(atomicLoad(&rc_buf.cells[slot].accum_g)),f32(atomicLoad(&rc_buf.cells[slot].accum_b)))*inv,vec3f(0.),vec3f(PRC_MAX_RAD));
                    let prev_rg=unpack2x16float(rc_buf.cells[slot].rad_rg);
                    let prev_bh=unpack2x16float(rc_buf.cells[slot].rad_bh);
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
                    rc_buf.cells[slot].rad_rg=pack2x16float(blended.xy);
                    rc_buf.cells[slot].rad_bh=pack2x16float(vec2f(blended.z,next_h));
                    atomicStore(&rc_buf.cells[slot].accum_r,0u);
                    atomicStore(&rc_buf.cells[slot].accum_g,0u);
                    atomicStore(&rc_buf.cells[slot].accum_b,0u);
                    atomicStore(&rc_buf.cells[slot].accum_n,0u);
                    atomicMax(&rc_buf.cells[slot].last_frame,frame_now);
                }
                let lf=atomicLoad(&rc_buf.cells[slot].last_frame);
                let age=select(0u,frame_now-lf,frame_now>=lf);
                if age>max_age{
                    prc_clear_cell(slot);
                }else{
                    occ=1u;
                    lf_val=lf;
                    key_val=lo;
                }
            }
        }
    }
    prc_wg_occ[local_idx]=occ;
    prc_wg_lf[local_idx]=lf_val;
    prc_wg_key[local_idx]=key_val;
    workgroupBarrier();
    if ((local_idx&15u)==0u)&&(slot<total)&&(rc_buf.table_mask!=0u)&&!do_clear{
        var occ_sum:u32=0u;
        var lru_way:u32=PRC_WAYS;
        var lru_frame:u32=0xffffffffu;
        var lru_key:u32=0xffffffffu;
        for(var w:u32=0u;w<PRC_WAYS;w=w+1u){
            let lane=local_idx+w;
            let o=prc_wg_occ[lane];
            occ_sum=occ_sum+o;
            if o!=0u{
                let lf_w=prc_wg_lf[lane];
                let k_w=prc_wg_key[lane];
                if (lf_w<lru_frame)||((lf_w==lru_frame)&&(k_w<lru_key)){lru_frame=lf_w;lru_key=k_w;lru_way=w;}
            }
        }
        if (occ_sum>=15u)&&(lru_way<PRC_WAYS){
            prc_clear_cell(slot+lru_way);
        }
    }
}
// `inside` marks a ray that met the back of a closed traced surface and
// `mesh` any traced triangle hit.
struct Hit{d:f32,n:vec3f,albedo:vec3f,extra_bounce:f32,inside:bool,mesh:bool,leafy:bool,emissive_rgb:vec3f}
// The box around a part of a rigged model has a negative red. Its whole number
// stands for the model (BoxProxy::envelope). That around leaves has a negative green.
fn box_model(node:OESceneNode)->f32{return max(0.,floor(-node.reflectance.x));}
// Read the sign bit so black carries the marker too (negative zero).
fn box_probe_mover(node:OESceneNode)->bool{return (bitcast<u32>(node.reflectance.z)&0x80000000u)!=0u;}
struct BoxMaterial{matte:vec3f,extra_bounce:f32,glow:vec3f}
fn box_material(node:OESceneNode)->BoxMaterial{
    let c=vec3f(node.reflectance.x,abs(node.reflectance.yz));
    let color=select(c,vec3f(fract(-c.x),c.yz),c.x<0.);
    let power=max(node.reflectance.w,-1.-node.reflectance.w);
    if c.z<2.{return BoxMaterial(color,0.,color*power);}
    // glow_leaf_lane keeps the diffuse reflector independent of its
    // emitted hue. Never multiply a bulb's normalized glow by its lamp.
    let g=bitcast<u32>(c.y);
    let b=bitcast<u32>(c.z);
    let r=((g>>20u)&31u)|(((b>>20u)&31u)<<5u);
    let gain=((g>>25u)&15u)|(((b>>25u)&15u)<<4u);
    let matte=vec3f(vec3u(r,(g>>10u)&1023u,(b>>10u)&1023u))*(1./1023.);
    let glow=vec3f(color.x,vec2f(vec2u(g,b)&vec2u(1023u))*(1./1023.));
    return BoxMaterial(matte,f32(gain)*(1./255.),glow*power);
}
// Whether a box stands for the ground, or a branch of the tree has such a box:
// see `flatten` in boxes.rs.
fn box_ground(node:OESceneNode)->bool{return select(node.hi.w>1.&&fract(node.hi.w)>.25,node.reflectance.x>0.,node.hi.w==0.);}
// A diffuse probe keeps visibility out to 1.5 cells on each axis. Fade in
// rig envelopes beyond that support, capped on the large grids so distant
// shadows still count. The same footprint protects placement and tracing.
fn rig_footprint(step_size:f32)->f32{return min(2.5*step_size,3.5);}
// A wheel or similar small prop passing through a probe should neither
// relocate it nor fill the cell with its own colour. Fade the outer shell
// by ray direction so a model's overlapping pieces agree on coverage.
fn probe_mesh(o:vec3f,d:vec3f,near:f32,far:f32,mover_near:f32)->MeshHit{
    probe_mover_near=mover_near;
    let hit=mesh_trace(o,d,near,far,f.mesh.w,false);
    probe_mover_near=0.;
    return hit;
}
// Objects count within `range`. The ground counts within `ground`, also where
// boxes stand for it, so a ray from a high floor meets the street and one along
// a valley meets the far hill rather than the sky.
// `model` is the rigged model whose box holds the origin, or zero.
// Reflections pass zero and see every hit, including the nearest envelope.
fn cast_ray(o:vec3f,d:vec3f,range:f32,ground:f32,model:f32,footprint:f32)->Hit{
    var h=Hit(range,vec3f(0.,1.,0.),vec3f(0.),0.,false,false,false,vec3f(0.));
    // Traced models replace the boxes that stand for them, which keep
    // a negative emission.
    let traced=mesh_enabled(MESH_PROBES);
    let mover_near=footprint*(.6+.4*hash2(d.xy*145.1+d.z*631.7));
    var far=ground;
    let soil=ground_hit(o,d,ground);
    if soil.t<ground{far=soil.t;h.d=min(range,soil.t);h.n=soil.n;h.albedo=soil.albedo;}
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    var i=0u;
    for(var step=0u;step<f.counts.y;step++){
        if i>=f.counts.y{break;}
        let node=nodes[i];
        if traced&&node.reflectance.w<0.{i=u32(node.lo.w);continue;}
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));let exit=min(e.x,min(e.y,e.z));
        let near=select(min(h.d,range),far,box_ground(node));
        if entry>near||exit<max(.009,entry){i=u32(node.lo.w);continue;}
        i=oe_node_after(node);
        if node.hi.w>0.{
           if mover_near>0.&&entry<mover_near&&box_probe_mover(node){continue;}
           // A fixed direction and proxy select the same cutout sample
           // across frames. The usual probe history integrates other rays.
           if node.hi.w<1.&&hash2(d.xy*145.1+d.z*631.7+node.lo.xz*41.3+node.hi.y)>=node.hi.w{continue;}
           // From within, the box around a rigged surface is not in the way,
           // and its own plates hide the lights that the model carries.
           if node.reflectance.x<0.&&(entry<=0.||(node.reflectance.w>.02&&box_model(node)==model)){continue;}
           // A bone envelope right beside a probe can occupy half its sky,
           // projecting a moving patch of its own colour back onto the rig.
           // Give close, non-luminous envelopes a soft footprint like cutouts.
           // Key this by direction and rig so overlapping bones fade together.
           if node.reflectance.x<0.&&entry<footprint&&max(node.reflectance.w,-1.-node.reflectance.w)<=.02{
               let coverage=smoothstep(.6*footprint,footprint,entry);
               if hash2(d.xy*145.1+d.z*631.7+box_model(node))>=coverage{continue;}
           }
           var axis=vec3f(0.,0.,1.);
           if c.x>=max(c.y,c.z){axis=vec3f(1.,0.,0.);}
           else if c.y>=c.z{axis=vec3f(0.,1.,0.);}
           if node.hi.w>=2.{
               let hit=oe_rigid_clip(node,o,d);
               if hit.near>near||hit.far<max(.009,hit.near){continue;}
               h.n=hit.normal;
               h.d=max(.001,hit.near);
           }else{
               h.n=-sign(d)*axis;
               h.d=max(.001,entry);
           }
           // Below the ground there is no light, though its boxes are open there.
           h.inside=box_ground(node)&&h.n.y<-.05;
           let surface=box_material(node);
           h.albedo=surface.matte;
           h.extra_bounce=surface.extra_bounce;
           h.emissive_rgb=surface.glow;
           h.leafy=node.reflectance.y<0.;
           far=h.d;
        }
    }
    if traced{
        // Ground may be a mesh too, so traced surfaces count as far as the ground.
        let end=select(h.d,far,h.d>=range);
        let m=probe_mesh(o,d,.009,end,mover_near);
        if m.t<end{h=Hit(max(.001,m.t),m.n,m.albedo,0.,!m.front,true,false,m.albedo*m.emission+m.emissive_rgb);far=h.d;}
    }
    // No object lies in range: the ground beyond, or nothing.
    h.d=max(h.d,far);
    return h;
}
// A small thing beside a probe, or around it: a person, a post, a lamp. All that
// the probe sees would be that thing, yet its light goes to a whole cell. So its
// rays start where they leave the box around it. Empty where hi is below lo.
struct Husk{lo:vec3f,hi:vec3f}
const NO_HUSK=Husk(vec3f(1e9),vec3f(-1e9));
fn husk_holds(h:Husk,n:OESceneNode)->bool{return all(n.lo.xyz>=h.lo-.001)&&all(n.hi.xyz<=h.hi+.001);}
// A mesh that is open or hollow, such as a table or a tent: its own light is
// what the probes in it are for.
fn hollow(n:OESceneNode)->bool{
    if !mesh_enabled(MESH_PROBES)||n.reflectance.w>=0.{return false;}
    // Askew, as straight up it can pass between the triangles of a pole or meet
    // the surface of what stands on top.
    let m=mesh_trace(.5*(n.lo.xyz+n.hi.xyz),vec3f(.829,.21,.518),.001,1e4,f.mesh.w,false);
    return m.t>=1e4||m.front;
}
// A coarse probe can touch hundreds of tiny pieces. The inside ray depends
// only on the box and the frame, so run it in parallel once per candidate,
// not in series on the one lane that grows each husk. The schedule occupies
// the first f.trace.z words, and the lamps to aim at the next ones: see AIMS.
// Only the frame's probe pass reads this tail.
@compute @workgroup_size(64) fn classify_probe_boxes(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x;
    if i>=f.counts.y||!mesh_enabled(MESH_PROBES){return;}
    let a=nodes[i];
    if a.hi.w<.999||a.reflectance.x<0.||box_probe_mover(a)||box_ground(a)||a.reflectance.w>=0.{return;}
    let widest=max(grid_spacing(0u).x,max(grid_spacing(1u).x,grid_spacing(2u).x));
    if any(a.hi.xz-a.lo.xz>=vec2f(.5*widest)){return;}
    updates[f.trace.z+AIM_TAIL+i]=select(0u,1u,hollow(a));
}
fn box_hollow(i:u32,a:OESceneNode)->bool{
    if !mesh_enabled(MESH_PROBES)||a.reflectance.w>=0.{return false;}
    // Standalone probe buffers need only the schedule.
    if arrayLength(&updates)<f.trace.z+AIM_TAIL+f.counts.y{return hollow(a);}
    return updates[f.trace.z+AIM_TAIL+i]!=0u;
}
// The thing is smaller than half a cell with all that touches it sideways. One
// block of a wall is no thing by itself, and past it lies the next room.
fn husk_around(p:vec3f,step_size:f32)->Husk{
    var h=NO_HUSK;
    for(var turn=0u;turn<4u;turn++){
        let first=turn==0u;
        let lo=select(h.lo-vec3f(.02,0.,.02),p-.1*step_size,first);
        let hi=select(h.hi+vec3f(.02,0.,.02),p+.1*step_size,first);
        var grown=false;
        var i=0u;
        for(var step=0u;step<f.counts.y;step++){
            if i>=f.counts.y{break;}
            let a=nodes[i];
            if any(a.lo.xyz>hi)||any(a.hi.xyz<lo){i=u32(a.lo.w);continue;}
            let own=i;
            i=oe_node_after(a);
            // Leaves, the boxes of rigged models and the ground don't count.
            if a.hi.w<.999||a.reflectance.x<0.||box_probe_mover(a)||box_ground(a)||husk_holds(h,a){continue;}
            let small=all(a.hi.xz-a.lo.xz<vec2f(.5*step_size))&&!box_hollow(own,a);
            if first{
                if !small||max(a.reflectance.w,-1.-a.reflectance.w)>.02{continue;}
            }else{
                // A house around it all.
                if all(a.lo.xyz<h.lo)&&all(a.hi.xyz>h.hi){continue;}
                // What it stands on, or what stands on it.
                let both=min(h.hi.y,a.hi.y)-max(h.lo.y,a.lo.y);
                if both<.5*min(h.hi.y-h.lo.y,a.hi.y-a.lo.y){continue;}
                if !small{return NO_HUSK;}
            }
            h=Husk(min(h.lo,a.lo.xyz),max(h.hi,a.hi.xyz));grown=true;
        }
        if !grown{return h;}
        if any(h.hi.xz-h.lo.xz>vec2f(.5*step_size)){return NO_HUSK;}
    }
    return NO_HUSK;
}
// How far a ray goes until it has left the husk, or meets a wall in it.
fn husk_exit(h:Husk,o:vec3f,d:vec3f)->f32{
    if h.hi.x<h.lo.x{return 0.;}
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    let a=(h.lo-o)*inv;let b=(h.hi-o)*inv;
    let c=min(a,b);let e=max(a,b);
    var way=min(e.x,min(e.y,e.z));
    if way<=max(0.,max(c.x,max(c.y,c.z))){return 0.;}
    var i=0u;
    for(var step=0u;step<f.counts.y;step++){
        if i>=f.counts.y{break;}
        let node=nodes[i];
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));
        if entry>way||min(e.x,min(e.y,e.z))<max(0.,entry){i=u32(node.lo.w);continue;}
        i=oe_node_after(node);
        if node.hi.w>=.999&&entry>0.&&!box_probe_mover(node)&&!husk_holds(h,node){way=max(0.,entry-.01);}
    }
    return way;
}
// Where the rays of a probe start, and in w zero for a probe that is no use,
// else one more than the rigged model whose box holds it.
fn relocate(p:vec3f,step_size:f32,husk:Husk)->vec4f{
    var q=p;
    // Right at a surface half of what a probe sees is that surface, and it
    // would hand that to a whole cell. So a probe keeps this far from what it
    // has left or stands beside, or half way to what comes next.
    let apart=.3*step_size;
    var gap=apart;var away=vec3f(0.);
    if !floor_open(p.xz){q.y=max(p.y,floor_at(p.xz)+.191);}
    var i=0u;var valid=1.;
    let traced=mesh_enabled(MESH_PROBES);
    for(var step=0u;step<f.counts.y;step++){
       if i>=f.counts.y{break;}
       let a=nodes[i];
       let d0=q-a.lo.xyz;let d1=a.hi.xyz-q;
       let deep=min(d0,d1);
       if any(deep<vec3f(-gap)){i=u32(a.lo.w);continue;}
       i=oe_node_after(a);
       if a.hi.w>0.&&(box_probe_mover(a)||husk_holds(husk,a)){continue;}
       if any(deep<vec3f(0.)){
          // Something small fills too little of the view to matter.
          let large=any(a.hi.xz-a.lo.xz>vec2f(.5*step_size));
          if large&&a.hi.w>=.999&&a.reflectance.x>=0.&&!box_ground(a){
             var k=0u;
             if deep.y<deep.x{k=1u;}
             if deep.z<deep[k]{k=2u;}
             gap=-deep[k];
             away=select(vec3f(0.),vec3f(select(-1.,1.,d0[k]>d1[k])),vec3u(0u,1u,2u)==vec3u(k));
          }
          continue;
       }
       // The box of a bone reaches past the surface that moves with it. The
       // probes in a large one light that surface, so they stay.
       if a.hi.w>0.&&a.reflectance.x<0.{valid=1.+box_model(a);continue;}
       // A covered box stands for a traced mesh, which may be hollow. Leave
       // the probe unless a ray from it leaves the mesh through a back face.
       if traced&&a.reflectance.w<0.&&a.hi.w>=.999{
          let m=probe_mesh(q,vec3f(0.,1.,0.),.001,1e4,rig_footprint(step_size));
          if m.t>=1e4||m.front{continue;}
       }
       if a.hi.w>=.999{
          var way=vec3f(0.);
          if a.hi.w>=2.{
              let row=nodes[u32(a.hi.w)-2u];
              let basis=oe_leaf_basis(row);
              let local=(q-.5*(a.lo.xyz+a.hi.xyz))*basis;
              let d=oe_leaf_extent(row)-abs(local);
              if any(d<vec3f(0.)){continue;}
              let k=select(select(2u,1u,d.y<=d.z),0u,d.x<=min(d.y,d.z));
              way=basis[k]*(select(-1.,1.,local[k]>0.)*(d[k]+.041));
          }else{
              let d=min(d0,d1);
              var k=0u;
              if d.y<d.x{k=1u;}
              if d.z<d[k]{k=2u;}
              way=select(way,vec3f(select(-1.,1.,d0[k]>d1[k])*(d[k]+.041)),vec3u(0u,1u,2u)==vec3u(k));
          }
          q+=way;gap=0.;away=normalize(way);
          // The nearest face of what stands on the ground can be its bottom.
          // Under it a probe sees little but that, and no ground.
          let under=q.y<floor_at(q.xz)&&!floor_open(q.xz);
          // Right beside an object much smaller than the grid's step a probe
          // sees little else, and would hand its colour to a whole cell.
          let beside=abs(way.y)<.7*length(way)&&all(a.hi.xz-a.lo.xz<vec2f(.25*step_size));
          if under||beside||length(q-p)>step_size*.52{valid=0.;break;}
       }
    }
    // Deep in a mountain the rays of a wide probe end before they meet its
    // slopes. A look straight up tells that it is buried.
    if traced&&valid>0.&&step_size>15.{
       let m=probe_mesh(q,vec3f(0.,1.,0.),.001,1e4,rig_footprint(step_size));
       if m.t<1e4&&!m.front{valid=0.;}
    }
    // The way out of one box of a mountain can end in the next. Such a probe is black,
    // and past the grid nobody asks what it sees.
    let footprint=rig_footprint(step_size);
    if valid>0.&&step_size>15.&&any(q!=p)&&cast_ray(q,vec3f(0.,1.,0.),.01,.01,0.,footprint).d<.005{valid=0.;}
    let stands=valid>0.&&dot(away,away)>0.;
    // The box of a turned or round thing can end short of its surface.
    if stands&&gap>0.{gap=cast_ray(q,-away,apart,apart,0.,footprint).d;}
    let room=min(apart-gap,.52*step_size-length(q-p));
    if stands&&room>0.{
       q+=away*min(room,.5*cast_ray(q,away,2.*room,2.*room,0.,footprint).d);
    }
    return vec4f(q,valid);
}
fn bounce(p:vec3f,n:vec3f)->vec3f{
   // Nearest lookup in the previous, fully published field. Clamp gain at the hit.
   // The wide probes stand too far apart for that, and few rays reach them.
   if grid_weight(p,0u)<=0.{return indirect(p,n);}
   let v=grid_view(select(0u,1u,grid_weight(p,1u)>0.&&f.grid_old[1].w>0.));
   if !v.ready{return vec3f(0.);}
   let u=(p+n*min(.17,.14*v.spacing.x)-v.origin)/v.spacing;
   let cell=vec3u(clamp(round(u),vec3f(0.),vec3f(v.dims.xyz)-1.));
   var probe=field[grid_at(v,grid_wrap(cell,v.shift,v.dims))];
   // The nearest probe can stand behind the surface, on the far side of a
   // thin wall. The next one on the lit side answers for it.
   if dot(probe_pos(probe)-p,n)<0.{
      let step=n/max(abs(n.x),max(abs(n.y),abs(n.z)));
      let next=vec3u(clamp(round(u+step),vec3f(0.),vec3f(v.dims.xyz)-1.));
      probe=field[grid_at(v,grid_wrap(next,v.shift,v.dims))];
   }
   let valid=probe_valid(probe);
   if valid<=0.{return vec3f(0.);}
   return grid_dir(probe,n)*valid*observed(probe,p+n*.09-probe_pos(probe));
}
// The sun on leaves that lie every way, as seen from where a ray comes from: on the sides that
// face it, and through those that don't. `x` is the cosine between the ways to the sun and back
// along the ray. The leaf's own numbers are those of the canopy in main.wgsl.
fn sun_on_leaves(x:f32)->vec3f{
   let lit=.212+x*(.333+.121*x);
   let far=.212-x*(.333-.121*x);
   let forward=sq(sq(.5-.5*x));
   return vec3f(lit)+vec3f(.96,1.,.64)*(.52+.47*forward)*far;
}
// `lamps` without those of plugins, whose rows have a `cone.w` below zero (guest_lamps.blood). A probe or a
// picture of the surroundings that comes to rest would keep a flash which is long over.
fn lasting_lamps(p:vec3f,n:vec3f)->vec3f{
    if !oe_has(oe_lamps)||f.counts.z==0u{return vec3f(0.);}
    var total=vec3f(0.);
    let list=lamp_list(p);
    for(var i=0u;i<list.count;i++){
        let index=lamp_at(list,i);
        if lights[index].cone.w<0.{continue;}
        let sample=lamp_sample(index,p,n,n,8u);
        total+=sample.radiance*sample.cosine;
    }
    return total;
}
fn ray_color(o:vec3f,d:vec3f,h:Hit,max_dist:f32)->vec3f{
    if h.d>=max_dist{return sky_light(d);}
    if h.inside{return vec3f(0.);}
    let p=o+d*h.d;
    let ndl=sat(dot(f.sun.xyz,h.n));
    var share=vec3f(ndl);
    var facing=h.n;
    if h.leafy{share=sun_on_leaves(-dot(f.sun.xyz,d));facing=f.sun.xyz;}
    var sun=vec3f(0.);
    if share.y>0.{sun=sunlight()*share*umbra_on(p,facing,facing,false,vec2f(0.))*sun_glass_near(sun_pair,p)*cloud_shadow(p);}
    var incident=(sun+lasting_lamps(p,h.n))*.31831;
    if f.settings.w!=1u&&f.counts.w>0u{
        // A mesh hit can lie a wall's width from probes on the far side, so
        // it reads the visibility-weighted field rather than the nearest probe.
        var ddgi_field=vec3f(0.);
        if h.mesh{ddgi_field=indirect(p+h.n*.05,h.n);}else{ddgi_field=bounce(p,h.n);}
        // The sky and the ground shine on both sides, too.
        if h.leafy{ddgi_field=(ddgi_field*.64+bounce(p,-h.n)*.36)*vec3f(1.52,1.56,1.43);}
        incident+=min(vec3f(3.1),ddgi_field)*(1.+h.extra_bounce);
    }
    let fresh=min(vec3f(16.),incident*min(h.albedo,vec3f(.88))+h.emissive_rgb);
    if !h.leafy{
        let cached=prc_query(p,h.n,f.eye.xyz);
        prc_accumulate(p,h.n,f.eye.xyz,fresh);
        if cached.valid&&(cached.history>=1.5){
            let l_f=luma(fresh);
            let l_c=luma(cached.rgb);
            let rel=abs(l_f-l_c)/max(max(l_f,l_c),.05);
            let w_cache=select(.35*(1.-smoothstep(.25,.75,rel)),0.,f.trace.w!=0u);
            return mix(fresh,cached.rgb,w_cache);
        }
    }
    return fresh;
}
// The ray of one texel of a local reflection. Every texel is independent.
// `update_probes` traces it like a probe's: the previous diffuse field, current
// BVH, lamps and sun shadow. Transparent misses keep the far environment.
struct TexelRay{o:vec3f,d:vec3f,reach:f32,at:vec2i,layer:i32}
fn texel_ray(id:u32)->TexelRay{
    let side=f.reflection_counts.y;
    let dst=vec2u(id%side,(id/side)%side);
    let layer=f.reflection_counts.w+id/(side*side);
    let b=f.reflections[layer/6u];
    let p=(vec2f(dst)+.5)*2./f32(side)-1.;
    // WebGPU cube face order +X, -X, +Y, -Y, +Z, -Z. Texels run top down.
    var dir=vec3f(0.);
    switch layer%6u{
        case 0u:{dir=vec3f(1.,-p.y,-p.x);}
        case 1u:{dir=vec3f(-1.,-p.y,p.x);}
        case 2u:{dir=vec3f(p.x,1.,p.y);}
        case 3u:{dir=vec3f(p.x,-1.,-p.y);}
        case 4u:{dir=vec3f(p.x,-p.y,1.);}
        default:{dir=vec3f(-p.x,-p.y,-1.);}
    }
    let d=normalize(dir);
    let origin=b.capture.xyz;
    let reach=reflection_exit(b,origin,d)+.02;
    return TexelRay(origin,d,reach,vec2i(dst),i32(layer));
}
fn ramp2(old_packed:u32,fresh:vec2f,w:f32)->u32{
    return pack2x16float(clamp(mix(unpack2x16float(old_packed),fresh,w),vec2f(-65000.),vec2f(65000.)));
}
// Probe rays run side by side: PROBE_LANES threads share a probe and
// trace every PROBE_LANES-th of its rays, and the first thread sums them.
// One thread a probe tracing its rays in turn left the GPU waiting on each
// ray's dependent node reads. The dispatch in render.rs counts probes times
// lanes, then reflection texels.
const PROBE_LANES=16u;
// How far a ray looks for objects. One that finds none within reach sees the
// sky, so this has to exceed the longest view inside a closed room.
const OBJECT_REACH=80.;
// How far a downward ray looks for the ground.
const GROUND_REACH=400.;
struct ProbeSum{color:vec3f,enclosed:f32,xx:vec3f,hx:f32,yy:vec3f,hy:f32,zz:vec3f,hz:f32,mu:vec3f,mv:vec3f,su:vec3f,sv:vec3f,top:vec3f,way:vec3f}
var<workgroup> probe_sums:array<ProbeSum,64>;
// Per probe of the group: where its rays start, and how many it traces
// this frame or none.
var<workgroup> probe_starts:array<vec4f,4>;
var<workgroup> probe_rays:array<u32,4>;
var<workgroup> probe_husks:array<Husk,4>;
// A probe is buried when more than this share of its rays meet a solid from within.
const BURIED=.25;
// A ray that meets a box of the ground from below counts as so many. Under a steep
// hill most rays end on the upright sides of the boxes, which tell nothing, while
// one in the open meets hardly any from below.
const BELOW=4.;
// What the rays write of a probe holds more than what surfaces read of it (Probe in light.wgsl).
// The last word of its place has bit 0 if the probe is valid, bit 1 once it has had rays, and
// ten bits for the balance along each axis. The signs of its distances, which are never below
// 0, hold the share of its rays that met something solid from within: see BURIED.
const DISTANCES:u32=0x7fff7fffu;
fn sign_bits(bits:u32,word:u32)->u32{
    let two=bits>>(2u*word);
    return ((two&1u)<<15u)|((two&2u)<<30u);
}
fn probe_enclosed(p:Probe)->f32{
    let words=array<u32,5>(p.sh1.z,p.sh1.w,p.vis.x,p.vis.y,p.vis.z);
    var bits=0u;
    for(var k=0u;k<5u;k++){bits|=(((words[k]>>15u)&1u)|((words[k]>>30u)&2u))<<(2u*k);}
    return f32(bits)*(1./1023.);
}
fn found_balance(p:Probe)->vec3f{
    let w=p.pos.w;
    return vec3f(bitcast<vec3i>(vec3u(w<<20u,w<<10u,w))>>vec3u(22u))*(1./511.);
}
struct Lobes{mean:vec3f,x:vec3f,y:vec3f,z:vec3f}
fn lobes_of(p:Probe)->Lobes{
    let r1=unpack2x16float(p.sh0.y);let x1=unpack2x16float(p.sh0.w);let y1=unpack2x16float(p.sh1.y);
    return Lobes(vec3f(unpack2x16float(p.sh0.x),r1.x),vec3f(unpack2x16float(p.sh0.z),x1.x),vec3f(unpack2x16float(p.sh1.x),y1.x),vec3f(r1.y,x1.y,y1.y));
}
fn half2(v:vec2f)->u32{return pack2x16float(clamp(v,vec2f(-65000.),vec2f(65000.)));}
// `spread` from 0 to 1 rounds up or down by turns. Late updates move the balance by less than
// a step, and would otherwise not move it at all.
fn probe_pack_pos(pos:vec3f,valid:f32,balance:vec3f,spread:vec3f)->vec4u{
    let b=bitcast<vec3u>(vec3i(min(vec3f(511.),floor(clamp(balance,vec3f(-1.),vec3f(1.))*511.+spread))))&vec3u(1023u);
    return vec4u(bitcast<vec3u>(pos),select(2u,3u,valid>.5)|(b.x<<2u)|(b.y<<12u)|(b.z<<22u));
}
fn probe_ray(j:u32,total:u32,vertical:f32,azimuth:f32)->vec3f{
    let y=1.-2.*((f32(j)+vertical)/f32(total));
    let t=2.39996323*f32(j)+azimuth;
    let radius=sqrt(max(.0,1.-y*y));
    return vec3f(cos(t)*radius,y,sin(t)*radius);
}
fn probe_weights(ray:vec3f)->array<vec3f,2>{
    let k=ray*ray;let coeff=k*k*k;
    let u=select(vec3f(0.),coeff,ray>vec3f(0.));
    return array<vec3f,2>(u,coeff-u);
}
// A lamp far brighter than its surroundings lights a small spot, which only one ray in dozens
// meets. The light of a probe would jump whenever one does. So a probe aims a part of its rays
// at the spots of the lamps that matter most to it, closer together towards their middle. A ray
// counts by how many of both kinds go its way, and the mean stays what it was.
// Behind the schedule lie the number of the brightest lamps, their rows, and their pre-traced
// spots: see `Bounce.aim` and `aim_lamps`.
const AIMS:u32=32u;
const AIM_WORDS:u32=4u;
const AIM_TAIL:u32=1u+AIMS*(1u+AIM_WORDS);
// Of one probe.
const AIMED:u32=4u;
// The way to the middle of a spot, and how wide it looks: half the square of its angle.
var<workgroup> probe_aims:array<vec4f,16>;
// The spot's part of the aimed rays, and the logarithm that spreads them.
var<workgroup> probe_parts:array<vec2f,16>;
// How many rays of a probe are aimed.
var<workgroup> probe_aimed:array<u32,4>;
// What a watt adds to the mean light of a place a metre away, by way of a grey surface.
const LAMP_SENDS_ON:f32=.04;
// Finds each bright lamp's lit spot once per frame (<= 32 lamps) instead of tracing a spotlight
// ray inside every probe's `update_probes` workgroup. Dispatched only when bright lamps are active.
@compute @workgroup_size(32) fn aim_lamps(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x;
    let first=f.trace.z;
    if arrayLength(&updates)<first+AIM_TAIL{return;}
    let count=min(updates[first],AIMS);
    if i>=count{return;}
    let light=lights[updates[first+1u+i]];
    var at=light.pos_radius.xyz;
    var size=.5;
    if light.cone.x>0.{
        let far=light.pos_radius.w;
        let way=cast_ray(at,light.direction.xyz,far,far,0.,0.).d;
        at+=light.direction.xyz*way;
        size=max(.3,.5*way*sqrt(max(0.,1.-sq(light.direction.w)))/max(.2,light.direction.w));
    }
    let base=first+1u+AIMS+i*AIM_WORDS;
    updates[base]=bitcast<u32>(at.x);
    updates[base+1u]=bitcast<u32>(at.y);
    updates[base+2u]=bitcast<u32>(at.z);
    updates[base+3u]=bitcast<u32>(size);
}
// Finds the spots for a probe at `p` whose mean light is `held`, and sets `probe_aimed[group]`.
fn take_aim(group:u32,p:vec3f,held:f32,rays:u32)->u32{
    probe_aimed[group]=0u;
    for(var k=0u;k<AIMED;k++){probe_parts[group*AIMED+k]=vec2f(0.);}
    let first=f.trace.z;
    if rays<4u||arrayLength(&updates)<first+AIM_TAIL{return rays;}
    let count=min(updates[first],AIMS);
    if count==0u{return rays;}
    var best:array<vec2f,AIMED>;
    for(var i=0u;i<count;i++){
        let row=updates[first+1u+i];
        let light=lights[row];
        var power=light.color_watts.w*max(light.color_watts.x,max(light.color_watts.y,light.color_watts.z));
        // The narrower a beam, the more it is raised.
        if light.cone.x>0.{power*=max(.5-.25*(light.direction.w+light.cone.x),.03);}
        let d=light.pos_radius.xyz-p;
        var one=vec2f(LAMP_SENDS_ON*power/(dot(d,d)+1.),f32(i));
        for(var k=0u;k<AIMED;k++){
            if one.x>best[k].x{let next=best[k];best[k]=one;one=next;}
        }
    }
    var sum=0.;
    for(var k=0u;k<AIMED;k++){sum+=best[k].x;}
    // Where the lamps add little to what is there, even rays do better.
    let aimed=u32(round(.5*f32(rays)*sum/max(1e-6,sum+.25*held)));
    if aimed==0u{return rays;}
    for(var k=0u;k<AIMED;k++){
        if best[k].x<.02*sum{break;}
        let base=first+1u+AIMS+u32(best[k].y)*AIM_WORDS;
        let at=vec3f(bitcast<f32>(updates[base]),bitcast<f32>(updates[base+1u]),bitcast<f32>(updates[base+2u]));
        let size=bitcast<f32>(updates[base+3u]);
        let d=at-p;
        let dd=max(dot(d,d),1e-4);
        let wide=min(1.,.5*sq(size)/dd);
        probe_aims[group*AIMED+k]=vec4f(d*inverseSqrt(dd),wide);
        probe_parts[group*AIMED+k]=vec2f(best[k].x/sum,log(1.+2./wide));
    }
    probe_aimed[group]=min(aimed,rays/2u);
    return rays;
}
fn aimed_ray(group:u32,part:f32,azimuth:f32)->vec3f{
    var k=group*AIMED;
    var rest=part;
    loop{
        let own=probe_parts[k].x;
        if rest<own||k%AIMED==AIMED-1u{break;}
        if probe_parts[k+1u].x<=0.{break;}
        rest-=own;k++;
    }
    let aim=probe_aims[k];
    let t=min(2.,aim.w*(exp(sat(rest/probe_parts[k].x)*probe_parts[k].y)-1.));
    let x=normalize(cross(aim.xyz,select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(aim.y)>.9)));
    let y=cross(aim.xyz,x);
    return normalize(aim.xyz*(1.-t)+(x*cos(azimuth)+y*sin(azimuth))*sqrt(max(0.,t*(2.-t))));
}
// How many times more aimed rays go along `ray` than if they went every way alike.
fn aimed_there(group:u32,ray:vec3f)->f32{
    var sum=0.;
    for(var k=group*AIMED;k<(group+1u)*AIMED;k++){
        let part=probe_parts[k];
        if part.x<=0.{break;}
        let aim=probe_aims[k];
        sum+=2.*part.x/(part.y*(max(0.,1.-dot(ray,aim.xyz))+aim.w));
    }
    return sum;
}
fn finish_probe(id:u32,entry:u32,turn:f32,start:vec4f,all_in:ProbeSum,a:vec3f,b:vec3f,all_count:f32){
    var all=all_in;
    // The record of a probe that just entered lies elsewhere.
    var prev=next_field[id];
    let was_enclosed=probe_enclosed(prev);
    prev.sh1&=vec4u(~0u,~0u,DISTANCES,DISTANCES);prev.vis&=vec4u(DISTANCES);
    let inv=1./all_count;
    // Six bits have no room for the samples that a long quiet time gathers.
    let named=f32((entry>>18u)&63u);
    let held=named+select(0.,(named-56.)*21.,named>56.&&named<62.);
    let here=f.counts.w>0u&&distance(start.xyz,probe_pos(prev))<.18;
    let can_reuse=here&&(prev.pos.w&1u)!=0u;
    let fresh=select(select(4./(held+4.),.157,held==62.),.542,held==63.);
    let blend=select(1.,fresh,can_reuse);
    // One ray in a few dozen that meets the wall behind a lamp would light a whole
    // street until the mean has grown. It counts for no more than the other rays
    // together at first, and in full once the probe holds enough samples to place it.
    let most=luma(all.top);
    let others=max(0.,luma(all.color)-most);
    let known=select(0.,held,can_reuse);
    let over=select(0.,1.-min(1.,others*(1.+known*known*.06)/max(1e-6,most)),known<48.);
    all.color-=all.top*over;
    all.xx-=all.top*(all.way.x*over);all.yy-=all.top*(all.way.y*over);all.zz-=all.top*(all.way.z*over);
    let all_high=vec3f(all.hx,all.hy,all.hz)-most*(2.*abs(all.way)-1.)*over;
    // With the balance, twice the mean of the light times its direction is what a surface along
    // an axis needs: see probe_balance.
    let slope=2.*inv;
    // A flash resets radiance, but needlessly replacing the geometry
    // with a handful of rays changes the probe weights on flat ground.
    // Preserve depth at the same site. New cells still start instantly.
    let depth_alpha=select(1.,min(.057,fresh),here&&held>0.);
    let plus_n=all.mu/a;let minus_n=all.mv/b;
    let plus2_n=all.su/a;let minus2_n=all.sv/b;
    var probe:Probe;
    // An update has few rays. By those alone a buried probe would count now and then,
    // and light a hill with the dark below it. So their mean tells, which also goes on
    // while the probe is buried.
    let enclosed=mix(was_enclosed,all.enclosed*inv,select(1.,fresh,here));
    let buried=enclosed>BURIED;
    // The balance is a share of the mean, so mix the light and divide after.
    let old=lobes_of(prev);
    var now:Lobes;
    now.mean=mix(old.mean,all.color*inv,blend);
    now.x=mix(old.x,all.xx*slope,blend);now.y=mix(old.y,all.yy*slope,blend);now.z=mix(old.z,all.zz*slope,blend);
    let high=mix(luma(old.mean)*found_balance(prev),all_high*inv,blend);
    let balance=clamp(high/max(1e-6,luma(now.mean)),vec3f(-1.),vec3f(1.));
    let spread=fract(turn*vec3f(.8191725,.6710436,.5497005)+f32(id)*vec3f(.6180340,.3761300,.7548777));
    probe.pos=probe_pack_pos(start.xyz,select(min(start.w,1.),0.,buried),balance,spread);
    // A rounded balance lights both ends of an axis more or less. Beside a very bright lamp that
    // is a lot for the end that lies in the shade. So the slope makes up for it there, and the
    // bright end, where it is little, has all of the error.
    let off=found_balance(probe)-balance;
    now.x+=now.mean*(off.x*sign(luma(now.x)));
    now.y+=now.mean*(off.y*sign(luma(now.y)));
    now.z+=now.mean*(off.z*sign(luma(now.z)));
    probe.sh0=vec4u(half2(now.mean.xy),half2(vec2f(now.mean.z,now.z.x)),half2(now.x.xy),half2(vec2f(now.x.z,now.z.y)));
    probe.sh1=vec4u(
        half2(now.y.xy),half2(vec2f(now.y.z,now.z.z)),
        ramp2(prev.sh1.z,plus_n.xy,depth_alpha),ramp2(prev.sh1.w,vec2f(plus_n.z,minus_n.x),depth_alpha),
    );
    probe.vis=vec4u(
        ramp2(prev.vis.x,minus_n.yz,depth_alpha),ramp2(prev.vis.y,plus2_n.xy,depth_alpha),
        ramp2(prev.vis.z,vec2f(plus2_n.z,minus2_n.x),depth_alpha),ramp2(prev.vis.w,minus2_n.yz,depth_alpha),
    );
    // The first ten signs of the distances
    let bits=u32(round(sat(enclosed)*1023.));
    probe.sh1.z|=sign_bits(bits,0u);probe.sh1.w|=sign_bits(bits,1u);
    probe.vis.x|=sign_bits(bits,2u);probe.vis.y|=sign_bits(bits,3u);probe.vis.z|=sign_bits(bits,4u);
    next_field[id]=probe;
}
fn reduce_probe_sums(local:u32)->ProbeSum{
    var all:ProbeSum;
    for(var k=0u;k<PROBE_LANES;k++){
        let s=probe_sums[local+k];
        all.color+=s.color;all.xx+=s.xx;all.yy+=s.yy;all.zz+=s.zz;
        all.hx+=s.hx;all.hy+=s.hy;all.hz+=s.hz;
        all.mu+=s.mu;all.mv+=s.mv;all.su+=s.su;all.sv+=s.sv;all.enclosed+=s.enclosed;
        if luma(s.top)>luma(all.top){all.top=s.top;all.way=s.way;}
    }
    return all;
}
// Zero-cost dormant probe update when no bright lamps need aimed rays: omits `take_aim`,
// `aimed_ray`, `aimed_there`, and the lamp-aim workgroup arrays so occupancy and threadgroup
// footprint stay minimal.
@compute @workgroup_size(64) fn update_probes(@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) local:u32){
    let lanes=f.trace.x*PROBE_LANES;
    let probe_thread=gid.x<lanes;
    grid_before=probe_thread;
    let entry=updates[min(gid.x/PROBE_LANES,max(f.trace.x,1u)-1u)];
    let id=entry&0xffffu;
    let lane=gid.x%PROBE_LANES;
    let group=local/PROBE_LANES;
    let level=select(select(0u,1u,id>=f.dims0.w),2u,id>=f.dims0.w+f.dims1.w);
    let dim=grid_dims(level);
    let step_size=grid_spacing(level);
    let index=id-grid_first(level);
    let slot=vec3u(index%dim.x,index/(dim.x*dim.z),(index/dim.x)%dim.z);
    let cell=grid_wrap(slot,dim.xyz-(f.grid_shift[level].xyz&vec3u(0xffffu)),dim);
    let loc=grid_origin(level).xyz+vec3f(cell)*step_size;
    let limit=1.5*step_size;
    let turn=f32(entry>>24u);
    let azimuth=fract(turn*.5698403+f32(id)*.6180340)*TAU;
    let vertical=fract(turn*.7548777+f32(id)*.3761300);
    if lane==0u{
        var rays=0u;
        if probe_thread{
            let husk=husk_around(loc,step_size.x);
            probe_husks[group]=husk;
            probe_starts[group]=relocate(loc,step_size.x,husk);
            rays=f.trace.y;
            let factor=(entry>>16u)&3u;
            if factor==1u{rays*=4u;}
            if factor==2u{rays/=4u;}
            if factor==3u{rays=0u;next_field[id].pos=vec4u(0u);}
        }
        probe_rays[group]=rays;
    }
    workgroupBarrier();
    let total=probe_rays[group];
    let pos=probe_starts[group].xyz;let model=max(0.,probe_starts[group].w-1.);
    var sum:ProbeSum;
    let texel=gid.x-lanes;
    let single=!probe_thread&&texel<f.reflection_counts.z;
    let sky=sky_ambient();
    let sparse_sky=!single&&f.sky.x<.5&&f.trace.y<=16u&&total<=16u;
    let sky_cap=max(1e-5,.5*f32(total)*max(sky.r,max(sky.g,sky.b)));
    let footprint=select(rig_footprint(step_size.x),0.,single);
    var own:TexelRay;
    if single{own=texel_ray(texel);}
    let last=select(total,1u,single);
    for(var j=select(lane,0u,single);j<last;j+=PROBE_LANES){
       var ray=own.d;var begin=own.o;var skip=0.;
       var objects=own.reach;var ground=own.reach;var inside=0.;
       if !single{
          ray=probe_ray(j,total,vertical,azimuth);
          skip=husk_exit(probe_husks[group],pos,ray);
          begin=pos+ray*skip;
          objects=OBJECT_REACH;ground=GROUND_REACH;inside=model;
       }
       let hit=cast_ray(begin,ray,objects,ground,inside,footprint);
       let seen=!single||(hit.d<own.reach&&hit.d>.004);
       var c=vec3f(0.);
       if seen{c=ray_color(begin,ray,hit,ground);}
       if sparse_sky&&hit.d>=ground{
           c*=min(1.,sky_cap/max(1e-6,max(c.r,max(c.g,c.b))));
       }
       if single{
          textureStore(local_radiance,own.at,own.layer,vec4f(c,select(0.,1.,seen)));
          break;
       }
       let reach=min(abs(ray)*(hit.d+skip),limit);
       let depth=select(reach,reach*.2,hit.inside);
       if hit.inside{sum.enclosed+=select(BELOW,1.,hit.mesh);}
       else if skip>0.&&hit.d<.02{sum.enclosed+=1.;}
       let w=probe_weights(ray);
       sum.mu+=depth*w[0];sum.mv+=depth*w[1];sum.su+=depth*depth*w[0];sum.sv+=depth*depth*w[1];
       sum.color+=c;sum.xx+=c*ray.x;sum.yy+=c*ray.y;sum.zz+=c*ray.z;
       let hi=luma(c)*(2.*abs(ray)-1.);
       sum.hx+=hi.x;sum.hy+=hi.y;sum.hz+=hi.z;
       if luma(c)>luma(sum.top){sum.top=c;sum.way=ray;}
    }
    probe_sums[local]=sum;
    workgroupBarrier();
    if lane!=0u||total==0u{return;}
    var a=vec3f(.00001);var b=a;
    for(var j=0u;j<total;j++){
        let w=probe_weights(probe_ray(j,total,vertical,azimuth));
        a+=w[0];b+=w[1];
    }
    let all=reduce_probe_sums(local);
    finish_probe(id,entry,turn,probe_starts[group],all,a,b,f32(total));
}
@compute @workgroup_size(64) fn update_probes_aimed(@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) local:u32){
    let lanes=f.trace.x*PROBE_LANES;
    let probe_thread=gid.x<lanes;
    grid_before=probe_thread;
    let entry=updates[min(gid.x/PROBE_LANES,max(f.trace.x,1u)-1u)];
    let id=entry&0xffffu;
    let lane=gid.x%PROBE_LANES;
    let group=local/PROBE_LANES;
    let level=select(select(0u,1u,id>=f.dims0.w),2u,id>=f.dims0.w+f.dims1.w);
    let dim=grid_dims(level);
    let step_size=grid_spacing(level);
    let index=id-grid_first(level);
    let slot=vec3u(index%dim.x,index/(dim.x*dim.z),(index/dim.x)%dim.z);
    let cell=grid_wrap(slot,dim.xyz-(f.grid_shift[level].xyz&vec3u(0xffffu)),dim);
    let loc=grid_origin(level).xyz+vec3f(cell)*step_size;
    let limit=1.5*step_size;
    let turn=f32(entry>>24u);
    let azimuth=fract(turn*.5698403+f32(id)*.6180340)*TAU;
    let vertical=fract(turn*.7548777+f32(id)*.3761300);
    if lane==0u{
        var rays=0u;
        if probe_thread{
            let husk=husk_around(loc,step_size.x);
            probe_husks[group]=husk;
            probe_starts[group]=relocate(loc,step_size.x,husk);
            rays=f.trace.y;
            let factor=(entry>>16u)&3u;
            if factor==1u{rays*=4u;}
            if factor==2u{rays/=4u;}
            if factor==3u{rays=0u;next_field[id].pos=vec4u(0u);}
            let last=next_field[id];
            let known=(last.pos.w&1u)!=0u&&distance(probe_starts[group].xyz,probe_pos(last))<.18;
            let was=luma(select(.5*sky_ambient(),vec3f(unpack2x16float(last.sh0.x),unpack2x16float(last.sh0.y).x),known));
            rays=take_aim(group,probe_starts[group].xyz,was,rays);
        }
        probe_rays[group]=rays;
    }
    workgroupBarrier();
    let total=probe_rays[group];
    let pos=probe_starts[group].xyz;let model=max(0.,probe_starts[group].w-1.);
    var sum:ProbeSum;
    let texel=gid.x-lanes;
    let single=!probe_thread&&texel<f.reflection_counts.z;
    let sky=sky_ambient();
    let sparse_sky=!single&&f.sky.x<.5&&f.trace.y<=16u&&total<=16u;
    let sky_cap=max(1e-5,.5*f32(total)*max(sky.r,max(sky.g,sky.b)));
    let footprint=select(rig_footprint(step_size.x),0.,single);
    var own:TexelRay;
    if single{own=texel_ray(texel);}
    let last=select(total,1u,single);
    var aimed=0u;
    if !single{aimed=probe_aimed[group];}
    let even=total-aimed;
    for(var j=select(lane,0u,single);j<last;j+=PROBE_LANES){
       var ray=own.d;var begin=own.o;var skip=0.;
       var objects=own.reach;var ground=own.reach;var inside=0.;
       var count=1.;
       if !single{
          if j<even{ray=probe_ray(j,even,vertical,azimuth);}
          else{ray=aimed_ray(group,(f32(j-even)+vertical)/f32(aimed),2.39996323*f32(j)+azimuth);}
          if aimed>0u{count=f32(total)/(f32(even)+f32(aimed)*aimed_there(group,ray));}
          skip=husk_exit(probe_husks[group],pos,ray);
          begin=pos+ray*skip;
          objects=OBJECT_REACH;ground=GROUND_REACH;inside=model;
       }
       let hit=cast_ray(begin,ray,objects,ground,inside,footprint);
       let seen=!single||(hit.d<own.reach&&hit.d>.004);
       var c=vec3f(0.);
       if seen{c=ray_color(begin,ray,hit,ground);}
       if sparse_sky&&hit.d>=ground{
           c*=min(1.,sky_cap/max(1e-6,max(c.r,max(c.g,c.b))));
       }
       if single{
          textureStore(local_radiance,own.at,own.layer,vec4f(c,select(0.,1.,seen)));
          break;
       }
       let reach=min(abs(ray)*(hit.d+skip),limit);
       let depth=select(reach,reach*.2,hit.inside);
       if hit.inside{sum.enclosed+=count*select(BELOW,1.,hit.mesh);}
       else if skip>0.&&hit.d<.02{sum.enclosed+=count;}
       c*=count;
       var w=probe_weights(ray);
       w[0]*=count;w[1]*=count;
       sum.mu+=depth*w[0];sum.mv+=depth*w[1];sum.su+=depth*depth*w[0];sum.sv+=depth*depth*w[1];
       sum.color+=c;sum.xx+=c*ray.x;sum.yy+=c*ray.y;sum.zz+=c*ray.z;
       let hi=luma(c)*(2.*abs(ray)-1.);
       sum.hx+=hi.x;sum.hy+=hi.y;sum.hz+=hi.z;
       if luma(c)>luma(sum.top){sum.top=c;sum.way=ray;}
    }
    probe_sums[local]=sum;
    workgroupBarrier();
    if lane!=0u||total==0u{return;}
    var a=vec3f(.00001);var b=a;
    var all_count=f32(total);
    if aimed==0u{
        for(var j=0u;j<total;j++){
            let w=probe_weights(probe_ray(j,total,vertical,azimuth));
            a+=w[0];b+=w[1];
        }
    }else{
        all_count=0.;
        for(var j=0u;j<total;j++){
            var ray:vec3f;
            if j<even{ray=probe_ray(j,even,vertical,azimuth);}
            else{ray=aimed_ray(group,(f32(j-even)+vertical)/f32(aimed),2.39996323*f32(j)+azimuth);}
            let c=f32(total)/(f32(even)+f32(aimed)*aimed_there(group,ray));
            let w=probe_weights(ray);
            a+=w[0]*c;b+=w[1]*c;all_count+=c;
        }
    }
    let all=reduce_probe_sums(local);
    finish_probe(id,entry,turn,probe_starts[group],all,a,b,all_count);
}
// The light past the wide grid: a record for each of its sides, +x, -x, +z and
// -z, behind the last probe, with the mean of the probes along that side. Ground
// a kilometre away looks at it, so it holds still. A flash or a lamp counts for
// no more than a few times the usual probe, and the mean follows over a second.
const FAR_SIDES:u32=4u;
// Cells from the edge inwards that count.
const FAR_DEEP:u32=4u;
// The most light of one probe, in terms of the geometric mean of its side.
const FAR_MOST:f32=4.;
// The share that a new mean gets once some thirty have come together.
const FAR_FOLLOW:f32=.03;
// The most rays of a probe in a live picture. With more it belongs to a film,
// whose pictures don't depend on the ones before.
const LIVE_RAYS:u32=12u;
struct FarSum{red:vec4f,green:vec4f,blue:vec4f,high:vec3f,count:f32}
var<workgroup> far_logs:array<vec2f,64>;
var<workgroup> far_sums:array<FarSum,64>;
var<workgroup> far_most:f32;
fn far_record(i:u32,side:u32)->u32{
    let dims=grid_dims(2u);
    let deep=i%FAR_DEEP;
    let row=i/FAR_DEEP;
    let along=row%dims.x;
    let across=select(deep,dims.x-1u-deep,(side&1u)==0u);
    let cell=select(vec3u(along,row/dims.x,across),vec3u(across,row/dims.x,along),side<2u);
    let slot=grid_wrap(cell,f.grid_shift[2].xyz&vec3u(0xffffu),dims);
    return grid_first(2u)+slot.x+dims.x*(slot.z+slot.y*dims.z);
}
@compute @workgroup_size(64) fn far_light(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32){
    let dims=grid_dims(2u);
    let total=FAR_DEEP*dims.x*dims.y;
    var logs=vec2f(0.);
    for(var i=lane;i<total;i+=64u){
        let id=far_record(i,group.x);
        if (next_field[id].pos.w&1u)==0u{continue;}
        let sh0=next_field[id].sh0;
        logs+=vec2f(log2(max(1e-6,luma(vec3f(unpack2x16float(sh0.x),unpack2x16float(sh0.y).x)))),1.);
    }
    far_logs[lane]=logs;
    workgroupBarrier();
    if lane==0u{
        var all=vec2f(0.);
        for(var k=0u;k<64u;k++){all+=far_logs[k];}
        far_most=FAR_MOST*exp2(all.x/max(1.,all.y));
    }
    workgroupBarrier();
    let most=far_most;
    var sum:FarSum;
    for(var i=lane;i<total;i+=64u){
        let id=far_record(i,group.x);
        let pos_w=next_field[id].pos.w;
        if (pos_w&1u)==0u{continue;}
        let balance=found_balance(next_field[id]);
        let sh0=next_field[id].sh0;let sh1=next_field[id].sh1.xy;
        let r0=unpack2x16float(sh0.x);let r1=unpack2x16float(sh0.y);
        let x0=unpack2x16float(sh0.z);let x1=unpack2x16float(sh0.w);
        let y0=unpack2x16float(sh1.x);let y1=unpack2x16float(sh1.y);
        let bright=luma(vec3f(r0,r1.x));
        let share=min(1.,most/max(1e-6,bright));
        sum.red+=vec4f(r0.x,x0.x,y0.x,r1.y)*share;
        sum.green+=vec4f(r0.y,x0.y,y0.y,x1.y)*share;
        sum.blue+=vec4f(r1.x,x1.x,y1.x,y1.y)*share;
        sum.high+=balance*bright*share;
        sum.count+=1.;
    }
    far_sums[lane]=sum;
    workgroupBarrier();
    if lane!=0u{return;}
    var all:FarSum;
    for(var k=0u;k<64u;k++){
        let s=far_sums[k];
        all.red+=s.red;all.green+=s.green;all.blue+=s.blue;all.high+=s.high;all.count+=s.count;
    }
    let id=grid_first(2u)+dims.w+group.x;
    let old=next_field[id];
    let known=f.trace.y<=LIVE_RAYS&&f.counts.w>0u&&f.grid_old[2].w>0.&&(old.pos.w&1u)!=0u;
    // A side without any light yet, or inside a mountain, says nothing.
    if all.count<1.{
        if !known{next_field[id].pos=vec4u(0u);}
        return;
    }
    // Another scene shows soon, and in the first pictures light is still on its way.
    let turns=min(select(0u,old.vis.x,known),select(1000u,16u,f.trace.w!=0u));
    let share=max(FAR_FOLLOW,2./f32(turns+2u));
    let inv=1./all.count;
    let red=all.red*inv;let green=all.green*inv;let blue=all.blue*inv;
    let before=luma(vec3f(unpack2x16float(old.sh0.x),unpack2x16float(old.sh0.y).x));
    let high=mix(before*found_balance(old),all.high*inv,share);
    let bright=mix(before,luma(vec3f(red.x,green.x,blue.x)),share);
    var mean:Probe;
    mean.pos=probe_pack_pos(vec3f(0.),1.,high/max(1e-6,bright),vec3f(.5));
    mean.sh0=vec4u(
        ramp2(old.sh0.x,vec2f(red.x,green.x),share),ramp2(old.sh0.y,vec2f(blue.x,red.w),share),
        ramp2(old.sh0.z,vec2f(red.y,green.y),share),ramp2(old.sh0.w,vec2f(blue.y,green.w),share),
    );
    mean.sh1=vec4u(ramp2(old.sh1.x,vec2f(red.z,green.z),share),ramp2(old.sh1.y,vec2f(blue.z,blue.w),share),0u,0u);
    mean.vis=vec4u(turns+1u,0u,0u,0u);
    next_field[id]=mean;
}
