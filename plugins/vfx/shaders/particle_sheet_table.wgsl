// Emitters whose particles play a film. Linked in front of emission.wgsl, particle_order.wgsl,
// particle_gather.wgsl and particle_sheets.wgsl. Mirrors `SheetGpu` and `SheetTable` in emission.rs.
struct Sheet{
    // Columns, rows, frames, seconds of one run (0 for the life of the particle).
    cells:vec4f,
    // Share of life to fade in, share to fade out, greatest turn at birth, farthest corner in radii.
    play:vec4f,
    // Height over width, foot, metres of soft contact (0 for automatic), width of the first frame.
    form:vec4f,
    // Linear colour of its fire, and its brightness.
    fire:vec4f,
    // One-based material layer (0 while there is none), flags with the reach of the motion
    // in the upper half, bits of the exponent by which the
    // width grows, bits of the exponent by which the film slows down.
    ids:vec4u,
}
// `head`: 0, how many particles are sorted, in how many stretches they stand, and the places of all particles.
struct SheetTable{head:vec4u,at:array<Sheet>}
@group(0) @binding(9) var<storage,read> sheets:SheetTable;
// A sprite type holds one plus the row of its sheet above these bits.
const SHEET_SHIFT:u32=4u;
const SHEET_LOOP:u32=1u;
const SHEET_RANDOM_START:u32=2u;
const SHEET_BLEND:u32=4u;
const SHEET_MIRROR:u32=8u;
const SHEET_GAS:u32=16u;
const SHEET_SUN_RIGHT:u32=32u;
const SHEET_FIRE_MAP:u32=64u;
const SHEET_ONE_SIDED:u32=128u;
fn sheet_flag(s:Sheet,flag:u32)->bool{return (s.ids.y&flag)!=0u;}
// The frame an age has reached, with the share of the way to the next. `roll` lies in 0..1.
fn sheet_frame(s:Sheet,age:f32,life:f32,roll:f32)->f32{
    let frames=s.cells.z;
    let run=age/select(life,s.cells.w,s.cells.w>0.);
    var at=frames*run;
    let ease=bitcast<f32>(s.ids.w);
    if ease>1.&&!sheet_flag(s,SHEET_LOOP){at=frames*(1.-pow(max(0.,1.-run),ease));}
    if sheet_flag(s,SHEET_RANDOM_START){at+=floor(roll*frames);}
    if sheet_flag(s,SHEET_LOOP){return clamp(at-frames*floor(at/frames),0.,frames-.001);}
    return min(at,frames-1.);
}
fn sheet_fade(s:Sheet,relative:f32)->f32{
    let rise=select(smoothstep(0.,max(s.play.x,1e-5),relative),1.,s.play.x<=0.);
    let fall=select(1.-smoothstep(1.-max(s.play.y,1e-5),1.,relative),1.,s.play.y<=0.);
    return rise*fall;
}
// How much of the particle's width the picture of a frame covers.
fn sheet_width(s:Sheet,frame:f32)->f32{
    let first=s.form.w;
    if first>=1.{return 1.;}
    return first+(1.-first)*pow(clamp(frame/max(1.,s.cells.z-1.),0.,1.),bitcast<f32>(s.ids.z));
}
