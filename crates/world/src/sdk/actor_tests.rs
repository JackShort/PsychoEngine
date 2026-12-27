//! Compare the engine-owned call site to the public OrderPolicy JSON path.
use super::*;

fn project(root: &str, exact: bool) -> Project {
    let mut p = fixtures::example();
    p.game.terrain = Some(Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    p.game.play = Some(serde_json::from_value(json!({"sdk":{"version":1,"preserveF32":exact}})).unwrap());
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"a","name":"A","components":{"Driver":{}}},
        {"id":"b","name":"B","components":{"Driver":{}}},
        {"id":"c","name":"C","components":{"Driver":{"pool":"copy"}}}
    ]})).unwrap();
    p.scripts.insert(p.game.rules.clone(), root.into());
    p
}

fn step(r: &mut Run, direct: bool) -> Result<()> {
    let mut scratch = Scratch::default();
    if direct {
        r.state.step_live(&[], &r.nav, &mut r.rules, &mut scratch)?;
    } else {
        r.state.step(&[], &r.nav, &mut r.rules, &mut scratch)?;
    }
    Ok(())
}

#[test]
fn single_read_preserves_getters_state_requests_and_numbers() {
    let code = r##"return {step(f){
        const s=f.state
        s.reads=0
        const a={
            get translation(){if(++s.reads>1)throw new Error("second read");return [f.tick*.0123456789123,1,2]},
            rotation:[0,0,0,1],visible:true,opacity:.77,tint:"#33ccff"
        }
        if(f.tick===1)f.request("ground",{type:"terrain",point:[0,0]})
        if(f.tick===2)s.height=f.results.ground.height
        if(f.tick===3)f.change("a",{scale:[2,2,2]})
        s.output={actors:{a:"this is state"}}
        return {actors:{b:{translation:[1,2,3],snap:true},a},state:s}
    }}"##;
    for exact in [false, true] {
        let p = project(code, exact);
        let mut plain = run(&p);
        let mut fast = run(&p);
        for _ in 0..4 {
            step(&mut plain, false).unwrap();
            step(&mut fast, true).unwrap();
            assert_eq!(fast.state, plain.state);
            assert_eq!(fast.state.play.as_ref().unwrap().state["reads"], 1);
        }
    }
}

#[test]
fn failures_keep_the_first_error_and_do_not_reread_a_getter() {
    for body in [
        "return {actors:{a:{translation:[1,undefined,3]}}}",
        "return {actors:{'k.dot':{'not simple':[0,NaN]}}}",
        "return {actors:{a:{visible:()=>true}}}",
        "return {actors:{a:{get translation(){throw new Error('only once')}}}}",
        "const a={};a.self=a;return {actors:{a}}",
        "const a={};a['_'.repeat(129)]=1;return {actors:{a}}",
        "let n=0;return {actors:{a:{get translation(){if(++n>1)throw new Error('twice');return [1]}}}}",
        "return {actors:{a:{unknown:1}}}",
        "return {actors:{a:{translation:[1,2]},c:{visible:false}}}",
        "return {actors:{bad:{},a:null}}",
        "return {actors:{a:0}}",
        "return {actors:{a:{scale:[1,0,1]},b:{tint:'oops'}}}",
        "f.change('a',{visible:true});return {actors:{a:{visible:false}}}",
    ] {
        let p = project(&format!("return {{step(f){{{body}}}}}"), false);
        let expected = step(&mut run(&p), false).unwrap_err();
        let actual = step(&mut run(&p), true).unwrap_err();
        assert_eq!(actual, expected, "{body}");
    }
}
