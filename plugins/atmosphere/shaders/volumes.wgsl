// Slab intersection in metres with a guard for axis-parallel sightlines.
fn interval(origin:vec3f,direction:vec3f,k:u32) -> vec2f {
    let lo=cloudMin(k)-origin;
    let safe=select(vec3f(.0000001),direction,abs(direction)>vec3f(.0000001));
    let a=lo/safe;
    let b=(lo+cloudSize(k))/safe;
    let mn=min(a,b);
    let mx=max(a,b);
    return vec2f(max(0.,max(mn.x,max(mn.y,mn.z))),min(mx.x,min(mx.y,mx.z)));
}
fn castShadow(point:vec3f) -> f32 {
    var remaining=1.;
    // oe:repeat 8 i
    if (cloudEnabled(i)) {
        let k=132u+i*6u;
        let span=interval(point,oe.sun.xyz,k);
        if (span.y>span.x && storm[k+4u].w>0.) {
            let step=(span.y-span.x)*.25;
            let start=(point+oe.sun.xyz*(span.x+.5*step)-cloudMin(k))/cloudSize(k);
            let dir=oe.sun.xyz*step/cloudSize(k);
            let integral=volume(stormLight3D,i,start).x+volume(stormLight3D,i,start+dir).x+
                volume(stormLight3D,i,start+2.*dir).x+volume(stormLight3D,i,start+3.*dir).x;
            let T=exp(-integral*storm[k+2u].w*step);
            remaining*=mix(1.,T,storm[k+4u].w);
        }
    }
    // oe:end
    return 1.-remaining;
}
