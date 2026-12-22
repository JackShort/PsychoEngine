use anyhow::Result;
use serde_json::{Value,json};
pub fn rule(r:&str)->Value{
    if let Some(v)=crate::topics::rule(r){return v}
    let text=match r{
        "accept"=>"Every selected formation passed ownership, activity, destination, queue and gameplay checks.",
        "no_control"=>"The command came from a spectator or a seat other than the current player.",
        "foreign"|"formation.owner"=>"Use formations owned by the issuing army. Identity is the army ID in the project and the zero-based seat at runtime.",
        "inactive"=>"An eliminated formation cannot respond. A routing formation can only rally.",
        "invalid_goal"=>"Choose an available ground point with enough clearance or an active opposing formation.",
        "invalid_facing"=>"A facing direction needs a nonzero two-component vector within the ground bounds.",
        "outside_map"=>"Play coordinates are bounded by 5200 centimetres on each axis.",
        "duplicate"=>"Each formation can appear at most once in an order.",
        "busy"=>"An earlier accepted order already wrote this formation on this tick. Schedule a later tick.",
        "cooldown"=>"Wait for the rally cooldown to finish.",
        "queue_full"=>"Replace the current order or wait for one of the eight queued slots to become free.",
        "unknown_group"=>"Select at least one live formation index from run.query.",
        "group_rejected"=>"Another member of this group order failed. No part of the order was applied.",
        "transform.cycle"=>"Parent chains must terminate at a root in 32 links or less.",
        "formation.slots"=>"Use count 1 to 64, columns 1 to count, a nonzero facing and spacing at least twice the role footprint.",
        "formation.blocked"|"formation.slot_blocked"=>"Move the formation away from a solid collider or inspect the ground path at its spawn.",
        "formation.crew"=>"A siege group has exactly two members. They are included in the army total.",
        "edit.expected_head"=>"Read the new branch head, inspect revision.diff, then reapply the intended change using a fresh request key.",
        "army.empty"=>"Deploy at least one formation per army.",
        "asset.reference"=>"Import a local mesh first and set Prop.asset to its logical ID.",
        _=>"Inspect the reported path with scene.query or trace.explain. Project gameplay programs may return custom reasons."
    };
    json!({"rule":r,"explanation":text})
}
pub const COMPONENTS:&[&str]=&["Transform","Driver","Body","Extensions","Visual","battle.Formation","Prop","Collider","Light","Camera","RenderTarget","Emitter","Decal","BendVolume","Policy","Spot","Player","Walkable","Goal","Interaction","Custom"];

fn deformation_schema() -> Value {
    let span = json!({
        "type":["object","null"],"additionalProperties":false,"required":["first","count"],
        "description":"Vertex range in the stream. Count must match the selected models.mesh detail level. first + count must fit in a u32.",
        "properties":{
            "first":{"type":"integer","minimum":0,"maximum":u32::MAX - 1},
            "count":{"type":"integer","minimum":1,"maximum":u32::MAX}
        }
    });
    json!({
        "type":["object","null"],"additionalProperties":false,
        "description":"Bind an imported model to a gpu.deform stream. Supply coarse, fine or both. An absent plugin leaves the binding dormant.",
        "required":["plugin","stream","meshId"],
        "properties":{
            "plugin":{"type":"string","pattern":"^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$"},
            "stream":{"type":"string","pattern":"^[A-Za-z][A-Za-z0-9_]{0,63}$"},
            "meshId":{"type":"string","pattern":"^[0-9a-f]{64}$","description":"Mesh digest from models.mesh."},
            "coarse":span,"fine":span
        },
        "anyOf":[
            {"required":["coarse"],"properties":{"coarse":{"type":"object"}}},
            {"required":["fine"],"properties":{"fine":{"type":"object"}}}
        ]
    })
}

pub fn component(name:&str)->Result<Value>{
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
                {"type":"object","description":"One 3D body with nonoverlapping convex, cylinder or cone parts in body-local coordinates. Convex parts have up to 256 vertices and 496 triangles in total. Validate with geometry.compound.",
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
            "asset":{"type":["string","null"]},"material":{"type":["string","null"]},"renderTarget":{"type":["string","null"],"description":"Entity ID carrying a RenderTarget component whose live camera image paints this geometry surface."},"clip":{"type":["string","null"]},
            "size":point,"translation":point,"scale":point,"rotation":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
            "color":color,"tint":color,"opacity":range(0.,1.,"fraction"),"emission":range(0.,128.,"multiplier"),"roughness":range(0.,1.,"fraction"),"metallic":range(0.,1.,"fraction"),
            "wetness":range(0.,1.,"rain wetness response multiplier, 0 keeps surface matte in rain, default 1"),
            "deformation":deformation_schema(),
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
            "viewmodel":{"type":"boolean","default":false,"description":"Render in the dedicated first-person viewmodel pass (independent FOV, tight near clip, isolated depth). Inherited by nested parts."},
            "viewmodelShadow":{"type":"boolean","default":false,"description":"Allow a viewmodel piece to cast world shadows (requires viewmodel: true on this node or an ancestor group)."}
        }),json!([])),
        "battle.Formation"=>("simulation",json!({"owner":{"type":"string","description":"game.armies ID"},"kind":{"enum":["foot","cavalry","siege"]},
            "count":{"type":"integer","minimum":1,"maximum":64},"columns":{"type":"integer","minimum":1,"maximum":64},
            "spacingM":range(0.84,5.0,"metres"),"facing":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"integer","minimum":-1000,"maximum":1000}}}),
            json!(["owner","kind","count","columns","spacingM","facing"])),
        "Prop"=>("presentation",json!({"kind":{"enum":["box","tree","pine","rock","ruin","arch","cart","tower","wall","shrub","tent","banner","bridge","house","mesh","torch","windmill","fence"]},
            "size":point,"asset":{"type":["string","null"]},"tint":color,"roughness":range(0.,1.,"linear"),"metallic":range(0.,1.,"linear"),
            "variant":{"type":"integer","minimum":0},"castsShadow":{"type":"boolean"}}),json!([])),
        "Light"=>("presentation",json!({"shadow":{"type":"string","enum":["proxy","map","none"],"default":"proxy","description":"Map requests cached mesh shadows for important local light faces. The default traces bounding volumes."},"color":color,"lumens":range(0.,200000.,"lm"),"radius":range(0.1,100.,"m"),"scattering":range(0.,4.,"volumetric light gain, default 0"),"spot":{"type":"object","additionalProperties":false,"required":["inner","outer"],"properties":{"direction":point,"inner":range(0.,88.9,"degrees"),"outer":range(0.1,89.,"degrees")},"description":"Local axis defaults to [0,0,-1]. Specify half angles with at least 0.1 degrees of falloff."},"source":{"type":"object","required":["kind"],"properties":{"kind":{"type":"string","enum":["sphere","rect","tube"]},"radius":range(0.,2.,"m, sphere 0.001–2, tube 0–1"),"width":range(0.01,20.,"m along local X"),"height":range(0.01,20.,"m along local Y"),"length":range(0.01,20.,"m along local X")},"description":"Emitter size. A sphere softens mapped shadows. A rect (one-sided, towards local -Z) or tube is an area light and cannot be a spot. The radius must reach past it."},"whenComplete":{"type":"string","description":"Switch on when this interaction completes."},"emissive":{"type":"string","description":"ID of the torch whose emissive surface follows this light."}}),json!(["color","lumens","radius"])),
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
            let settings=json!({"space":{"type":"string","enum":["local","world"],"default":"local","description":"'world' leaves particles where they were born and turns velocity, spread and volume with the emitter at each birth. 'local' (default) keeps them in world axes and carries live particles along with the emitter."},
                "capacity":{"type":"integer","minimum":1,"maximum":8192,"description":"particles alive at once. Births beyond it are thinned evenly. Leave room for burst + rate × lifetime."},
                "burst":{"type":"integer","minimum":0,"maximum":8192,"default":0,"description":"particles born at once when a pulse starts, on top of the rate. At most capacity. A pulse starts when rate goes from 0 to above 0, and when an emitter enters with its rate set. A change between two rates above 0, or hiding and showing, starts none."},"lifetime":range(0.01,30.,"seconds"),
                "start":range(0.,86400.,"seconds after the game starts before the first birth"),"seed":{"type":"integer","minimum":0,"maximum":4294967295u64},
                "velocity":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"m/s at birth. See space for the axes.")},
                "spread":{"type":"array","minItems":3,"maxItems":3,"items":range(0.,100.,"m/s plus or minus")},
                "volume":{"type":"array","minItems":3,"maxItems":3,"items":range(0.,200.,"m half extent")},
                "acceleration":{"type":"array","minItems":3,"maxItems":3,"items":range(-100.,100.,"m/s² world axes")},
                "drag":range(0.,20.,"horizontal damping per second"),"wind":range(-10.,10.,"drift multiplier"),
                "rain":range(0.,1.,"fraction of opacity lost in rain"),
                "radius":{"type":"array","minItems":2,"maxItems":2,"items":range(0.,12.,"m, start and end")},
                "opacity":range(0.,1.,"linear"),
                "sceneLight":{"type":"boolean","default":false,"description":"Light every sprite of this emitter, including ribbon trails and subEmitter bursts, with the scene's sun, sky and lamps. Off, each kind and trail keeps its own brightness: sparks and ribbons glow in the dark, and dust takes sun and sky but no lamps."},
                "gpuSim":{"type":"boolean","default":false,"description":"Use the stateful GPU simulation, which steps each particle from its last state. turbulence, collideScene, attractor, ribbon and subEmitter turn it on by themselves. Presentation only: gameplay digests do not change."},
                "turbulence":turbulence,"collideScene":collide_scene,"attractor":attractor,"ribbon":ribbon,"subEmitter":sub_emitter,
                "spin":range(-100.,100.,"rad/s"),"aspect":range(0.02,4.,"height / width"),
                "collision":{"type":["object","null"],"additionalProperties":false,"properties":{"floor":{"type":["number","null"],"minimum":-2000,"maximum":2000,"description":"world Y, needs negative Y acceleration"},
                  "restitution":range(0.,1.,"retained speed"),"extinguishInWater":{"type":"boolean"}}}
            });
            ("presentation",json!({"kind":{"type":"string","enum":["smoke","dust","mist","motes","embers"]},"rate":range(0.,500.,"particles born per second, for as long as it is above 0. At 0, live particles age out."),"color":color.clone(),
            "simulation":{"type":"object","additionalProperties":false,"default":world::particles::Config::default(),
              "description":"Optional GPU emitter. Positions in metres. Time in presentation seconds. Capacity admission precedes weather and visibility.",
              "properties":settings}}),json!(["kind","rate","color"]))},
        "Player"=>("simulation",json!({"goal":{"type":"string"},"color":color,"radius":range(0.15,1.5,"metres"),"speed":range(0.5,12.,"metres per second"),"inventory":{"type":"object"},"dashTicks":{"type":"integer","minimum":0,"maximum":180},"rechargeTicks":{"type":"integer","minimum":0,"maximum":3600}}),json!(["goal"])),
        "Walkable"=>("simulation",json!({"size":{"type":"array","items":range(2.,104.,"metres"),"minItems":2,"maxItems":2}}),json!(["size"])),
        "Goal"=>("simulation",json!({"radius":range(0.25,12.,"metres"),"requires":{"type":"array","items":{"type":"string"}},"message":{"type":"string","maxLength":256}}),json!([])),
        "Interaction"=>("simulation",json!({"prompt":{"type":"string","maxLength":128},"radius":range(0.25,12.,"metres"),"faceTarget":{"type":"boolean"},"priority":{"type":"integer"},"automatic":{"type":"boolean"},
           "cost":{"type":"object"},"give":{"type":"object"},"requires":{"type":"array","items":{"type":"string"}},"lines":{"type":"object","description":"Start at start. Each line has text and choices with label, optional next and final-only give or cost maps."}}),json!([])),
        "Extensions"=>return Ok(json!({"name":"Extensions","version":1,"class":"simulation","grant":"stage",
            "schema":{"type":"object","description":"Map installed simulation-v2 plugin IDs to component maps on scene roots. plugin.inspect returns exact manifest.simulation.components field types, bounds and defaults.",
                "additionalProperties":{"type":"object","minProperties":1,"additionalProperties":{"type":"object"}}},
            "example":{"springs":{"Mount":{"rest":0.9}}}})),
        "Custom"=>("extension",json!({}),json!([])),
        _=>anyhow::bail!("unknown component. Inspect installed kit schemas with kit.describe")
    };
    let mut schema=json!({"type":"object","properties":properties,"required":required,"additionalProperties":name=="Custom"});
    if name=="Visual" {
        schema["not"]=json!({"required":["color","tint"]});
        schema["allOf"]=json!([
            {"if":{"required":["deformation"],"properties":{"deformation":{"type":"object"}}},
             "then":{"required":["kind"],"properties":{"kind":{"const":"model"}}}},
            {"if":{"required":["kind"],"properties":{"kind":{"const":"model"}}},
             "then":{"required":["asset"],"properties":{"asset":{"type":"string","minLength":1}}}},
            {"if":{"required":["kind"],"properties":{"kind":{"const":"torus"}}},
             "then":{"properties":{"tube":{"exclusiveMaximum":0.25}}}}
        ]);
    }
    Ok(json!({"name":name,"version":1,"class":class,"grant":"stage","schema":schema}))
}
