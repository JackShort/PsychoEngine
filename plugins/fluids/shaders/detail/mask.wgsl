// Open fraction of a cell's three low faces and the cell's own type.
// Bits 0..23 hold the fractions, bits 24..25 hold 0 air, 1 fluid, 2 solid.
fn openLow(g:Grid,m:u32,c:vec3i,axis:u32) -> f32 {
    return f32((m>>(8u*axis))&255u)*(1./255.);
}
fn kindOf(m:u32) -> u32 {return (m>>24u)&3u;}
