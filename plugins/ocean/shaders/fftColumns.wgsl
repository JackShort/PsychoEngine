fn fftRead(z:u32, x:u32, band:u32)->vec4f {
    return fftRows[(band*128u+x)*129u+z];
}
fn fftWrite(z:u32, x:u32, band:u32, value:vec4f) {
    let p = vec2u(x,z);
    if (band == 0u) {
        textureStore(fftLong,p,value);
    } else if (band == 1u) {
        textureStore(fftMid,p,value);
    } else {
        textureStore(fftShort,p,value);
    }
}
