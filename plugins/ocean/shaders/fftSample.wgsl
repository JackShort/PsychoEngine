// Grid indices correspond to the nodes, not the corners of texture pixels.
// The ABI sampler is linear and periodic. Explicit LOD also works in vertices.
fn waves(p:vec2f)->vec4f {
    let halfTexel = vec2f(.5 / 128.);
    return textureSampleLevel(fftLong, oRepeat, p/192. + halfTexel, 0.)
         + textureSampleLevel(fftMid, oRepeat, p/48. + halfTexel, 0.)
         + textureSampleLevel(fftShort, oRepeat, p/8. + halfTexel, 0.);
}
