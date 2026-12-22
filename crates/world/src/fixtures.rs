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
            package_lock:Default::default(),
            #[cfg(feature="compiler")]
            native_extensions:Default::default(),
            terrain:Some(Terrain::default()),
            plugin_configs:Default::default(),
            requirements:vec![],
            description:String::new(),
            retired_armies:(),
        },
        scene:Scene{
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
