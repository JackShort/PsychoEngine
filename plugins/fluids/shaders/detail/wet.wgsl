// First hit, filled length and exit of a ray through the liquid field. The
// full-resolution pass refines the hit, so this march only has to find it.
struct Wet {front:f32,back:f32,path:f32,peak:f32,foam:f32,cover:f32}
fn wetRay(g:Grid,eye:vec3f,dir:vec3f,near:f32,far:f32) -> Wet {
    var out=Wet(60000.,0.,0.,0.,0.,0.);
    if (far<=near){return out;}
    let step=(far-near)/112.;
    var last=0.;
    // oe:repeat 56 i
    // Two samples a turn keep the loop inside the portable expansion limit.
    let t=near+(2.*f32(i)+.5)*step;
    let a=surfaceAt(g,(eye+t*dir)/g.d);
    let b=surfaceAt(g,(eye+(t+step)*dir)/g.d);
    if (out.cover==0. && max(a,b)>=.5){
        let early=a>=.5;
        let lo=select(a,last,early);
        let hi=select(b,a,early);
        out.front=max(near,select(t+step,t,early)-step*(hi-.5)/max(.001,hi-lo));
        out.cover=1.;
        out.foam=tap(sb,g,(eye+(out.front+.4*g.d.y)*dir)/g.d).x;
    }
    out.path+=step*(smoothstep(.3,.7,a)+smoothstep(.3,.7,b));
    if (max(a,b)>=.5){out.back=t+step;}
    out.peak=max(out.peak,max(a,b));
    last=b;
    // oe:end
    return out;
}
