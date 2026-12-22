// Relative blackbody colour (Wien's law at 610, 550 and 465 nm). The curve is
// softened so the visible range of a normalized heat stays wide enough.
fn blackbody(heat:f32,peak:f32) -> vec3f {
    let kelvin=300.+heat*(peak-300.);
    let c=vec3f(23587.,26160.,30942.)*.8;
    let base=exp(-c/max(300.,kelvin)+c.x/peak);
    return base*vec3f(1.,1.06,1.1);
}
