// The liquid emitters of a scene, one row for every emitter whose particles keep a state.
// A row with no lanes belongs to an emitter that draws sprites.
struct Liquid{
    ring:vec4u,  // first state, states, lanes that hold a strand, all lanes
    size:vec4f,  // radius at birth and at the end in metres, reach of a strand in radii, longest gap in a strand in seconds
    life:vec4f,  // lifetime, how soon strands tear, seconds that a drop's streak lasts, how much the surface ripples
    dye:vec4f,   // linear colour of a deep layer, roughness
    film:vec4f,  // scale of the thickness, seconds of this picture's step, births per lump of a strand
    mouth:vec4f, // where the opening is, and whether liquid leaves it
}
// Mirrors LiquidRow in liquid.blood.
@group(1) @binding(4) var<storage,read> liquids:array<Liquid>;
// A pixel that only the outskirts of pieces reach holds its depth times this, far below any real one.
const OUTSKIRTS:f32=9.5367431640625e-7;
fn within(stored:f32)->bool{return stored>2.*OUTSKIRTS;}
fn first_surface(stored:f32)->f32{return camera_axial(select(stored/OUTSKIRTS,stored,within(stored)));}
fn depth_of(axial:f32)->f32{
    let n=camera_near();let far=camera_far();
    return clamp((n*far/max(axial,n)-n)/(far-n),0.,1.);
}
// A piece of a strand, on the screen. 96 bytes.
struct Strand{
    ends:vec4f,      // the two ends of its axis in pixels
    joints:vec2u,    // the direction across the line that it shares with the piece before and after it, 0 at an open end
    inverse:vec2f,   // one over the view depth of both ends
    size:vec2f,      // radius at both ends in metres
    left:vec2u,      // how far the liquid reaches to the left of the axis at four places along it, in radii
    right:vec2u,     // and to the right. Where the two cross there is a gap.
    beyond:vec2u,    // the same a step before and after them: left, right
    worn:u32,        // how far the skin of a sheet has opened at both ends
    moved:vec2u,     // movement of both ends since the last picture, as a share of the picture
    row:u32,
    seed:u32,
    at_gain:u32,     // its place along the strand in births, and what it counts for where pieces overlap
    air:u32,         // the light around it
}
// A drop, on the screen. 32 bytes.
struct Drop{
    at:vec2f,        // its middle in pixels
    inverse:f32,     // one over its view depth
    size:u32,        // radius in metres, length over width
    axis:u32,        // direction of its length
    bow_row:u32,     // how bent it is, and its emitter
    moved:u32,
    air:u32,
}
// Light from all around at a place, for surfaces of any direction: the mean, and how it grows along
// each axis, as halves. 32 bytes. Eight particles that were born together share one.
struct Around{light:array<u32,6>,spare:vec2u}
// What the image of the nearest surface says of it: which light it stands in, and its emitter.
fn owner_of(air:u32,row:u32)->u32{return air|(row<<20u);}
// Least half width of a piece, in pixels. A thinner one is drawn this wide and lets the rest through.
const LEAST:f32=.62;
fn roll(seed:u32)->u32{
    let v=seed*747796405u+2891336453u;
    let w=((v>>((v>>28u)+4u))^v)*277803737u;
    return (w>>22u)^w;
}
fn draw1(seed:u32)->f32{return f32(roll(seed)>>8u)/16777216.;}
