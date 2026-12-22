// Cubic B-spline fetch from eight filtered taps (GPU Gems 2, chapter 20).
// Sharp flame colours would otherwise show the linear facets of the grid.
fn smoothTap(source:texture_2d<f32>,g:Grid,x:vec3f) -> vec4f {
    let q=x-.5;
    let i=floor(q);
    let f=q-i;
    let f2=f*f;
    let f3=f2*f;
    let w0=(1.-f)*(1.-f)*(1.-f)/6.;
    let w1=(4.-6.*f2+3.*f3)/6.;
    let w3=f3/6.;
    let g0=w0+w1;
    let g1=1.-g0;
    let a=i-.5+w1/g0;
    let b=i+1.5+w3/g1;
    let lo=mix(mix(tap(source,g,vec3f(a.x,a.y,a.z)),tap(source,g,vec3f(b.x,a.y,a.z)),g1.x),
        mix(tap(source,g,vec3f(a.x,b.y,a.z)),tap(source,g,vec3f(b.x,b.y,a.z)),g1.x),g1.y);
    let hi=mix(mix(tap(source,g,vec3f(a.x,a.y,b.z)),tap(source,g,vec3f(b.x,a.y,b.z)),g1.x),
        mix(tap(source,g,vec3f(a.x,b.y,b.z)),tap(source,g,vec3f(b.x,b.y,b.z)),g1.x),g1.y);
    return mix(lo,hi,g1.z);
}
