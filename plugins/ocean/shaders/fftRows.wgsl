fn fftRead(x:u32, z:u32, band:u32)->vec4f {
    let bin = fftBin(x,z);
    let hv = fftCoefficients(bin,band);
    let k = fftKStep(band)*vec2f(bin);
    // Two transforms carry four real fields: H + i*dH/dt, dH/dx + i*dH/dz.
    return vec4f(hv.x-hv.w, hv.y+hv.z, -k.x*hv.y-k.y*hv.x, k.x*hv.x-k.y*hv.y);
}

fn fftWrite(x:u32, z:u32, band:u32, value:vec4f) {
    fftRows[(band*128u+x)*129u+z] = value;
}
