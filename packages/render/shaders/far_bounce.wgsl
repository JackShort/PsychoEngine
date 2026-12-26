// The light that streamed ground and what grows on it take from everywhere but
// the sun and the lamps: bounce light and the sky, from the probes that light
// every other surface. Past the last probes those at the edge answer. Match
// shade_lit_surface in main.wgsl.
struct FarBounce{diffuse:vec3f,mirror:vec3f}
// `around` is the normal for matte light, which foliage shortens.
fn far_bounce(p:vec3f,around:vec3f,n:vec3f,eye:vec3f,f0:vec3f,rough:f32)->FarBounce{
    let alpha=rough*rough;
    let mirrored=reflect(-eye,n);
    let gather=normalize(mix(n,mirrored,(1.-alpha)*(sqrt(1.-alpha)+alpha)));
    let pair=indirect_pair(p,around,gather);
    var seen=pair.r;
    let nv=max(abs(dot(n,eye)),.02);
    var share=lobe_albedo(nv,rough,f0);
    if f.sky.w>.5{
        share=environment_brdf(nv,rough,f0);
        // The prefiltered sky shows its detail where the sky is open.
        let open=select(sat(.18+mirrored.y*.897),1.,f.trail.w>.5);
        seen=mix(seen,environment_lobe(mirrored,rough),open);
    }
    return FarBounce(pair.n,seen*share);
}
// Boxes and pictures of models bring the light of their corners in `fill`, which
// costs less where many overlap. Ground has none, nor has a model without probes.
fn far_around(fill:Fill,p:vec3f,around:vec3f,n:vec3f,eye:vec3f,f0:vec3f,rough:f32)->FarBounce{
    if fill.red.x+fill.green.x+fill.blue.x>0.{
        return FarBounce(fill_light(fill,around),far_mirror(fill,n,eye,f0,rough));
    }
    return far_bounce(p,around,n,eye,f0,rough);
}
