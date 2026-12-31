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

// ===========================================================================
// Spatiotemporal Variance-Guided Filtering (SVGF / A-SVGF, Schied et al. 2017/2018)
// Portable WebGPU WGSL (<= 4 storage buffers, 1 uniform, 0 textures per stage).
// ===========================================================================
struct SvgfParams{
    size:vec4u,       // width, height, aov_base_block (1 or 3), flags
    step:vec4u,       // samples_this_frame, atrous_step_size (1,2,4,8), frame_index, history_cap
    weights:vec4f,    // min_alpha, moments_alpha, phi_luma, phi_normal
    thresholds:vec4f, // phi_depth, normal_dot_min, depth_rel_max, clamp_sigma
}
const SVGF_FLAG_RESET:u32=1u;
const SVGF_FLAG_FINAL:u32=2u;
const SVGF_FLAG_REMODULATE:u32=4u;
const SVGF_FLAG_FIREFLY_CLAMP:u32=8u;
// The view stands still and the sums hold all its samples: there is no history,
// and the samples themselves tell how far their mean may be off.
const SVGF_FLAG_STILL:u32=16u;
// In a still view, noise of this share of the light is plain to see.
const SVGF_PLAIN_NOISE:f32=.2;

@group(0) @binding(4) var<uniform> svgf:SvgfParams;
// Packed temporal history buffer (3 * width * height vec4f):
//   [0 .. N)   : vec4f(demod_irrad.rgb, variance)
//   [N .. 2N)  : vec4f(moment1, moment2, history_len, bitcast<f32>(mesh_mat_id))
//   [2N .. 3N) : vec4f(bitcast<f32>(pack_oct_n), linear_depth, bitcast<f32>(mesh_mat_id), history_len)
@group(0) @binding(5) var<storage,read> svgf_hist_in:array<vec4f>;
@group(0) @binding(6) var<storage,read_write> svgf_hist_out:array<vec4f>;
@group(0) @binding(7) var<storage,read_write> svgf_dst:array<vec4f>;
@group(0) @binding(8) var<storage,read> svgf_src:array<vec4f>;

// 10x10 workgroup SRAM tiles (8x8 block + 1-pixel apron) for zero-DRAM-traffic
// 3x3 depth gradients, YCoCg neighborhood clamping, and Gaussian variance filtering.
var<workgroup> svgf_tile_a:array<vec4f,100>;
var<workgroup> svgf_tile_b:array<vec2u,100>;

fn svgf_finite1(x:f32)->f32{return select(0.,x,abs(x)<1e18);}
fn svgf_finite3(c:vec3f)->vec3f{return select(vec3f(0.),c,abs(c)<vec3f(1e18));}
fn svgf_safe_norm(n:vec3f)->vec3f{
    let l2=dot(n,n);
    return select(vec3f(0.,1.,0.),n*inverseSqrt(l2),l2>1e-12);
}
fn svgf_pack_oct(v:vec3f)->u32{
    let s=abs(v.x)+abs(v.y)+abs(v.z);
    if s<1e-20{return 0u;}
    var p=v.xy/s;
    if v.z<0.{p=(1.-abs(p.yx))*select(vec2f(-1.),vec2f(1.),p>=vec2f(0.));}
    return pack2x16snorm(p);
}
fn svgf_unpack_oct(bits:u32)->vec3f{
    let e=unpack2x16snorm(bits);
    var v=vec3f(e,1.-abs(e.x)-abs(e.y));
    if v.z<0.{v=vec3f((1.-abs(v.yx))*select(vec2f(-1.),vec2f(1.),v.xy>=vec2f(0.)),v.z);}
    return normalize(v+vec3f(0.,0.,1e-20));
}
fn svgf_index(at:vec2i)->u32{
    let q=vec2u(clamp(at,vec2i(0),vec2i(svgf.size.xy)-1));
    return q.y*svgf.size.x+q.x;
}
fn svgf_rgb_to_ycocg(c:vec3f)->vec3f{
    return vec3f(
        .25*c.r+.5*c.g+.25*c.b,
        .5*c.r-.5*c.b,
        -.25*c.r+.5*c.g-.25*c.b,
    );
}
fn svgf_ycocg_to_rgb(ycc:vec3f)->vec3f{
    let tmp=ycc.x-ycc.z;
    return max(vec3f(0.),vec3f(tmp+ycc.y,ycc.x+ycc.z,tmp-ycc.y));
}
fn svgf_effective_albedo(i:u32,pixels:u32,aov:u32,inv_n:f32,is_sky:bool)->vec3f{
    if is_sky{return vec3f(1.);}
    let alb_rec=pc_sums[aov+i];
    let raw_l=pc_luma(max(vec3f(0.),svgf_finite3(pc_sums[i].rgb*inv_n)));
    let air_frac=clamp(svgf_finite1(alb_rec.w)/max(raw_l,1e-6),0.,1.);
    let base=clamp(svgf_finite3(alb_rec.rgb),vec3f(0.),vec3f(1.));
    return max(mix(base,vec3f(1.),air_frac),vec3f(.02));
}
fn svgf_demod_pixel(i:u32,pixels:u32,aov:u32,inv_n:f32,is_sky:bool)->vec3f{
    let raw=max(vec3f(0.),svgf_finite3(pc_sums[i].rgb*inv_n));
    let alb=svgf_effective_albedo(i,pixels,aov,inv_n,is_sky);
    return clamp(svgf_finite3(raw/alb),vec3f(0.),vec3f(65000.));
}

// Pass 1: Temporal Reprojection, Bilateral 2x2 Tap Validation, YCoCg Anti-Firefly
// Neighborhood Clamping (via 10x10 workgroup SRAM tile), and Adaptive Moment Accumulation.
@compute @workgroup_size(8,8)
fn pt_temporal_accumulate(
    @builtin(global_invocation_id) gid:vec3u,
    @builtin(workgroup_id) wid:vec3u,
    @builtin(local_invocation_id) lid:vec3u,
    @builtin(local_invocation_index) lane:u32,
){
    let w=svgf.size.x;let h=svgf.size.y;
    let pixels=w*h;
    let aov=svgf.size.z*pixels;
    let n_f=max(f32(svgf.step.x),1.);
    let inv_n=1./n_f;
    let base_xy=vec2i(wid.xy*8u)-vec2i(1,1);

    // Cooperative load of 10x10 tile (100 texels across 64 threads -> 1-2 loads/thread).
    for(var pass_k=0u;pass_k<2u;pass_k++){
        let slot=lane+pass_k*64u;
        if slot<100u{
            let tx=i32(slot%10u);let ty=i32(slot/10u);
            let q=base_xy+vec2i(tx,ty);
            let j=svgf_index(q);
            let q_id=bitcast<u32>(pc_sums[aov+2u*pixels+j].z);
            let q_sky=q_id==0u;
            let q_g=pc_sums[aov+pixels+j];
            let q_n=select(svgf_safe_norm(q_g.xyz),vec3f(0.),q_sky);
            let q_z=max(svgf_finite1(q_g.w),1e-4);
            let q_ir=svgf_demod_pixel(j,pixels,aov,inv_n,q_sky);
            svgf_tile_a[slot]=vec4f(svgf_rgb_to_ycocg(q_ir),q_z);
            svgf_tile_b[slot]=vec2u(q_id,svgf_pack_oct(q_n));
        }
    }
    workgroupBarrier();

    if gid.x>=w||gid.y>=h{return;}
    let at=vec2i(gid.xy);
    let i=gid.y*w+gid.x;
    let lx=i32(lid.x)+1;let ly=i32(lid.y)+1;
    let c_slot=u32(ly*10+lx);

    let motion_rec=pc_sums[aov+2u*pixels+i];
    let c_b=svgf_tile_b[c_slot];
    let curr_id=c_b.x;
    let is_sky=curr_id==0u;
    let curr_n=select(svgf_unpack_oct(c_b.y),vec3f(0.),is_sky);
    let c_a=svgf_tile_a[c_slot];
    let curr_z=c_a.w;
    let exp_prev_z=svgf_finite1(motion_rec.w);
    var curr_irrad=svgf_ycocg_to_rgb(c_a.xyz);

    // Gentler-side screen-space depth gradient from SRAM tile.
    let zr=svgf_tile_a[u32(ly*10+lx+1)].w;
    let zl=svgf_tile_a[u32(ly*10+lx-1)].w;
    let zd=svgf_tile_a[u32((ly+1)*10+lx)].w;
    let zu=svgf_tile_a[u32((ly-1)*10+lx)].w;
    let dzx=select(curr_z-zl,zr-curr_z,abs(zr-curr_z)<abs(curr_z-zl));
    let dzy=select(curr_z-zu,zd-curr_z,abs(zd-curr_z)<abs(curr_z-zu));
    let fwidth_z=max(abs(dzx),abs(dzy));

    // Geometry-aware 3x3 YCoCg moments entirely from workgroup SRAM tile.
    var nb_m1=vec3f(0.);
    var nb_m2=vec3f(0.);
    var nb_cnt=0.;
    let use_clamp=(svgf.size.w&SVGF_FLAG_FIREFLY_CLAMP)!=0u;
    if use_clamp&&!is_sky{
        let z_nb_tol=max(fwidth_z*2.5,.02)+svgf.thresholds.z*max(curr_z,.1);
        for(var dy=-1;dy<=1;dy++){
            let row_o=(ly+dy)*10+lx;
            for(var dx=-1;dx<=1;dx++){
                let q=at+vec2i(dx,dy);
                if q.x<0||q.y<0||q.x>=i32(w)||q.y>=i32(h){continue;}
                let s=u32(row_o+dx);
                let qb=svgf_tile_b[s];
                if qb.x!=curr_id{continue;}
                let qa=svgf_tile_a[s];
                if abs(qa.w-curr_z)>z_nb_tol{continue;}
                if dot(curr_n,svgf_unpack_oct(qb.y))<.85{continue;}
                nb_m1+=qa.xyz;
                nb_m2+=qa.xyz*qa.xyz;
                nb_cnt+=1.;
            }
        }
        if nb_cnt>=3.{
            let inv_c=1./nb_cnt;
            nb_m1*=inv_c;
            let nb_std=sqrt(max(vec3f(0.),nb_m2*inv_c-nb_m1*nb_m1));
            let ff_hi=nb_m1.x+6.*max(nb_std.x,.25*max(nb_m1.x,.05)+.05);
            if c_a.x>ff_hi&&c_a.x>1e-4{
                curr_irrad*=ff_hi/c_a.x;
            }
            nb_m2=nb_std;
        }
    }

    // Back-project pixel via motion_aov into previous frame's history buffers.
    let reset=(svgf.size.w&SVGF_FLAG_RESET)!=0u;
    let size_f=vec2f(f32(w),f32(h));
    let motion=svgf_finite3(vec3f(motion_rec.xy,0.)).xy;
    let curr_uv=(vec2f(at)+.5)/size_f;
    let prev_uv=curr_uv-motion;
    let proj_ok=!reset&&all(prev_uv>=vec2f(0.))&&all(prev_uv<vec2f(1.))&&all(abs(motion)<vec2f(1.5))&&(is_sky||exp_prev_z>0.);

    var sum_irrad=vec3f(0.);
    var sum_moments=vec3f(0.);
    var sum_w=0.;

    if proj_ok{
        let prev_pos=prev_uv*size_f-.5;
        let base=vec2i(floor(prev_pos));
        let frac=clamp(prev_pos-vec2f(base),vec2f(0.),vec2f(1.));
        let z_tol=max(fwidth_z*2.5,.02)+svgf.thresholds.z*max(exp_prev_z,.1);
        for(var ty=0;ty<2;ty++){
            for(var tx=0;tx<2;tx++){
                let q=base+vec2i(tx,ty);
                if q.x<0||q.y<0||q.x>=i32(w)||q.y>=i32(h){continue;}
                let bw=select(1.-frac.x,frac.x,tx==1)*select(1.-frac.y,frac.y,ty==1);
                if bw<=1e-5{continue;}
                let j=u32(q.y)*w+u32(q.x);
                // Single-load packed guide check (oct_n, depth, id, hist_len) before loading radiance/moments!
                let h2=svgf_hist_in[2u*pixels+j];
                if bitcast<u32>(h2.z)!=curr_id{continue;}
                if !is_sky{
                    if abs(h2.y-exp_prev_z)>z_tol{continue;}
                    if dot(curr_n,svgf_unpack_oct(bitcast<u32>(h2.x)))<svgf.thresholds.y{continue;}
                }
                let h0=svgf_hist_in[j];
                let h1=svgf_hist_in[pixels+j];
                sum_irrad+=bw*max(vec3f(0.),svgf_finite3(h0.rgb));
                sum_moments+=bw*vec3f(max(0.,svgf_finite1(h1.x)),max(0.,svgf_finite1(h1.y)),max(1.,svgf_finite1(h2.w)));
                sum_w+=bw;
            }
        }
    }

    let curr_luma=pc_luma(curr_irrad);
    var out_irrad=curr_irrad;
    var out_m1=curr_luma;
    var out_m2=curr_luma*curr_luma;
    var hist_len=1.;
    var out_var=0.;

    if sum_w>1e-4{
        let inv_w=1./sum_w;
        var prev_irrad=sum_irrad*inv_w;
        let prev_m1=sum_moments.x*inv_w;
        let prev_m2=sum_moments.y*inv_w;
        hist_len=min(sum_moments.z*inv_w+1.,max(f32(svgf.step.w),1.));

        if use_clamp&&!is_sky&&nb_cnt>=3.{
            let gamma=max(svgf.thresholds.w,1.);
            let nb_std=nb_m2;
            let floor_y=.15*max(nb_m1.x,.05);
            let floor_c=.1*max(nb_m1.x,.05);
            let pad=max(nb_std*gamma,vec3f(floor_y,floor_c,floor_c));
            let bmin=nb_m1-pad;
            let bmax=nb_m1+pad;
            let prev_ycc=svgf_rgb_to_ycocg(prev_irrad);
            let cl_ycc=clamp(prev_ycc,bmin,bmax);
            let diff_y=abs(prev_ycc.x-cl_ycc.x);
            if diff_y>1e-4{
                prev_irrad=svgf_ycocg_to_rgb(cl_ycc);
                let rel_shift=diff_y/max(nb_m1.x+nb_std.x,.05);
                hist_len=max(1.,hist_len/(1.+rel_shift*2.));
            }
        }

        let alpha=max(svgf.weights.x,1./hist_len);
        let alpha_m=max(svgf.weights.y,1./hist_len);
        out_irrad=mix(prev_irrad,curr_irrad,alpha);
        out_m1=mix(prev_m1,curr_luma,alpha_m);
        out_m2=mix(prev_m2,curr_luma*curr_luma,alpha_m);
        out_var=max(0.,out_m2-out_m1*out_m1);
    }else if n_f>1.5{
        let alb=svgf_effective_albedo(i,pixels,aov,inv_n,is_sky);
        let alb_l=max(pc_luma(alb),.02);
        let raw_l2=max(0.,svgf_finite1(pc_sums[i].w*inv_n));
        out_var=max(0.,raw_l2/(alb_l*alb_l)-curr_luma*curr_luma)/max(n_f-1.,1.);
        if (svgf.size.w&SVGF_FLAG_STILL)!=0u{hist_len=4.;}
    }

    svgf_hist_out[i]=vec4f(svgf_finite3(out_irrad),max(0.,svgf_finite1(out_var)));
    svgf_hist_out[pixels+i]=vec4f(max(0.,svgf_finite1(out_m1)),max(0.,svgf_finite1(out_m2)),hist_len,bitcast<f32>(curr_id));
    svgf_hist_out[2u*pixels+i]=vec4f(bitcast<f32>(c_b.y),curr_z,bitcast<f32>(curr_id),hist_len);
}

// Pass 1b: Bilateral Spatial Variance & Pre-Filter Fallback when history_len < 4
// (Schied et al. 2017 Sec. 4.2: stabilizes frame 0 and newly disoccluded pixels).
@compute @workgroup_size(8,8)
fn pt_filter_moments(@builtin(global_invocation_id) gid:vec3u){
    let w=svgf.size.x;let h=svgf.size.y;
    if gid.x>=w||gid.y>=h{return;}
    let at=vec2i(gid.xy);
    let pixels=w*h;
    let i=gid.y*w+gid.x;

    let h0=svgf_hist_in[i];
    let h1=svgf_hist_in[pixels+i];
    let hist_len=h1.z;
    let center_id=bitcast<u32>(h1.w);
    // Of a still view one sample alone tells nothing yet and goes the way of a new pixel.
    let still=(svgf.size.w&SVGF_FLAG_STILL)!=0u&&hist_len>=4.;
    if center_id==0u||(hist_len>=4.&&!still){
        let v=max(0.,svgf_finite1(h1.y-h1.x*h1.x));
        svgf_dst[i]=vec4f(max(vec3f(0.),svgf_finite3(h0.rgb)),v);
        return;
    }

    let h2=svgf_hist_in[2u*pixels+i];
    let center_n=svgf_unpack_oct(bitcast<u32>(h2.x));
    let center_z=max(svgf_finite1(h2.y),1e-4);
    let zr=max(svgf_finite1(svgf_hist_in[2u*pixels+svgf_index(at+vec2i(1,0))].y),1e-4);
    let zl=max(svgf_finite1(svgf_hist_in[2u*pixels+svgf_index(at-vec2i(1,0))].y),1e-4);
    let zd=max(svgf_finite1(svgf_hist_in[2u*pixels+svgf_index(at+vec2i(0,1))].y),1e-4);
    let zu=max(svgf_finite1(svgf_hist_in[2u*pixels+svgf_index(at-vec2i(0,1))].y),1e-4);
    let dzx=select(center_z-zl,zr-center_z,abs(zr-center_z)<abs(center_z-zl));
    let dzy=select(center_z-zu,zd-center_z,abs(zd-center_z)<abs(center_z-zu));

    let radius=select(1,2,hist_len<2.||still);
    var sum_v=max(0.,svgf_finite1(h0.w));
    var sum_irrad=max(vec3f(0.),svgf_finite3(h0.rgb));
    var sum_m1=max(0.,svgf_finite1(h1.x));
    var sum_m2=max(0.,svgf_finite1(h1.y));
    var sum_w=1.;

    for(var dy=-radius;dy<=radius;dy++){
        for(var dx=-radius;dx<=radius;dx++){
            if dx==0&&dy==0{continue;}
            let q=at+vec2i(dx,dy);
            if q.x<0||q.y<0||q.x>=i32(w)||q.y>=i32(h){continue;}
            let j=u32(q.y)*w+u32(q.x);
            let q2=svgf_hist_in[2u*pixels+j];
            if bitcast<u32>(q2.z)!=center_id{continue;}
            let ndot=dot(center_n,svgf_unpack_oct(bitcast<u32>(q2.x)));
            if ndot<.8{continue;}
            let wn=pow(ndot,svgf.weights.w);
            let exp_z=center_z+dzx*f32(dx)+dzy*f32(dy);
            let sig_z=svgf.thresholds.x*(abs(dzx*f32(dx))+abs(dzy*f32(dy)))+.02*max(center_z,.1);
            let wz=exp(-abs(q2.y-exp_z)/max(sig_z,1e-5));
            let wt=wn*wz;
            if wt<1e-4{continue;}
            let q0=svgf_hist_in[j];
            let q1=svgf_hist_in[pixels+j];
            sum_irrad+=wt*max(vec3f(0.),svgf_finite3(q0.rgb));
            sum_m1+=wt*max(0.,svgf_finite1(q1.x));
            sum_m2+=wt*max(0.,svgf_finite1(q1.y));
            sum_v+=wt*max(0.,svgf_finite1(q0.w));
            sum_w+=wt;
        }
    }
    let inv_w=1./max(sum_w,1e-6);
    let m1=sum_m1*inv_w;
    let m2=sum_m2*inv_w;
    let spatial_var=max(0.,m2-m1*m1);
    if still{
        // The mean of the neighbours counts for as much as noise explains how they
        // differ, and only where noise shows. So real detail stays as it was traced,
        // and with more samples the picture comes to the traced one. The error is
        // taken over the neighbours too: few samples know their own badly.
        let near_v=sum_v*inv_w;
        let noise=near_v/max(m1*m1,1e-12);
        let share=clamp(near_v/max(spatial_var,1e-12),0.,1.)*noise/(noise+SVGF_PLAIN_NOISE*SVGF_PLAIN_NOISE);
        let own=max(vec3f(0.),svgf_finite3(h0.rgb));
        let v=max(near_v,svgf_finite1(h0.w));
        svgf_dst[i]=vec4f(mix(own,svgf_finite3(sum_irrad*inv_w),share),svgf_finite1(mix(v,max(v,4.*spatial_var),share)));
        return;
    }
    let boost=4./max(hist_len,1.);
    let var_out=max(max(0.,svgf_finite1(h0.w)),spatial_var*boost);
    svgf_dst[i]=vec4f(svgf_finite3(sum_irrad*inv_w),svgf_finite1(var_out));
}

// Pass 2: Multi-Iteration Variance-Guided A-Trous Wavelet Filter (step = 1, 2, 4, 8).
// Uses single-load packed guides (normal+depth+id in 16 B) + workgroup SRAM 3x3
// variance & depth-gradient pre-filtering + 3x3 B-spline wavelet kernel [1/4, 1/2, 1/4]
// across 4 cascaded levels (31x31 effective support) with sharp albedo_aov re-modulation.
@compute @workgroup_size(8,8)
fn pt_atrous_wavelet(
    @builtin(global_invocation_id) gid:vec3u,
    @builtin(workgroup_id) wid:vec3u,
    @builtin(local_invocation_id) lid:vec3u,
    @builtin(local_invocation_index) lane:u32,
){
    let w=svgf.size.x;let h=svgf.size.y;
    let pixels=w*h;
    let base_xy=vec2i(wid.xy*8u)-vec2i(1,1);

    // Cooperative 10x10 SRAM load for 3x3 Gaussian variance pre-filter and depth gradients.
    for(var pass_k=0u;pass_k<2u;pass_k++){
        let slot=lane+pass_k*64u;
        if slot<100u{
            let tx=i32(slot%10u);let ty=i32(slot/10u);
            let j=svgf_index(base_xy+vec2i(tx,ty));
            let qg=svgf_hist_in[2u*pixels+j];
            svgf_tile_a[slot]=vec4f(max(0.,svgf_finite1(svgf_src[j].w)),max(svgf_finite1(qg.y),1e-4),0.,0.);
            svgf_tile_b[slot]=vec2u(bitcast<u32>(qg.z),bitcast<u32>(qg.x));
        }
    }
    workgroupBarrier();

    if gid.x>=w||gid.y>=h{return;}
    let at=vec2i(gid.xy);
    let i=gid.y*w+gid.x;
    let aov=svgf.size.z*pixels;
    let inv_n=1./max(f32(svgf.step.x),1.);
    let step_sz=i32(max(svgf.step.y,1u));
    let is_final=(svgf.size.w&SVGF_FLAG_FINAL)!=0u;
    let do_remod=(svgf.size.w&SVGF_FLAG_REMODULATE)!=0u;

    let lx=i32(lid.x)+1;let ly=i32(lid.y)+1;
    let c_slot=u32(ly*10+lx);
    let c_b=svgf_tile_b[c_slot];
    let center_id=c_b.x;

    let c_val=svgf_src[i];
    let center_irrad=max(vec3f(0.),svgf_finite3(c_val.rgb));
    let center_var=max(0.,svgf_finite1(c_val.w));

    if center_id==0u{
        if is_final{
            svgf_dst[i]=vec4f(clamp(center_irrad,vec3f(0.),vec3f(65000.)),1.);
        }else{
            svgf_dst[i]=vec4f(center_irrad,center_var);
        }
        return;
    }

    let center_n=svgf_unpack_oct(c_b.y);
    let center_z=svgf_tile_a[c_slot].y;
    let center_l=pc_luma(center_irrad);

    // Gentler-side depth gradient & 3x3 Gaussian variance filter directly from SRAM tile.
    let zr=svgf_tile_a[u32(ly*10+lx+1)].y;
    let zl=svgf_tile_a[u32(ly*10+lx-1)].y;
    let zd=svgf_tile_a[u32((ly+1)*10+lx)].y;
    let zu=svgf_tile_a[u32((ly-1)*10+lx)].y;
    let dzx=select(center_z-zl,zr-center_z,abs(zr-center_z)<abs(center_z-zl));
    let dzy=select(center_z-zu,zd-center_z,abs(zd-center_z)<abs(center_z-zu));

    var sum_v=0.;
    var sum_vw=0.;
    for(var vy=-1;vy<=1;vy++){
        let row_o=(ly+vy)*10+lx;
        for(var vx=-1;vx<=1;vx++){
            let q=at+vec2i(vx,vy);
            if q.x<0||q.y<0||q.x>=i32(w)||q.y>=i32(h){continue;}
            let s=u32(row_o+vx);
            if svgf_tile_b[s].x!=center_id{continue;}
            let m=abs(vx)+abs(vy);
            let gwt=select(select(.25,.125,m==1),.0625,m==2);
            sum_v+=gwt*svgf_tile_a[s].x;
            sum_vw+=gwt;
        }
    }
    let filt_var=sum_v/max(sum_vw,1e-6);
    let phi_l=max(svgf.weights.z*sqrt(max(filt_var,0.)),1e-4);

    // 3x3 B-spline A-Trous kernel [1/4, 1/2, 1/4] (cascaded across steps 1, 2, 4, 8 -> 31x31 support)
    // with single-load packed guide rejection before radiance fetch.
    let w0=.25;
    var sum_irrad=center_irrad*w0;
    var sum_var=center_var*w0*w0;
    var sum_w=w0;

    for(var dy=-1;dy<=1;dy++){
        let ky=select(.5,.25,dy!=0);
        for(var dx=-1;dx<=1;dx++){
            if dx==0&&dy==0{continue;}
            let off=vec2i(dx*step_sz,dy*step_sz);
            let q=at+off;
            if q.x<0||q.y<0||q.x>=i32(w)||q.y>=i32(h){continue;}
            let j=u32(q.y)*w+u32(q.x);
            let qg=svgf_hist_in[2u*pixels+j];
            if bitcast<u32>(qg.z)!=center_id{continue;}
            let ndot=dot(center_n,svgf_unpack_oct(bitcast<u32>(qg.x)));
            if ndot<.85{continue;}
            let wn=pow(ndot,svgf.weights.w);
            let off_f=vec2f(f32(off.x),f32(off.y));
            let exp_z=center_z+dzx*off_f.x+dzy*off_f.y;
            let sig_z=svgf.thresholds.x*max(abs(dzx*off_f.x)+abs(dzy*off_f.y),.005*center_z)+.015*max(center_z,.1);
            let wz=exp(-abs(qg.y-exp_z)/max(sig_z,1e-5));
            let q_val=svgf_src[j];
            let q_irrad=max(vec3f(0.),svgf_finite3(q_val.rgb));
            let q_var=max(0.,svgf_finite1(q_val.w));
            let wl=exp(-abs(center_l-pc_luma(q_irrad))/phi_l);
            let kx=select(.5,.25,dx!=0);
            let wt=kx*ky*wn*wz*wl;
            sum_irrad+=wt*q_irrad;
            sum_var+=wt*wt*q_var;
            sum_w+=wt;
        }
    }

    let inv_w=1./max(sum_w,1e-6);
    let out_irrad=svgf_finite3(sum_irrad*inv_w);
    let out_var=max(0.,svgf_finite1(sum_var*inv_w*inv_w));

    if is_final{
        var final_rgb=out_irrad;
        if do_remod{
            let eff_alb=svgf_effective_albedo(i,pixels,aov,inv_n,false);
            final_rgb=out_irrad*eff_alb;
        }
        svgf_dst[i]=vec4f(clamp(svgf_finite3(final_rgb),vec3f(0.),vec3f(65000.)),1.);
    }else{
        svgf_dst[i]=vec4f(out_irrad,out_var);
    }
}
