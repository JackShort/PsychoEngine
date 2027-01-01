// Draws the strands and drops of liquid emitters into the images that liquid_surface.wgsl shades.
//
// Two passes draw both. `front` keeps the nearest surface and the light around it. `body` adds up
// everything that lies close behind that surface, so that the normals of pieces that touch run into
// one another, and the gap between two that nearly touch closes.
@group(1) @binding(1) var opaque:texture_depth_2d;
@group(1) @binding(2) var nearest:texture_depth_2d;
@group(1) @binding(9) var<storage,read> strands:array<Strand>;
@group(1) @binding(10) var<storage,read> drops:array<Drop>;

struct Seat{@builtin(position) pos:vec4f,@location(0) @interpolate(flat) id:u32}
fn seat(p:vec2f,id:u32)->Seat{return Seat(vec4f(p/f.screen.xy*vec2f(2.,-2.)+vec2f(-1.,1.),.5,1.),id);}
@vertex fn strand_seat(@builtin(vertex_index) corner:u32,@builtin(instance_index) id:u32)->Seat{
    if id>=arrayLength(&strands){return Seat(vec4f(0.,0.,-1.,1.),0u);}
    let s=strands[id];
    let way=s.ends.zw-s.ends.xy;
    let long=length(way);
    let dir=select(vec2f(1.,0.),way/long,long>1e-3);
    let left=vec4f(unpack2x16float(s.left.x),unpack2x16float(s.left.y));
    let right=vec4f(unpack2x16float(s.right.x),unpack2x16float(s.right.y));
    let join=liquids[s.row].size.z;
    let scale=mix(vec4f(s.size.x*s.inverse.x),vec4f(s.size.y*s.inverse.y),vec4f(0.,1./3.,2./3.,1.))*f.lens.x;
    // To either side of the axis, at the four places.
    let half=max(.5*(left+right)*scale*1.08,vec4f(LEAST))*join+1.;
    let shift=.5*(right-left)*scale;
    let on_left=(corner&1u)==0u;
    let far=select(half-shift,half+shift,on_left);
    var ends=vec2f(max(far.x,far.y),max(far.z,far.w));
    ends=max(ends,vec2f(1.5*far.y-.5*ends.y,1.5*far.z-.5*ends.x));
    let second=corner>=2u;
    let reach=select(ends.x,ends.y,second);
    // A joint cuts the piece at a slant. An open end is round.
    let cut=unpack2x16snorm(select(s.joints.x,s.joints.y,second));
    let slant=abs(dir.x*cut.y-dir.y*cut.x)/max(dot(dir,cut),.05);
    let extra=select(max(half.x,half.w)*1.05,slant*max(half.x,half.w)+max(slant*abs(shift.x),slant*abs(shift.w))+.75,any(cut!=vec2f(0.)));
    let side=vec2f(-dir.y,dir.x)*select(1.,-1.,on_left);
    return seat(select(s.ends.xy-dir*extra,s.ends.zw+dir*extra,second)+side*reach,id);
}
@vertex fn drop_seat(@builtin(vertex_index) corner:u32,@builtin(instance_index) id:u32)->Seat{
    if id>=arrayLength(&drops){return Seat(vec4f(0.,0.,-1.,1.),0u);}
    let d=drops[id];
    let size=unpack2x16float(d.size);
    let own=normalize(unpack2x16snorm(d.axis));
    let join=liquids[d.bow_row>>16u].size.z;
    let wide=max(size.x*f.lens.x*d.inverse,LEAST);
    let bow=abs(unpack2x16snorm(d.bow_row).x);
    let along=own*(wide*size.y*join+.75);
    let across=vec2f(-own.y,own.x)*(wide*(1.45*join+bow*join*join)+.75);
    return seat(d.at+along*select(-1.,1.,(corner&1u)!=0u)+across*select(-1.,1.,corner>=2u),id);
}
fn lattice(seed:u32,p:vec2f)->f32{
    let i=vec2i(floor(p));
    let w=fract(p);
    let u=w*w*(3.-2.*w);
    let c=vec2u(i);
    let n=c.x*7919u+c.y*104729u;
    return mix(mix(draw1(seed^n),draw1(seed^(n+7919u)),u.x),mix(draw1(seed^(n+104729u)),draw1(seed^(n+112648u)),u.x),u.y);
}
// Ripples on a strand. Their lattice lies at a slant, so that they do not stand across it in rows.
fn waves(seed:u32,p:vec2f)->f32{
    return lattice(seed,vec2f(.8*p.x+.6*p.y,.8*p.y-.6*p.x)+vec2f(0.,4096.));
}
// A piece or a drop at one pixel.
struct Touch{
    hit:bool,
    core:bool,    // within it, and not only near it
    depth:f32,    // of its surface along the view axis, in metres
    weight:f32,   // 1 at the edge of one that stands alone
    normal:vec2f, // to the right and up in the view
    along:f32,    // from its first end to the second
    radius:f32,
    thick:f32,    // metres of liquid
    cover:f32,    // share of the pixel that it fills
    skin:f32,     // 1 in the thin middle of a sheet
    over:f32,     // from the middle across it, in radii of the strand
}
// A smooth curve through four places a third of the way apart and one beyond each end, with its slope.
fn curve(k:vec4f,ends:vec2f,t:f32)->vec2f{
    var p=vec4f(ends.x,k.xyz);
    if t>=2./3.{p=vec4f(k.yzw,ends.y);}else if t>=1./3.{p=k;}
    let w=fract(min(t*3.,2.99999));
    let a=p.w-p.x+3.*(p.y-p.z);
    let b=2.*p.x-5.*p.y+4.*p.z-p.w;
    let c=p.z-p.x;
    return vec2f(p.y+.5*w*(c+w*(b+w*a)),1.5*(c+w*(2.*b+w*3.*a)));
}
fn touch_strand(v:Strand,p:vec2f,reach:f32)->Touch{
    var out:Touch;
    let pa=v.ends.xy;
    let pb=v.ends.zw;
    let ab=pb-pa;
    let dir=select(vec2f(1.,0.),ab/max(length(ab),1e-4),dot(ab,ab)>1e-6);
    let before=select(dir,unpack2x16snorm(v.joints.x),v.joints.x!=0u);
    let after=select(dir,unpack2x16snorm(v.joints.y),v.joints.y!=0u);
    // The place along the piece is 0 on the line that it shares with the one before it and 1 on that
    // with the one after it, so that their outlines meet all across.
    let from_a=dot(p-pa,before);
    let to_b=dot(pb-p,after);
    if (v.joints.x!=0u&&from_a<0.)||(v.joints.y!=0u&&to_b<=0.){return out;}
    let s=sat(from_a/max(from_a+to_b,1e-4));
    let inverse=mix(v.inverse.x,v.inverse.y,s);
    let t=s*v.inverse.y/inverse;
    let one=curve(vec4f(unpack2x16float(v.left.x),unpack2x16float(v.left.y)),unpack2x16float(v.beyond.x),t);
    let two=curve(vec4f(unpack2x16float(v.right.x),unpack2x16float(v.right.y)),unpack2x16float(v.beyond.y),t);
    let edges=vec2f(one.x,two.x);
    let half=.5*(edges.x+edges.y);
    if half<=.02{return out;}
    let size=mix(v.size.x,v.size.y,t);
    let r=size*half;
    let px=r*f.lens.x*inverse;
    let wide=max(px,LEAST);
    // Across the strand, turned evenly from one joint to the next.
    let flow=normalize(before*(1.-t)*(1.-t)+dir*(2.*t*(1.-t)+1e-3)+after*t*t);
    let side=vec2f(-flow.y,flow.x);
    // From the middle of the liquid here: along the axis past its ends, and across it.
    let off=p-(pa+ab*s);
    let across=(dot(off,side)-.5*(edges.y-edges.x)*size*f.lens.x*inverse)/wide;
    let past=(min(from_a,0.)-min(to_b,0.))/wide;
    // A wide band has thick rims and a thin skin between them, which opens in holes.
    let rim=select(clamp(.5*size/max(r,1e-5),.2,1.),1.,px<LEAST*2.||half<.75);
    let e=(abs(across)-(1.-rim))/rim;
    let skin=e<0.&&rim<1.;
    let film=sat(-e);
    var d=length(vec2f(past/rim,select(max(e,0.),e,past==0.||rim>=1.)));
    var hole=0.;
    if skin{
        let worn=unpack2x16float(v.worn);
        let at=vec2f((f32(v.at_gain>>16u)+t)*2.3,across*half*1.1+9.);
        hole=lattice(v.seed^40503u,at)-mix(-.1,.85,mix(worn.x,worn.y,t));
        d=min(d,max(clamp(1.-hole*5.,0.,3.),abs(past)/rim));
    }
    if d>=reach{return out;}
    out.hit=true;
    out.core=d<=1.;
    let rim_r=size*mix(min(half,1.),.5,sat((1.-rim)*2.));
    let ball=sqrt(max(0.,1.-sq(length(vec2f(past/rim,e)))));
    let sheet=select(0.,.05*size*sat(hole*4.)*min(film*4.,1.),skin);
    let high=sqrt(sq(rim_r*ball)+sheet*sheet);
    // Outside, the surface falls back behind the axis, so that it never covers what is behind it.
    out.depth=1./inverse-select(-(d-1.)*2.5*rim_r,high,out.core);
    let fall=1.-d*d/(reach*reach);
    let edge=1.-1./(reach*reach);
    out.weight=fall*fall/(edge*edge)*f32(v.at_gain&0xffffu)/65535.;
    // It slopes where it widens, and toward its rims.
    let share=sq(rim_r*ball)/max(high*high,1e-12);
    let slope=clamp(.5*(one.y+two.y)*size*f.lens.x*inverse/max(length(ab),.3*px),-1.2,1.2)*ball*select(1.,0.,skin);
    var n=side*(clamp(e,-1.,1.)*sign(across)*share)+dir*(past/rim-slope);
    // A skin bulges a little between its rims.
    if skin{n+=side*(.45*across*film);}
    if !out.core{n=(dir*past/rim+side*(e*sign(across)))*(.985/max(d,1e-4));}
    n*=min(1.,.985/max(length(n),1e-4));
    out.normal=n*vec2f(1.,-1.);
    out.along=t;
    out.radius=rim_r;
    out.thick=select(.35*rim_r*fall,2.*max(high,.04*rim_r),out.core);
    out.cover=px/wide;
    out.skin=select(0.,sat(film*3.),skin);
    out.over=across*half;
    return out;
}
fn touch_drop(v:Drop,p:vec2f,reach:f32)->Touch{
    var out:Touch;
    let size=unpack2x16float(v.size);
    let own=normalize(unpack2x16snorm(v.axis));
    let over=vec2f(-own.y,own.x);
    let px=size.x*f.lens.x*v.inverse;
    let wide=max(px,LEAST);
    let off=p-v.at;
    // Thick at one end, thin at the other.
    let along=dot(off,own)/(wide*size.y);
    let across=(dot(off,over)/wide+unpack2x16snorm(v.bow_row).x*(along*along-.3))/(1.-.45*clamp(along,-1.,1.));
    let d=length(vec2f(along,across));
    if d>=reach{return out;}
    out.hit=true;
    out.core=d<=1.;
    let ball=sqrt(max(0.,1.-d*d));
    out.depth=1./v.inverse-select(-(d-1.)*2.5*size.x,size.x*ball,out.core);
    let fall=1.-d*d/(reach*reach);
    let edge=1.-1./(reach*reach);
    out.weight=fall*fall/(edge*edge);
    var n=own*along+over*across;
    n*=min(1.,.985/max(length(n),1e-4));
    out.normal=n*vec2f(1.,-1.);
    out.radius=size.x;
    out.thick=select(.35*size.x*fall,2.*size.x*max(ball,.04),out.core);
    out.cover=px/wide*min(1.,px*size.y/LEAST);
    return out;
}
fn hidden(px:vec2f,axial:f32)->bool{return axial>camera_axial(textureLoad(opaque,vec2i(px),0));}
// A discarded pixel would still run what follows, so each of these returns.
struct Front{@location(0) owner:u32,@builtin(frag_depth) depth:f32}
fn front_of(got:Touch,owner:u32)->Front{
    return Front(owner,depth_of(got.depth)*select(OUTSKIRTS,1.,got.core));
}
@fragment fn strand_front(v:Seat)->Front{
    let s=strands[v.id];
    let got=touch_strand(s,v.pos.xy,liquids[s.row].size.z);
    if !got.hit||hidden(v.pos.xy,got.depth){discard;return Front(0u,0.);}
    return front_of(got,owner_of(s.air,s.row));
}
@fragment fn drop_front(v:Seat)->Front{
    let s=drops[v.id];
    let got=touch_drop(s,v.pos.xy,liquids[s.bow_row>>16u].size.z);
    if !got.hit||hidden(v.pos.xy,got.depth){discard;return Front(0u,0.);}
    return front_of(got,owner_of(s.air,s.bow_row>>16u));
}
struct Body{
    @location(0) surface:vec4f, // weighted distance behind the nearest surface, normal, weight
    @location(1) inside:vec4f,  // metres of liquid, weighted movement, weighted cover
}
// How far `got` lies behind the nearest surface, in metres, and what share of it belongs to that
// surface. Liquid flows together over about its own width. What lies deeper is another strand.
fn behind_of(got:Touch,stored:f32,join:f32)->vec3f{
    let back=got.depth-first_surface(stored);
    let apart=max(back,0.)/(got.radius*join+.004);
    return vec3f(back,1.-smoothstep(.35,1.,apart),1.-smoothstep(1.,4.,apart));
}
@fragment fn strand_body(v:Seat)->Body{
    let s=strands[v.id];
    let join=liquids[s.row].size.z;
    let got=touch_strand(s,v.pos.xy,join);
    let stored=textureLoad(nearest,vec2i(v.pos.xy),0);
    if !got.hit||stored<=0.||hidden(v.pos.xy,got.depth){discard;return Body(vec4f(0.),vec4f(0.));}
    let back=behind_of(got,stored,join);
    let w=got.weight*back.y;
    var n=got.normal;
    // Waves run along the strand with it. They fade where a pixel holds several of them.
    let fine=liquids[s.row].life.w*(1.+1.5*got.skin)*sat(got.radius*f.lens.x*s.inverse.x*.5-1.);
    if fine>0.&&w>0.{
        let dir=normalize(s.ends.zw-s.ends.xy+vec2f(1e-4,0.))*vec2f(1.,-1.);
        let over=vec2f(-dir.y,dir.x);
        let at=vec2f((f32(s.at_gain>>16u)+got.along)*1.5,got.over*1.7);
        let e=.12;
        let h=waves(s.seed,at);
        let slope=vec2f(waves(s.seed,at+vec2f(e,0.))-h,waves(s.seed,at+vec2f(0.,e))-h)/e;
        n-=(dir*slope.x+over*slope.y)*fine;
        n*=min(1.,.985/max(length(n),1e-4));
    }
    let moved=mix(unpack2x16float(s.moved.x),unpack2x16float(s.moved.y),got.along);
    return Body(vec4f(w*back.x,n*w,w),vec4f(got.thick*back.z,moved*w,w*got.cover));
}
@fragment fn drop_body(v:Seat)->Body{
    let s=drops[v.id];
    let join=liquids[s.bow_row>>16u].size.z;
    let got=touch_drop(s,v.pos.xy,join);
    let stored=textureLoad(nearest,vec2i(v.pos.xy),0);
    if !got.hit||stored<=0.||hidden(v.pos.xy,got.depth){discard;return Body(vec4f(0.),vec4f(0.));}
    let back=behind_of(got,stored,join);
    let w=got.weight*back.y;
    return Body(vec4f(w*back.x,got.normal*w,w),vec4f(got.thick*back.z,unpack2x16float(s.moved)*w,w*got.cover));
}
