use anyhow::Result;
use serde_json::{Value,json};
pub fn rule(r:&str)->Value{
    if let Some(v)=crate::topics::rule(r){return v}
    let text=match r{
        "no_control"=>"The command came from a spectator or a seat other than the current player.",
        "transform.cycle"=>"Parent chains must terminate at a root. An entity cannot be above itself.",
        "edit.expected_head"=>"Read the new branch head, inspect revision.diff, then reapply the intended change using a fresh request key.",
        "asset.reference"=>"Import a local mesh first and set Prop.asset to its logical ID.",
        _=>"Inspect the reported path with scene.query or trace.explain. Project gameplay programs may return custom reasons."
    };
    json!({"rule":r,"explanation":text})
}
pub const COMPONENTS:&[&str]=&["Transform","Driver","Body","Visual","Prop","Collider","Light","Camera","RenderTarget","Emitter","Gas","Decal","BendVolume","Clearing","Policy","Spot","Custom"];

/// The one part of `game.play` that a player touches directly.
fn controls()->Value{
    let code=json!({"type":["string","array"],"description":"Physical key code such as KeyE, Space or ArrowUp, or up to eight that do the same"});
    let button=json!({"type":"integer","minimum":0,"maximum":31,"description":"Standard gamepad button"});
    let share=|text:&str,min:f64,max:f64,default:f64|json!({"type":"number","minimum":min,"maximum":max,"default":default,"description":text});
    let id=json!({"type":"string","description":"The name a script reads in f.input, f.pressed and f.released"});
    json!({"name":"play.controls","class":"gameplay","fields":{"set":"game.set","field":"play.controls"},"schema":{"type":"object","additionalProperties":false,"properties":{
        "move":{"type":"boolean","default":true,"description":"WASD, arrows and the left stick as moveX and moveY. On unless false once controls is an object"},
        "look":{"type":"boolean","default":false,"description":"Arrows, drag and the right stick as lookX and lookY"},
        "lookDelta":{"type":"boolean","default":false,"description":"Captured mouse motion as lookDX and lookDY. Needs look"},
        "cursor":{"enum":["visible","hidden","captured"],"default":"visible"},
        "actions":{"type":"array","maxItems":24,"items":{"type":"object","additionalProperties":false,"required":["id"],"properties":{
            "id":id,"label":{"type":"string","description":"Shown in the controls sheet and on the touch button"},
            "key":code,"keys":{"description":"Another word for key"},"button":button,
            "mouse":{"type":"integer","minimum":0,"maximum":4,"description":"0 left, 1 middle, 2 right"},
            "touch":{"type":"boolean","default":true}}},
            "description":"Without key, the first six get Space, KeyE, ShiftLeft, KeyR, KeyF and KeyQ"},
        "axes":{"type":"array","maxItems":12,"items":{"type":"object","additionalProperties":false,"required":["id"],"properties":{
            "id":id,"label":{"type":"string"},"labels":{"type":"array","description":"[negative, positive]"},
            "negative":code,"positive":code,"buttons":{"type":"array","items":button,"description":"[negative, positive]"},
            "touch":{"type":"boolean","default":true}}}},
        "invertY":{"type":"boolean","default":false},
        "deadzone":share("Both sticks",0.,0.95,0.17),"moveDeadzone":share("Left stick",0.,0.95,0.17),"lookDeadzone":share("Right stick",0.,0.95,0.17),
        "sensitivity":share("Look speed",0.05,8.,1.),"trigger":share("How far a trigger counts as pressed",0.05,1.,0.45),
        "players":{"type":"integer","minimum":1,"maximum":4,"description":"Players on one screen. Further seats add P2, P3 and P4 to each name"}
    }},
    "example":{"op":"game.set","field":"play.controls","value":{"move":false,"actions":[{"id":"crank","label":"Turn the crank","key":"Space"},{"id":"drawer","label":"Drawer","key":"KeyE"}]}},
    "script":"if (f.input.crank) { /* held */ } if (f.pressed.drawer) { /* just pressed */ }"})
}
/// The simple ground: `game.terrain`, which is no component.
fn ground()->Value{
    let number=|min:f64,max:f64,text:&str|json!({"type":"number","minimum":min,"maximum":max,"description":text});
    let color=|text:&str|json!({"type":"string","pattern":"^#[0-9a-fA-F]{6}$","description":text});
    let point=|text:&str|json!({"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"},"description":text});
    let mut properties=json!({
        "form":{"enum":["flat","hills","island","valley","void"],"description":"void has no ground. valley is the classic scene and takes no paths, brushes or elevation."},
        "water":{"enum":["dry","sea","river"],"description":"river belongs to valley"},
        "seed":{"type":"integer","minimum":0,"maximum":u32::MAX},
        "elevation":number(-10_000.,10_000.,"metres. Heights in the scene count from the ground, so entities go with it."),
        "relief":number(0.,10_000.,"metres, height of the hills"),"wavelength":number(1.,10_000.,"metres from hill to hill"),
        "center":point("[x,z] of an island"),"radius":point("[x,z] of an island, 1 to 100000 metres"),
        "shore":number(1.,10_000.,"metres"),"maxGrade":number(0.,5.,"steepest slope one can walk, as height over distance"),"wadeDepth":number(0.,10_000.,"metres"),
        "turf":color("the ground"),"beach":color("sand by the water"),"trail":color("the paths"),"waterColor":color("the sea"),
        "paths":{"type":"array","description":"Trodden ways in the trail colour, without plants","items":{"type":"object","additionalProperties":false,"required":["points","width"],"properties":{
            "points":{"type":"array","minItems":2,"items":point("[x,z] metres")},"width":number(0.48,64.,"metres")}}},
        "brushes":{"type":"array","maxItems":4096,"items":{"type":"object","additionalProperties":false,"required":["center","radius"],"properties":{
            "center":point("[x,z]"),"radius":number(0.5,100_000.,"metres"),"core":number(0.,0.99,"share of the radius that has the full effect"),
            "add":number(-10_000.,10_000.,"metres up"),"level":{"type":["number","null"],"description":"a height to level the ground to"}}}},
        "field":{"type":["object","null"],"description":"Heights as centimetres, row by row from the least x and z","required":["origin","spacing","columns","rows","cm"],"properties":{
            "origin":point("[x,z]"),"spacing":number(0.25,128.,"metres"),"columns":{"type":"integer","minimum":2,"maximum":4097},"rows":{"type":"integer","minimum":2,"maximum":4097},
            "cm":{"type":"array","items":{"type":"integer","minimum":-32767,"maximum":32767}}}},
        "surfaces":{"type":["object","null"],"description":"Imported tiles and plants for the ground. See rule.explain terrain.surface."}
    });
    let usual=serde_json::to_value(world::Terrain::default()).unwrap_or_default();
    for (name,field) in properties.as_object_mut().into_iter().flatten(){
        if let Some(v)=usual.get(name).filter(|v|!v.is_null()){field["default"]=v.clone()}
    }
    json!({"name":"terrain","class":"source","fields":{"set":"game.set","field":"terrain.<name>"},
        "description":"The simple ground of a scene. terrain.configure replaces all of it, game.set one field. To keep grass out of a house give the house a Clearing. terrain.build makes landscapes with cliffs, caves and roads.",
        "schema":{"type":"object","additionalProperties":false,"properties":properties},
        "example":{"op":"game.set","field":"terrain.paths","value":[{"points":[[0,2],[0,12],[6,20]],"width":2.4}]}})
}
pub fn component(name:&str)->Result<Value>{
    if matches!(name,"play.controls"|"controls"){return Ok(controls())}
    if name=="terrain"{return Ok(ground())}
    if let Some(field)=name.strip_prefix("terrain."){
        let all=ground();
        let one=&all["schema"]["properties"][field];
        if !one.is_null(){return Ok(json!({"name":name,"class":"source","fields":{"set":"game.set","field":name},"schema":one}))}
    }
    let point=json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}});
    let color=json!({"type":"string","pattern":"^#[0-9a-fA-F]{6}$","description":"sRGB"});
    let range=|min:f64,max:f64,unit:&str|json!({"type":"number","minimum":min,"maximum":max,"description":unit});
    let preset=|mut field:Value,value:Value|{field["default"]=value;field};
    let convex=json!({"type":"object","description":"Closed solid for 3D bodies. Zero-based indices, outward right-hand winding. Validate with geometry.convex.",
                 "properties":{"type":{"const":"convex"},"vertices":{"type":"array","items":point,"minItems":4,"maxItems":64},
                  "triangles":{"type":"array","minItems":4,"maxItems":124,"items":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"integer","minimum":0,"maximum":63}}}},"required":["type","vertices","triangles"]});
    let revolved=json!({"type":"object","description":"Exact solid cylinder or cone for 3D bodies. center and unit axis are body-local and default to the origin and +Y. A cone's base disc is halfHeight below center and its apex halfHeight above.",
                 "properties":{"type":{"enum":["cylinder","cone"]},"radius":range(0.001,1000.,"metres"),"halfHeight":range(0.001,1000.,"metres"),"center":point,"axis":point},"required":["type","radius","halfHeight"]});
    let (class,properties,required)=match name{
        "Transform"=>("source",json!({"translation":point,"scale":point,"rotation":{"type":"array","items":{"type":"number"},"minItems":4,"maxItems":4,"description":"normalized XYZW"}}),json!([])),
        "Driver"=>("simulation",json!({"bindings":{"type":"object"},"components":{"type":"object"},"pool":{"type":["string","null"]},"hidden":{"type":"boolean"},"receive":{"type":["boolean","null"],"description":"Include in script actor views"},"data":{"description":"Up to 4096 bytes of gameplay data"}}),json!([])),
        "Body"=>("simulation",json!({
            "kind":{"enum":["static","kinematic","dynamic"]},
            "shape":{"oneOf":[
                {"type":"object","properties":{"type":{"const":"box"},"halfExtents":{"type":"array","minItems":3,"maxItems":3,"items":range(0.001,1000.,"metres")}},"required":["type","halfExtents"]},
                {"type":"object","properties":{"type":{"const":"sphere"},"radius":range(0.001,1000.,"metres")},"required":["type","radius"]},
                {"type":"object","properties":{"type":{"const":"capsule"},"radius":range(0.001,1000.,"metres"),"halfHeight":range(0.,1000.,"metres")},"required":["type","radius","halfHeight"]},
                revolved,
                convex,
                {"type":"object","description":"One 3D body with nonoverlapping convex, cylinder or cone parts in body-local coordinates. Convex parts support up to 256 parts, 16384 vertices and 32768 triangles in total. Validate with geometry.compound.",
                 "properties":{"type":{"const":"compound"},"parts":{"type":"array","items":{"oneOf":[convex,revolved]},"minItems":1,"maxItems":16}},"required":["type","parts"]},
                {"type":"object","description":"Two-sided triangles for a static or kinematic body. 3–65,536 vertices and 1–131,072 triangles.","properties":{"type":{"const":"mesh"},"vertices":{"type":"array","items":point},"triangles":{"type":"array","items":point}},"required":["type","vertices","triangles"]}
            ]},
            "velocity":point,"angularVelocity":point,"mass":range(0.001,1.0e6,"kg"),"gravityScale":range(-100.,100.,"multiplier"),
            "inertia":{"type":"array","minItems":3,"maxItems":3,"items":range(1.0e-12,1.0e13,"kg m²"),
                "description":"Dynamic principal moments about centerOfMass. Each must be no larger than the other two combined."},
            "inertiaOrientation":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"},
                "description":"Unit XYZW from principal axes to body axes. Requires explicit inertia. Omit for identity with explicit moments. Automatic convex and compound inertia derive their own bases."},
            "centerOfMass":{"type":"array","minItems":3,"maxItems":3,"items":range(-1000.,1000.,"local metres"),
                "description":"Dynamic mass center in body axes, independent of collision shape and inertia orientation."},
            "linearDamping":range(0.,1000.,"per second"),"angularDamping":range(0.,1000.,"per second"),"friction":range(0.,8.,"coefficient"),"restitution":range(0.,1.,"coefficient"),"buoyancy":range(0.,100.,"multiplier"),
            "terrain":{"type":"boolean"},"enabled":{"type":"boolean"},"sensor":{"type":"boolean"},"layer":{"type":"integer","minimum":1,"maximum":u32::MAX},"mask":{"type":"integer","minimum":0,"maximum":u32::MAX},
            "lockRotation":{"type":"boolean"},"canSleep":{"type":"boolean"},"ccd":{"type":"boolean"},
            "frame":{"type":["string","null"],"description":"Optional moving reference frame entity ID (ship, lift, train). Dynamic and kinematic bodies inside a frame simulate in its local SE(3) basis and local gravity."},
            "surface":{"type":["string","null"],"minLength":1,"maxLength":64,"description":"Optional physical surface identifier (1–64 ASCII alphanumeric, '-', '_' or '.') reported on physics query hits unless overridden per part or triangle."},
            "partSurfaces":{"type":"array","maxItems":16,"items":{"type":["string","null"],"minLength":1,"maxLength":64},"description":"Optional per-part surface overrides for compound shapes (length must match shape.parts; null falls back to surface)."},
            "surfaces":{"type":"array","maxItems":65535,"items":{"type":"string","minLength":1,"maxLength":64},"description":"Optional surface palette for mesh shapes indexed by triangleSurfaces."},
            "triangleSurfaces":{"type":"array","maxItems":131072,"items":{"type":"integer","minimum":0,"maximum":65535},"description":"Optional per-triangle surface palette indices for mesh shapes (length must match shape.triangles; 65535 falls back to surface)."},
            "triangleSections":{"type":"array","maxItems":131072,"items":{"type":"integer","minimum":0,"maximum":65535},"description":"Optional per-triangle piece/section indices for mesh shapes (length must match shape.triangles)."},
            "uvs":{"type":"array","maxItems":65536,"items":{"type":"array","minItems":2,"maxItems":2,"items":range(-10000.,10000.,"UV coordinate")},"description":"Optional per-vertex UV coordinates for mesh shapes (length must match shape.vertices), interpolated via barycentric coordinates on hits."}
        }),json!([])),
        "Visual"=>("presentation",json!({
            "kind":{"enum":["group","box","sphere","capsule","cylinder","cone","torus","tube","plane","mesh","model"]},
            "asset":{"type":["string","null"]},
            "material":{"type":["string","null"],"description":"Surface asset ID, first-class Material ID, or MaterialInstance ID painted on this Visual (or default material for untextured model pieces)."},
            "materials":{"type":"object","additionalProperties":{"type":"string"},"description":"Per-slot material overrides mapping model material slot name (or piece index string) to a surface asset ID, Material ID, or MaterialInstance ID."},
            "renderTarget":{"type":["string","null"],"description":"Entity ID carrying a RenderTarget component whose live camera image paints this geometry surface."},"clip":{"type":["string","null"]},
            "size":point,"translation":point,"scale":point,"rotation":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
            "color":color,"tint":color,"opacity":range(0.,1.,"fraction"),"emission":range(0.,128.,"multiplier"),"roughness":range(0.,1.,"fraction"),"metallic":range(0.,1.,"fraction"),
            "wetness":range(0.,1.,"rain wetness response multiplier, 0 keeps surface matte in rain, default 1"),
            "shading":{"type":["object","null"],"required":["family"],"additionalProperties":false,"properties":{
                "family":{"enum":world::shading::FAMILIES},"weight":range(0.,1.,"fraction"),"roughness":range(0.,1.,"layer roughness"),"ior":range(1.,2.5,"index of refraction"),
                "iris":range(0.05,0.5,"eye only: iris radius in texture space from the map centre, default 0.16"),"depth":range(0.,1.,"eye only: iris depth under the cornea as a share of its radius, default 0.45"),"skinSpecular":range(0.,1.,"reflection strength for skin only")}},
            "repeat":range(0.001,1024.,"UV multiplier"),
            "uvMeters":{"type":["array","null"],"minItems":2,"maxItems":2,"items":range(0.001,4096.,"metres per texture repeat"),"description":"Local horizontal and vertical tile size on boxes, planes, cylinders, cones or tubes."},
            "parts":{"type":"array","items":{"$ref":"#"},"description":"Nested Visual nodes. Maximum depth 16 and 2048 nodes in total."},
            "positions":{"type":"array","maxItems":240000,"items":point},"normals":{"type":"array","items":point},
            "indices":{"type":"array","maxItems":720000,"items":{"type":"integer","minimum":0,"maximum":239999}},
            "uv":{"type":"array","items":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}}},
            "speed":range(-32.,32.,"playback multiplier"),"looping":{"type":"boolean"},
            "segments":{"type":"integer","minimum":3,"maximum":128},"tube":{"type":"number","minimum":0.001,"exclusiveMaximum":0.5},
            "bevel":range(0.,2048.,"metres"),"gi":{"type":"boolean"},"castsShadow":{"type":"boolean"},"visible":{"type":"boolean"},
            "shadowOnly":{"type":"boolean","default":false,"description":"Cast shadows without appearing in any view or in bounce light. Inherited by nested parts."},
            "sortOffset":{"type":"number","minimum":-10000,"maximum":10000,"default":0,"description":"Metres added to the distance by which see-through pieces are sorted. Below 0 the piece draws later, over things that stand nearer. Adds up through nested parts."},
            "receivesDecals":{"type":"boolean","default":true,"description":"Let projected decals paint this geometry. False keeps ground marks off things that move over them. Inherited by nested parts."},
            "form":{"type":["string","null"],"enum":["whole","broken",null],"description":"State of a breakable model that this node shows. The simulation swaps whole for broken when the first piece comes off. destruction.breakable makes the broken model and sets both."},
            "viewmodel":{"type":"boolean","default":false,"description":"Render in the dedicated first-person viewmodel pass (independent FOV, tight near clip, isolated depth). Inherited by nested parts."},
            "viewmodelShadow":{"type":"boolean","default":false,"description":"Allow a viewmodel piece to cast world shadows (requires viewmodel: true on this node or an ancestor group)."}
        }),json!([])),
        "Prop"=>("presentation",json!({"kind":{"enum":["box","tree","pine","rock","ruin","arch","cart","tower","wall","shrub","tent","banner","bridge","house","mesh","torch","windmill","fence"]},
            "size":point,"asset":{"type":["string","null"]},"tint":color,"roughness":range(0.,1.,"linear"),"metallic":range(0.,1.,"linear"),
            "variant":{"type":"integer","minimum":0},"castsShadow":{"type":"boolean"}}),json!([])),
        "Light"=>("presentation",json!({"shadow":{"type":"string","enum":["proxy","map","none"],"default":"proxy","description":"Map requests cached mesh shadows for important local light faces. The default traces bounding volumes."},"color":color,"lumens":range(0.,4000000.,"lm"),"radius":range(0.1,500.,"m"),"scattering":range(0.,4.,"volumetric light gain, default 0"),"spot":{"type":"object","additionalProperties":false,"required":["inner","outer"],"properties":{"direction":point,"inner":range(0.,88.9,"degrees"),"outer":range(0.1,89.,"degrees")},"description":"Local axis defaults to [0,0,-1]. Specify half angles with at least 0.1 degrees of falloff."},"source":{"type":"object","required":["kind"],"properties":{"kind":{"type":"string","enum":["sphere","rect","tube"]},"radius":range(0.,2.,"m, sphere 0.001–2, tube 0–1"),"width":range(0.01,20.,"m along local X"),"height":range(0.01,20.,"m along local Y"),"length":range(0.01,20.,"m along local X")},"description":"Emitter size. A sphere softens mapped shadows. A rect (one-sided, towards local -Z) or tube is an area light and cannot be a spot. The radius must reach past it."},"emissive":{"type":"string","description":"ID of the torch whose emissive surface follows this light."},"flicker":{"type":"object","additionalProperties":false,"required":["amount","rate"],"properties":{"amount":range(0.,1.,"share of its lumens, up and down"),"rate":range(0.1,60.,"times a second"),"sway":range(0.,10.,"m from its place")},"description":"Unsteady like a fire, in every picture and without a script. Lumens and place are the mean."}}),json!(["color","lumens","radius"])),
        "Camera"=>("presentation",json!({"target":point,"fov":range(10.,100.,"degrees"),
            "nearMeters":range(0.01,10000.,"near clip plane in metres, default 0.07"),
            "farMeters":range(0.01,10000.,"far clip plane in metres, default 490"),
            "viewmodelFov":range(10.,120.,"vertical FOV in degrees for first-person viewmodels"),
            "viewmodelNearMeters":range(0.002,1.0,"near clip distance in metres for first-person viewmodels, default 0.01"),
            "viewmodel":{"type":"boolean","description":"Render first-person viewmodels in this camera (primary defaults true; secondary views default false)."},
            "grade":crate::grading::grade_schema(),"optics":crate::grading::optics_schema()}),json!(["target","fov"])),
        "RenderTarget"=>("presentation",json!({
            "target":point,
            "fov":range(5.,155.,"vertical degrees, default 50"),
            "roll":range(-100.,100.,"radians, default 0"),
            "nearMeters":range(0.01,10000.,"near clip distance in metres"),
            "farMeters":range(0.01,10000.,"far clip distance in metres"),
            "size":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"integer","minimum":64,"maximum":1024,"multipleOf":2},"description":"Internal render resolution [width, height], default [512, 512]"},
            "active":{"type":"boolean","default":true,"description":"Whether this render target renders on schedule"},
            "every":{"type":"integer","minimum":0,"maximum":60,"default":1,"description":"Update cadence in frames (0 = on-demand via refresh:true)"},
            "mode":{"type":"string","enum":["optical","monitor"],"default":"optical","description":"optical = scene-linear HDR for scopes/mirrors; monitor = independent exposure with soft highlight rolloff for CCTV screens"},
            "exposure":range(0.05,16.,"exposure multiplier, default 1"),
            "taa":{"type":"boolean","default":false,"description":"Enable temporal anti-aliasing history on this render target"},
            "hide":{"type":"array","maxItems":2,"items":{"type":"string"},"description":"Up to 2 entity IDs hidden from this camera (e.g. scope housing or lens mesh)"}
        }),json!([])),
        "Collider"=>("simulation",json!({"radius":{"type":"number","exclusiveMinimum":0,"maximum":40,"description":"metres"},"sensor":{"type":"boolean"}}),json!(["radius"])),
        "Decal"=>("presentation",json!({"size":{"type":"array","minItems":3,"maxItems":3,"items":range(0.01,64.,"metres: width, depth along the local -Y projection, length")},
            "color":color,"opacity":range(0.,1.,"linear, default 1"),"shape":{"type":"string","enum":["box","disc"],"default":"box"},
            "edge":range(0.,1.,"fraction of the footprint that fades at the rim, default 0.1"),"roughness":range(0.,1.,"replaces the surface roughness"),
            "texture":{"type":"string","description":"surface asset painted through the box: colour, opacity, normal, roughness and metalness"},
            "metallic":range(0.,1.,"replaces the surface metalness"),"normal":range(0.,2.,"strength of the texture's normal map, default 1"),
            "emission":range(0.,128.,"light given off as a multiple of the colour, default 0"),"emissive":{"type":"string","description":"surface asset whose colour the decal gives off"}}),json!(["size","color"])),
        "Gas"=>("presentation",json!({
            "asset":{"type":"string","minLength":1,"description":"Animated volume from fluid.bake with volumeEdge"},
            "actorClock":{"type":"boolean","default":false,"description":"Use the Driver clock in place of scene seconds"},
            "offset":range(-3600.,3600.,"Clip time offset in seconds"),
            "speed":range(0.,256.,"Playback speed, default 1"),
            "density":range(0.,256.,"Optical thickness multiplier, default 1"),
            "fire":range(0.,256.,"Emitted light multiplier, default 1"),
            "turbulence":range(0.,1.,"Motion detail, zero preserves the sampled grid"),
            "fade":{"type":"array","minItems":2,"maxItems":2,"items":range(0.,3600.,"seconds"),"description":"Fade in and out in clip time. Ignored on loops."}
        }),json!(["asset"])),
        "BendVolume"=>("presentation",json!({
            "size":{"type":"array","minItems":3,"maxItems":3,"items":range(0.05,16.,"metres: width, height above the underside and length of the box whose leaves are pressed. Make the height reach the tallest leaves.")},
            "offset":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"metres"),"description":"Centre of the underside in the entity's space, default [0,0,0]. The transform's scale is not applied."},
            "rotation":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"},"description":"Unit quaternion that turns the box in the entity's space, default [0,0,0,1]. Leaves are pressed along the box's -Y."},
            "edge":range(0.01,4.,"metres outside the box over which the press fades out, default 0.15"),
            "strength":range(0.,1.,"share of the way down, default 1"),
            "flex":range(0.01,1.,"wind bend weight from which a leaf goes all the way down, default 0.1; lighter weights move in proportion"),
            "easeIn":range(0.,10.,"seconds to press down, default 0.2"),"easeOut":range(0.,10.,"seconds to rise again, default 0.5"),
            "active":{"type":"boolean","default":true,"description":"false lets the leaves rise and keeps the volume for later"}
        }),json!(["size"])),
        "Clearing"=>("presentation",json!({
            "areas":{"type":"array","minItems":1,"maxItems":world::schema::Clearing::AREAS,"description":"Rectangles where none of the ground's own grass and flowers grow, such as the floor of a house. They stand and turn with the entity. The transform's scale is not applied.",
                "items":{"type":"object","additionalProperties":false,"required":["size"],"properties":{
                    "center":{"type":"array","minItems":2,"maxItems":2,"items":range(-1000.,1000.,"metres along the entity's X and Z"),"default":[0,0]},
                    "size":{"type":"array","minItems":2,"maxItems":2,"items":range(0.05,1000.,"metres along the entity's X and Z")}}}}
        }),json!(["areas"])),
        "Policy"=>("simulation",json!({
            "policy":{"type":"string","description":"Named policy in play.npc.policies. Mutually exclusive with inline."},
            "inline":{"type":"object","description":"Self-contained declarative policy object ({entry, modes, transitions}) carried directly by this entity or prefab."},
            "profile":{"type":"string","description":"Perception profile in play.npc.profiles (defaults to a standard profile if omitted)."},
            "targets":{"type":"array","items":{"type":"string"},"description":"Target actor IDs observed by this NPC."},
            "team":{"type":"string","description":"Named team for fact sharing and spacing queries."},
            "phase":{"type":"integer","minimum":0,"maximum":35999,"description":"Explicit scheduling phase tick offset."},
            "entry":{"type":"string","description":"Optional entry mode override."},
            "enabled":{"type":"boolean","default":true,"description":"Enable or disable automatic policy evaluation."}
        }),json!([])),
        "Spot"=>("simulation",json!({
            "id":{"type":"string","description":"Optional explicit spot ID (defaults to entity ID)."},
            "offset":point,
            "facing":point,
            "tags":{"type":"array","maxItems":16,"items":{"type":"string"},"description":"Semantic tags for filtering in spots queries (e.g. cover, formation, flank)."},
            "capacity":{"type":"integer","minimum":1,"maximum":32,"default":1,"description":"Max concurrent claimants."},
            "leaseTicks":{"type":"integer","minimum":1,"maximum":36000,"description":"Default claim lease duration in 60 Hz ticks."},
            "snapToNav":{"type":"boolean","default":false,"description":"Snap resolved world position onto the 3D navmesh."},
            "navProfile":{"type":"string","description":"Navmesh profile used when snapToNav is true (defaults to walk)."},
            "snapRadius":range(0.05,32.,"metres, default 2"),
            "enabled":{"type":"boolean","default":true,"description":"Whether this spot is active for queries and claiming."}
        }),json!([])),
        "Emitter"=>{
            let turbulence=json!({"type":["object","null"],"additionalProperties":false,"description":"Curl-noise force.","properties":{
                  "strength":preset(range(0.,100.,"peak acceleration, m/s²"),json!(2.)),"frequency":preset(range(0.01,20.,"cycles per metre"),json!(0.75)),"scrollSpeed":preset(range(0.,50.,"m/s"),json!(0.6))}});
            let collide_scene=json!({"type":["object","null"],"additionalProperties":false,"description":"Bounce off scene geometry.","properties":{
                  "enabled":{"type":"boolean","default":true},"friction":preset(range(0.,1.,"tangential"),json!(0.25)),"restitution":preset(range(0.,1.,"retained normal speed"),json!(0.45)),
                  "depthBuffer":{"type":"boolean","default":true,"description":"Also bounce off surfaces found in the depth buffer."},
                  "radiusScale":preset(range(0.1,4.,"collision radius / sprite radius"),json!(1.))}});
            let attractor=json!({"type":["object","null"],"additionalProperties":false,"description":"Point or vortex force.","properties":{
                  "center":{"type":"array","minItems":3,"maxItems":3,"items":range(-2000.,2000.,"metres"),"default":[0,0,0],"description":"Offset from the emitter, or a world position when local is false."},
                  "strength":preset(range(-200.,200.,"m/s², negative repels"),json!(5.)),"radial":preset(range(-10.,10.,"weight of the pull"),json!(1.)),"swirl":preset(range(-10.,10.,"weight of the turn around axis"),json!(0.)),
                  "axis":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"direction"),"default":[0,1,0],"description":"Swirl axis. Must not be zero."},
                  "radius":preset(range(0.,500.,"falloff in metres, 0 for a soft inverse-distance falloff"),json!(12.)),"local":{"type":"boolean","default":true,"description":"Read center as an offset from the emitter."}}});
            let ribbon=json!({"type":["object","null"],"additionalProperties":false,"description":"Draw each particle as a streak or a trail.","properties":{
                  "enabled":{"type":"boolean","default":true},"width":preset(range(0.,4.,"half-width in metres, 0 for the particle radius"),json!(0.)),
                  "segments":{"type":"integer","minimum":1,"maximum":16,"default":1,"description":"1 is a streak along the velocity, 2 or more a connected trail."},
                  "stretch":preset(range(0.,10.,"streak length multiplier"),json!(1.))}});
            let sub_emitter=json!({"type":["object","null"],"additionalProperties":false,"description":"Burst of small streaks where a particle hits something.","properties":{
                  "burstCount":{"type":"integer","minimum":1,"maximum":32,"default":4,"description":"particles per hit"},"spread":preset(range(0.,50.,"m/s, random"),json!(1.5)),"speed":preset(range(0.,100.,"m/s off the surface"),json!(3.)),
                  "color":preset(color.clone(),json!("#ffd27d")),"lifetime":preset(range(0.05,10.,"seconds"),json!(0.6)),"radius":preset(range(0.002,4.,"m at the start"),json!(0.03)),
                  "onCollision":{"type":"boolean","default":true,"description":"Burst on a floor or scene hit."},"onWater":{"type":"boolean","default":true,"description":"Burst on entering water."}}});
            let pair=|item:Value,default:Value,text:&str|json!({"type":"array","minItems":2,"maxItems":2,"items":item,"default":default,"description":text});
            let on=|default:bool,text:&str|json!({"type":"boolean","default":default,"description":text});
            let sheet=json!({"type":["object","null"],"additionalProperties":false,"required":["surface"],"description":"Frames of a film on one surface, in rows from the top left, which every particle plays from its own birth. These particles are drawn from back to front, at most 4096 in a scene.","properties":{
                  "surface":{"type":"string","minLength":1,"description":"surface asset with the frames"},
                  "columns":{"type":"integer","minimum":1,"maximum":32,"default":8},"rows":{"type":"integer","minimum":1,"maximum":32,"default":8},
                  "frames":{"type":"integer","minimum":0,"maximum":1024,"default":0,"description":"cells in use, 0 for all"},
                  "seconds":preset(range(0.,600.,"seconds one run takes, 0 for the particle's lifetime"),json!(0.)),
                  "ease":preset(range(1.,8.,"how much the film slows toward its end, as an exponent: 1 is even, 2 starts at twice the pace and comes to rest. Not with loop"),json!(1.)),
                  "loop":on(false,"Start over at the end instead of holding the last frame."),"randomStart":on(false,"Begin each particle at a random frame."),
                  "blend":on(true,"Blend each frame into the next."),"mirror":on(false,"Mirror a random half of the particles left to right."),
                  "turn":preset(range(0.,std::f64::consts::PI,"greatest random turn at birth, either way, in radians"),json!(0.)),
                  "foot":preset(range(0.,1.,"where on the frame the particle sits, from its lower edge to its upper one"),json!(0.5)),
                  "soft":preset(range(0.,100.,"metres over which it fades into geometry behind it, 0 to go by its size"),json!(0.)),
                  "fade":pair(range(0.,1.,"share of the lifetime"),json!([0.,0.2]),"Shares of the lifetime spent fading in and out. Together at most 1."),
                  "zoom":pair(json!({"type":"number","minimum":0.01,"maximum":8}),json!([1.,1.]),"For a film shot through a lens that pulls back: width of the first frame as a share of radius, and the exponent with which it grows to all of it."),
                  "motion":preset(range(0.,1.,"how far a full value of the surface's normal map moves a frame on toward the next while they blend, as a share of the frame: red to the right, green down, 128 for no motion. Fast gas then does not show twice. 0 without such a map"),json!(0.)),
                  "gas":on(false,"Read the frames as gas that the scene lights: red is sunlight reaching it, blue light from the sky, the metallic map its heat and alpha how much it hides."),
                  "sunRight":on(false,"With gas: the sun of the film stood to its right, not its left. The picture is mirrored to agree with the scene's sun."),
                  "oneSided":on(false,"With gas: never mirrored, for a film that fits one side of a thing beside it, such as smoke from a window."),
                  "fireMap":on(false,"With gas: the surface's roughness says how bright the fire is at each place, and its metallic only which color it has."),
                  "fire":preset(range(0.,1000.,"with gas: brightness of what is hot"),json!(5.)),"fireColor":preset(color.clone(),json!("#ff7e23"))}});
            let settings=json!({"space":{"type":"string","enum":["local","world"],"default":"local","description":"'world' leaves particles where they were born and turns velocity, spread and volume with the emitter at each birth. 'local' (default) keeps them in world axes and carries live particles along with the emitter."},
                "capacity":{"type":"integer","minimum":1,"maximum":8192,"description":"particles alive at once. Births beyond it are thinned evenly. Leave room for burst + rate × lifetime."},
                "burst":{"type":"integer","minimum":0,"maximum":8192,"default":0,"description":"particles born at once when a pulse starts, on top of the rate. At most capacity. A pulse starts when rate goes from 0 to above 0, and when an emitter enters with its rate set. A change between two rates above 0, or hiding and showing, starts none."},"lifetime":range(0.01,30.,"seconds"),
                "start":range(0.,86400.,"seconds after the game starts before the first birth"),"seed":{"type":"integer","minimum":0,"maximum":4294967295u64},
                "velocity":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"m/s at birth. See space for the axes.")},
                "spread":{"type":"array","minItems":3,"maxItems":3,"items":range(0.,100.,"m/s plus or minus")},
                "volume":{"type":"array","minItems":3,"maxItems":3,"items":range(0.,200.,"m half extent")},
                "outward":preset(range(-200.,200.,"m/s at birth away from the emitter's upright axis. Births then fill a disc of volume, not a box, so a burst leaves as a ring"),json!(0.)),
                "acceleration":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"m/s² world axes")},
                "drag":range(0.,20.,"horizontal damping per second"),"wind":range(-10.,10.,"drift multiplier"),
                "rain":range(0.,1.,"fraction of opacity lost in rain"),
                "radius":{"type":"array","minItems":2,"maxItems":2,"items":range(0.,200.,"m, start and end")},
                "sizeSpread":preset(range(0.,0.95,"how far a particle's size may lie from radius, either way, as a share of it"),json!(0.)),
                "opacity":range(0.,1.,"linear"),
                "sceneLight":{"type":"boolean","default":false,"description":"Light every sprite of this emitter, including ribbon trails and subEmitter bursts, with the scene's sun, sky and lamps. Off, each kind and trail keeps its own brightness: sparks and ribbons glow in the dark, and dust takes sun and sky but no lamps."},
                "sheet":sheet,
                "gpuSim":{"type":"boolean","default":false,"description":"Use the stateful GPU simulation, which steps each particle from its last state. turbulence, collideScene, attractor, ribbon and subEmitter turn it on by themselves. Presentation only: gameplay digests do not change."},
                "turbulence":turbulence,"collideScene":collide_scene,"attractor":attractor,"ribbon":ribbon,"subEmitter":sub_emitter,
                "spin":range(-100.,100.,"rad/s"),"aspect":range(0.02,4.,"height / width"),
                "collision":{"type":["object","null"],"additionalProperties":false,"properties":{"floor":{"type":["number","null"],"minimum":-2000,"maximum":2000,"description":"world Y, needs negative Y acceleration"},
                  "restitution":range(0.,1.,"retained speed"),"extinguishInWater":{"type":"boolean"}}}
            });
            ("presentation",json!({"kind":{"type":"string","enum":["smoke","dust","mist","motes","embers"]},"rate":range(0.,20000.,"particles born per second, for as long as it is above 0. At 0, live particles age out."),"color":color.clone(),
            "simulation":{"type":"object","additionalProperties":false,"default":world::particles::Config::default(),
              "description":"Optional GPU emitter. Positions in metres. Time in presentation seconds. Capacity admission precedes weather and visibility.",
              "properties":settings}}),json!(["kind","rate","color"]))},
        "Custom"=>("extension",json!({}),json!([])),
        _=>anyhow::bail!("no component has the name {name}. The components are {}. The ground is `terrain`, or one field such as terrain.paths, and the controls are `play.controls`. For what a kit brings, use kit.describe",COMPONENTS.join(", "))
    };
    let mut schema=json!({"type":"object","properties":properties,"required":required,"additionalProperties":name=="Custom"});
    if name=="Visual" {
        schema["not"]=json!({"required":["color","tint"]});
        schema["allOf"]=json!([
            {"if":{"required":["kind"],"properties":{"kind":{"const":"model"}}},
             "then":{"required":["asset"],"properties":{"asset":{"type":"string","minLength":1}}}},
            {"if":{"required":["kind"],"properties":{"kind":{"const":"torus"}}},
             "then":{"properties":{"tube":{"exclusiveMaximum":0.25}}}}
        ]);
    }
    Ok(json!({"name":name,"version":1,"class":class,"grant":"stage","schema":schema}))
}
