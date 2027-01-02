// Area lights: rectangles and tubes, found through the same clusters as
// points. Diffuse light is exact for the shape: the irradiance of the
// rectangle's polygon or the tube's axis, clipped to the receiver's
// horizon. Their highlights integrate the engine's lobe over the source as
// a linearly transformed cosine (Heitz et al. 2016), from a table fitted to
// specular() by examples/fit_area_lobe.rs. A sphere source keeps point
// diffuse, and its highlight moves to the sphere's point nearest the
// reflected ray, with the lobe normalized for its size, after Karis 2013.
// art::scene::Radiance packs the shape into a lamp.
const AREA_BIT:u32=512u;
struct Area { kind:u32, center:vec3f, normal:vec3f, x:vec3f, y:vec3f, half:vec2f }
// The shape sits below a spot's profile code (sources.wgsl).
fn lamp_kind(light:OESceneLamp)->u32{return u32(max(0.,floor(light.cone.z*.125)))&7u;}
// A rectangle's normal is `direction`, its half sides `direction.w` and
// `cone.w`, its width axis an angle about the normal in the basis that
// art::scene::basis builds. A tube's axis is `direction`, its half length
// `direction.w` and its radius `cone.w`. A sphere's radius is `cone.w`.
fn lamp_area(light:OESceneLamp)->Area{
    var a:Area;
    a.kind=lamp_kind(light);
    a.center=light.pos_radius.xyz;
    a.normal=light.direction.xyz;
    a.x=light.direction.xyz;
    a.half=vec2f(light.direction.w,light.cone.w);
    if a.kind==1u{
        let n=a.normal;
        let s=select(-1.,1.,n.z>=0.);
        let k=-1./(s+n.z);
        let b=n.x*n.y*k;
        let angle=light.cone.z-8.;
        a.x=vec3f(1.+s*n.x*n.x*k,s*b,-s*n.x)*cos(angle)+vec3f(b,s+n.y*n.y*k,-n.y)*sin(angle);
        a.y=cross(a.x,n);
    }
    return a;
}
// Vector irradiance of the edge from `a` to `b` seen from the origin, per
// unit radiance and before the factor one half.
fn area_edge(a:vec3f,b:vec3f)->vec3f{
    let c=cross(a,b);
    let s=length(c);
    return select(vec3f(0.),c*(atan2(s,dot(a,b))/s),s>1e-12);
}
// Integrate vertices in clipping order. Only the first and the most recent
// vertex are needed to close the loop, so no pixel needs a scratch array of
// clipped vertices or a variable remainder to look up the following vertex.
struct AreaChain { first:vec3f, last:vec3f, sum:vec3f, started:bool }
fn area_append(chain:ptr<function,AreaChain>,p:vec3f){
    if (*chain).started{
        (*chain).sum+=area_edge((*chain).last,p);
    }else{
        (*chain).first=p;
        (*chain).started=true;
    }
    (*chain).last=p;
}
fn area_clip_edge(chain:ptr<function,AreaChain>,a:vec3f,b:vec3f,da:f32,db:f32){
    if da>=0.{area_append(chain,a);}
    if (da>=0.)!=(db>=0.){area_append(chain,a+(b-a)*(da/(da-db)));}
}
// With `clip` the polygon loses what lies below the plane normal to `n`.
// Its dot product with `n` is the exact irradiance there.
fn area_poly(corners:array<vec3f,4>,n:vec3f,clip:bool)->vec3f{
    let a=corners[0];let b=corners[1];let c=corners[2];let d=corners[3];
    let h=select(vec4f(1.),vec4f(dot(a,n),dot(b,n),dot(c,n),dot(d,n)),clip);
    let above=h>=vec4f(0.);
    if all(above){
        return .5*(area_edge(a,b)+area_edge(b,c)+area_edge(c,d)+area_edge(d,a));
    }
    if !any(above){return vec3f(0.);}
    var chain:AreaChain;
    area_clip_edge(&chain,a,b,h.x,h.y);
    area_clip_edge(&chain,b,c,h.y,h.z);
    area_clip_edge(&chain,c,d,h.z,h.w);
    area_clip_edge(&chain,d,a,h.w,h.x);
    return .5*(chain.sum+area_edge(chain.last,chain.first));
}
// The power per metre of a tube stays constant when the horizon cuts
// through it. Both the irradiance and the highlight see the same segment.
struct TubeSpan { e0:vec3f, e1:vec3f, fraction:f32 }
fn tube_span(c:vec3f,hx:vec3f,n:vec3f,clip:bool)->TubeSpan{
    let e0=c-hx;let e1=c+hx;
    if clip{
        let d0=dot(e0,n);let d1=dot(e1,n);
        if d0<=0.&&d1<=0.{return TubeSpan(e0,e0,0.);}
        if d0<0.{
            let t=d1/(d1-d0);
            return TubeSpan(e1-hx*(2.*t),e1,t);
        }
        if d1<0.{
            let t=d0/(d0-d1);
            return TubeSpan(e0,e0+hx*(2.*t),t);
        }
    }
    return TubeSpan(e0,e1,1.);
}
// Corners relative to `p` of what a surface sees: a rectangle's panel, or
// for a tube a ribbon along its axis turned to face `p`. The ribbon is the
// tube's width where `p` sees it broadside and widens toward each end by
// one over the sine of the angle there, so that it subtends what the
// isotropic line of area_light does.
fn area_corners(a:Area,p:vec3f,n:vec3f,clip:bool)->array<vec3f,4>{
    let c=a.center-p;
    let hx=a.x*a.half.x;
    if a.kind==1u{
        let hy=a.y*a.half.y;
        return array<vec3f,4>(c+hx+hy,c-hx+hy,c-hx-hy,c+hx-hy);
    }
    let side=cross(a.x,c);
    let b=side/max(length(side),1e-8);
    let span=tube_span(c,hx,n,clip);
    let e0=span.e0;let e1=span.e1;
    let r=max(a.half.y,1e-3);
    let w0=r/max(length(cross(a.x,e0))/max(length(e0),1e-6),.1);
    let w1=r/max(length(cross(a.x,e1))/max(length(e1),1e-6),.1);
    return array<vec3f,4>(e1+b*w1,e0+b*w0,e0-b*w0,e1-b*w1);
}
// Vector irradiance of the rectangle per unit radiance at `p`, clipped to
// the horizon of `n` with `clip`.
fn area_rect(a:Area,p:vec3f,n:vec3f,clip:bool)->vec3f{
    let sum=area_poly(area_corners(a,p,n,clip),n,clip);
    // Light arrives against the panel's normal: orient the sum that way.
    return sum*select(1.,-1.,dot(sum,a.normal)>0.);
}
// Irradiance along `n` from a segment of unit total intensity,
// from end `e0` to end `e1` relative to the receiver,
// both above its horizon. A tube of radius `r` bounds the near field.
fn area_line(e0:vec3f,e1:vec3f,n:vec3f,r:f32)->f32{
    let l0=max(length(e0),1e-6);let l1=max(length(e1),1e-6);
    return max(0.,dot(n,e0)/l0+dot(n,e1)/l1)/max(l0*l1+dot(e0,e1),2.*r*r+1e-6);
}
// Direction and magnitude, per unit intensity, of the light from an area
// source. In `plain` mode the magnitude times the cosine of the direction to
// `n` is the exact irradiance on that side. Otherwise it is the unclipped
// vector irradiance, for fibres and skin that wrap light around the
// terminator. The magnitude is zero behind a one-sided panel.
fn area_light(a:Area,p:vec3f,n:vec3f,plain:bool)->vec4f{
    if a.kind==1u{
        if dot(p-a.center,a.normal)<=0.{return vec4f(0.);}
        // One side of a Lambertian panel of area 4xy carries the flux of an
        // isotropic point of intensity I: its radiance is I/(xy).
        let v=area_rect(a,p,n,plain)/max(a.half.x*a.half.y,1e-8);
        let m=length(v);
        return vec4f(v/max(m,1e-20),m);
    }
    let span=tube_span(a.center-p,a.x*a.half.x,n,plain);
    if span.fraction<=0.{return vec4f(0.);}
    let e0=span.e0;let e1=span.e1;
    // An isotropic line of intensity I in all carries I/length per metre.
    let mid=e0/max(length(e0),1e-6)+e1/max(length(e1),1e-6);
    let wi=select(normalize(a.center-p),normalize(mid),dot(mid,mid)>1e-8);
    if plain{
        return vec4f(wi,span.fraction*area_line(e0,e1,n,a.half.y)/max(dot(wi,n),1e-3));
    }
    return vec4f(wi,area_line(e0,e1,wi,a.half.y));
}
// The highlight table: AREA_LOBE_SIZE squared cells, roughness across and
// sqrt(1 - n.v) down, each the inverse matrix of the transformed cosine,
// with m11 = 1, the lobe's reflectance and its Schlick part, and the
// reflectance under specular()'s clamp, as half floats. It rides at the
// end of the local shadow book.
const AREA_LOBE_SIZE:u32=24u;
// `inv` holds m00, m20, m02 and m22.
struct AreaLobe { inv:vec4f, reflectance:f32, schlick:f32, clamped:f32 }
fn area_lobe(rough:f32,nv:f32)->AreaLobe{
    let at=vec2f(sat(rough),sqrt(1.-sat(nv)))*f32(AREA_LOBE_SIZE-1u);
    let i=min(vec2u(at),vec2u(AREA_LOBE_SIZE-2u));
    let t=at-vec2f(i);
    var m=vec4f(0.);var e=vec3f(0.);
    for(var k=0u;k<4u;k++){
        let o=vec2u(k&1u,k>>1u);
        let w=select(1.-t.x,t.x,o.x==1u)*select(1.-t.y,t.y,o.y==1u);
        let c=lamp_tables.lobes[(i.y+o.y)*AREA_LOBE_SIZE+i.x+o.x];
        m+=w*vec4f(unpack2x16float(c.x),unpack2x16float(c.y));
        e+=w*vec3f(unpack2x16float(c.z),unpack2x16float(c.w).x);
    }
    return AreaLobe(m,e.x,e.y,e.z);
}
fn area_transform(p:vec3f,t1:vec3f,t2:vec3f,n:vec3f,m:vec4f)->vec3f{
    let c=vec3f(dot(p,t1),dot(p,t2),dot(p,n));
    return vec3f(m.x*c.x+m.z*c.z,c.y,m.y*c.x+m.w*c.z);
}
// The highlight of a rectangle or tube per unit of the radiance lamp_sample
// returns for it: the lobe integrated over the source's corners as a
// transformed cosine, over the irradiance the same corners give, so the
// shadow, window and power in that radiance carry over. The Fresnel factor
// is Schlick's at the half vector of the direction the lobe meets the
// source from, moving to the table's mean over the lobe as the source
// covers more of it. specular() clamps lobe times Fresnel at 4, which
// only a metal reaches: the clamped reflectance bounds the result. With
// `axis.w` the lobe stretches along `axis` as gloss_lobe's does: the
// source squeezes across the reflected ray by as much, which keeps the
// lobe's energy.
fn area_gloss(light:OESceneLamp,p:vec3f,n:vec3f,v:vec3f,f0:vec3f,rough:f32,axis:vec4f,plain:bool)->vec3f{
    let a=lamp_area(light);
    var corners=area_corners(a,p,n,plain);
    let diffuse=length(area_poly(corners,n,true));
    if diffuse<=1e-12{return vec3f(0.);}
    if axis.w>0.{
        let alpha=max(.034,rough*rough);
        let r=reflect(-v,n);
        let t=axis.xyz-n*dot(axis.xyz,n);
        let across=normalize(t-r*dot(t,r)+vec3f(1e-12,0.,0.));
        let squeeze=alpha/mix(alpha,1.,axis.w*axis.w)-1.;
        corners[0]+=across*(squeeze*dot(across,corners[0]));
        corners[1]+=across*(squeeze*dot(across,corners[1]));
        corners[2]+=across*(squeeze*dot(across,corners[2]));
        corners[3]+=across*(squeeze*dot(across,corners[3]));
    }
    // A frame of the normal and the view's part across it.
    var tv=v-n*dot(n,v);
    if dot(tv,tv)<1e-8{tv=cross(n,select(vec3f(1.,0.,0.),vec3f(0.,0.,1.),abs(n.x)>.9));}
    let t1=normalize(tv);let t2=cross(n,t1);
    let lobe=area_lobe(rough,dot(n,v));
    let m=lobe.inv;
    corners[0]=area_transform(corners[0],t1,t2,n,m);
    corners[1]=area_transform(corners[1],t1,t2,n,m);
    corners[2]=area_transform(corners[2],t1,t2,n,m);
    corners[3]=area_transform(corners[3],t1,t2,n,m);
    let vector=area_poly(corners,vec3f(0.,0.,1.),true);
    let share=abs(vector.z)/PI;
    if share<=0.||lobe.reflectance<=0.{return vec3f(0.);}
    // Back through the matrix, its inverse times the determinant: where
    // the lobe meets the source from.
    let u=vector*sign(vector.z);
    let det=m.x*m.w-m.z*m.y;
    let toward=normalize(vec3f(m.w*u.x-m.z*u.z,det*u.y,m.x*u.z-m.y*u.x)*sign(det));
    let view=vec3f(dot(v,t1),0.,dot(v,n));
    let weight=pow(1.-sat(dot(view,normalize(view+toward))),5.);
    let fresnel=f0+(1.-f0)*mix(weight,lobe.schlick/lobe.reflectance,sat(share));
    return min(fresnel*lobe.reflectance,vec3f(lobe.clamped))*(share/diffuse);
}
struct Glint { l:vec3f, scale:f32 }
// The highlight of a sphere source for reflected ray `r`: the direction to
// the sphere's point nearest the ray and the normalization of a lobe of
// roughness `rough` widened by the sphere's angular size. The light sent
// along that direction is the sphere's whole radiance times solid angle,
// which lamp_sample already holds. An anisotropic lobe passes its width
// along its stretch in `stretch`, and the sphere widens that axis from
// there; zero keeps the round lobe.
fn area_glint(light:OESceneLamp,p:vec3f,r:vec3f,rough:f32,stretch:f32)->Glint{
    let alpha=max(.034,rough*rough);
    let c=light.pos_radius.xyz-p;
    let radius=light.cone.w;
    let toward=dot(c,r)*r-c;
    let point=c+toward*sat(radius/max(length(toward),1e-6));
    let wide=radius/(2.*max(length(point),1e-4));
    let along=max(alpha,stretch);
    return Glint(normalize(point),alpha/min(1.,alpha+wide)*along/min(1.,along+wide));
}
