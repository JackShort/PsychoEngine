fn carryTap(source:texture_2d<f32>,sam:sampler,uv:vec2f,motion:bool)->vec2f {
    let tap=textureSampleLevel(source,sam,uv,0.);
    if (motion){
        // Interpolation touching a shallow discharge is invalid for this
        // representation. Reject it before applying the cubic weights.
        return select(vec2f(0.),tap.yz,tap.w<-.9999);
    }
    return tap.xy;
}
// Nine filtered taps implement separable Catmull-Rom interpolation. Simple
// bilinear advection at sub-texel speeds quickly erases the wave train.
fn transport(uv:vec2f,source:texture_2d<f32>,sam:sampler,motion:bool)->vec2f {
    let cell = uv*256.-.5;
    let f = fract(cell);
    let f2 = f*f;
    let f3 = f*f2;
    let a = f2 - .5*(f3 + f);
    let b = 1. - 2.5*f2 + 1.5*f3;
    let c = .5*f + 2.*f2 - 1.5*f3;
    let d = .5*(f3 - f2);
    let m = b+c;
    let center = floor(cell) + .5;
    let lo = (center-1.)/256.;
    let mid = (center+c/m)/256.;
    let hi = (center+2.)/256.;
    let top = a.x*carryTap(source,sam,lo,motion)
            + m.x*carryTap(source,sam,vec2f(mid.x,lo.y),motion)
            + d.x*carryTap(source,sam,vec2f(hi.x,lo.y),motion);
    let row = a.x*carryTap(source,sam,vec2f(lo.x,mid.y),motion)
            + m.x*carryTap(source,sam,mid,motion)
            + d.x*carryTap(source,sam,vec2f(hi.x,mid.y),motion);
    let bot = a.x*carryTap(source,sam,vec2f(lo.x,hi.y),motion)
            + m.x*carryTap(source,sam,vec2f(mid.x,hi.y),motion)
            + d.x*carryTap(source,sam,hi,motion);
    return a.y*top + m.y*row + d.y*bot;
}

