//! Executable examples used by describe and MCP tool discovery.
use super::*;

pub fn apply(name: &str, example: &mut Value) {
    let curve =
        json!({"kind":"catmullRom","points":[[-4,0.2,1],[0,0.2,0],[4,0.2,1]],"widths":[1,1.25,1]});
    let sweep =
        json!({"curve":curve,"profile":[[-1,0],[0,0.03],[1,0]],"segments":32,"lods":[16,8]});
    let state = json!({"seed":18,"stream":"grove"});
    let scatter = json!({"state":state,"count":24,"bounds":[-10,-10,10,10],"spacing":1.5});
    let visual = json!({"kind":"box","size":[1,2,3],"translation":[0,1,0]});
    let fit = json!({"visual":visual,"settings":{"kind":"hull"}});
    if example.get("id").is_some() {
        example["id"] = json!("trail");
    }
    match name {
        "geometry.curve" => {
            example["items"] = json!([{"curve":curve,"sampling":{"fractions":[0,0.5,1]}}])
        }
        "geometry.sweep" => example["items"] = json!([sweep]),
        "geometry.polygon" => {
            example["items"] = json!([{"op":"triangulate","regions":[{
            "outer":[[-5,-5],[5,-5],[5,5],[-5,5]],"holes":[[[-1,-1],[-1,1],[1,1],[1,-1]]]}]}])
        }
        "geometry.random" => {
            example["items"] = json!([{"state":state,"count":10,"distribution":{"type":"uniform"}}])
        }
        "geometry.sample" => {
            example["items"] = json!([{"points":[[0,0],[5,5]],"radius":0.4,"overhead":4}])
        }
        "geometry.query" => {
            example["items"] = json!([{"type":"nearest","origin":[0,0,0],"filter":{"limit":8}}])
        }
        "geometry.mesh" => {
            example["items"] =
                json!([{"mesh":{"positions":[[0,0,0],[0,0,1],[1,0,0]],"indices":[0,1,2]}}])
        }
        "geometry.scatter" => example["items"] = json!([scatter]),
        "geometry.compound" => {
            let faces = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
            example["items"] = json!([{"shape":{"type":"compound","parts":[
                {"type":"convex","vertices":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],"triangles":faces},
                {"type":"convex","vertices":[[0,0,0],[0,1,0],[1,0,0],[0,0,-1]],"triangles":faces}
            ]},"mass":2}]);
        }
        "geometry.convex" => {
            example["items"] = json!([{"shape":{"type":"convex",
            "vertices":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],
            "triangles":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]},"mass":2}])
        }
        "geometry.ragdoll" => {
            example["items"] = json!([{"bones":[
                {"name":"Hips","translation":[0,1,0]},
                {"name":"Spine","parent":0,"translation":[0,1.15,0]},
                {"name":"Head","parent":1,"translation":[0,1.55,0]},
                {"name":"LeftUpLeg","parent":0,"translation":[0.09,0.93,0]},
                {"name":"LeftLeg","parent":3,"translation":[0.09,0.5,0]},
                {"name":"LeftFoot","parent":4,"translation":[0.09,0.08,0]}],
                "options":{"prefix":"hero","mass":70}}])
        }
        "geometry.collision" => example["items"] = json!([fit]),
        "geometry.generate" => {
            example["recipe"] = json!({"sweep":sweep,"collision":true,"collisionLod":1})
        }
        "geometry.instance" => {
            example["id"] = json!("grove");
            example["recipe"] = json!({"scatter":scatter,"visual":visual});
        }
        "geometry.interior" => {
            example["id"] = json!("cottage");
            example["prefab"] = json!("cottage");
            example["blueprint"] = json!({
                "storeyHeight":3.0,
                "floors":[
                    {"rooms":[{"id":"hall","bounds":[-3,-3,3,3]}],
                     "walls":[
                        {"id":"north","from":[-3,-3],"to":[3,-3],"openings":[{"kind":"door","at":3.0,"width":1.2,"height":2.2}]},
                        {"id":"south","from":[-3,3],"to":[3,3],"openings":[{"kind":"window","at":3.0,"width":1.4,"height":1.1,"sillHeight":0.9}]},
                        {"id":"west","from":[-3,-3],"to":[-3,3]},
                        {"id":"east","from":[3,-3],"to":[3,3]}
                     ]},
                    {"rooms":[{"id":"loft","bounds":[-3,-3,3,3]}]}
                ],
                "stairs":[{"id":"main","fromFloor":0,"toFloor":1,"from":[1.5,-2.0],"to":[1.5,2.5],"width":1.4}],
                "fixtures":[{"id":"hall_lamp","floor":0,"at":[0,2.5,0],"kind":"light","color":"#ffddaa","lumens":240,"radius":8}]
            });
        }
        "geometry.pcg" => {
            example["id"] = json!("village");
            example["recipe"] = json!({
                "seed":77,
                "nodes":[
                    {"id":"pts","type":"sample","bounds":[-18,-18,18,18],"count":4,"spacing":10.0},
                    {"id":"flat","type":"filter","input":"pts","maxSlopeDegrees":25.0,"maxWaterDepth":0.0},
                    {"id":"orient","type":"transform","input":"flat","yawDegrees":[0,360]},
                    {"id":"houses","type":"spawnPrefab","input":"orient","prefab":"cottage","maxInstances":3}
                ]
            });
        }
        "geometry.fit" => {
            example["id"] = json!("solid");
            example["recipe"] = fit;
        }
        "geometry.layer" => {
            example["id"] = json!("hill");
            example["input"] = json!({"type":"brush","value":{"center":[0,0],"radius":3,"add":1}});
        }
        _ => {}
    }
}
