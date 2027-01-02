// Turns the particles of liquid emitters into what liquid_body.wgsl draws, once for each picture.
//
// The births of an emitter take turns on a few lanes. Most lanes carry a strand: the particles on
// it are its nodes, in the order of their births, and the liquid between two neighbours is one
// piece. Where a piece has become long and thin it tears into drops, and the other lanes throw
// drops from the start. What the picture does not show is left out.
struct Particle{pos_age:vec4f,vel_life:vec4f,color_alpha:vec4f,state_meta:vec4u,prev_pos_size:vec4f}
@group(1) @binding(0) var<storage,read> states:array<Particle>;
// Stretches of up to 64 states that may hold something: the first one, and how many.
@group(1) @binding(5) var<storage,read> batches:array<vec2u>;
@group(1) @binding(6) var<storage,read_write> strands_out:array<Strand>;
@group(1) @binding(7) var<storage,read_write> drops_out:array<Drop>;
// What an indexed draw of the strands takes, and one of the drops.
@group(1) @binding(8) var<storage,read_write> counts:array<atomic<u32>,10>;
@group(1) @binding(11) var<storage,read_write> airs_out:array<Around>;
// PARTICLE_FLAG_LANDED and PARTICLE_SUB_BIT of emission.wgsl.
const LANDED:u32=4u;
const SPLASH:u32=0x80000000u;
// How much wider a strand gets where it opens into a sheet, in radii.
const SHEETS:f32=.45;

struct Node{p:vec3f,age:f32,v:vec3f,r:f32,from_mouth:vec3f,pace:f32,landed:bool,there:bool,mouth:bool}
fn node_at(l:Liquid,local:u32)->Node{
    let s=states[l.ring.x+local];
    let rel=sat(max(s.pos_age.w,0.)/l.life.x);
    // The last of a strand thins out instead of vanishing at once.
    let end=1.-smoothstep(.86,1.,rel);
    return Node(s.pos_age.xyz,s.pos_age.w,s.vel_life.xyz,mix(l.size.x,l.size.y,rel)*s.vel_life.w*sqrt(end),
        s.color_alpha.xyz,s.color_alpha.w,(s.state_meta.z&LANDED)!=0u,s.pos_age.w>=0.,false);
}
// The next node on the lane. The newest one is followed by the place in the opening that it came from.
fn follower(l:Liquid,local:u32,own:Node)->Node{
    var n=node_at(l,(local+l.ring.w)%l.ring.y);
    if (n.there&&n.age<=own.age)||l.mouth.w<=0.||own.landed||!own.there{return n;}
    n=own;
    n.p=l.mouth.xyz+own.from_mouth;
    n.age=0.;
    n.mouth=true;
    return n;
}
// Whether the liquid between an older particle and the next one on its lane still hangs together.
fn joined(l:Liquid,older:Node,younger:Node)->bool{
    let gap=older.age-younger.age;
    if !older.there||!younger.there||younger.landed||gap<=0.||gap>l.size.w{return false;}
    let way=older.p-younger.p;
    let rest=max(gap*max(older.pace,.05),.002);
    return dot(way,way)<sq(max(rest*9.,.06));
}
// A strand that is pulled long gets thin.
fn pulled(older:Node,younger:Node)->f32{
    let rest=max((older.age-younger.age)*.5*(older.pace+younger.pace),.0005);
    return clamp(sqrt(rest/max(distance(older.p,younger.p),.0005)),.3,1.45);
}
// Smooth chance along a strand, on a lattice of `n` points that closes like the ring of its states.
fn along(seed:u32,x:f32,n:u32)->f32{
    let i=floor(x);
    let w=x-i;
    let at=u32(i);
    return mix(draw1(seed^((at%n)*2654435761u)),draw1(seed^(((at+1u)%n)*2654435761u)),w*w*(3.-2.*w));
}
// The outline of a strand at `x` births along it: how far it reaches to the left and right of its
// axis, in radii, and how far it has come apart. It is a band that twists and here and there opens
// into a sheet, with lobes along both edges. The unevenness of a jet grows with its age until the
// thin places tear. A thin jet tears sooner: the time follows from surface tension, as the radius to
// the power of 1.5. One that is pulled long does too. What is left gathers in the thick places.
// `pull` is how many times longer the strand became, `room` how long its lumps are for their width.
fn outline(l:Liquid,seed:u32,x:f32,age:f32,r:f32,pull:f32,room:f32)->vec3f{
    let n=l.ring.y/l.ring.w/u32(l.film.z);
    let lumps=x/l.film.z;
    let lump=mix(along(seed,lumps,n),along(seed+77u,lumps*2.,n*2u),sat(.3+.2*pull));
    let whole=mix(.6,lump,room);
    let worn=l.life.y*(age/(min(620.*pow(max(r,.0004),1.5),.45)+.03)+max(pull-1.5,0.)*.4);
    let cut=mix(-.9,.56,smoothstep(.1,2.,worn));
    let left=(whole-cut)/(1.-cut);
    let body=sqrt(abs(left))*sign(left)*mix(1.,1.5,smoothstep(.5,2.,worn));
    let wild=mix(.2,.7,sat(age*6.))*room;
    let open=along(seed+311u,lumps*.5,max(n/2u,1u));
    let wide=mix(.6,1.4,open)+SHEETS*smoothstep(.45,.85,open)*room;
    let twist=mix(1.,mix(wide,1.,smoothstep(1.2,2.2,worn)),sat(age*9.));
    let a=along(seed+901u,lumps*1.5,n+n/2u)*2.-1.;
    let b=along(seed+1733u,lumps*1.5,n+n/2u)*2.-1.;
    let lean=(along(seed+2503u,lumps*.5,max(n/2u,1u))*2.-1.)*wild;
    return vec3f(body*(twist+wild*vec2f(a,b))+vec2f(-lean,lean),sat(age*2.6*l.life.y));
}
// How many times as long as at its birth a piece is.
fn stretch(older:Node,younger:Node)->f32{
    return distance(older.p,younger.p)/max((older.age-younger.age)*max(older.pace,.05),.0005);
}
// How far a strand has torn into drops where its next node is `long` metres away. A thread does so
// once it is several times as long as it is thick.
fn torn_at(l:Liquid,long:f32,r:f32,age:f32)->f32{
    return smoothstep(4.5,10.,l.life.y*long/max(r,.0005))*sat(age*12.-.6);
}
// The line that two pieces share where they meet, as the direction across it. Zero where a strand
// folds or points at the eye: there both end round and overlap.
fn joint(dir:vec2f,long:f32,next:vec2f,node:f32)->vec2f{
    let n=length(next);
    if min(long,n)<.45*node||dot(dir,next)<.2*n{return vec2f(0.);}
    return normalize(dir+next/n);
}
fn to_pixels(clip:vec4f)->vec2f{return uv_for(clip)*f.screen.xy;}
// The axis of a piece or of a group of drops in the picture.
struct Axis{
    a:vec2f,b:vec2f,inverse:vec2f,dir:vec2f,long:f32,
    moved:vec4f,
    there:bool,
}
fn axis_of(a:vec3f,b:vec3f,va:vec3f,vb:vec3f,dt:f32,room:f32)->Axis{
    let ca=f.clip*vec4f(a,1.);let cb=f.clip*vec4f(b,1.);
    var out:Axis;
    if min(ca.w,cb.w)<=camera_near()+room{return out;}
    out.a=to_pixels(ca);out.b=to_pixels(cb);
    out.inverse=vec2f(1./ca.w,1./cb.w);
    let way=out.b-out.a;
    out.long=length(way);
    out.dir=select(vec2f(1.,0.),way/out.long,out.long>1e-3);
    let wide=room*f.lens.x*max(out.inverse.x,out.inverse.y)+2.;
    out.there=all(max(out.a,out.b)>vec2f(-wide))&&all(min(out.a,out.b)<f.screen.xy+wide);
    out.moved=vec4f(uv_for(ca)-uv_for(f.previous*vec4f(a-va*dt,1.)),uv_for(cb)-uv_for(f.previous*vec4f(b-vb*dt,1.)));
    return out;
}
// Leaves `count` drops along an axis, with the radii `ra` and `rb` at its ends. `torn` says how far
// each end has come apart, and `stray` how far the drops lie from the axis, in metres.
fn scatter(x:Axis,row:u32,air:u32,seed:u32,count:u32,ra:f32,rb:f32,torn:vec2f,stray:f32){
    for(var i=0u;i<count;i++){
        let fate=roll(seed^(i*40503u+17u));
        let s=(f32(i)+.5+.8*(draw1(fate)-.5))/f32(count);
        let inverse=mix(x.inverse.x,x.inverse.y,s);
        let t=s*x.inverse.y/inverse;
        let chance=draw1(fate+1u);
        let r=mix(ra,rb,t)*(.2+1.25*chance*chance*chance)*sqrt(mix(torn.x,torn.y,s));
        let px=r*f.lens.x*inverse;
        if px<.05{continue;}
        let side=vec2f(-x.dir.y,x.dir.x);
        let at=mix(x.a,x.b,s)+side*((draw1(fate+2u)*2.-1.)*stray*f.lens.x*inverse);
        let turn=(draw1(fate+3u)-.5)*1.8;
        // Some are still short threads, bent like a comma.
        let pulled=draw1(fate+4u);
        let long=1.+3.2*pulled*pulled*pulled;
        let bow=(draw1(fate+5u)-.5)*.5*long;
        let n=atomicAdd(&counts[6],1u);
        if n>=arrayLength(&drops_out){return;}
        drops_out[n]=Drop(at,inverse,pack2x16float(vec2f(r,long)),pack2x16snorm(x.dir*cos(turn)+side*sin(turn)),
            (pack2x16snorm(vec2f(bow,0.))&0xffffu)|(row<<16u),pack2x16float(mix(x.moved.xy,x.moved.zw,s)),air);
    }
}
// What the probes say here, from four directions.
fn air_at(p:vec3f)->Around{
    const K:f32=.57735;
    let way=array<vec3f,4>(vec3f(K,K,K),vec3f(K,-K,-K),vec3f(-K,K,-K),vec3f(-K,-K,K));
    var mean=vec3f(0.);var x=vec3f(0.);var y=vec3f(0.);var z=vec3f(0.);
    for(var i=0u;i<4u;i++){
        let e=min(indirect(p,way[i]),vec3f(16000.));
        mean+=.25*e;
        x+=.75*way[i].x*e;y+=.75*way[i].y*e;z+=.75*way[i].z*e;
    }
    return Around(array<u32,6>(pack2x16float(mean.rg),pack2x16float(vec2f(mean.b,x.r)),pack2x16float(x.gb),
        pack2x16float(y.rg),pack2x16float(vec2f(y.b,z.r)),pack2x16float(z.gb)),vec2u(0u));
}
@compute @workgroup_size(64) fn shape(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) i:u32){
    let batch=batches[group.x];
    if i==0u{atomicStore(&counts[0],6u);atomicStore(&counts[5],6u);}
    if i>=batch.y{return;}
    let slot=batch.x+i;
    let air=group.x*8u+i/8u;
    if i%8u==0u{
        for(var k=i;k<min(i+8u,batch.y);k++){
            let s=states[batch.x+k];
            if s.pos_age.w>=0.{airs_out[air]=air_at(s.pos_age.xyz);break;}
        }
    }
    let own=states[slot];
    if own.pos_age.w<0.{return;}
    let splash=(own.state_meta.x&SPLASH)!=0u;
    let row=own.state_meta.x&~SPLASH;
    let l=liquids[row];
    let lanes=l.ring.w;
    if lanes==0u{return;}
    let states_of=l.ring.y;
    let local=slot-l.ring.x;
    let lane=local%lanes;
    let landed=(own.state_meta.z&LANDED)!=0u;
    var r=own.prev_pos_size.w;
    if !splash&&lane<l.ring.z{
        let old=node_at(l,local);
        let next=follower(l,local,old);
        let last=node_at(l,(local+states_of-lanes)%states_of);
        let off=joined(l,last,old);
        if joined(l,old,next){strand(l,row,lane,local,last,old,next,off,air);return;}
        if off||old.landed||old.age<=0.{return;}
        // All that is left of a strand is a drop.
        r=old.r*1.25;
    }else{
        if landed{return;}
        if splash{r*=1.-.5*sat(own.pos_age.w/max(.01,own.vel_life.w));}
        else{r*=sqrt(1.-smoothstep(.86,1.,sat(own.pos_age.w/l.life.x)));}
    }
    if r<=0.{return;}
    // One to four drops that came off together and drift apart.
    let seed=roll(own.state_meta.y^local);
    let v=own.vel_life.xyz;
    let far=length(v)*l.life.z+own.pos_age.w*(.1+.5*draw1(seed+5u));
    let dir=normalize(v+vec3f(1e-4,0.,0.)+length(v)*.8*(vec3f(draw1(seed+6u),draw1(seed+7u),draw1(seed+8u))-.5));
    let x=axis_of(own.pos_age.xyz+dir*far*.5,own.pos_age.xyz-dir*far*.5,v,v,l.film.y,r*4.+far*.3);
    if x.there{scatter(x,row,air,seed,1u+seed%4u,r,r,vec2f(1.),.3*far);}
}
// The piece from `old` to the younger `next`, with what it has torn into.
fn strand(l:Liquid,row:u32,lane:u32,local:u32,last:Node,old:Node,next:Node,off:bool,air:u32){
    let lanes=l.ring.w;
    let states_of=l.ring.y;
    let seed=roll(l.ring.x*31u+lane+1u);
    let at=local/lanes;
    let long=distance(old.p,next.p);
    var then=next;
    var on=false;
    if !next.mouth{then=follower(l,(local+lanes)%states_of,next);on=joined(l,next,then);}
    // What both pieces at a node say about it is the same, so that they fit together.
    let thin=pulled(old,next);
    let ra=old.r*select(thin,.5*(thin+pulled(last,old)),off);
    let rb=next.r*select(thin,.5*(thin+pulled(next,then)),on);
    var pulls=vec2f(stretch(old,next));
    var spans=vec2f(long);
    if off{pulls.x=.5*(pulls.x+stretch(last,old));spans.x=max(long,distance(last.p,old.p));}
    if on{pulls.y=.5*(pulls.y+stretch(next,then));spans.y=max(long,distance(next.p,then.p));}
    if max(ra,rb)<=0.{return;}
    let va=select(old.v,vec3f(0.),old.landed);
    let x=axis_of(old.p,next.p,va,next.v,l.film.y,max(ra,rb)*3.+.2*long);
    if !x.there{return;}
    let torn=vec2f(torn_at(l,spans.x,ra,old.age),torn_at(l,spans.y,rb,next.age));
    if max(torn.x,torn.y)>0.{
        let fate=roll(seed^((at+1u)*2654435761u));
        scatter(x,row,air,fate,2u+fate%3u,ra,rb,torn,.16*long);
        if min(torn.x,torn.y)>=1.{return;}
    }
    // Whole turns of the ring go on top, so that a step before its start is one too.
    let place=f32(at)+f32(states_of/lanes);
    let rooms=min(spans*l.film.z/(5.*l.size.x),vec2f(1.));
    var found:array<vec3f,6>;
    for(var i=0;i<6;i++){
        let t=f32(i-1)/3.;
        let k=sat(t);
        found[i]=outline(l,seed,place+t,max(mix(old.age,next.age,t),0.),mix(ra,rb,k),mix(pulls.x,pulls.y,k),mix(rooms.x,rooms.y,k));
        let whole=1.-mix(torn.x,torn.y,k);
        found[i]=vec3f(found[i].xy*whole,found[i].z);
    }
    var most=-1.;
    for(var i=1;i<5;i++){most=max(most,found[i].x+found[i].y);}
    if most<=.04{return;}
    var out:Strand;
    let nodes=max(vec2f(ra,rb)*x.inverse*f.lens.x,vec2f(LEAST));
    if off{let c=f.clip*vec4f(last.p,1.);if c.w>camera_near(){out.joints.x=pack2x16snorm(joint(x.dir,x.long,x.a-to_pixels(c),nodes.x));}}
    if on{let c=f.clip*vec4f(then.p,1.);if c.w>camera_near(){out.joints.y=pack2x16snorm(joint(x.dir,x.long,to_pixels(c)-x.b,nodes.y));}}
    let wide=max(nodes.x,nodes.y);
    // Without a joint the pieces of a strand that points at the eye lie on top of one another.
    let gain=select(1.,clamp(x.long/(1.6*wide),.12,1.),x.long<.45*wide&&(off||on)&&out.joints.x==0u&&out.joints.y==0u);
    out.ends=vec4f(x.a,x.b);
    out.inverse=x.inverse;
    out.size=vec2f(ra,rb);
    out.left=vec2u(pack2x16float(vec2f(found[1].x,found[2].x)),pack2x16float(vec2f(found[3].x,found[4].x)));
    out.right=vec2u(pack2x16float(vec2f(found[1].y,found[2].y)),pack2x16float(vec2f(found[3].y,found[4].y)));
    out.beyond=vec2u(pack2x16float(vec2f(found[0].x,found[5].x)),pack2x16float(vec2f(found[0].y,found[5].y)));
    out.worn=pack2x16float(vec2f(found[1].z,found[4].z));
    out.moved=vec2u(pack2x16float(x.moved.xy),pack2x16float(x.moved.zw));
    out.row=row;
    out.seed=seed;
    out.at_gain=(at<<16u)|u32(gain*65535.);
    out.air=air;
    let n=atomicAdd(&counts[1],1u);
    if n<arrayLength(&strands_out){strands_out[n]=out;}
}
