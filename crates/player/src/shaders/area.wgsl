// Area lights: rectangles and tubes, found through the same clusters as
// points. Diffuse light is exact for the shape: the irradiance of the
// rectangle's polygon or the tube's axis, clipped to the receiver's
// horizon. A highlight moves to the point of the source nearest the
// reflected ray, with the lobe normalized for the source's size, after
// Karis 2013. A sphere source keeps point diffuse and takes the same
// highlight. art::scene::Radiance packs the shape into a lamp.
const AREA_BIT:u32=512u;
struct Area { kind:u32, center:vec3f, normal:vec3f, x:vec3f, y:vec3f, half:vec2f }
fn lamp_kind(light:OESceneLamp)->u32{return u32(max(0.,floor(light.cone.z*.125)));}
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
// Vector irradiance of the rectangle per unit radiance at `p`. With `clip`
// the polygon first loses what lies below the plane through `p` normal to
// `n`, so its dot product with `n` is the exact irradiance there.
fn area_rect(a:Area,p:vec3f,n:vec3f,clip:bool)->vec3f{
    let c=a.center-p;
    let hx=a.x*a.half.x;let hy=a.y*a.half.y;
    var v=array<vec3f,4>(c+hx+hy,c-hx+hy,c-hx-hy,c+hx-hy);
    var w:array<vec3f,5>;
    var count=0u;
    for(var i=0u;i<4u;i++){
        let e=v[i];let g=v[(i+1u)%4u];
        let de=select(1.,dot(e,n),clip);let dg=select(1.,dot(g,n),clip);
        if de>=0.{w[count]=e;count+=1u;}
        if (de>=0.)!=(dg>=0.){w[count]=e+(g-e)*(de/(de-dg));count+=1u;}
    }
    var sum=vec3f(0.);
    for(var i=0u;i<count;i++){sum+=area_edge(w[i],w[(i+1u)%count]);}
    // Light arrives against the panel's normal: orient the sum that way.
    return .5*sum*select(1.,-1.,dot(sum,a.normal)>0.);
}
// Irradiance along `n` from a line of unit intensity per unit length
// times its length, from end `e0` to end `e1` relative to the receiver,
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
    var e0=a.center-a.x*a.half.x-p;
    var e1=a.center+a.x*a.half.x-p;
    if plain{
        let d0=dot(e0,n);let d1=dot(e1,n);
        if d0<=0.&&d1<=0.{return vec4f(0.);}
        if d0<0.{e0=e0+(e1-e0)*(d0/(d0-d1));}
        if d1<0.{e1=e1+(e0-e1)*(d1/(d1-d0));}
    }
    // An isotropic line of intensity I in all carries I/length per metre.
    let mid=e0/max(length(e0),1e-6)+e1/max(length(e1),1e-6);
    let wi=select(normalize(a.center-p),normalize(mid),dot(mid,mid)>1e-8);
    if plain{
        return vec4f(wi,area_line(e0,e1,n,a.half.y)/max(dot(wi,n),1e-3));
    }
    return vec4f(wi,area_line(e0,e1,wi,a.half.y));
}
struct Glint { l:vec3f, scale:f32 }
// The highlight of an area or sphere source for reflected ray `r`: the
// direction to the source's point nearest the ray and the normalization of
// a lobe of roughness `rough` widened by the source's angular size along
// each of its extents. The light sent along that direction is the source's
// whole radiance times solid angle, which lamp_sample already holds; the
// nearest point alone would overstate a long source seen off its centre.
// An anisotropic lobe passes its stretched tangent and width in `lobe` and
// the narrow direction in `across`; each extent then widens the lobe by its
// width along that extent. `lobe.w` zero keeps the round lobe.
fn glint_alpha(e:vec3f,alpha:f32,lobe:vec4f,across:vec3f)->f32{
    if lobe.w<=alpha{return alpha;}
    let d=vec2f(dot(e,lobe.xyz),dot(e,across));
    // The lobe's radius along the extent; an extent along the normal keeps
    // the narrow width.
    return (length(d)+1e-4)/(length(d/vec2f(lobe.w,alpha))+1e-4/alpha);
}
fn area_glint(light:OESceneLamp,p:vec3f,r:vec3f,rough:f32,lobe:vec4f,across:vec3f)->Glint{
    let a=lamp_area(light);
    let alpha=max(.034,rough*rough);
    let c=a.center-p;
    var point=c;
    var scale=1.;
    if a.kind==1u{
        // Where the ray meets the panel's plane, else the ray's point
        // nearest the centre, kept inside the panel.
        let along=dot(r,a.normal);
        let t=dot(c,a.normal)/select(along,-1.,abs(along)<1e-6);
        let hit=select(r*max(0.,dot(c,r)),r*t,t>0.&&abs(along)>=1e-6)-c;
        point=c+a.x*clamp(dot(hit,a.x),-a.half.x,a.half.x)+a.y*clamp(dot(hit,a.y),-a.half.y,a.half.y);
        let dist=max(length(point),1e-4);
        let ax=glint_alpha(a.x,alpha,lobe,across);let ay=glint_alpha(a.y,alpha,lobe,across);
        scale=ax/min(1.,ax+a.half.x/(2.*dist))*ay/min(1.,ay+a.half.y/(2.*dist));
    }else{
        var radius=a.half.y;
        if a.kind==2u{
            let ld=a.x*(2.*a.half.x);
            let l0=c-.5*ld;
            let rl=dot(r,ld);
            let t=sat((dot(r,l0)*rl-dot(l0,ld))/max(dot(ld,ld)-rl*rl,1e-8));
            point=l0+ld*t;
            let ax=glint_alpha(a.x,alpha,lobe,across);
            scale=ax/min(1.,ax+a.half.x/(2.*max(length(point),1e-4)));
        }
        let toward=dot(point,r)*r-point;
        point+=toward*sat(radius/max(length(toward),1e-6));
        let wide=radius/(2.*max(length(point),1e-4));
        let along=max(alpha,lobe.w);
        scale*=alpha/min(1.,alpha+wide)*along/min(1.,along+wide);
    }
    return Glint(normalize(point),scale);
}
