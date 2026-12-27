//! Reproducible sample sources for unit tests, project.create and local smoke tests.
use crate::*;
pub fn example()->Project{
    let mut scripts=std::collections::BTreeMap::new();
    scripts.insert("game".into(),"return { step(f) { return { state: f.state }; } }".into());
    Project{
        ui:Default::default(),
        game:Game{
            schema:ENGINE_API,
            id:"example".into(),
            name:"Example".into(),
            scene:"main".into(),
            seed:41,
            tick_limit:MAX_TICKS,
            rules:"game".into(),
            environment:Environment::default(),
            gpu:None,
            budgets:None,
            play:Some(Play::default()),
            terrain:Some(Terrain::default()),
            plugin_configs:Default::default(),
            requirements:vec![],
            description:String::new(),
            release:None,
            cache_seeks:None,
            retired_armies:(),
        },
        scene:Scene{
            places:Default::default(),
            schema:ENGINE_API,
            scene:"main".into(),
            entities:vec![Entity{
                id:"camera".into(),
                name:"Opening".into(),
                parent:None,
                tags:vec![],
                components:Components{
                    transform:Transform::at(0.,8.,16.),
                    camera:Some(Camera{
                        target:[0.,1.,0.],
                        fov:52.,
                        grade:None,
                        optics:None,
                        near_meters:None,
                        far_meters:None,
                        viewmodel_fov:None,
                        viewmodel_near_meters:None,
                        viewmodel:None,
                    }),
                    ..Default::default()
                },
            }],
            prefabs:Default::default(),
            prefab_trees:Default::default(),
            recipes:Default::default(),
            instances:Default::default(),
        },
        documents:Default::default(),
        assets:Default::default(),
        scripts,
        routes:Default::default(),
        kits:Default::default(),
        material_functions:Default::default(),
        materials:Default::default(),
        material_instances:Default::default(),
    }
}
/// Run `p` in cells of 64 m while a courier flies east and a little south, once with an origin
/// that follows it and once with one that stays. Every root is shared, so it keeps its place in
/// the world. After each tick both runs must have the same `state` of the script, and the same
/// `places` but for how far the first has shifted. Seeks and restored states of the plugins
/// around a shift must go on as the first run did.
pub fn streamed(mut p:Project,source:&str,plugins:plugin::PluginRegistry,ticks:u32,places:impl Fn(&Run)->Vec<[f32;3]>){
    let body=serde_json::from_value(serde_json::json!({"sensor":true,"terrain":false,"gravityScale":0,"linearDamping":0,
        "canSleep":false,"velocity":[120,0,45],"shape":{"type":"sphere","radius":0.4}})).expect("a valid body");
    p.scene.entities.push(Entity{id:"courier".into(),name:"Courier".into(),parent:None,tags:vec![],
        components:Components{transform:Transform::at(0.,30.,0.),body:Some(body),driver:Some(Default::default()),..Default::default()}});
    if p.scene.entities.iter().all(|e|e.components.camera.is_none()){p.scene.entities.append(&mut example().scene.entities);}
    let shared:Vec<_>=p.scene.entities.iter().filter(|e|e.parent.is_none()).map(|e|&e.id).collect();
    let levels=serde_json::json!({"version":1,"initial":"start","shared":shared,"references":["courier"],"scenes":{"start":{}},
        "cells":{"size":64,"origins":{"start":[0,0,0]},"focus":"courier","terrain":{"segments":8,"relief":0,"ridges":0},
            "stream":{"extent":{"min":[-8,0,-8],"max":[23,0,7]}}}});
    let play=p.game.play.get_or_insert_default();
    if play.sdk.is_none(){play.sdk=Some(serde_json::from_value(serde_json::json!({"version":1})).expect("a valid SDK"));}
    play.levels=Some(serde_json::from_value(levels).expect("a valid catalog"));
    p.scripts.insert(p.game.rules.clone(),source.into());
    let code=cook_rules(&sdk::link(&p,source).expect("a linked script")).expect("a valid script");
    let plugins=std::sync::Arc::new(plugins);
    let mut open=|recenter:u32|{
        p.game.play.as_mut().unwrap().levels.as_mut().unwrap().cells.as_mut().unwrap().stream.as_mut().unwrap().recenter=Some(recenter);
        Run::new_with_plugins(&p,&code,17,0,plugins.clone()).expect("a valid project")
    };
    let (mut moving,mut still)=(open(1),open(8));
    let opened=moving.state.play.as_ref().unwrap().native_states.clone();
    let (mut digests,mut shifts,mut last)=(vec![moving.state.digest()],vec![],[0.;3]);
    for tick in 1..=ticks{
        moving.step().unwrap_or_else(|e|panic!("tick {tick}: {e}"));
        still.step().unwrap_or_else(|e|panic!("tick {tick} without shifts: {e}"));
        digests.push(moving.state.digest());
        let shift=moving.frame_shift();
        assert_eq!(still.frame_shift(),[0.;3]);
        if shift!=last{shifts.push(tick);last=shift;}
        let (a,b)=(&moving.state.play.as_ref().unwrap().state,&still.state.play.as_ref().unwrap().state);
        assert!(alike(a,b),"tick {tick}, moved by {shift:?}: {a} {b}");
        let (a,b)=(places(&moving),places(&still));
        assert_eq!(a.len(),b.len(),"tick {tick}");
        for (i,(a,b)) in a.iter().zip(&b).enumerate(){
            let near=(0..3).all(|k|(a[k]-shift[k]-b[k]).abs()<=0.05);
            assert!(near,"tick {tick}, moved by {shift:?}: place {i} is at {a:?} and not at {b:?}");
        }
    }
    assert!(shifts.len()>1&&last[0]!=0.&&last[2]!=0.,"the origin has moved at {shifts:?} by {last:?}");
    assert!(!places(&still).is_empty());
    let shift=shifts[shifts.len()-2];
    for tick in [shift-1,shift]{
        moving.seek(tick).unwrap();
        assert_eq!(moving.state.digest(),digests[tick as usize],"after a seek to tick {tick}");
        let states=&mut moving.state.play.as_mut().unwrap().native_states;
        let saved=states.snapshot_map();
        states.clone_from(&opened);
        states.restore_from_snapshots(&saved).unwrap();
        assert_eq!(states.snapshot_map(),saved,"a restored state at tick {tick}");
        for t in tick+1..=ticks{
            moving.step().unwrap();
            assert_eq!(moving.state.digest(),digests[t as usize],"tick {t}, on from a state restored at tick {tick}");
        }
    }
}
/// The same but for what rounding makes of other coordinates: a hundredth, or a hundredth part.
fn alike(a:&serde_json::Value,b:&serde_json::Value)->bool{
    use serde_json::Value::{Array,Number,Object};
    match (a,b){
        (Number(a),Number(b))=>a.as_f64().zip(b.as_f64()).is_some_and(|(a,b)|(a-b).abs()<=0.01*b.abs().max(1.)),
        (Array(a),Array(b))=>a.len()==b.len()&&a.iter().zip(b).all(|(a,b)|alike(a,b)),
        (Object(a),Object(b))=>a.len()==b.len()&&a.iter().all(|(k,v)|b.get(k).is_some_and(|b|alike(v,b))),
        _=>a==b,
    }
}
#[cfg(test)]
mod tests {
 use super::*;
 use serde_json::json;
 fn new(seed:u32,seat:u8)->Run{
    let mut p=example();
    p.scripts.insert("game".into(),"return { step(f) { return { state: { x: (f.state.x || 0) + (f.input.right || 0), tick: f.tick } }; } }".into());
    let code=cook_rules(&p.scripts["game"]).unwrap();
    Run::new(&p,&code,seed,seat).unwrap()
 }
 #[test] fn example_is_valid(){
    let p=example();
    p.validate().unwrap();
    let code=cook_rules(&p.scripts["game"]).unwrap();
    let mut run=Run::new(&p,&code,p.game.seed,0).unwrap();
    run.advance(10).unwrap();
    run.state.invariant().unwrap();
 }
 #[test] fn snapshot_and_undo(){
    let mut run=new(41,0);
    let mv=Command{id:"move".into(),action:Action::Input,seat:0,input:json!({"right":1}),..Default::default()};
    run.enqueue(mv.clone()).unwrap();run.enqueue(mv.clone()).unwrap();
    run.enqueue(Command{id:"bad".into(),seat:1,..mv.clone()}).unwrap();
    run.advance(357).unwrap();
    assert_eq!(run.receipts.len(),2);
    assert!(run.receipts[0].accepted);assert_eq!(run.receipts[1].reason,"foreign");
    let s=run.recording();
    run.advance(290).unwrap();
    let expected=run.state.clone();
    run.seek(244).unwrap();run.advance(403).unwrap();assert_eq!(run.state,expected);
    run.restore(&s).unwrap();run.advance(290).unwrap();assert_eq!(run.state,expected);
    let mut branch=run.branch(244).unwrap();branch.enqueue(Command{id:"stop".into(),input:json!({"right":0}),..mv}).unwrap();
    branch.advance(403).unwrap();assert_ne!(branch.state,expected);assert_eq!(run.state,expected);
    let mut damaged=s.clone();damaged.seed=0;assert!(run.restore(&damaged).is_err());assert_eq!(run.state,expected);
 }
 #[test]fn script_is_atomic(){
    let mut p=example();p.scripts.insert("game".into(),"return { step(f) { if (f.tick > 3) throw Error('intentional'); return { state: { tick: f.tick } }; } }".into());
    let mut bad=Run::new(&p,&cook_rules(&p.scripts["game"]).unwrap(),41,PLAYER_NONE).unwrap();
    bad.advance(3).unwrap();let snap=bad.state.clone();assert!(bad.step().is_err());assert_eq!(snap,bad.state);
 }
}

/// A model with a pose binding of two bones and the clip `nod`.
#[cfg(test)]
pub(crate) fn nodding_model() -> crate::Asset {
    use crate::visual::evaluator::{Channel, Clip, Curve, Key, Node, Path, Rig};
    let node = |name: &str, parent| Node { name: name.into(), parent, rest: Default::default(), matrix: None };
    let channel = Channel { node: 1, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 };
    let rig = Rig {
        nodes: vec![node("Hips", None), node("Head", Some(0))],
        clips: vec![Clip { name: "nod".into(), length: 1., channels: vec![channel] }],
        ..Default::default()
    };
    let keys = [Key { time: 0., value: [0., 0.6, 0., 0.] }, Key { time: 1., value: [0., 0.5, 0.1, 0.] }];
    let mut asset = crate::Asset {
        format: "model".into(),
        digest: crate::digest(b"guard"),
        license: "CC0".into(),
        author: "test".into(),
        distribute: true,
        bytes: 0,
        source: "test".into(),
        settings: serde_json::json!({"motion": {"nod": {"seconds": 1.0}}}),
    };
    let binding = crate::visual::bones::asset::encode(&asset, &crate::digest(b"mesh"), &rig, &keys[..], None).unwrap();
    asset.settings[crate::visual::bones::asset::FIELD] = binding;
    asset
}
