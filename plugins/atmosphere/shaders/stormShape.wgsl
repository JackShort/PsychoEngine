// Broad footprint mirrors field.rs. Fine cellular erosion and non-rigid
// deformation live in feature coordinates. Neither depends on the camera.
fn wave(x:f32) -> f32 {
    return 2.*smoothstep(0.,1.,abs(2.*fract(x)-1.))-1.;
}
// Connected updrafts. A rising core overlaps smaller thermal cells,
// then spreads laterally beneath the authored cap. Evaluate once per
// refreshed voxel. Jitter and deformation remain locked to this cloud.
fn mergeCells(a:f32,b:f32) -> f32 {
    let r=max(.32-abs(a-b),0.);
    return max(a,b)+r*r*.78125;
}
// Parameters are uniform within each 8 x 8 tile. Stage eight ellipsoids
// cooperatively to avoid repeating seed hashing and trigonometry per voxel.
var<workgroup> lobe:array<vec4f,8>;
var<workgroup> stretch:array<f32,8>;
fn turret(l:u32,seed:u32,cap:f32) {
    let a=rand3(seed+919u+37u*l);
    let z=.236+.069*f32(l)+.09*(a.z-.5);
    let fan=1.+.84*cap*smoothstep(.5,.79,z);
    let centre=unit(f32(l)*2.399963+5.*rand1(seed)+.39*(a.x-.5))*(.344+.21*a.y)*fan;
    lobe[l]=vec4f(centre,z,1./((.306+.156*a.x)*fan));
    stretch[l]=1./(.173+.061*a.y);
}
fn towers(xz:vec2f,h:f32,cap:f32,warp:vec3f) -> f32 {
    let spread=smoothstep(.49,.79,h)*cap;
    let x=xz+warp.xz*.83;
    let height=h+.37*warp.y;
    let waist=.45+.07*wave(height+.46)+spread*.49;
    let stem=vec3f(x/waist,(height-.48)/.42);
    var plume=1.-dot(stem,stem);
    // A vertically staggered ring of eight turrets joined to the core.
    // oe:repeat 8 l
    let cell=lobe[l];
    let p=vec3f((x-cell.xy)*cell.w,(height-cell.z)*stretch[l]);
    plume=mergeCells(plume,1.-dot(p,p));
    // oe:end
    return plume;
}
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u,@builtin(local_invocation_index) lane:u32) {
    let k=132u+6u*gid.z;
    let refresh=cloudEnabled(gid.z) && !sameShape(gid.z);
    if (lane<8u && refresh && storm[k].y==4. && riseFactor(k)>0.) {
        turret(lane,u32(storm[k].z),storm[k+3u].x);
    }
    workgroupBarrier();
    if (!refresh){return;}
    let uvw=voxel(gid);
    let shape=u32(storm[k].y);
    let seed=storm[k].z;
    let s=seed/16777216.;
    let cover=storm[k+1u].w;
    let settings=storm[k+3u];
    let edge=max(.006,settings.z);
    let erosion=settings.y;
    let h=uvw.y;
    let xz=(2.*uvw.xz-1.)*broadening(k);
    let u=xz.x;
    let v=xz.y;
    let drift=settings.w*wave(s+.033*storm[3].z);
    let f=wave(s+u*1.5+.23*v+drift*.24);
    let g=wave(2.*s-u*.42+1.7*v);
    var coverage=cover;
    if (storm[k+5u].x>.5 && cover>0.) {
        coverage=smoothstep(-.5*edge,.5*edge,cover-.5+.32*f+.24*g);
    }
    let p=2.*h-1.;
    var footprint=1.-dot(xz,xz);
    var profile=.5;
    if (shape==1u) {
        footprint=1.-max(abs(u),abs(v));
        profile=0.;
    } else if (shape==3u) {
        footprint+=.15*wave(1.35*u+1.8*v+s);
        profile=1.;
    } else if (shape==4u) {
        footprint=1.-dot(xz,xz)*1.55;
        profile=.55;
    }
    let age=storm[3].z*settings.w;
    let rise=riseFactor(k);
    var domain=uvw*vec3f(1.18,.65,1.18);
    if (rise>0.) {
        let rate=mix(vec3f(1.18,.65,1.18),parcelRatio(k)*1.35,rise);
        domain=rollTower((uvw-.5)*rate,rise)+vec3f(.59,.325,.59);
    }
    let q=domain+rand3(u32(seed));
    let swell=turbulence(q*.54+vec3f(.005,-.009,.011)*age);
    let warp=.154*(swell.zyw-.5);
    let billow=turbulence(q+warp+vec3f(.011,-.02,.014)*age);
    let curl=turbulence(q*2.35-warp*1.51+vec3f(-.016,-.038,.011)*age);
    let field=.45*billow.y+.32*swell.y+.23*curl.y;
    let rough=1.5*(swell.x-.5)+.66*(billow.x-.5)+1.21*(field-.5);
    let anvil=settings.x*smoothstep(.58,.90,h)*1.45;
    var r=footprint+anvil+.09*(f+g)*erosion-p*p*profile;
    if (shape==4u && rise>0.) {
        let core=towers(xz,h,settings.x,warp);
        r=mix(r,core,rise);
    }
    let billows=.75*(swell.x-.5)+1.12*(billow.y-.5)+.84*(curl.y-.5)+.56*(billow.x-.5);
    let distortion=erosion*mix(rough+.24*(curl.w-.5),billows*1.08,rise);
    let horizontal=smoothstep(0.,edge,r+distortion);
    // Uneven condensation base and undercut billows. Vertical offsets
    // are inward, preserving the authored lower altitude as a hard bound.
    let base=erosion*mix(.48+.24*(g+f)+.51*(swell.y-.5),
                         .20+.086*(g+f)+.17*(swell.y-.5),rise);
    let bottom=smoothstep(0.,edge,h-max(0.,base-(.94-.68*rise)*distortion));
    let top=smoothstep(0.,edge,1.-h-max(0.,(.29-.135*rise)*erosion-distortion*(.89-.43*rise)));
    let envelope=min(min(h,1.-h),.5-max(abs(uvw.x-.5),abs(uvw.z-.5)));
    let occupancy=horizontal*bottom*top*smoothstep(0.,.056,envelope);
    let detail=.5+.26*f+.14*g+.10*wave(4.*h-2.15*v+u+s+drift);
    let erosionGain=clamp(1.-erosion*detail,0.,1.);
    let bands=2.8*rough+2.1*(curl.y-.5);
    let filaments=clamp(1.+erosion*mix(bands,4.6*billows+1.9*(curl.x-.5),rise),.03,1.74);
    var density=occupancy*coverage*erosionGain*filaments;
    if (rise>0.) {
        // Moist thermal cells condense around their cores. Drier channels
        // let shafts of directional light through without adding view samples.
        let vapour=.44*swell.z+.31*billow.x+.25*curl.x;
        let wet=smoothstep(.324,.59,vapour);
        density*=clamp(1.+rise*erosion*2.75*(wet-.414),.056,1.71);
    }
    textureStore(stormShape3D,texel(gid),vec4f(density,field,occupancy,curl.w));
}
