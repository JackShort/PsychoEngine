use super::*;

/// Two shots with a dissolve, 30 frames of 1/60 s each, that set everything a sequence can set.
fn intro()->Value{
    json!({"version":1,"fps":[60,1],"shots":[
        {"id":"wide","range":[0,30],"camera":"high",
            "tracks":{"fog":{"keys":[{"frame":0,"value":0.5},{"frame":30,"value":1.5}]}},
            "params":{"glow":{"keys":[{"frame":0,"value":0},{"frame":29,"value":0.25}]},"heat":0.75},
            "actors":{"mover":{"tracks":{"translation":{"keys":[{"frame":0,"value":[0,1,0]},{"frame":30,"value":[3,1,0]}]},"emission":2}}}},
        {"id":"close","range":[26,60],"dissolve":4,
            "tracks":{"eye":{"keys":[{"frame":26,"value":[2,2,2]},{"frame":60,"value":[4,2,2]}]},"target":[0,1,0],"fov":30},
            "params":{"glow":{"interpolation":"cubic","keys":[{"frame":26,"value":0.5},{"frame":60,"value":1}]}},
            "actors":{"mover":{"clip":"wave","tracks":{"rotation":{"keys":[{"frame":26,"value":[0,0,0,1]},{"frame":60,"value":[0,1,0,0]}]}}},
                "lamp":{"tracks":{"opacity":0.5}}}}],
        "cues":[{"frame":3,"cue":"hum"},{"frame":40,"cue":"hit"},{"frame":50,"cue":"hum"}],
        "markers":[{"frame":50,"label":"late"},{"frame":10,"label":"early"},{"frame":60,"label":"last"}],
        "triggers":[{"frame":45,"name":"boom","detail":{"n":2}},{"frame":0,"name":"door"},{"frame":20,"name":"boom","detail":{"n":1}}]})
}
fn project(src:&str)->Project{
    let mut p=fixtures::example();
    p.kits.clear();p.game.requirements.clear();
    p.game.terrain=Some(Terrain::default());
    p.game.play=Some(serde_json::from_value(json!({
        "params":{"glow":{"type":"number","default":0,"min":0,"max":1},"heat":{"type":"number","default":0,"min":0,"max":1}},
        "triggers":{"boom":{},"door":{}},
        "audio":{"graphs":{"hum":{"duration":5,"nodes":[{"id":"o","type":"oscillator","hz":110}],"output":"o"},
            "hit":{"duration":0.05,"nodes":[{"id":"o","type":"oscillator","hz":440}],"output":"o"}}},
        "sequences":{"intro":intro(),"glide":{"version":1,"fps":[30,1],"shots":[{"id":"only","range":[0,60],"camera":"high"}]}}})).unwrap());
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"high","name":"High","components":{"Transform":{"translation":[0,20,1]},"Camera":{"target":[0,0,0],"fov":60}}},
        {"id":"lamp","name":"Lamp","components":{"Driver":{}}},
        {"id":"mover","name":"Actor","components":{"Driver":{}}}]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),src.into());
    p
}
/// A script that writes down what it learns, with `body` for what the test wants.
fn script(body:&str)->String{
    format!("return {{step(f){{const s=f.state;const out={{state:s}};s.log=s.log||[];s.seen=f.sequenceState||null;
        for(const e of f.sequenceEvents||[])s.log.push(f.tick+':'+e.type+(e.label?'='+e.label:'')+(e.skipped?'!':''));
        for(const t of f.triggers||[])s.log.push(f.tick+':'+t.name+(t.detail?t.detail.n:''));
        {body};return out}}}}")
}
fn start(p:&Project)->Run{Run::new(p,&cook_rules(&p.scripts[&p.game.rules]).unwrap(),119,0).unwrap()}
fn run(body:&str)->Run{start(&project(&script(body)))}
fn play(r:&Run)->&Arcade{r.state.play.as_ref().unwrap()}
fn log(r:&Run)->Vec<String>{serde_json::from_value(play(r).state["log"].clone()).unwrap()}
fn press(r:&mut Run,tick:u32,input:Value){
    r.enqueue(Command{id:format!("in{tick}"),tick,action:Action::Input,input,..Default::default()}).unwrap();
}
fn words(rows:&[String])->Vec<&str>{rows.iter().map(|v|v.split_once(':').unwrap().1.trim_end_matches('!')).collect()}

#[test]fn a_sequence_runs_in_the_ticks_of_the_world(){
    let mut r=run("if(f.tick===2)out.sequence={play:'intro'}");
    r.advance(2).unwrap();
    assert!(play(&r).state["seen"].is_null());
    assert_eq!(play(&r).camera.eye,[0.,4.,7.]);
    r.advance(1).unwrap();
    let seen=&play(&r).state["seen"];
    assert_eq!((&seen["name"],&seen["shot"],seen["frame"].as_f64(),seen["duration"].as_f64()),(&json!("intro"),&json!("wide"),Some(0.),Some(1.)));
    assert_eq!((play(&r).camera.eye,play(&r).camera.cut),([0.,20.,1.],true));
    assert_eq!(play(&r).weather.as_ref().unwrap().fog,0.5);
    r.advance(1).unwrap();
    assert!(!play(&r).camera.cut);
    // The dissolve from frame 26 to 30 is a cut at 28.
    r.advance(26).unwrap();
    assert_eq!((r.state.tick,play(&r).camera.fov),(30,60.));
    r.advance(1).unwrap();
    assert_eq!((play(&r).camera.fov,play(&r).camera.cut),(30.,true));
    let mover=&play(&r).poses["mover"];
    assert_eq!((mover.translation,mover.emission,mover.clip.as_deref()),([3.,1.,0.],2.,Some("wave")));
    assert!((mover.seconds-2./60.).abs()<1e-6);
    r.advance(31).unwrap();
    assert_eq!(play(&r).camera.fov,30.);
    r.advance(1).unwrap();
    assert_eq!((r.state.tick,play(&r).camera.eye,play(&r).camera.cut),(63,[0.,4.,7.],true));
    assert!(play(&r).cutscene.is_none()&&play(&r).state["seen"].is_null());
    assert_eq!(log(&r),["3:start","3:door","13:marker=early","23:boom1","48:boom2","53:marker=late","63:marker=last","63:end"]);
    let kinds=r.events.iter().filter(|e|e.kind.starts_with("sequence.")).map(|e|(e.tick,e.kind.as_str())).collect::<Vec<_>>();
    assert_eq!(kinds,[(3,"sequence.start"),(13,"sequence.marker"),(53,"sequence.marker"),(63,"sequence.marker"),(63,"sequence.end")]);
}
#[test]fn a_skip_leaves_what_watching_leaves(){
    let left=|r:&Run|{
        let g=play(r);
        let params=["glow","heat"].map(|k|g.params.values[k].value.clone());
        let counts=["boom","door"].map(|k|g.params.triggers[k].count);
        let mover=&g.poses["mover"];
        (params,counts,(mover.clone(),g.poses["lamp"].opacity),g.weather.clone(),g.camera.eye)
    };
    // The triggers and the rest, each in its order.
    let order=|r:&Run|words(&log(r)).into_iter().map(str::to_owned).filter(|v|v!="skip")
        .partition::<Vec<_>,_>(|v|v.starts_with("boom")||v=="door");
    for speed in ["1","0.37","2.5","8"]{
        let mut watched=run(&format!("if(f.tick===1)out.sequence={{play:'intro',speed:{speed}}}"));
        // A clip goes on from there, so both are looked at in the tick after the end.
        let after=|r:&mut Run|{
            while !log(r).iter().any(|v|v.contains(":end")){r.step().unwrap();}
            r.step().unwrap();
            assert!(play(r).cutscene.is_none());
        };
        watched.step().unwrap();
        after(&mut watched);
        for at in [2,3,9,12,20,28,30,31,33,60,61,140]{
            let mut r=run(&format!("if(f.tick===1)out.sequence={{play:'intro',speed:{speed},skip:true}};if(f.tick==={at})out.sequence={{skip:true}}"));
            r.step().unwrap();
            after(&mut r);
            assert_eq!(left(&r),left(&watched),"speed {speed}, skipped in tick {at}");
            assert_eq!(order(&r),order(&watched),"speed {speed}, skipped in tick {at}");
        }
    }
    let mut r=run("if(f.tick===1)out.sequence={play:'intro',skip:true};if(f.tick===20)out.sequence={skip:true}");
    r.advance(30).unwrap();
    assert_eq!(log(&r),["2:start","2:door","12:marker=early","21:skip","21:marker=late!","21:marker=last!","21:end!","21:boom1","21:boom2"]);
    assert_eq!(play(&r).params.values["glow"].value,crate::ParamValue::Number(1.));
}
#[test]fn only_what_may_be_skipped_is(){
    let mut r=run("if(f.tick===1)out.sequence={play:'intro'};if(f.tick===20)out.sequence={skip:true}");
    r.advance(40).unwrap();
    assert!(play(&r).cutscene.is_some());
    // A stop always works, writes nothing more and says so.
    let mut r=run("if(f.tick===1)out.sequence={play:'intro'};if(f.tick===20||f.tick===25)out.sequence={stop:true}");
    r.advance(40).unwrap();
    assert!(play(&r).cutscene.is_none());
    assert_eq!(log(&r),["2:start","2:door","12:marker=early","21:stop"]);
    assert_eq!(play(&r).params.triggers["boom"].count,0);
    // Nothing plays, and nothing remains.
    let mut r=run("if(f.tick===3)out.sequence={skip:true};if(f.tick===4)out.sequence={stop:true}");
    r.advance(5).unwrap();
    assert!(serde_json::to_value(play(&r)).unwrap().get("cutscene").is_none());
    for wrong in ["{play:'none'}","{}","{skip:false}","{skip:true,stop:true}","{play:'intro',speed:0}","{play:'intro',blendIn:601}","{play:'intro',skip:'a b'}","{stop:true,speed:2}","{play:'intro',sped:2}"]{
        let mut r=run(&format!("out.sequence={wrong}"));
        assert!(r.advance(1).is_err(),"{wrong}");
    }
}
#[test]fn the_camera_blends_in_and_back(){
    // The game's own camera moves on below.
    let mut r=run("out.camera={eye:[f.tick/10,4,7],target:[f.tick/10,0,0],fov:45};if(f.tick===1)out.sequence={play:'glide',blendIn:9,blendOut:4}");
    r.advance(1).unwrap();
    let mut eyes=vec![];
    for _ in 0..9{
        r.advance(1).unwrap();
        let g=play(&r);
        assert!(!g.camera.cut,"tick {}",r.state.tick);
        eyes.push(g.camera.eye[1]);
        assert_eq!(g.cutscene.as_ref().unwrap().own.as_ref().unwrap().camera.eye[0],r.state.tick as f32/10.);
    }
    assert!(eyes.windows(2).all(|w|w[0]<w[1])&&eyes[0]>4.&&eyes[8]<20.,"{eyes:?}");
    r.advance(1).unwrap();
    assert_eq!((play(&r).camera.eye,play(&r).camera.fov,play(&r).camera.cut),([0.,20.,1.],60.,false));
    // 60 frames of 1/30 s from tick 2.
    r.advance(121-11).unwrap();
    assert_eq!(play(&r).camera.eye,[0.,20.,1.]);
    let mut eyes=vec![];
    for _ in 0..4{r.advance(1).unwrap();assert!(!play(&r).camera.cut);eyes.push(play(&r).camera.eye[1])}
    assert!(eyes.windows(2).all(|w|w[0]>w[1])&&eyes[0]<20.&&eyes[3]>4.,"{eyes:?}");
    assert!(play(&r).cutscene.is_some());
    r.advance(1).unwrap();
    assert_eq!((play(&r).camera.eye[1],play(&r).camera.cut),(4.,false));
    assert!(play(&r).cutscene.is_none());
    assert_eq!(log(&r),["2:start","122:end"]);
}
#[test]fn a_sequence_takes_over_from_another_and_from_a_split_screen(){
    let mut r=run("if(f.tick===1)out.sequence={play:'glide'};if(f.tick===10)out.sequence={play:'intro',blendIn:5}");
    r.advance(10).unwrap();
    let high=play(&r).camera.eye;
    r.advance(1).unwrap();
    assert_eq!((play(&r).camera.eye,play(&r).camera.cut),(high,false));
    assert_eq!(log(&r),["2:start","11:stop","11:start","11:door"]);
    let two="out.views=[{eye:[1,2,6],target:[0,1,0],fov:50},{eye:[-1,2,6],target:[0,1,0],fov:60}]";
    let mut r=run(&format!("{two};if(f.tick===3)out.sequence={{play:'intro',blendIn:5,skip:true}};if(f.tick===8)out.sequence={{skip:true}}"));
    r.advance(4).unwrap();
    assert!(play(&r).views.is_empty()&&play(&r).camera.cut&&play(&r).camera.eye==[0.,20.,1.]);
    r.advance(4).unwrap();
    assert!(play(&r).views.is_empty());
    r.advance(1).unwrap();
    assert!(play(&r).views.len()==2&&play(&r).views.iter().all(|v|v.cut));
    r.advance(1).unwrap();
    assert!(play(&r).views.iter().all(|v|!v.cut));
}
#[test]fn held_input_comes_back_without_a_press(){
    let see="s.keys=s.keys||[];s.keys.push([f.input.right||0,f.pressed.right?1:0,f.released.right?1:0]);";
    let mut r=run(&format!("{see}if(f.tick===3)out.sequence={{play:'intro',holdInput:true,skip:'menu'}}"));
    press(&mut r,2,json!({"right":1}));
    press(&mut r,10,json!({"right":0}));
    press(&mut r,12,json!({"right":0.5}));
    press(&mut r,20,json!({"right":0.5,"menu":1}));
    press(&mut r,25,json!({"right":0}));
    press(&mut r,26,json!({"right":1}));
    r.advance(12).unwrap();
    assert_eq!(play(&r).controls["right"],500);
    r.advance(15).unwrap();
    let keys:Vec<[f64;3]>=serde_json::from_value(play(&r).state["keys"].clone()).unwrap();
    assert_eq!(keys[1..5],[[1.,1.,0.],[1.,0.,0.],[0.,0.,1.],[0.,0.,0.]]);
    assert!(keys[4..19].iter().all(|v|*v==[0.;3]),"{keys:?}");
    // The skip gives the control back that is still down.
    assert_eq!(keys[19..26],[[0.5,0.,0.],[0.5,0.,0.],[0.5,0.,0.],[0.5,0.,0.],[0.5,0.,0.],[0.,0.,1.],[1.,1.,0.]]);
    assert!(log(&r).contains(&"20:skip".into()));
}
#[test]fn the_sequence_owns_what_it_sets(){
    let set="out.params={glow:0.9,heat:0.1};out.actors={mover:{translation:[9,9,9],tint:[1,0,0]},lamp:{opacity:1}};out.weather={fog:0,rain:1};";
    let mut r=run(&format!("{set}if(f.tick===1)out.sequence={{play:'intro'}}"));
    r.advance(12).unwrap();
    let g=play(&r);
    let value=|k:&str|g.params.values[k].value.clone();
    assert_eq!((value("glow"),value("heat")),(crate::ParamValue::Number(0.25*10./29.),crate::ParamValue::Number(0.75)));
    let (mover,lamp)=(&g.poses["mover"],&g.poses["lamp"]);
    assert_eq!((mover.translation,mover.tint,lamp.opacity),([1.,1.,0.],[1.,0.,0.],1.));
    let sky=g.weather.as_ref().unwrap();
    assert!((sky.fog-(0.5+10./30.)).abs()<1e-6&&sky.rain==1.);
    // The second shot has no track for heat, so the script sets it again.
    r.advance(20).unwrap();
    let g=play(&r);
    assert_eq!((g.params.values["heat"].value.clone(),g.poses["lamp"].opacity),(crate::ParamValue::Number(0.1),0.5));
}
#[test]fn a_skip_stops_the_sounds_of_the_sequence(){
    let audio=|r:&Run|r.events.iter().filter(|e|e.kind=="audio").map(|e|{
        let v:Value=serde_json::from_str(&e.detail).unwrap();
        format!("{} {} {}",e.tick,v["cursor"]["instance"].as_str().unwrap(),v["action"].as_str().unwrap())
    }).collect::<Vec<_>>();
    let mut r=run("if(f.tick===1)out.sequence={play:'intro',skip:true};if(f.tick===45)out.sequence={skip:true}");
    r.advance(60).unwrap();
    // The short one has ended by itself, and the one after the skip never starts.
    let rows=audio(&r);
    assert_eq!(rows,["5 sequence.0 play","42 sequence.1 play","46 sequence.0 stop"]);
}
#[test]fn saves_seeks_and_recordings_go_on_with_a_sequence(){
    let body="if(f.tick===3)out.sequence={play:'intro',blendIn:6,blendOut:8,holdInput:true,skip:'menu'};if(f.tick===90)out.sequence={play:'intro',skip:true};if(f.tick===100)out.sequence={skip:true}";
    let mut r=run(body);
    press(&mut r,8,json!({"right":1}));
    press(&mut r,40,json!({"right":1,"menu":1}));
    let mut digests=vec![r.state.digest()];
    for _ in 0..120{r.step().unwrap();digests.push(r.state.digest());}
    for tick in [0,3,4,7,12,31,39,40,41,45,95,101]{
        r.seek(tick).unwrap();
        assert_eq!(r.state.digest(),digests[tick as usize],"tick {tick}");
        let saved=r.saved().unwrap();
        let mut other=run(body);
        other.resume(&saved).unwrap();
        assert_eq!(other.state,r.state,"tick {tick}");
        let text=serde_json::to_string(&r.state).unwrap();
        assert_eq!(serde_json::from_str::<State>(&text).unwrap(),r.state,"tick {tick}");
        r.state.invariant().unwrap();
        for t in tick+1..=120{r.step().unwrap();assert_eq!(r.state.digest(),digests[t as usize],"tick {t} from {tick}");}
    }
    let mut other=run(body);
    other.restore(&r.recording()).unwrap();
    assert_eq!((other.state.digest(),other.events.len()),(r.state.digest(),r.events.len()));
}
#[test]fn a_frozen_game_holds_the_sequence(){
    let mut r=run("if(f.tick===1)out.sequence={play:'intro'}");
    r.advance(10).unwrap();
    let eye=play(&r).sequence_view(r.nav.stage.as_ref().unwrap(),10).unwrap();
    r.state.play.as_mut().unwrap().locks=Some(serde_json::from_value(json!({"systems":["scripts"]})).unwrap());
    let mut rules=Rules::new(&cook_rules(&script("if(f.tick===1)out.sequence={play:'intro'}")).unwrap()).unwrap();
    for _ in 0..50{r.state.step(&[],&r.nav,&mut rules,&mut Scratch::default()).unwrap();}
    assert_eq!(play(&r).sequence_view(r.nav.stage.as_ref().unwrap(),60).unwrap(),eye);
    assert_eq!(log(&r),["2:start","2:door"]);
}
#[test]fn a_streamed_world_moves_its_origin_below_a_sequence(){
    let mut p=project("return {}");
    let play=p.game.play.as_mut().unwrap();
    play.sequences=serde_json::from_value(json!({"ride":{"version":1,"fps":[60,1],"shots":[
        {"id":"a","range":[0,100],"camera":"high"},
        {"id":"b","range":[100,200],"tracks":{"eye":{"keys":[{"frame":100,"value":[5,9,9]},{"frame":200,"value":[50,9,9]}]},"target":[0,0,0]},
            "actors":{"mover":{"tracks":{"translation":{"keys":[{"frame":100,"value":[0,5,0]},{"frame":200,"value":[30,5,0]}]}}}}}]}})).unwrap();
    let src="return {step(f){const out={state:f.state};if(f.tick===5)out.sequence={play:'ride',blendIn:60,blendOut:40};return out}}";
    // The script leaves the camera alone, so the blend starts at one that goes along with the origin.
    fixtures::streamed(p,src,crate::plugin::PluginRegistry::default(),230,|r|{
        let g=r.state.play.as_ref().unwrap();
        vec![g.camera.eye,g.camera.target,g.poses["mover"].translation]
    });
}
#[test]fn a_sequence_goes_on_in_the_next_level(){
    for carry in [false,true]{
        let mut p=project(&script("if(f.tick===3)out.sequence={play:'trip',blendOut:3};if(f.tick===10)out.level={to:'hall',leadTicks:1,carry:{state:['log','keep'],camera:CARRY}}")
            .replace("CARRY",if carry{"true"}else{"false"}).replace("s.log=","s.keep=1;s.log="));
        let game=p.game.play.as_mut().unwrap();
        game.state=json!({"log":[],"keep":0,"seen":null});
        game.levels=Some(serde_json::from_value(json!({"version":1,"initial":"yard","shared":["camera","mover"],
            "scenes":{"yard":{"tags":["outside"],"camera":"camera"},"hall":{"tags":["inside"],"camera":"alt"}}})).unwrap());
        // The first shot looks through a camera that only the yard has.
        game.sequences.insert("trip".into(),json!({"version":1,"fps":[60,1],"markers":[{"frame":25,"label":"arrived"}],"shots":[
            {"id":"yard","range":[0,20],"camera":"high","actors":{"lamp":{"tracks":{"opacity":0.5}}}},
            {"id":"hall","range":[20,30],"tracks":{"eye":[1,2,3],"target":[0,0,0]},"actors":{"mover":{"tracks":{"opacity":0.25}}}}]}));
        for e in p.scene.entities.iter_mut().filter(|e|["high","lamp"].contains(&e.id.as_str())){e.tags.push("outside".into())}
        p.scene.entities.push(serde_json::from_value(json!({"id":"alt","name":"Inside","tags":["inside"],
            "components":{"Transform":{"translation":[0,7,10]},"Camera":{"target":[0,2,0],"fov":62}}})).unwrap());
        let mut r=start(&p);
        r.advance(9).unwrap();
        assert_eq!(play(&r).camera.eye,[0.,20.,1.]);
        while r.active_level().unwrap().id=="yard"{r.step().unwrap();}
        assert!(r.state.tick<20);
        let own=if carry{[0.,4.,7.]}else{[0.,7.,10.]};
        assert_eq!((play(&r).camera.eye,play(&r).camera.cut),(own,true),"the hall has no such camera");
        while r.state.tick<24{r.step().unwrap();}
        assert_eq!((play(&r).camera.eye,play(&r).poses["mover"].opacity),([1.,2.,3.],0.25));
        r.advance(14).unwrap();
        assert_eq!((play(&r).camera.eye,play(&r).cutscene.is_none()),(own,true));
        assert_eq!(log(&r),["4:start","29:marker=arrived","34:end"]);
        let digest=r.state.digest();
        r.seek(15).unwrap();
        while r.state.tick<38{r.step().unwrap();}
        assert_eq!(r.state.digest(),digest);
    }
}
#[test]fn a_live_edit_ends_a_sequence_that_is_gone(){
    let mut p=project(&script("if(f.tick===1)out.sequence={play:'intro',holdInput:true}"));
    let mut r=start(&p);
    r.advance(20).unwrap();
    p.game.play.as_mut().unwrap().sequences.remove("intro");
    r.swap_scene(&p,"a","b",crate::PoseMode::Preserve).unwrap();
    r.advance(3).unwrap();
    assert!(play(&r).cutscene.is_none());
    assert_eq!(play(&r).camera.eye,[0.,4.,7.]);
    assert_eq!(log(&r).last().unwrap(),"21:stop");
}
#[test]fn a_game_without_sequences_has_no_trace_of_them(){
    let mut p=project(&script(""));
    p.game.play.as_mut().unwrap().sequences.clear();
    assert!(serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap().get("sequences").is_none());
    let mut r=start(&p);
    r.advance(2).unwrap();
    assert!(serde_json::to_value(play(&r)).unwrap().get("cutscene").is_none());
}
#[test]fn the_check_names_what_a_game_cannot_play(){
    let p=project("return {step(f){return {}}}");
    p.validate().unwrap();
    let wrong=|path:&str,value:Value|{
        let mut p=p.clone();
        let raw=p.game.play.as_mut().unwrap().sequences.get_mut("intro").unwrap();
        let (parent,key)=path.rsplit_once('/').unwrap();
        raw.pointer_mut(parent).unwrap()[key]=value;
        crate::cutscene::validate(&p).unwrap_err()
    };
    for (path,value,says) in [
        ("/startTick",json!(3),"startTick picks the time"),
        ("/bindings",json!({}),"bindings"),
        ("/shots/0/speed",json!(2),"recorded take"),
        ("/shots/0/camera",json!("nowhere"),"no camera nowhere"),
        ("/shots/0/camera",json!("mover"),"no camera mover"),
        ("/shots/1/dissolve",json!(3),"cover frame"),
        ("/shots/0/tracks/aperture",json!(2),"can't show the track aperture"),
        ("/shots/0/params/none",json!(2),"unknown runtime parameter none"),
        ("/shots/0/params/heat",json!(2),"heat"),
        ("/shots/0/actors/ghost",json!({"tracks":{"opacity":1}}),"ghost has no pose"),
        ("/shots/0/actors/mover/tracks",json!({"visible":1}),"visible"),
        ("/shots/1/tracks/eye",json!([0,1,0]),"frame 28"),
        ("/triggers/0/frame",json!(60),"outside sequence"),
        ("/triggers/0/name",json!("none"),"none"),
        ("/markers/0/frame",json!(61),"marker"),
        ("/cues/0/cue",json!(""),"cue"),
        ("/cues/0/caption",json!("Hm"),"caption"),
        ("/version",json!(2),"version 1"),
    ]{
        let e=wrong(path,value);
        assert!(e.starts_with("intro: ")&&e.contains(says),"{path}: {e}");
    }
    let mut p=p.clone();
    p.game.play.as_mut().unwrap().params.get_mut("glow").unwrap().writers=vec![crate::ParamSource::Script];
    assert!(p.validate().is_err());
}
