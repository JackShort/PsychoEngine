//! What a script returns has to become the same changes with and without JSON in between.
use super::{Changes, rows::Rows, *};
use crate::rules::{OrderPolicy, Rules, cook_rules};

fn both(body: &str) -> [Result<Changes>; 2] {
    let game = Run::new(&crate::fixtures::example(), &cook_rules("return {step(){return {}}}").unwrap(), 1, 0).unwrap();
    let game = game.state.play.unwrap();
    let stage = Stage::from_project(&crate::fixtures::example());
    let rows = Rows::new(&game, &stage, &[]).unwrap();
    let mut rules = Rules::new(&cook_rules(&format!("return {{step(f){{{body}}}}}")).unwrap()).unwrap();
    let frame = json!({"tick": 1});
    let direct = rules.step_with_actors(frame.clone(), &rows, 1, |v| {
        let read = Changes::from_json(v);
        assert!(read.is_err(), "a good reply took the long way");
        read
    });
    let mut rules = Rules::new(&cook_rules(&format!("return {{step(f){{{body}}}}}")).unwrap()).unwrap();
    [direct, rules.frame_with_actors(frame, &rows, 1).and_then(Changes::from_json)]
}

#[test]
fn a_reply_is_the_same_with_and_without_json() {
    for body in [
        "return {}",
        "return {state:null,ui:null,camera:null,npc:null}",
        "return {state:{n:-0,whole:3,less:-7,big:9007199254740991,part:0.1+0.2,tiny:1e-12,list:[1,[2.5,null,true],'é\\ud800'],deep:{a:{b:{}}}},ui:{title:'x'}}",
        "return {actors:{hero:{translation:[1,2.123456789,-3],rotation:[0,0,0,1],visible:false,sectionMask:7,tint:'#ff8000',clip:'run',roughness:null,opacity:0.3},
            other:{navigate:{to:[1,0,2],speed:1.3,cell:[1,2,-3],avoid:false},tint:[1,0.5,0],frame:null,velocity:[0,0,0]}}}",
        "return {actors:{hero:{impulse:[1,2,3],mass:2,massProperties:{mass:3},actions:[{type:'impulse',value:[1,0,0]}],light:{lumens:2},materials:{skin:{tint:[1,1,1],opacity:null},'*':null}}}}",
        "return {actorBatches:[{ids:['a','b'],translations:[[1,2,3],[4,5,6]],visibles:[true,false]}],joints:{hinge:{target:1.5}}}",
        "return {queries:{q:{type:'ray',from:[0,1,0],to:[0,-1,0]}},events:[{kind:'hit'},{kind:'hit',detail:{n:1}}],sounds:[{cue:'x'}],params:{a:1,b:'two'},triggers:['t',{name:'u'}]}",
        "return {camera:{eye:[0,1,2],target:[0,0,0],fov:45.5,cut:true},materials:{a:[1,2,3,4],b:null},passes:{p:null},finish:{win:true,reason:'done'},debug:[1]}",
    ] {
        let [direct, json] = both(body);
        assert_eq!(format!("{:?}", direct.unwrap()), format!("{:?}", json.unwrap()), "{body}");
    }
    for body in [
        "return",
        "return 3",
        "return {speed:1}",
        "return {state:{f(){}}}",
        "return {state:{a:[1,{b:undefined}]}}",
        "return {state:{n:1/0}}",
        "return {state:{n:1e16}}",
        "const a=[];a.push(a);return {state:a}",
        "return {state:Array(65537).fill(0)}",
        "return {state:{['k'.repeat(129)]:1}}",
        "return {actors:{hero:{translation:[1,2]}}}",
        "return {actors:{hero:{translation:[1,2,3,4]}}}",
        "return {actors:{hero:{translation:[1,2,'3']}}}",
        "return {actors:{hero:{translation:{x:1}}}}",
        "return {actors:{hero:{sectionMask:-1}}}",
        "return {actors:{hero:{sectionMask:1.5}}}",
        "return {actors:{hero:{tint:'red'}}}",
        "return {actors:{hero:{navigate:{speed:1}}}}",
        "return {actors:{hero:{actions:[{type:'jump'}]}}}",
        "return {actors:[]}",
        "return {finish:{win:1,reason:''}}",
        // The first fault of a reply is one that no field may have.
        "return {actors:{hero:{speed:1}},ui:{n:0/0}}",
    ] {
        let [direct, json] = both(body);
        assert_eq!(direct.unwrap_err(), json.unwrap_err(), "{body}");
    }
}
