// Diffuse light under skin, spread on screen where the surface shader left
// it sharp. The opaque pass wrote that light apart from everything else, so
// highlights, eyes, hair and armour keep their edges. The profile is the
// normalized diffusion of Christensen and Burley 2015. Taps sit where the
// red profile puts equal energy and the other colours reweigh them, after
// Golubev 2018. art::visual::skin holds the same numbers and checks them.
@group(0) @binding(1) var skin_light:texture_2d<f32>;
@group(0) @binding(2) var skin_z:texture_depth_2d;
const SKIN_SHAPE=vec3f(.00045,.00009,.000072);
const SKIN_NEAR=vec2f(.75,2.);
// Widest tap in pixels. A closer view than this allows scatters a little less.
const SKIN_LIMIT=48.;
/*SKIN_TAPS*/
// Twice the profile times its shape, which leaves only its form.
fn skin_form(x:vec3f)->vec3f{return exp(-x)+exp(-x/3.);}
@fragment fn skin_diffusion(v:Quad)->@location(0) vec4f{
    let size=vec2f(textureDimensions(skin_light));
    let at=vec2i(v.pos.xy);
    let here=textureLoad(skin_light,at,0);
    let mark=abs(here.a);
    // Nothing but near skin carries a mark.
    if mark<1.{discard;}
    let forward=normalize(f.view.xyz-f.eye.xyz);
    let centre=point(v.pos.xy/size,textureLoad(skin_z,at,0));
    let axial=max(1e-4,dot(centre-f.eye.xyz,forward));
    let scale=f.lens.x/axial;
    let whole=SKIN_SHAPE*(floor(mark)/7.);
    // The surface shader kept the rest of the scattering to itself.
    let near=smoothstep(SKIN_NEAR.x,SKIN_NEAR.y,2.5*whole.x*scale);
    if near<=0.{discard;}
    let shape=whole*near;
    let fit=min(1.,SKIN_LIMIT/(SKIN_TAPS[SKIN_COUNT-1u].x*shape.x*scale));
    // The pattern turns with the temporal jitter and is fixed without it.
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let spin=TAU*fract(52.9829189*fract(dot(v.pos.xy,vec2f(.06711056,.00583715)))+phase);
    var sum=vec3f(0.);
    var total=vec3f(0.);
    for(var i=0u;i<SKIN_COUNT;i++){
        let tap=SKIN_TAPS[i];
        let r=tap.x*shape.x*fit;
        let turn=tap.y+spin;
        let q=vec2i(clamp(v.pos.xy+vec2f(cos(turn),sin(turn))*r*scale,vec2f(0.),size-1.));
        let there=textureLoad(skin_light,q,0);
        // Light on anything else, or on another body, is not this skin's.
        if abs(there.a)<1.||(there.a<0.)!=(here.a<0.){continue;}
        let p=point((vec2f(q)+.5)/size,textureLoad(skin_z,q,0));
        // The tap's place on the surface is its radius on screen and its
        // step in depth. Across a silhouette that distance ends the exchange.
        // At the transition, a tap can be much smaller than the rounding
        // error in the two world positions. A texel has no depth step to itself.
        let deep=select(dot(p-centre,forward),0.,all(q==at));
        let d=sqrt(r*r+deep*deep);
        // Each colour's profile at that distance over the red one that
        // placed the tap. On flat skin red weighs every tap alike.
        let w=shape.x*r/(shape*d)*skin_form(vec3f(d)/shape)/skin_form(vec3f(r/shape.x)).x;
        // Divide the albedo's brightness out, so that what spreads is
        // light and freckles stay where they are.
        sum+=w*there.rgb/max(fract(abs(there.a)),.02);
        total+=w;
    }
    let spread=sum/max(total,vec3f(1e-6))*max(fract(mark),.02);
    // Added to the opaque colour, which already holds the unspread light.
    return vec4f(select(vec3f(0.),spread-here.rgb,total>vec3f(0.)),0.);
}
