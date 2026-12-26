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
            "lights":{"key":{"follow":"mover","lookAt":"mover","tracks":{"position":[1,2,1],"lumens":{"keys":[{"frame":26,"value":90},{"frame":60,"value":500}]}}}},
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
        "sequences":{"intro":intro(),"tail":{"version":1,"fps":[60,1],
            "bindings":{"head":{"entity":"mover","socket":"top","size":[1,2,1]},"foot":{"entity":"lamp","size":[0.5,1,0.5]}},"shots":[
                {"id":"only","range":[0,30],"follow":"mover","lookAt":"lamp","dampingFrames":6,"tracks":{"eye":[0,2,5],"gain.music":0.5},
                    "stabilization":{"version":1,"mode":"transport"},"framing":{"subjects":["head","foot"],"dampingFrames":6}}]},"glide":{"version":1,"fps":[30,1],"shots":[{"id":"only","range":[0,60],"camera":"high"}]}}})).unwrap());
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
    let see="s.keys=s.keys||[];s.keys.push([f.input.right||0,f.pressed.right?1:0,f.released.right?1:0]);\
        s.menu=s.menu||[];if(f.input.menu||f.pressed.menu||f.released.menu)s.menu.push([f.tick,f.input.menu||0,f.pressed.menu?1:0]);";
    let mut r=run(&format!("{see}if(f.tick===3)out.sequence={{play:'intro',holdInput:true,skip:'menu'}}"));
    press(&mut r,2,json!({"right":1}));
    press(&mut r,10,json!({"right":0}));
    press(&mut r,12,json!({"right":0.5}));
    press(&mut r,20,json!({"right":0.5,"menu":1}));
    press(&mut r,22,json!({"right":0.5}));
    press(&mut r,23,json!({"right":0.5,"menu":1}));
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
    // Its own press was for the sequence. The game sees the control down, and the next press.
    assert_eq!(play(&r).state["menu"],json!([[20,1,0],[21,1,0],[22,0,0],[23,1,1],[24,1,0],[25,0,0]]));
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
    let body="if(f.tick===3)out.sequence={play:'intro',blendIn:6,blendOut:8,holdInput:true,skip:'menu'};if(f.tick===90)out.sequence={play:'intro',skip:true};if(f.tick===100)out.sequence={skip:true};\
        if(f.tick>50)out.actors={mover:{translation:[f.tick*0.1,1,0]}};if(f.tick===55)out.sequence={play:'tail'}";
    let mut r=run(body);
    press(&mut r,8,json!({"right":1}));
    press(&mut r,40,json!({"right":1,"menu":1}));
    let mut digests=vec![r.state.digest()];
    for _ in 0..120{r.step().unwrap();digests.push(r.state.digest());}
    for tick in [0,3,4,7,12,31,39,40,41,45,56,70,95,101]{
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
        {"id":"a","range":[0,100],"camera":"high","lights":{"key":{"tracks":{"position":[3,4,5],"target":[1,0,2],"lumens":90}}}},
        {"id":"b","range":[100,200],"tracks":{"eye":{"keys":[{"frame":100,"value":[5,9,9]},{"frame":200,"value":[50,9,9]}]},"target":[0,0,0]},
            "actors":{"mover":{"pose":{"look":[{"node":"Head","target":[40,6,7],"limit":3}]},"tracks":{"translation":{"keys":[{"frame":100,"value":[0,5,0]},{"frame":200,"value":[30,5,0]}]}}}}}]},
        "tail":{"version":1,"fps":[60,1],"shots":[{"id":"c","range":[0,150],"follow":"mover","lookAt":"high","dampingFrames":9,"tracks":{"eye":[0,1,5],"clearance":2},
            "lights":{"key":{"follow":"mover","lookAt":"high","tracks":{"position":[1,1,1],"lumens":90}}}}]}})).unwrap();
    p.assets.insert("guard".into(),fixtures::nodding_model());
    let mover=p.scene.entities.iter_mut().find(|e|e.id=="mover").unwrap();
    mover.components.visual=Some(serde_json::from_value(json!({"kind":"model","asset":"guard"})).unwrap());
    let src="return {step(f){const out={state:f.state};if(f.tick===5)out.sequence={play:TICK5,blendIn:60,blendOut:40};return out}}";
    // Once with its own path and once behind an actor.
    for name in ["'ride'","'tail'"]{
        let src=&src.replace("TICK5",name);
        let p=p.clone();
    // The script leaves the camera alone, so the blend starts at one that goes along with the origin.
    fixtures::streamed(p,src,crate::plugin::PluginRegistry::default(),230,|r|{
        let g=r.state.play.as_ref().unwrap();
        let mut lamp=g.camera.film_lights.first().cloned();
        let mut lit=lamp.iter_mut().flat_map(|cue|cue.places()).map(|at|*at).collect::<Vec<_>>();
        lit.resize(2,g.camera.eye);
        // The head goes on looking at the same place, also between two ticks.
        let shown=r.state.presentation("mover",0.5).unwrap();
        let sight=shown.animation.map_or(g.camera.eye,|a|a.look[0].target);
        let head=g.bone(r.nav.stage.as_ref().unwrap(),r.state.tick,"mover","Head").unwrap();
        lit.extend([sight,head.transform_point3(Vec3::Z).to_array()]);
        [vec![g.camera.eye,g.camera.target,g.poses["mover"].translation],lit].concat()
    });
    }
}
#[test]fn a_sequence_goes_on_in_the_next_level(){
    for carry in [false,true]{
        let mut p=project(&script("if(f.tick===3)out.sequence={play:'trip',blendOut:3,skip:'jump',skipBy:'all'};if(f.tick===10)out.level={to:'hall',leadTicks:1,carry:{state:['log','keep'],camera:CARRY}}")
            .replace("CARRY",if carry{"true"}else{"false"}).replace("s.log=","s.keep=1;s.log="));
        let game=p.game.play.as_mut().unwrap();
        game.state=json!({"log":[],"keep":0,"seen":null});
        game.levels=Some(serde_json::from_value(json!({"version":1,"initial":"yard","shared":["camera","mover"],
            "scenes":{"yard":{"tags":["outside"],"camera":"camera"},"hall":{"tags":["inside"],"camera":"alt"}}})).unwrap());
        // The first shot looks through a camera that only the yard has.
        game.sequences.insert("trip".into(),json!({"version":1,"fps":[60,1],"markers":[{"frame":25,"label":"arrived"}],"shots":[
            {"id":"yard","range":[0,20],"camera":"high","actors":{"lamp":{"tracks":{"opacity":0.5}}}},
            {"id":"hall","range":[20,30],"tracks":{"eye":[1,2,3],"target":[0,0,0]},"actors":{"mover":{"tracks":{"opacity":0.25}}}},
            {"id":"with","range":[30,34],"follow":"mover","tracks":{"eye":[1,2,3],"target":[0,0,0]}},
            {"id":"gone","range":[34,38],"follow":"lamp","tracks":{"eye":[1,2,3],"target":[0,0,0]}}]}));
        for e in p.scene.entities.iter_mut().filter(|e|["high","lamp"].contains(&e.id.as_str())){e.tags.push("outside".into())}
        p.scene.entities.push(serde_json::from_value(json!({"id":"alt","name":"Inside","tags":["inside"],
            "components":{"Transform":{"translation":[0,7,10]},"Camera":{"target":[0,2,0],"fov":62}}})).unwrap());
        let mut r=start(&p);
        press(&mut r,4,json!({"voters":[0,1]}));
        press(&mut r,6,json!({"jump":1}));
        r.advance(9).unwrap();
        assert_eq!(play(&r).camera.eye,[0.,20.,1.]);
        assert_eq!(votes(&r)["seats"],json!([0]));
        while r.active_level().unwrap().id=="yard"{r.step().unwrap();}
        assert!(r.state.tick<20);
        // Who is there stays, what they wanted doesn't.
        assert_eq!(votes(&r),json!({"seats":[],"of":2,"needed":2}));
        let own=if carry{[0.,4.,7.]}else{[0.,7.,10.]};
        assert_eq!((play(&r).camera.eye,play(&r).camera.cut),(own,true),"the hall has no such camera");
        while r.state.tick<24{r.step().unwrap();}
        assert_eq!((play(&r).camera.eye,play(&r).poses["mover"].opacity),([1.,2.,3.],0.25));
        // The hall shares the mover with the yard, but it has no lamp to follow.
        while r.state.tick<35{r.step().unwrap();}
        let at=play(&r).poses["mover"].translation;
        assert_eq!(play(&r).camera.eye,[at[0]+1.,at[1]+2.,at[2]+3.]);
        while r.state.tick<38{r.step().unwrap();}
        assert_eq!((play(&r).camera.eye,play(&r).camera.cut),(own,true));
        while r.state.tick<46{r.step().unwrap();}
        assert_eq!((play(&r).camera.eye,play(&r).cutscene.is_none()),(own,true));
        assert_eq!(log(&r),["4:start","29:marker=arrived","42:end"]);
        let digest=r.state.digest();
        r.seek(15).unwrap();
        while r.state.tick<46{r.step().unwrap();}
        assert_eq!(r.state.digest(),digest);
    }
}
#[test]fn a_streamed_world_loads_what_a_far_shot_shows(){
    let mut p=project("");
    let shared:Vec<_>=p.scene.entities.iter().map(|e|e.id.clone()).collect();
    let game=p.game.play.as_mut().unwrap();
    game.sequences=serde_json::from_value(json!({
        "tour":{"version":1,"fps":[60,1],"shots":[{"id":"here","range":[0,300],"camera":"high"},
            {"id":"far","range":[300,330],"tracks":{"eye":[900,5,0],"target":[890,0,0]}}]},
        "away":{"version":1,"fps":[60,1],"shots":[{"id":"far","range":[0,30],"tracks":{"eye":[900,5,0],"target":[890,0,0]}}]}})).unwrap();
    game.levels=Some(serde_json::from_value(json!({"version":1,"initial":"start","shared":shared,"references":["mover"],"scenes":{"start":{}},
        "cells":{"size":64,"origins":{"start":[0,0,0]},"focus":"mover","terrain":{"segments":8,"relief":0,"ridges":0},
            "stream":{"extent":{"min":[-8,0,-8],"max":[23,0,7]}}}})).unwrap());
    p.scripts.insert(p.game.rules.clone(),script("if(f.tick===4)out.sequence={play:'tour'};if(f.tick===400)out.sequence={play:'away',prepare:60}"));
    let mut r=start(&p);
    let near=|r:&Run|{let live=r.active_level().unwrap().stream.clone().unwrap();(live.contains([14,0,0]),live.contains([0,0,0]),live.origin)};
    let (mut first,mut cut)=(0,0);
    while r.state.tick<380{
        r.step().unwrap();
        let (far,here,origin)=near(&r);
        assert!(here&&origin==[0,0,0],"tick {}: the player's place stays",r.state.tick);
        if far&&first==0{first=r.state.tick}
        if play(&r).camera.eye[0]==900.&&cut==0{cut=r.state.tick}
        if cut>0&&r.state.tick<cut+30{assert!(far,"tick {}",r.state.tick)}
    }
    assert!(cut==305&&first>=120&&first<=cut-150,"loaded in tick {first}, shown in {cut}");
    assert!(!near(&r).0,"the far place goes again");
    while play(&r).camera.eye[0]!=900.{
        r.step().unwrap();
        if r.state.tick>420{assert!(near(&r).0)}
    }
    assert_eq!(r.state.tick,461);
    assert_eq!(log(&r),["5:start","335:end","461:start"]);
    let digest=r.state.digest();
    r.seek(430).unwrap();
    while r.state.tick<461{r.step().unwrap();}
    assert_eq!(r.state.digest(),digest);
}
#[test]fn a_start_that_waits_can_be_called_off(){
    let mut r=run("if(f.tick===1)out.sequence={play:'glide'};if(f.tick===5)out.sequence={play:'intro',prepare:10};if(f.tick===8)out.sequence={skip:true};
        if(f.tick===20)out.sequence={play:'glide',prepare:5};if(f.tick===22)out.sequence={stop:true}");
    r.advance(60).unwrap();
    assert_eq!(log(&r),["2:start","16:stop","16:start","16:door","23:stop"]);
    assert!(play(&r).cutscene.is_none());
}
#[test]fn every_player_of_a_split_screen_can_skip(){
    for name in ["jump","jumpP2","jumpP16","jumpP17"]{
        let mut r=run("if(f.tick===1)out.sequence={play:'intro',holdInput:true,skip:'jump'}");
        press(&mut r,10,json!({name:1}));
        r.advance(12).unwrap();
        assert_eq!(play(&r).cutscene.is_none(),name!="jumpP17","{name}");
    }
}
/// The intro from tick 2 on, which the seats skip with `jump`.
fn ballot(by:&str,more:&str)->Run{run(&format!("if(f.tick===1)out.sequence={{play:'intro',holdInput:true,skip:'jump',skipBy:'{by}'}};{more}"))}
fn votes(r:&Run)->Value{
    play(r).sequence_view(r.nav.stage.as_ref().unwrap(),r.state.tick).map_or(Value::Null,|v|v["skipVotes"].clone())
}
fn skips(r:&Run)->Vec<String>{log(r).into_iter().filter(|v|v.ends_with(":skip")).collect()}
#[test]fn as_many_seats_as_the_script_says_skip(){
    // Each presses in a tick of its own and lets go again. The seat 3 has a control and no person.
    for (by,seats,at) in [("majority",json!([0,1,2]),12),("majority",json!([0,1,2,4]),14),("majority",json!([0,1]),12),("all",json!([0,1,2]),14),("all",json!([1]),12)]{
        let mut r=ballot(by,"");
        press(&mut r,2,json!({"voters":seats}));
        for (tick,name) in [(8,"jumpP4"),(10,"jump"),(12,"jumpP2"),(14,"jumpP3"),(16,"jumpP5")]{
            press(&mut r,tick,json!({name:1}));
            press(&mut r,tick+1,json!({}));
        }
        r.advance(at-1).unwrap();
        assert!(play(&r).cutscene.is_some(),"{by} {seats}");
        r.advance(10).unwrap();
        assert_eq!(skips(&r),[format!("{at}:skip")],"{by} {seats}");
        assert_eq!(log(&r).iter().filter(|v|v.ends_with(":end!")).count(),1);
        assert!(play(&r).cutscene.is_none());
    }
    // One is enough unless the script says otherwise, and then there is no vote to show.
    let mut r=ballot("one","");
    press(&mut r,2,json!({"voters":[0,1,2]}));
    press(&mut r,8,json!({"jumpP2":1}));
    r.advance(7).unwrap();
    assert!(votes(&r).is_null()&&play(&r).state["seen"].get("skipVotes").is_none());
    r.advance(1).unwrap();
    assert_eq!(skips(&r),["8:skip"]);
}
#[test]fn a_vote_can_be_shown_and_goes_with_its_seat(){
    let mut r=ballot("all","");
    r.advance(1).unwrap();
    assert!(votes(&r).is_null());
    press(&mut r,2,json!({"voters":[2,0,1]}));
    press(&mut r,5,json!({"jump":1,"jumpP4":1}));
    // Still held, so it isn't pressed again.
    press(&mut r,6,json!({"jump":1,"jumpP2":1}));
    r.advance(1).unwrap();
    assert_eq!(votes(&r),json!({"seats":[],"of":3,"needed":3}));
    r.advance(4).unwrap();
    assert_eq!(votes(&r),json!({"seats":[0,1],"of":3,"needed":3}));
    assert_eq!(play(&r).state["seen"]["skipVotes"],votes(&r));
    // One leaves and takes its vote along, comes back and has to vote anew.
    press(&mut r,8,json!({"voters":[0,2]}));
    press(&mut r,9,json!({"voters":[0,1,2]}));
    r.advance(3).unwrap();
    assert_eq!(votes(&r),json!({"seats":[0],"of":3,"needed":3}));
    // A record with nothing but the seats leaves the controls alone, so this is no new press.
    press(&mut r,12,json!({"jump":1,"jumpP2":1,"jumpP3":1}));
    r.advance(1).unwrap();
    press(&mut r,11,json!({"jump":1}));
    r.advance(2).unwrap();
    assert_eq!(skips(&r),["12:skip"]);
    // The last one that was waited for leaves.
    let mut r=ballot("all","");
    press(&mut r,2,json!({"voters":[0,1,2]}));
    press(&mut r,5,json!({"jump":1,"jumpP2":1}));
    press(&mut r,20,json!({"voters":[0,1]}));
    r.advance(19).unwrap();
    assert!(skips(&r).is_empty());
    r.advance(1).unwrap();
    assert_eq!(skips(&r),["20:skip"]);
    // All leave. Nobody has agreed to anything then.
    let mut r=ballot("majority","");
    press(&mut r,2,json!({"voters":[0,1]}));
    press(&mut r,5,json!({"jump":1}));
    press(&mut r,9,json!({"voters":[]}));
    r.advance(12).unwrap();
    assert_eq!((skips(&r).len(),votes(&r)),(0,json!({"seats":[],"of":0,"needed":1})));
}
#[test]fn seats_with_the_same_controls_vote_for_themselves(){
    let seats=|seats:Value|json!({"v":2,"seats":seats});
    let mut r=ballot("all","");
    press(&mut r,2,json!({"voters":[3,7]}));
    press(&mut r,5,seats(json!({"3":{"jump":1},"5":{"jump":1}})));
    // The one that holds it on doesn't hide the other.
    press(&mut r,8,seats(json!({"3":{"jump":1},"5":{"jump":1},"7":{"jump":1}})));
    r.advance(7).unwrap();
    assert_eq!(votes(&r),json!({"seats":[3],"of":2,"needed":2}));
    r.advance(1).unwrap();
    assert_eq!(skips(&r),["8:skip"]);
}
#[test]fn votes_are_state_and_end_with_the_sequence(){
    let more="if(f.tick===20)out.sequence={play:'intro',skip:'jump',skipBy:'all'};if(f.tick===30)out.sequence={stop:true};if(f.tick===33)out.sequence={play:'glide',skip:'jump',skipBy:'majority'};if(f.tick===50)out.sequence={skip:true}";
    let mut r=ballot("majority",more);
    for tick in [2,21,34]{press(&mut r,tick,json!({"voters":[0,1]}))}
    for tick in [8,24,40]{press(&mut r,tick,json!({"jumpP2":1}));press(&mut r,tick+1,json!({}))}
    let mut digests=vec![r.state.digest()];
    for tick in 1..=60{
        r.step().unwrap();
        digests.push(r.state.digest());
        let voted=matches!(tick,8..=20|24..=30|40..=50);
        if (2..=30).contains(&tick)||(34..=50).contains(&tick){assert_eq!(votes(&r)["seats"],if voted{json!([1])}else{json!([])},"tick {tick}")}
    }
    // The script skips without a vote.
    assert_eq!(skips(&r),["51:skip"]);
    for tick in [1,2,7,8,20,21,23,31,45,50]{
        r.seek(tick).unwrap();
        let mut other=ballot("majority",more);
        other.resume(&r.saved().unwrap()).unwrap();
        assert_eq!(other.state,r.state,"tick {tick}");
        r.state.invariant().unwrap();
        for t in tick+1..=60{r.step().unwrap();assert_eq!(r.state.digest(),digests[t as usize],"tick {t} from {tick}");}
    }
    let mut other=ballot("majority",more);
    other.restore(&r.recording()).unwrap();
    assert_eq!(other.state.digest(),r.state.digest());
    // Back before the vote and on without it.
    r.seek(7).unwrap();
    press(&mut r,10,json!({"jump":1}));
    r.advance(4).unwrap();
    assert_eq!(votes(&r)["seats"],json!([0]));
}
#[test]fn a_frozen_game_counts_the_seats_once_it_goes_on(){
    let mut r=ballot("all","");
    r.control(json!({"voters":[0,1]})).unwrap();
    press(&mut r,5,json!({"jump":1}));
    r.advance(8).unwrap();
    r.state.play.as_mut().unwrap().locks=Some(serde_json::from_value(json!({"systems":["scripts"]})).unwrap());
    r.control(json!({"jump":1,"voters":[0]})).unwrap();
    let before=r.recording().inputs.len();
    r.advance(5).unwrap();
    assert_eq!((votes(&r),r.recording().inputs.len()),(json!({"seats":[0],"of":1,"needed":1}),before+1));
    r.state.play.as_mut().unwrap().locks=None;
    r.advance(1).unwrap();
    assert_eq!(skips(&r),["14:skip"]);
}
#[test]fn a_player_says_who_is_there_and_only_a_vote_records_it(){
    // Without a vote the recording is what it always was.
    let mut plain=ballot("one","");
    let mut told=ballot("one","");
    for (r,input) in [(&mut plain,json!({"right":1})),(&mut told,json!({"right":1,"voters":[0,1]}))]{r.control(input).unwrap();r.advance(9).unwrap();}
    assert_eq!(told.recording(),plain.recording());
    let mut r=ballot("all","");
    r.control(json!({"voters":[0,1]})).unwrap();
    r.advance(4).unwrap();
    r.control(json!({"jump":1,"voters":[0,1]})).unwrap();
    r.advance(4).unwrap();
    assert_eq!(votes(&r),json!({"seats":[0],"of":2,"needed":2}));
    // The second controller is put away.
    r.control(json!({"jump":1,"voters":[0]})).unwrap();
    r.advance(4).unwrap();
    assert_eq!(skips(&r),["9:skip"]);
    let inputs=r.recording().inputs;
    assert_eq!(inputs.iter().filter(|c|c.input.get("voters").is_some()).map(|c|c.tick).collect::<Vec<_>>(),[2,9]);
    let mut other=ballot("all","");
    other.restore(&r.recording()).unwrap();
    assert_eq!(other.state,r.state);
    // An axis of that name is still one, and nobody has to name the only player.
    assert_eq!(crate::controls(&json!({"voters":1})).unwrap()["voters"],1000);
    let mut r=ballot("all","");
    press(&mut r,5,json!({"jump":1}));
    r.advance(5).unwrap();
    assert_eq!(skips(&r),["5:skip"]);
    for bad in [json!([254]),json!([-1]),json!([0.5]),json!(["0"])]{assert!(crate::controls(&json!({"voters":bad})).unwrap_err().contains("voters"))}
    for (order,says) in [("skip:true,skipBy:'all'","skipBy needs a control"),("skipBy:'majority'","skipBy needs a control"),("skip:'jump',skipBy:'most'","most")]{
        let mut r=run(&format!("if(f.tick===1)out.sequence={{play:'intro',{order}}}"));
        let e=r.advance(1).unwrap_err();
        assert!(e.contains(says),"{e}");
    }
}
#[test]fn the_largest_skip_fits_in_a_tick(){
    let mut p=project(&script("if(f.tick===2)out.sequence={play:'full',skip:true};if(f.tick===4)out.sequence={skip:true};
        if(f.triggers&&f.triggers.length)s.n=[f.triggers.length,f.triggers.filter(t=>t.skipped).length,(f.sequenceEvents||[]).length]"));
    p.game.budgets=Some(serde_json::from_value(json!({"target":"web"})).unwrap());
    let long="x".repeat(1000);
    let triggers=(0..32).map(|i|json!({"frame":i,"name":"boom","detail":{"n":long}})).collect::<Vec<_>>();
    let markers=(0..64).map(|i|json!({"frame":10,"label":format!("m{i}")})).collect::<Vec<_>>();
    let mut full=json!({"version":1,"fps":[60,1],"triggers":triggers,"markers":markers,"shots":[{"id":"a","range":[0,60],"camera":"high"}]});
    p.game.play.as_mut().unwrap().sequences.insert("full".into(),full.clone());
    let mut r=start(&p);
    r.advance(10).unwrap();
    // Frames 0 and 1 fired on their own, frame 2 falls into the tick of the skip.
    assert_eq!(play(&r).state["n"],json!([30,29,66]));
    let told=r.events.iter().filter(|e|e.kind=="trigger.boom"&&e.detail.contains("skipped")).count();
    assert_eq!(told,29);
    for (key,row) in [("triggers",json!({"frame":3,"name":"boom"})),("markers",json!({"frame":3,"label":"m"}))]{
        let kept=full[key].clone();
        full[key].as_array_mut().unwrap().push(row);
        p.game.play.as_mut().unwrap().sequences.insert("full".into(),full.clone());
        assert!(p.validate().unwrap_err().contains("in one tick"),"{key}");
        full[key]=kept;
    }
}
#[test]fn a_sequence_focuses_and_blends_its_blur(){
    let mut p=project(&script("out.camera={eye:[0,4,7],target:[0,0,0],fov:45};if(f.tick===1)out.sequence={play:'close',blendIn:10,blendOut:10}"));
    p.game.play.as_mut().unwrap().sequences.insert("close".into(),json!({"version":1,"fps":[60,1],"shots":[
        {"id":"a","range":[0,30],"tracks":{"eye":[0,1,4],"target":[0,1,0],"aperture":2.8,"shutter":180}},
        {"id":"b","range":[30,60],"tracks":{"eye":[0,1,4],"target":[0,1,0],"aperture":2,"focusMeters":{"keys":[{"frame":30,"value":2},{"frame":60,"value":8}]}}}]}));
    let mut r=start(&p);
    let mut last=128.;
    for tick in 2..=12{
        while r.state.tick<tick{r.step().unwrap();}
        let o=play(&r).camera.optics.unwrap();
        assert!(o.aperture<last&&o.focus_meters==4.,"tick {tick}: {o:?}");
        last=o.aperture;
    }
    let o=play(&r).camera.optics.unwrap();
    assert_eq!((o.aperture,o.shutter_angle,o.sensor_height_mm),(2.8,180.,20.25));
    while r.state.tick<47{r.step().unwrap();}
    let o=play(&r).camera.optics.unwrap();
    assert!(o.aperture==2.&&(o.focus_meters-5.).abs()<1e-5&&o.shutter_angle==0.,"{o:?}");
    while r.state.tick<66{r.step().unwrap();}
    assert!(play(&r).camera.optics.unwrap().aperture>50.);
    r.advance(20).unwrap();
    assert!(play(&r).camera.optics.is_none());
    for (tracks,why) in [(json!({"eye":[0,1,4],"target":[0,1,0],"focusMeters":3}),"needs a track for aperture"),
        (json!({"eye":[0,1,4],"rotation":[0,0,0,1],"aperture":3}),"needs focusOn or a track for focusMeters"),
        (json!({"eye":[0,1,4],"target":[0,1,0],"aperture":300}),"aperture")]{
        p.game.play.as_mut().unwrap().sequences.insert("close".into(),json!({"version":1,"fps":[60,1],"shots":[{"id":"a","range":[0,30],"tracks":tracks}]}));
        let e=p.validate().unwrap_err();
        assert!(e.contains(why),"{e}");
    }
}
/// An actor that walks and turns, a hat on it without a pose of its own, and a post that stands.
fn walk(shots:Value,options:&str,more:&str)->Project{
    let mut p=project(&script(&format!("out.actors={{mover:{{translation:[f.tick*0.05,1,0],rotation:[0,Math.sin(f.tick*0.01),0,Math.cos(f.tick*0.01)]}}}};{more};\
        if(f.tick===1)out.sequence={{play:'walk'{options}}}")));
    for (id,parent,at) in [("hat",Some("mover"),[0.,0.5,0.1]),("post",None,[3.,0.,-4.])]{
        p.scene.entities.push(serde_json::from_value(json!({"id":id,"name":id,"parent":parent,"components":{"Transform":{"translation":at}}})).unwrap());
    }
    p.scene.entities.push(serde_json::from_value(json!({"id":"bulb","name":"Bulb","components":{"Light":{"color":"#ffffff","lumens":60,"radius":4}}})).unwrap());
    p.game.play.as_mut().unwrap().sequences.insert("walk".into(),json!({"version":1,"fps":[60,1],
        "bindings":{"face":{"entity":"mover","offset":[0,0.7,0.2]}},"shots":shots}));
    p.validate().unwrap();
    p
}
#[test]fn a_camera_follows_and_focuses_on_what_moves(){
    let p=walk(json!([
        {"id":"a","range":[0,20],"follow":"mover","lookAt":"mover","focusOn":"post","tracks":{"eye":[0,1,4],"aperture":2}},
        {"id":"b","range":[20,60],"follow":"hat","local":true,"lookAt":"face","focusOn":"face","focusFrom":"post","tracks":{"eye":[0.1,0.2,2],"target":[0.1,0,0],"aperture":2,
            "focusOffset":[0,0,0.3],"focusMix":{"keys":[{"frame":20,"value":0},{"frame":50,"value":1}]}}},
        {"id":"c","range":[60,80],"tracks":{"eye":[0,1,-3],"target":[0,1,-9],"aperture":2},"focusOn":"mover"}]),"","");
    let mut r=start(&p);
    let ground=r.nav.stage.as_ref().unwrap().terrain.height(3.,-4.);
    let post=glam::vec3(3.,ground,-4.);
    let near=|a:[f32;3],b:Vec3,what:&str|assert!(Vec3::from(a).distance(b)<1e-4,"{what}: {a:?} instead of {b:?}");
    for tick in 2..=81{
        while r.state.tick<tick{r.step().unwrap();}
        let g=play(&r);
        let m=&g.poses["mover"];
        let (at,turn)=(Vec3::from(m.translation),glam::Quat::from_array(m.rotation));
        let (c,frame)=(&g.camera,tick-2);
        // Where all stands in this tick, not in the last one.
        assert!((m.translation[0]-tick as f32*0.05).abs()<1e-5);
        let ahead=(Vec3::from(c.target)-Vec3::from(c.eye)).normalize();
        let depth=|p:Vec3|(p-Vec3::from(c.eye)).dot(ahead);
        let focus=c.optics.unwrap().focus_meters;
        assert_eq!(c.cut,[0,20,60].contains(&frame),"tick {tick}");
        if frame<20{
            near(c.eye,at+glam::vec3(0.,1.,4.),"eye");
            near(c.target,at,"target");
            assert!((focus-depth(post)).abs()<1e-3,"tick {tick}: {focus}");
            // Between two ticks both go the same way.
            if frame>0{
                let half=Vec3::from(m.sample(&g.previous["mover"],0.5).translation);
                near(g.camera_across(0.5,None).eye,half+glam::vec3(0.,1.,4.),"halfway");
            }
        }else if frame<60{
            let face=at+turn*glam::vec3(0.,0.7,0.2);
            near(c.eye,at+turn*(glam::vec3(0.,0.5,0.1)+glam::vec3(0.1,0.2,2.)),"eye");
            near(c.target,face+turn*glam::vec3(0.1,0.,0.),"target");
            let u=((frame-20) as f32/30.).min(1.);
            let wanted=1./((1.-u)/depth(post).max(0.05)+u/depth(face+glam::vec3(0.,0.,0.3)));
            // A post behind the camera counts as the nearest that the lens can show.
            if depth(post)>0.1||u==1.{assert!((focus-wanted).abs()<2e-3*wanted,"tick {tick}: {focus} instead of {wanted}");}
        }else{
            assert!((0.05..0.1).contains(&focus),"what is behind the camera is as near as can be: {focus}");
            c.validate().unwrap();
        }
    }
}
#[test]fn a_shot_brings_its_lights_and_takes_them_away(){
    use crate::sequence::lights::Cue;
    let p=walk(json!([{"id":"a","range":[0,20],"tracks":{"eye":[0,2,9],"target":[0,1,0]},"lights":{
        "key":{"follow":"mover","lookAt":"face","color":"#ff8040","tracks":{"position":[1,2,3],"target":[0,0.1,0],"inner":10,"outer":20,
            "lumens":{"keys":[{"frame":0,"value":100},{"frame":20,"value":300}]}}},
        "side":{"follow":"hat","local":true,"tracks":{"position":[0,0,1],"lumens":50}},
        "eyes":{"cameraRelative":true,"tracks":{"position":[0.2,0.1,1],"lumens":20,"radius":3,"linearRgb":[0.5,0.25,1]}},
        "dusk":{"source":"bulb","tracks":{"dimmer":{"keys":[{"frame":0,"value":1},{"frame":20,"value":0}]}}}}}]),",blendIn:4,blendOut:4","");
    let mut r=start(&p);
    let near=|a:[f32;3],b:Vec3,what:&str|assert!(Vec3::from(a).distance(b)<1e-4,"{what}: {a:?} instead of {b:?}");
    let power=|cues:&[Cue],name:&str|cues.iter().find(|c|c.id()==name).map(|c|match c{Cue::Add{lumens,..}=>*lumens,Cue::Dim{dimmer,..}=>*dimmer});
    r.advance(1).unwrap();
    assert!(play(&r).camera.film_lights.is_empty());
    let share=|k:u32|{let t=(k+1) as f32/5.;t*t*(3.-2.*t)};
    for frame in 0..20{
        r.step().unwrap();
        let g=play(&r);
        let m=&g.poses["mover"];
        let (at,turn)=(Vec3::from(m.translation),glam::Quat::from_array(m.rotation));
        let cues=&g.camera.film_lights;
        assert_eq!(cues.len(),4);
        // On the way in the lights come up, and the lamp of the scene goes down.
        let there=if frame<4{share(frame)}else{1.};
        assert!((power(cues,"key").unwrap()-there*(100.+10.*frame as f32)).abs()<1e-2,"frame {frame}");
        assert!((power(cues,"dusk").unwrap()-(1.-there*frame as f32/20.)).abs()<1e-5,"frame {frame}");
        for cue in cues{
            let Cue::Add{id,position,camera_relative,linear_rgb,radius,spot,target,..}=cue else{continue};
            assert_eq!((*camera_relative,spot.is_some(),target.is_some()),(id=="eyes",id=="key",id=="key"));
            match id.as_str(){
                "key"=>{
                    near(*position,at+glam::vec3(1.,2.,3.),"key");
                    near(target.unwrap(),at+turn*glam::vec3(0.,0.7,0.2)+glam::vec3(0.,0.1,0.),"face");
                    near(*linear_rgb,glam::vec3(1.,(128f32/255.).powi(2),(64f32/255.).powi(2)),"color");
                    assert_eq!((spot.as_ref().unwrap().inner,spot.as_ref().unwrap().outer,*radius),(10.,20.,8.));
                }
                "side"=>near(*position,at+turn*glam::vec3(0.,0.5,1.1),"side"),
                _=>assert_eq!((*position,*linear_rgb,*radius),([0.2,0.1,1.],[0.5,0.25,1.],3.)),
            }
        }
        if frame>0{
            // Between two ticks a light stays with what it follows.
            let half=Vec3::from(m.sample(&g.previous["mover"],0.5).translation);
            let lens=g.camera_across(0.5,None);
            let Some(Cue::Add{position,..})=lens.film_lights.iter().find(|c|c.id()=="key") else{panic!("no key light")};
            near(*position,half+glam::vec3(1.,2.,3.),"halfway");
        }
    }
    for k in 0..4{
        r.step().unwrap();
        let cues=&play(&r).camera.film_lights;
        assert!((power(cues,"key").unwrap()-(1.-share(k))*300.).abs()<1e-2,"way back {k}");
        assert!((power(cues,"dusk").unwrap()-share(k)).abs()<1e-5,"way back {k}");
    }
    r.step().unwrap();
    assert!(play(&r).camera.film_lights.is_empty()&&play(&r).cutscene.is_none());
}
#[test]fn a_save_in_the_middle_of_a_shot_with_lights_goes_on_as_the_run_did(){
    let shots=json!([{"id":"a","range":[0,400],"follow":"mover","lookAt":"face","dampingFrames":9,"tracks":{"eye":[0,1,6]},"lights":{
        "key":{"follow":"mover","lookAt":"face","tracks":{"position":[1,2,3],"inner":10,"outer":20,"lumens":{"keys":[{"frame":0,"value":100},{"frame":400,"value":300}]}}},
        "side":{"follow":"hat","local":true,"tracks":{"position":[0,0,1],"lumens":50}},
        "dusk":{"source":"bulb","tracks":{"dimmer":{"keys":[{"frame":0,"value":1},{"frame":400,"value":0}]}}}}}]);
    let p=walk(shots,",blendIn:30,blendOut:30","out.actors.mover.translation=[Math.sin(f.tick*0.07)*4,1,f.tick*0.02+(f.input.moveX||0)]");
    let on=|r:&mut Run,ticks:u32|for _ in 0..ticks{
        if r.state.tick%17==0{r.control(json!({"moveX":(r.state.tick%9) as f64/9.})).unwrap();}
        r.advance(1).unwrap();
    };
    let mut r=start(&p);
    // While the shot blends in, in the middle of it, and at the end of the recording.
    let states=[20,150,100].map(|ticks|{on(&mut r,ticks);r.keep_state().unwrap().pack("build")});
    let (whole,end)=(r.recording(),r.saved().unwrap());
    let lights=play(&r).camera.film_lights.clone();
    assert_eq!(lights.len(),3);
    let mut after=vec![];
    for _ in 0..12{on(&mut r,50);after.push(r.saved().unwrap());}
    assert!(play(&r).cutscene.is_none());
    for threads in [1,3,16]{
        crate::parallel::with_threads(threads,||{
            for (from,state) in [(0,&[][..]),(20,&states[0]),(170,&states[1]),(270,&states[2])]{
                let mut replay=start(&p).replay(&whole,state,"build").unwrap();
                assert_eq!(replay.progress(),[from,270]);
                while !replay.advance(||true).unwrap(){}
                let mut other=replay.finish().unwrap();
                assert!(play(&other).camera.film_lights==lights&&other.saved().unwrap()==end,"from {from} on {threads} threads");
                for want in &after{on(&mut other,50);assert!(&other.saved().unwrap()==want,"after {from} on {threads} threads");}
            }
        });
    }
}
#[test]fn a_damped_camera_falls_behind_and_catches_up(){
    let shots=json!([{"id":"a","range":[0,200],"follow":"mover","dampingFrames":9,"tracks":{"eye":[0,1,4],"target":[0,0,-50]}}]);
    let p=walk(shots,"","if(f.tick===60)out.actors.mover.translation=[90,1,0];if(f.tick>60)out.actors.mover.translation=[90+Math.min(f.tick-60,60)*0.05,1,0]");
    let mut r=start(&p);
    let behind=|r:&Run|play(r).poses["mover"].translation[0]-play(r).camera.eye[0];
    r.advance(2).unwrap();
    assert_eq!(behind(&r),0.,"the shot starts at its place");
    let mut last=0.;
    while r.state.tick<59{
        r.step().unwrap();
        assert!(behind(&r)>=last-1e-4&&!play(&r).camera.cut,"tick {}",r.state.tick);
        last=behind(&r);
    }
    // 0.4 of ten frames, at 5 cm each.
    assert!((last-0.2).abs()<1e-3,"{last}");
    r.step().unwrap();
    assert_eq!((behind(&r),play(&r).camera.cut),(0.,true),"it jumps along");
    while r.state.tick<119{r.step().unwrap();}
    assert!((behind(&r)-0.2).abs()<1e-3);
    while r.state.tick<180{r.step().unwrap();}
    assert!(behind(&r).abs()<1e-3,"it comes to rest where it belongs");
}
#[test]fn a_shot_has_its_own_colours(){
    let mut p=walk(json!([{"id":"a","range":[0,20],"camera":"high","tracks":{"grade.stops":{"keys":[{"frame":0,"value":1},{"frame":20,"value":2}]}}},
        {"id":"b","range":[20,40],"camera":"high","grade":{"stops":2,"saturation":0}}]),",blendIn:10,blendOut:10","");
    p.game.environment.grade=Some(serde_json::from_value(json!({"contrast":1.5})).unwrap());
    let mut r=start(&p);
    let grade=|r:&Run|play(r).camera.grade;
    r.advance(1).unwrap();
    assert!(grade(&r).is_none());
    let mut last=0.;
    while r.state.tick<12{
        r.step().unwrap();
        let g=grade(&r).unwrap();
        assert!(g.stops>last&&g.stops-last<0.35&&g.contrast==1.5,"tick {}: {g:?}",r.state.tick);
        last=g.stops;
    }
    while r.state.tick<30{r.step().unwrap();}
    let g=grade(&r).unwrap();
    assert_eq!((g.stops,g.saturation,g.contrast),(2.,0.,1.));
    while r.state.tick<42{
        r.step().unwrap();
        last=grade(&r).unwrap().stops;
    }
    // And back without a jump.
    while grade(&r).is_some(){
        assert!(last-grade(&r).unwrap().stops<0.35,"tick {}",r.state.tick);
        last=grade(&r).unwrap().stops;
        r.step().unwrap();
    }
    assert!(last<0.1&&r.state.tick<55,"{last}");
}
#[test]fn a_shot_turns_the_mix_down_and_gives_it_back(){
    let mut p=walk(json!([{"id":"a","range":[0,20],"camera":"high","tracks":{"gain.music":{"keys":[{"frame":0,"value":0.2},{"frame":20,"value":0.6}]},"gain.effects":2}},
        {"id":"b","range":[20,40],"camera":"high"},
        {"id":"c","range":[40,60],"follow":"mover","tracks":{"eye":[0,1,4],"target":[0,1,0],"gain.master":0.5}}]),",blendIn:9,blendOut:9,skip:true","");
    let gains=|r:&Run|play(r).camera.gains;
    let near=|a:f32,b:f32,r:&Run|assert!((a-b).abs()<1e-5,"tick {}: {a} instead of {b}",r.state.tick);
    let share=|k:u32|{let t=(k+1) as f32/10.;t*t*(3.-2.*t)};
    let mut r=start(&p);
    r.advance(1).unwrap();
    assert!(gains(&r).is_none());
    for frame in 0..20{
        r.step().unwrap();
        let there=if frame<9{share(frame)}else{1.};
        let g=gains(&r).unwrap();
        near(g.music,1.+there*(0.2+0.02*frame as f32-1.),&r);
        near(g.effects,1.+there,&r);
        assert_eq!((g.ambient,g.dialogue,g.ui,g.master),(1.,1.,1.,1.));
    }
    // The next shot says nothing about it.
    r.step().unwrap();
    assert!(gains(&r).is_none());
    r.advance(39).unwrap();
    near(gains(&r).unwrap().master,0.5,&r);
    for k in 0..9{
        r.step().unwrap();
        near(gains(&r).unwrap().master,0.5+0.5*share(k),&r);
    }
    r.step().unwrap();
    assert!(gains(&r).is_none()&&play(&r).cutscene.is_none());
    // A skip gives everything back at once.
    p.scripts.insert(p.game.rules.clone(),script("if(f.tick===1)out.sequence={play:'walk',blendOut:9,skip:true};if(f.tick===10)out.sequence={skip:true}"));
    let mut r=start(&p);
    r.advance(10).unwrap();
    assert!(gains(&r).is_some());
    r.step().unwrap();
    assert!(gains(&r).is_none());
    // What it follows is gone. The picture is the game's, and the sound goes on.
    let program=&crate::cutscene::programs(&p)["walk"];
    let own=play(&r).camera.clone();
    let see=Sight{pose:&|_|None,bone:&|_,_|None,shift:Vec3::ZERO,ground:None,grade:Default::default(),trail:None};
    let lens=program.lens(50.,&own,&see);
    assert_eq!((lens.eye,lens.gains.unwrap().master),(own.eye,0.5));
    // What the game itself does with the mix counts as well.
    let own=Lens{gains:Some(serde_json::from_value(json!({"music":0.5,"ui":0.7})).unwrap()),..own};
    let g=program.lens(0.,&own,&see).gains.unwrap();
    assert_eq!((g.music,g.effects,g.ui),(0.1,2.,0.7));
}
/// Right and up of the picture, as the renderer finds them.
fn sides(lens:&Lens)->[Vec3;3]{
    let ahead=(Vec3::from(lens.target)-Vec3::from(lens.eye)).normalize();
    let side=ahead.cross(lens.upright()).normalize();
    let bank=glam::Quat::from_axis_angle(ahead,-lens.roll);
    [bank*side,bank*side.cross(ahead),ahead]
}
#[test]fn a_view_from_above_does_not_turn_over(){
    let over=|control:Value|{
        let mut shot=json!({"id":"a","range":[0,60],"tracks":{"target":[0,1,0],"eye":{"keys":[{"frame":0,"value":[0,9,6]},{"frame":60,"value":[0,9,-6]}]}}});
        if !control.is_null(){shot["stabilization"]=control}
        shot
    };
    // The largest turn of the picture in a tick beyond what the view itself turns, in degrees.
    let most=|shots:Value|{
        let mut r=start(&walk(shots,"",""));
        r.advance(2).unwrap();
        let (mut most,mut last)=(0f32,sides(&play(&r).camera));
        while r.state.tick<61{
            r.step().unwrap();
            let c=&play(&r).camera;
            assert!(!c.cut);
            let now=sides(c);
            let turn=glam::Quat::from_rotation_arc(last[2],now[2]);
            most=most.max((turn*last[1]).angle_between(now[1]).to_degrees());
            // Between two ticks as well.
            let half=play(&r).camera_across(0.5,None);
            assert!(sides(&half)[1].dot(now[1])>0.99||c.up.is_none(),"tick {}",r.state.tick);
            last=now;
        }
        (most,last)
    };
    assert!(most(json!([over(Value::Null)])).0>170.,"without it the picture turns over");
    let (turned,last)=most(json!([over(json!({"version":1,"mode":"transport"}))]));
    assert!(turned<0.1&&last[1].dot(Vec3::NEG_Y)>0.5,"{turned} {last:?}");
    let (turned,last)=most(json!([over(json!({"version":1,"mode":"worldUp","up":[0,0,-1]}))]));
    assert!(turned<0.1&&last[1].z< -0.5,"{turned} {last:?}");
    // A new shot starts with a horizon of its own, and a bank adds to it without adding up.
    let mut two=json!([over(json!({"version":1,"mode":"transport"})),{"id":"b","range":[60,90],"stabilization":{"version":1,"mode":"transport"},
        "tracks":{"eye":[0,2,6],"target":[0,1,0],"roll":0.5}}]);
    let mut r=start(&walk(two.clone(),"",""));
    for tick in [63,90]{
        while r.state.tick<tick{r.step().unwrap();}
        let c=&play(&r).camera;
        assert!(c.up.unwrap()[1]>0.9&&c.roll==0.5&&(sides(c)[1].y-0.5f32.cos()).abs()<0.03,"tick {tick}: {c:?}");
    }
    two[1]["tracks"]["rotation"]=json!([0,0,0,1]);
    two[1]["tracks"].as_object_mut().unwrap().remove("target");
    let mut p=walk(json!([over(Value::Null)]),"","");
    p.game.play.as_mut().unwrap().sequences.get_mut("walk").unwrap()["shots"]=two;
    assert!(p.validate().unwrap_err().contains("controls a look-at shot"));
}
#[test]fn a_shot_keeps_two_things_in_the_picture(){
    let shot=|framing:Value|json!([{"id":"a","range":[0,60],"framing":framing,"tracks":{"eye":[0,1.5,5],"target":[0,1,0],"focalMm":50}}]);
    let make=|framing:Value|{
        let mut p=walk(json!([{"id":"a","range":[0,60],"camera":"high"}]),"","");
        p.scene.entities.iter_mut().find(|e|e.id=="hat").unwrap().components.visual=Some(serde_json::from_value(json!({"kind":"box","size":[0.6,0.4,0.6],"color":"#ffffff"})).unwrap());
        let s=p.game.play.as_mut().unwrap().sequences.get_mut("walk").unwrap();
        s["shots"]=shot(framing);
        s["bindings"]["pole"]=json!({"entity":"post","size":[0.4,2,0.4],"center":[0,1,0]});
        p.validate().unwrap();
        p
    };
    // How far the corners of both reach in the picture, and how far the camera went.
    let look=|p:&Project,ticks:std::ops::RangeInclusive<u32>|{
        let mut r=start(p);
        let ground=r.nav.stage.as_ref().unwrap().terrain.height(3.,-4.);
        let mut rows=vec![];
        for tick in ticks{
            while r.state.tick<tick{r.step().unwrap();}
            let g=play(&r);
            let c=&g.camera;
            let [right,up,ahead]=sides(c);
            // The hat rides on the mover, and is all that one sees of it.
            let m=aim::matrix([1.;3],g.poses["mover"].rotation,g.poses["mover"].translation);
            let hat=glam::vec3(0.,0.5,0.1);
            let boxes=[(m,hat,glam::vec3(0.3,0.2,0.3)),(glam::Mat4::from_translation(glam::vec3(3.,ground,-4.)),Vec3::Y,glam::vec3(0.2,1.,0.2))];
            let mut reach=[1f32,1.,0.,0.];
            for (m,center,half) in boxes{for i in 0..8{
                let sign=glam::vec3(if i&1>0{1.}else{-1.},if i&2>0{1.}else{-1.},if i&4>0{1.}else{-1.});
                let p=m.transform_point3(center+half*sign)-Vec3::from(c.eye);
                let tall=0.5/(c.fov.to_radians()*0.5).tan()/p.dot(ahead);
                let (x,y)=(0.5+p.dot(right)*tall*9./16.,0.5-p.dot(up)*tall);
                reach=[reach[0].min(x),reach[1].min(y),reach[2].max(x),reach[3].max(y)];
            }}
            rows.push((reach,Vec3::from(c.eye)-glam::vec3(0.,1.5,5.),c.clone()));
        }
        rows
    };
    let inside=|reach:[f32;4],safe:[f32;4]|reach[0]>=safe[0]-1e-4&&reach[1]>=safe[1]-1e-4&&reach[2]<=safe[2]+1e-4&&reach[3]<=safe[3]+1e-4;
    let same=[0.05,0.05,0.95,0.95];
    let p=make(json!({"subjects":["mover","pole"]}));
    let rows=look(&p,2..=61);
    assert!(rows.iter().all(|(reach,_,_)|inside(*reach,same)),"{:?}",rows.iter().map(|r|r.0).find(|r|!inside(*r,same)));
    assert!(rows.iter().any(|r|r.1.length()>0.2),"it had to move");
    // It moves parallel to itself, and stays where nothing asks for more.
    let ahead=Vec3::new(0.,-0.5,-5.).normalize();
    assert!(rows.iter().all(|r|sides(&r.2)[2].dot(ahead)>0.999999&&r.2.fov==rows[0].2.fov));
    // A lens may take part. Damping never lets anything leave the picture.
    let p=make(json!({"subjects":["mover","pole"],"locks":["eye"],"lensMm":[18,60],"safe":[0.02,0.1,0.98,0.9]}));
    let rows=look(&p,2..=61);
    assert!(rows.iter().all(|(reach,way,_)|inside(*reach,[0.02,0.1,0.98,0.9])&&way.length()<1e-5));
    assert!(rows.windows(2).any(|w|w[0].2.fov!=w[1].2.fov));
    let p=make(json!({"subjects":["mover","pole"],"dampingFrames":12}));
    assert!(look(&p,2..=61).iter().all(|(reach,_,_)|inside(*reach,same)));
    // Where it can't be done, the camera stops at its limits.
    let p=make(json!({"subjects":["mover","pole"],"maxOffset":[0.1,0.1,0.2]}));
    assert!(look(&p,2..=61).iter().all(|(_,way,_)|way.length()<0.25));
    // Without one of the two the shot shows as it was written.
    let program=&crate::cutscene::programs(&p)["walk"];
    let see=Sight{pose:&|_|None,bone:&|_,_|None,shift:Vec3::ZERO,ground:None,grade:Default::default(),trail:None};
    assert_eq!(program.lens(3.,&crate::cutscene::blank(),&see).eye,[0.,1.5,5.]);
}
#[test]fn a_binding_names_a_point_of_the_box(){
    let mut p=walk(json!([{"id":"a","range":[0,60],"camera":"high"}]),"","");
    p.scene.entities.iter_mut().find(|e|e.id=="hat").unwrap().components.visual=Some(serde_json::from_value(json!({"kind":"box","size":[0.6,0.4,0.6],"color":"#ffffff"})).unwrap());
    let s=p.game.play.as_mut().unwrap().sequences.get_mut("walk").unwrap();
    s["shots"]=json!([{"id":"a","range":[0,60],"follow":"top","lookAt":"middle","tracks":{"eye":[0,0,3]}}]);
    s["bindings"]=json!({"top":{"entity":"mover","socket":"top","offset":[0,0.1,0]},"middle":{"entity":"post","socket":"center","size":[1,2,1],"center":[0,1,0.5],"screen":[0.5,0.3],"part":"full"}});
    p.validate().unwrap();
    let mut r=start(&p);
    let ground=r.nav.stage.as_ref().unwrap().terrain.height(3.,-4.);
    while r.state.tick<40{
        r.step().unwrap();
        if r.state.tick<2{continue}
        let g=play(&r);
        let m=&g.poses["mover"];
        // The hat is all there is to see of the mover, so its top is the top.
        let top=Vec3::from(m.translation)+glam::Quat::from_array(m.rotation)*glam::vec3(0.,0.8,0.1);
        assert!(Vec3::from(g.camera.eye).distance(top+Vec3::Z*3.)<1e-4,"tick {}",r.state.tick);
        assert!(Vec3::from(g.camera.target).distance(glam::vec3(3.,ground+1.,-3.5))<1e-4);
    }
}
#[test]fn subtitles_come_with_their_frames_and_go_with_a_skip(){
    let mut p=project(&script("if(f.tick===3||f.tick===60)out.sequence={play:'talk',skip:true,speed:2};if(f.tick===70)out.sequence={skip:true}"));
    let lines=json!([{"range":[10,20],"text":"Who's there?"},{"range":[20,30],"text":{"en":"Me.","de":"Ich.","pt-BR":"Eu."}},{"range":[34,40],"text":{"fr":"Moi."}}]);
    p.game.play.as_mut().unwrap().sequences.insert("talk".into(),json!({"version":1,"fps":[60,1],"subtitles":lines,
        "shots":[{"id":"a","range":[0,40],"camera":"high"}]}));
    p.validate().unwrap();
    let mut r=start(&p);
    let shown=|r:&Run,locale:&str|r.subtitle().map_or(String::new(),|c|c.read(locale).to_owned());
    while r.state.tick<80{
        r.step().unwrap();
        // Two frames a tick, from the tick after the command on.
        let first=if r.state.tick<60{4}else{61};
        let frame=(r.state.tick as i32-first)*2;
        let skipped=r.state.tick>70;
        let texts=match frame{_ if skipped=>["";3],10..20=>["Who's there?";3],20..30=>["Me.","Ich.","Me."],34..40=>["Moi.";3],_=>["";3]};
        assert_eq!(["en-GB","de-AT","ja"].map(|l|shown(&r,l)),texts,"tick {}",r.state.tick);
        assert_eq!(r.hud()["play"].get("subtitle").is_some(),!texts[0].is_empty());
    }
    let eu=crate::caption::Caption::Many([("pt-BR","Eu."),("pt","Eu sou."),("en","Me.")].map(|(k,v)|(k.into(),v.into())).into());
    assert_eq!(["pt-BR","pt-PT","","de"].map(|l|eu.read(l)),["Eu.","Eu sou.","Me.","Me."]);
    // A page that plays the same reads it from the status.
    let own=serde_json::from_value(p.game.play.as_ref().unwrap().sequences["talk"].clone()).unwrap();
    let mut player=crate::sequence::SequencePlayer::load(&p,own).unwrap();
    assert!(player.status()["subtitle"].is_null());
    player.frame=25.;
    assert_eq!(player.status()["subtitle"]["de"],"Ich.");
}
#[test]fn a_turn_never_loses_its_length(){
    let mut p=project(&script("if(f.tick===1)out.sequence={play:'turn',skip:true}"));
    let turn=|keys:&[[f64;4]],mode:&str,add:Value|{
        let keys:Vec<_>=keys.iter().enumerate().map(|(i,v)|json!({"frame":i*20,"value":v})).collect();
        json!({"version":1,"fps":[60,1],"shots":[{"id":"a","range":[0,40],"camera":"high",
            "actors":{"mover":{"tracks":{"rotation":{"interpolation":mode,"keys":keys,"additive":add}}}}}]})
    };
    let q=[0.5,-0.5,0.5,0.5];
    let not=q.map(|v:f64|-v);
    // The same turn with opposite signs, half a turn either way, and signs that nearly cancel.
    let rows=[vec![q,not,q],vec![[0.,0.,0.,1.],[0.,1.,0.,0.],[0.,-1.,0.,0.]],vec![[0.,0.,0.,1.],[0.,0.,1e-9,-1.],[0.,1.,0.,1e-9]]];
    let back=json!([{"weight":0.5,"keys":[{"frame":0,"value":[0,0,0,1]},{"frame":40,"value":[0,0,0,-1]}]},
        {"weight":1,"keys":[{"frame":0,"value":[0,1,0,0]},{"frame":40,"value":[0,-1,0,0]}]}]);
    for keys in &rows{for mode in ["hold","linear","cubic"]{for add in [json!([]),back.clone()]{
        p.game.play.as_mut().unwrap().sequences.insert("turn".into(),turn(keys,mode,add));
        p.validate().unwrap();
        let program=&crate::cutscene::programs(&p)["turn"];
        for i in 0..=400{
            let mut w=crate::cutscene::Writes::default();
            program.write(0,f64::from(i)*0.1,&p.game.play.as_ref().unwrap().params,[0.;3],&mut w);
            let r=glam::Quat::from_array(w.actors["mover"].rotation.unwrap());
            assert!((r.length()-1.).abs()<1e-5,"{mode} at {i}: {r:?}");
        }
        let mut r=start(&p);
        for _ in 0..50{
            r.step().unwrap();
            for t in [0.,0.3,0.5,1.]{
                let shown=play(&r).poses["mover"].sample(&play(&r).previous["mover"],t);
                assert!((glam::Quat::from_array(shown.rotation).length()-1.).abs()<1e-3,"{mode} tick {}",r.state.tick);
            }
        }
    }}}
    // Two signs of one turn show that turn all the way.
    p.game.play.as_mut().unwrap().sequences.insert("turn".into(),turn(&rows[0],"linear",json!([])));
    let mut w=crate::cutscene::Writes::default();
    crate::cutscene::programs(&p)["turn"].write(0,10.,&p.game.play.as_ref().unwrap().params,[0.;3],&mut w);
    assert!(glam::Quat::from_array(w.actors["mover"].rotation.unwrap()).dot(glam::Quat::from_array(q.map(|v|v as f32))).abs()>0.99999);
    for bad in [[0.;4],[0.,0.,0.,0.5]]{
        p.game.play.as_mut().unwrap().sequences.insert("turn".into(),turn(&[q,bad,q],"linear",json!([])));
        let e=p.validate().unwrap_err();
        assert!(e.contains("unit quaternion"),"{e}");
    }
}
#[test]fn a_cut_carries_nothing_over(){
    let mut p=project(&script("if(f.tick===1)out.sequence={play:'two'}"));
    p.game.play.as_mut().unwrap().sequences.insert("two".into(),json!({"version":1,"fps":[60,1],"shots":[
        {"id":"a","range":[0,10],"camera":"high","actors":{"lamp":{"tracks":{"opacity":1,"tint":[1,0,0],"translation":[0,0,0]}},"mover":{"tracks":{"opacity":1}}}},
        {"id":"b","range":[10,20],"tracks":{"eye":[5,1,4],"target":[0,1,0]},
            "actors":{"lamp":{"tracks":{"opacity":0.25,"tint":[0,0,1],"translation":[9,0,0]}},"mover":{"tracks":{"opacity":0.25,"emission":3}}}}]}));
    let mut r=start(&p);
    while r.state.tick<12{r.step().unwrap();}
    let g=play(&r);
    for id in ["lamp","mover"]{
        let (now,old)=(&g.poses[id],&g.previous[id]);
        assert_eq!((now.opacity,now.tint,now.emission,now.translation),(old.opacity,old.tint,old.emission,old.translation),"{id}");
        assert_eq!(now.opacity,0.25);
    }
    // Halfway between two ticks the picture is wholly in the new shot.
    assert_eq!((g.camera_across(0.1,None).eye,g.camera.cut),([5.,1.,4.],true));
    // A player that draws once in several ticks learns of the cut as well.
    r.advance(3).unwrap();
    assert!(play(&r).missed_cuts(11,15).camera&&!play(&r).missed_cuts(12,15).camera);
}
#[test]fn behaviors_start_sequences_and_hear_of_them(){
    let mut p=project("return {step(f){return {state:f.state}},onSequence(c,e){c.state.log=[...(c.state.log||[]),c.tick+':'+e.type+(e.label||'')]}}");
    let host="return {onTick(c){if(c.tick===1){c.state.before=JSON.stringify(c.sequence());c.playSequence('intro',{skip:true,holdInput:true})}\
        if(c.tick===12){c.state.during=JSON.stringify(c.sequence());c.skipSequence()}\
        if(c.tick===20)c.playSequence('glide',{blendIn:3});if(c.tick===30)c.stopSequence()}}";
    // Runs in one tick of a hundred, and in those in which it is told something.
    let ear="return {onTick(c){},onSequence(c,e){c.state.heard+=c.tick+e.type[0]+' ';c.state.at=c.sequence()?.name||''}}";
    let play_=p.game.play.as_mut().unwrap();
    play_.sdk=Some(serde_json::from_value(json!({"version":1,"behaviors":{
        "host":{"script":"host","state":{"type":"object","properties":{"before":{"type":"string","default":""},"during":{"type":"string","default":""}}}},
        "ear":{"script":"ear","interval":100,"batch":true,"hooks":["onTick","onSequence"],"state":{"type":"object","properties":{
            "heard":{"type":"string","default":""},"at":{"type":"string","default":""}}}},
        "deaf":{"script":"ear","interval":100,"hooks":["onTick"],"state":{"type":"object","properties":{
            "heard":{"type":"string","default":""},"at":{"type":"string","default":""}}}}}})).unwrap());
    for (id,modules) in [("mover",json!({"a":{"module":"host"},"b":{"module":"ear"}})),("lamp",json!({"b":{"module":"ear"},"c":{"module":"deaf"}}))]{
        let e=p.scene.entities.iter_mut().find(|e|e.id==id).unwrap();
        e.components.driver=Some(serde_json::from_value(json!({"bindings":modules})).unwrap());
    }
    p.scripts.insert("host".into(),host.into());
    p.scripts.insert("ear".into(),ear.into());
    let code=cook_rules(&crate::sdk::link(&p,&p.scripts[&p.game.rules]).unwrap()).unwrap();
    let mut r=Run::new(&p,&code,21,0).unwrap();
    r.advance(40).unwrap();
    let state=|owner:&str|{let (id,k)=owner.split_once('/').unwrap();json!(play(&r).sdk)["members"][id]["bindings"][k]["state"].clone()};
    let host=state("mover/a");
    assert_eq!(host["before"],"null");
    let during:Value=serde_json::from_str(host["during"].as_str().unwrap()).unwrap();
    assert_eq!((&during["shot"],during["frame"].as_f64(),&during["canSkip"]),(&json!("wide"),Some(10.),&json!(true)));
    for owner in ["mover/b","lamp/b"]{
        let v=state(owner);
        assert_eq!((v["heard"].as_str().unwrap(),v["at"].as_str().unwrap()),("2s 12m 13s 13m 13m 13e 21s 31s ",""),"{owner}");
    }
    assert_eq!(state("lamp/c")["heard"],"");
    assert_eq!(log(&r),["2:start","12:markerearly","13:skip","13:markerlate","13:markerlast","13:end","21:start","31:stop"]);
}
#[test]fn many_behaviors_hear_the_largest_skip(){
    let mut p=project("return {step(f){return {state:f.state}}}");
    p.game.budgets=Some(serde_json::from_value(json!({"target":"web"})).unwrap());
    let markers=(0..64).map(|i|json!({"frame":10,"label":format!("m{i}")})).collect::<Vec<_>>();
    let triggers=(0..32).map(|_|json!({"frame":9,"name":"boom"})).collect::<Vec<_>>();
    let play_=p.game.play.as_mut().unwrap();
    play_.sequences.insert("full".into(),json!({"version":1,"fps":[60,1],"triggers":triggers,"markers":markers,"shots":[{"id":"a","range":[0,60],"camera":"high"}]}));
    play_.sdk=Some(serde_json::from_value(json!({"version":1,"behaviors":{"ear":{"script":"ear","hooks":["onSequence"],
        "state":{"type":"object","properties":{"n":{"type":"integer","default":0}}}},"host":{"script":"host","hooks":["onTick"]}}})).unwrap());
    p.scripts.insert("ear".into(),"return {onSequence(c,e){c.state.n+=1}}".into());
    p.scripts.insert("host".into(),"return {onTick(c){if(c.tick===1)c.playSequence('full',{skip:true});if(c.tick===3)c.skipSequence()}}".into());
    for i in 0..50{
        p.scene.entities.push(serde_json::from_value(json!({"id":format!("ear{i}"),"name":"Ear","components":{"Driver":{"bindings":{"ear":{"module":"ear"}}}}})).unwrap());
    }
    p.scene.entities.iter_mut().find(|e|e.id=="lamp").unwrap().components.driver=Some(serde_json::from_value(json!({"bindings":{"host":{"module":"host"}}})).unwrap());
    let code=cook_rules(&crate::sdk::link(&p,&p.scripts[&p.game.rules]).unwrap()).unwrap();
    let mut r=Run::new(&p,&code,21,0).unwrap();
    r.advance(10).unwrap();
    // Start, skip, 64 markers and the end.
    for i in 0..50{assert_eq!(json!(play(&r).sdk)["members"][format!("ear{i}")]["bindings"]["ear"]["state"]["n"],67);}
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
        ("/bindings",json!({"face":{"entity":"mover","socket":"eyes"}}),"binding face: its socket is root, center or top"),
        ("/bindings",json!({"face":{"entity":"mover","rig":{}}}),"exactly one of node, role and socket"),
        ("/bindings",json!({"face":{"entity":"mover","rig":{"role":"head"},"socket":"top"}}),"either rig or socket"),
        ("/bindings",json!({"face":{"entity":"mover","size":[1,0,1]}}),"its size is 0.001 to 2000 m"),
        ("/bindings",json!({"face":{"entity":"mover","part":"head"}}),"part is \"full\""),
        ("/shots/0/framing",json!({"subjects":["mover","mover"]}),"framing: two distinct subjects"),
        ("/shots/0/framing",json!({"subjects":["mover","nobody"]}),"the scene has no nobody"),
        ("/shots/0/framing",json!({"subjects":["mover","lamp"]}),"framing doesn't know how large mover is"),
        ("/shots/0/framing",json!({"subjects":["mover","lamp"],"locks":["zoom"]}),"unknown lock zoom"),
        ("/shots/0/framing",json!({"subjects":["mover","lamp"],"zoom":1}),"zoom"),
        ("/shots/0/stabilization",json!({"version":1,"mode":"gimbal"}),"gimbal"),
        ("/shots/0/stabilization",json!({"version":1,"mode":"worldUp","up":[0,20,1]}),"parallel to view"),
        ("/shots/0/actors/mover/pose",json!({"look":[]}),"mover.pose: empty pose track"),
        ("/shots/0/actors/mover/pose",json!({"joints":[{"node":"head","scale":[1,2,1]}]}),"mover has no model with bones"),
        ("/shots/0/actors/mover/pose",json!({"joints":[{"node":"head","scale":{"keys":[{"frame":99,"value":[1,2,1]}]}}]}),"key at frame 99 lies outside shot"),
        ("/bindings",json!({"face":{"entity":"mover","offset":[0,2000,0]}}),"within 1000 m"),
        ("/shots/0/follow",json!("nobody"),"the scene has no nobody"),
        ("/shots/0/focusOn",json!("mover"),"focusOn needs a track for aperture"),
        ("/shots/0/focusFrom",json!("mover"),"a track for focusMix"),
        ("/shots/0/dampingFrames",json!(25),"up to 24"),
        ("/shots/0/grade",json!({"stops":99}),"stops"),
        ("/shots/0/tracks/grade.gamma",json!(0),"gamma"),
        ("/shots/0/tracks/gain.music",json!(3.5),"gain.music is 3.5, but goes from 0 to 3"),
        ("/shots/0/tracks/gain.voices",json!(1),"can't show the track gain.voices"),
        ("/subtitles",json!([{"range":[0,9],"text":"a"},{"range":[8,12],"text":"b"}]),"subtitle at frame 8: it starts before the one in front of it has ended"),
        ("/subtitles",json!([{"range":[9,9],"text":"a"}]),"subtitle at frame 9: its range"),
        ("/subtitles",json!([{"range":[0,99999],"text":"a"}]),"ends with the sequence"),
        ("/subtitles",json!([{"range":[0,9],"text":{}}]),"one for each language"),
        ("/subtitles",json!([{"range":[0,9],"text":"a".repeat(641)}]),"up to 640 bytes"),
        ("/subtitles",json!([{"range":[0,9],"text":"a","speaker":"b"}]),"speaker"),
        ("/shots/0/lights",json!({"k":{"tracks":{"position":[0,1,0]}}}),"light k: it needs a track for lumens"),
        ("/shots/0/lights",json!({"k":{"tracks":{"position":[0,1,0],"lumens":-1}}}),"light k, frame 0: lumens is -1"),
        ("/shots/0/lights",json!({"k":{"tracks":{"position":[0,1,0],"lumens":1,"size":3}}}),"unknown track size"),
        ("/shots/0/lights",json!({"k":{"tracks":{"position":[0,1,0],"lumens":1,"inner":3}}}),"inner and outer need lookAt"),
        ("/shots/0/lights",json!({"k":{"lookAt":"mover","tracks":{"position":[0,1,0],"lumens":1,"inner":30}}}),"at least 0.1 degrees more"),
        ("/shots/0/lights",json!({"k":{"cameraRelative":true,"follow":"mover","tracks":{"lumens":1}}}),"would both place it"),
        ("/shots/0/lights",json!({"k":{"follow":"nobody","tracks":{"lumens":1}}}),"the scene has no nobody"),
        ("/shots/0/lights",json!({"k":{"source":"mover","tracks":{"dimmer":0.5}}}),"the scene has no mover with a Light"),
        ("/shots/0/speed",json!(2),"recorded take"),
        ("/shots/0/camera",json!("nowhere"),"no camera nowhere"),
        ("/shots/0/camera",json!("mover"),"no camera mover"),
        ("/shots/1/dissolve",json!(3),"cover frame"),
        ("/shots/0/tracks/lookAt",json!([0,1,0]),"can't show the track lookAt"),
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
/// What a tick costs without sequences, with some that wait, and while one plays.
#[test]#[ignore="a measurement, run it alone in release"]fn cost_of_a_tick(){
    let mut plain=project("return {step(f){return {}}}");
    for i in 0..200{
        plain.scene.entities.push(serde_json::from_value(json!({"id":format!("extra{i}"),"name":"Extra","components":{"Transform":{"translation":[i,0,0]},"Driver":{}}})).unwrap());
    }
    let mut waiting=plain.clone();
    plain.game.play.as_mut().unwrap().sequences.clear();
    // A long one with ten actors on two tracks each.
    let actors=(0..10).map(|i|(format!("extra{i}"),json!({"tracks":{"opacity":0.5,"translation":{"keys":[{"frame":0,"value":[0,0,0]},{"frame":7200,"value":[9,0,0]}]}}}))).collect::<serde_json::Map<_,_>>();
    waiting.game.play.as_mut().unwrap().sequences.insert("long".into(),json!({"version":1,"fps":[24,1],"shots":[{"id":"one","range":[0,7200],
        "tracks":{"eye":{"keys":[{"frame":0,"value":[0,2,5]},{"frame":7200,"value":[9,2,5]}]},"target":[0,1,0],"fog":0.4},"actors":actors}]}));
    let mut playing=waiting.clone();
    playing.scripts.insert(playing.game.rules.clone(),"return {step(f){return f.tick===1?{sequence:{play:'long'}}:{}}}".into());
    // The same with one of eight votes given.
    let mut voting=playing.clone();
    voting.scripts.insert(voting.game.rules.clone(),"return {step(f){return f.tick===1?{sequence:{play:'long',skip:'jump',skipBy:'all'}}:{}}}".into());
    // The same behind an actor that it moves.
    let mut following=playing.clone();
    let shot=&mut following.game.play.as_mut().unwrap().sequences.get_mut("long").unwrap()["shots"][0];
    for (key,value) in [("follow",json!("extra3")),("lookAt",json!("extra4")),("focusOn",json!("extra4")),("dampingFrames",json!(6))]{shot[key]=value}
    shot["tracks"]["aperture"]=json!(2);
    // And with everything that a camera can keep from tick to tick.
    let mut framed=following.clone();
    let play=framed.game.play.as_mut().unwrap().sequences.get_mut("long").unwrap();
    play["bindings"]=json!({"a":{"entity":"extra3","size":[1,2,1]},"b":{"entity":"extra5","size":[1,2,1]}});
    for (key,value) in [("framing",json!({"subjects":["a","b"],"dampingFrames":6,"lensMm":[18,50]})),("stabilization",json!({"version":1,"mode":"transport"}))]{play["shots"][0][key]=value}
    for (key,value) in [("gain.music",json!(0.4)),("focalMm",json!(50))]{play["shots"][0]["tracks"][key]=value}
    let mut runs=[("none",&plain),("waiting",&waiting),("playing",&playing),("voting",&voting),("following",&following),("framed",&framed)].map(|(name,p)|(name,start(p),Vec::new()));
    for (_,r,_) in &mut runs{
        r.control(json!({"jump":1,"right":1,"voters":[0,1,2,3,4,5,6,7]})).unwrap();
        r.advance(60).unwrap();
    }
    for _ in 0..60{
        for (_,r,times) in &mut runs{
            let from=std::time::Instant::now();
            r.advance(60).unwrap();
            times.push(from.elapsed().as_secs_f64()*1e6/60.);
        }
    }
    for (name,_,times) in &mut runs{
        times.sort_by(f64::total_cmp);
        println!("{name}: {:.1} microseconds a tick, best {:.1}",times[30],times[0]);
    }
}
