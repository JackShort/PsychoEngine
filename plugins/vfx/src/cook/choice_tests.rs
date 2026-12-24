use super::*;

fn preset()->Value{assets::preset("prism-fan").unwrap()}
fn tag(s:&System,label:&str,ordinal:usize)->u32{
    s.plan.names(s.params[label] as usize)[ordinal][0]
}
fn bytes(state:&sim::State,p:&Plan)->Vec<u8>{
    let mut out=Vec::new();
    state.encode_canonical(p,&mut out);
    out
}
#[test]
fn live_controls_keep_existing_births_and_migrate_by_name()->Check<()>{
    let doc=preset();
    let s=lower::compile(&doc)?;
    let p=&s.plan;
    assert_eq!(p.version(),5);
    assert!(p.encoded_len()<=core::mem::size_of::<Plan>());
    let mut state=Box::new(sim::State::EMPTY);
    let h=state.play(p,1,3,[0.;3],0).handle;
    state.step(p,1,&mut sim::Empty);
    let a=*state.particle(p,0,0).unwrap();
    assert!(a.origin[0]<0. && a.tint[0]>a.tint[2]);
    for name in s.params.keys(){
        assert_eq!(state.choose(p,h,key(name),tag(&s,name,1)).status,sim::ACCEPTED);
    }
    assert_eq!(state.choose(p,h,key("source"),tag(&s,"palette",0)).status,sim::REJECTED);
    assert_eq!(state.set(p,h,key("palette"),[0.5;4]).status,sim::REJECTED);
    state.step(p,2,&mut sim::Empty);
    let b=state.particle(p,0,0).unwrap();
    assert_eq!((a.id,a.origin),(b.id,b.origin));
    assert!(b.body.velocity[1]>a.body.velocity[1] && b.tint[2]>b.tint[0] && b.width>a.width*1.5);
    assert!(state.particle(p,0,1).unwrap().origin[0]>0.);
    let mut revised=doc.clone();
    for d in revised["params"].as_object_mut().unwrap().values_mut(){d["values"].as_array_mut().unwrap().reverse()}
    let t=lower::compile(&revised)?;
    let result=state.reconfigure(p,&t.plan);
    assert_eq!((result.status,result.kept_parameters,result.cleared_particles),(1,5,2));
    for (label,index) in &t.params{
        let active=state.inspect(h).unwrap();
        assert_eq!(active.params[*index as usize][0],0.);
        assert_eq!(active.targets[*index as usize][0],0.);
        assert_eq!(tag(&s,label,1),tag(&t,label,0));
    }
    state.step(&t.plan,3,&mut sim::Empty);
    let c=state.particle(&t.plan,0,0).unwrap();
    assert!(c.origin[0]>0. && c.tint[2]>c.tint[0]);
    let saved=bytes(&state,&t.plan);
    let mut removed=doc.clone();
    removed["params"]["palette"]["values"]=json!(["ember"]);
    removed["resources"].as_object_mut().unwrap().remove("ice");
    let incompatible=lower::compile(&removed)?;
    let fail=state.reconfigure(&t.plan,&incompatible.plan);
    assert_eq!((fail.status,fail.reason,fail.failed_key),(4,sim::transition::CHOICE_REMOVED,key("palette")));
    assert!(saved==bytes(&state,&t.plan));
    assert_eq!(state.reconfigure(&t.plan,p).status,1);
    assert_eq!(state.inspect(h).unwrap().params[s.params["palette"] as usize][0],1.);
    Ok(())
}

#[test]
fn named_resources_in_a_linked_library()->Check<()>{
    let library=library::compose(&json!({"id":"duet","members":[{"id":"red","preset":"prism-fan"},{"id":"blue","preset":"prism-fan"}]}),&Files::new())?;
    let s=lower::compile(&library)?;
    let p=&s.plan;
    let mut state=Box::new(sim::State::EMPTY);
    let h=state.start(p,key("blue"),1,13,[0.;3],0).handle;
    assert_eq!(state.choose(p,h,key("red.palette"),tag(&s,"red.palette",1)).status,sim::REJECTED);
    assert_eq!(state.choose(p,h,key("blue.palette"),tag(&s,"blue.palette",1)).status,sim::ACCEPTED);
    state.step(p,1,&mut sim::Empty);
    let a=state.particle(p,1,0).unwrap();
    assert!(a.tint[2]>a.tint[0]);
    assert_eq!(state.stats(0).live,0);
    Ok(())
}

#[test]
fn reject_wrong_kind_missing_label_and_malformed_layout()->Check<()>{
    let mut bad=preset();
    bad["resources"].as_object_mut().unwrap().remove("east");
    assert!(lower::compile(&bad).err().unwrap().contains("missing mask resource east"));
    let mut bad=preset();
    bad["params"]["palette"]["values"][1]=json!("west");
    assert!(lower::compile(&bad).err().unwrap().contains("expected gradient"));
    let mut bad=preset();
    bad["resources"]["up"]["data"]["origin"]=json!([1,1,1]);
    assert!(lower::compile(&bad).err().unwrap().contains("matching origin"));
    let mut bad=preset();
    bad["params"]["source"]["default"]=json!("north");
    assert!(lower::compile(&bad).err().unwrap().contains("default"));
    let s=lower::compile(&preset())?;
    let mut p=*s.plan;
    p.choices.used=u32::MAX;
    assert!(!sim::valid(&p));
    let mut p=*s.plan;
    p.choices.shapes[0]=17;
    assert!(!sim::valid(&p));
    let mut p=*s.plan;
    p.choices.ranges[0][0]=u32::MAX;
    assert!(!sim::valid(&p));
    Ok(())
}

#[test]
fn mesh_births_and_spline_followers_use_selected_points()->Check<()>{
    for kind in ["mesh","spline"]{
        let mut doc=preset();
        doc["params"]["source"]["kind"]=json!(kind);
        for (label,x) in [("east",1),("west",-1)]{
            let data=if kind=="mesh"{json!({"triangles":[[[x,0,0],[x,1,0],[x,1,1]]]})}
                     else{json!({"points":[[x,0,0],[x,1,0]]})};
            doc["resources"][label]=json!({"type":kind,"data":data});
        }
        if kind=="spline"{
            doc["params"]["source"]["affects"]=json!("both");
            doc["emitters"][0]["update"].as_array_mut().unwrap().push(json!({"id":"path","type":"followSpline"}));
        }
        let s=lower::compile(&doc)?;
        let p=&s.plan;
        let mut state=Box::new(sim::State::EMPTY);
        let h=state.play(p,1,9,[0.;3],0).handle;
        state.step(p,1,&mut sim::Empty);
        assert!(state.particle(p,0,0).unwrap().origin[0]< -0.99);
        assert_eq!(state.choose(p,h,key("source"),tag(&s,"source",1)).status,1);
        state.step(p,2,&mut sim::Empty);
        let live=state.particle(p,0,0).unwrap();
        assert!(live.origin[0]< -0.99);
        assert_eq!(live.body.position[0]>0.,kind=="spline");
        assert!(state.particle(p,0,1).unwrap().origin[0]>0.99);
        let bad=&mut doc["resources"]["east"]["data"];
        if kind=="mesh"{
            let second=bad["triangles"][0].clone();
            bad["triangles"].as_array_mut().unwrap().push(second);
        }else{bad["points"].as_array_mut().unwrap().push(json!([1,3,1]))}
        assert!(lower::compile(&doc).is_err());
    }
    Ok(())
}

#[test]
fn distance_selection_switches_contact_plane_and_checks_each_volume()->Check<()>{
    let doc=json!({"id":"strike","params":{"wall":{"type":"asset","kind":"distanceField",
          "values":["clear","solid"],"default":"clear"}},
        "resources":{
           "clear":{"type":"distanceField","data":{"dimensions":[2,2,2],"values":[1,1,1,1,1,1,1,1]}},
           "solid":{"type":"distanceField","data":{"dimensions":[2,2,2],"values":[-0.5,-0.5,0.5,0.5,-0.5,-0.5,0.5,0.5]}}},
        "emitters":[{"id":"pebbles","capacity":4,"init":{"life":1,"velocity":[0,-12,0]},
        "shape":{"type":"point","at":[0.5,0.65,0.5]},"spawn":{"bursts":[{"time":0,"count":1}]},
        "update":[{"id":"hit","type":"collide","surface":"sdf","response":"bounce","asset":{"param":"wall"},
          "radius":0.05,"restitution":1,"friction":0,"maxContacts":1}],"render":[{"type":"mesh"}]}]});
    let s=lower::compile(&doc)?;
    let p=&s.plan;
    for option in 0..2{
        let mut state=Box::new(sim::State::EMPTY);
        let h=state.play(p,1,1,[0.;3],0).handle;
        assert_eq!(state.choose(p,h,key("wall"),tag(&s,"wall",option)).status,1);
        for k in 1..=4{state.step(p,k,&mut sim::Empty);}
        assert_eq!(state.stats(0).contacts,option as u32);
        assert_eq!(state.particle(p,0,0).unwrap().body.velocity[1]>0.,option==1);
    }
    let mut broken=**p;
    broken.points[0][3][0]=1.;
    assert!(!sim::valid(&broken));
    Ok(())
}

#[test]
fn selected_lifetime_curves_override_static_fast_paths()->Check<()>{
    for op in ["opacityOverLife","dragOverLife"]{
        let doc=json!({"id":"fall","params":{"fade":{"type":"curve","values":["off","on"],"default":"off"}},
            "resources":{"off":{"type":"curve","data":{"keys":[[0,0],[1,0]]}},
                         "on":{"type":"curve","data":{"keys":[[0,1],[1,1]]}}},
            "emitters":[{"id":"dust","capacity":2,"spawn":{"bursts":[{"time":0,"count":1}]},
               "init":{"life":1,"velocity":[0,1,0]},"update":[{"id":"change","type":op,"asset":{"param":"fade"}}],
               "render":[{"type":"sprite"}]}]});
        let s=lower::compile(&doc)?;
        let p=&s.plan;
        let mut state=Box::new(sim::State::EMPTY);
        let h=state.play(p,1,1,[0.;3],0).handle;
        for k in 1..=2{state.step(p,k,&mut sim::Empty);}
        let initial=*state.particle(p,0,0).unwrap();
        assert_eq!(state.choose(p,h,key("fade"),tag(&s,"fade",1)).status,1);
        state.step(p,3,&mut sim::Empty);
        let changed=state.particle(p,0,0).unwrap();
        assert_eq!(initial.id,changed.id);
        if op=="opacityOverLife"{assert_eq!((initial.tint[3],changed.tint[3]),(0.,1.))}
        else{assert!(initial.body.velocity[1]>changed.body.velocity[1])}
    }
    Ok(())
}

#[test]
fn selected_dependency_fallback_coexists_with_events_and_lamps()->Check<()>{
    let mut doc=assets::preset("cooling-sparks")?;
    doc["params"]["glow"]=json!({"type":"gradient","values":["ember","ice"],"default":"ice"});
    let resources=preset()["resources"].clone();
    doc["resources"]=json!({"ember":resources["ember"]});
    doc["dependencies"]=json!([{"id":"ice","type":"gradient","optional":true,"fallback":resources["ice"]}]);
    doc["emitters"][0]["render"].as_array_mut().unwrap().push(json!({"type":"light","transport":"native","radius":3,"lumens":30}));
    doc["emitters"][1]["update"].as_array_mut().unwrap().push(json!({"id":"tint","type":"colorOverLife","asset":{"param":"glow"}}));
    let s=lower::compile(&doc)?;
    let p=&s.plan;
    assert_eq!(p.version(),5);
    assert!(p.has_lights()&&p.has_events()&&sim::valid(p));
    let mut state=Box::new(sim::State::EMPTY);
    state.play(p,1,7,[0.;3],0);
    for k in 1..=21{state.step(p,k,&mut sim::Empty);}
    let spark=state.particle(p,1,0).unwrap();
    assert!(spark.tint[2]>spark.tint[0]);
    Ok(())
}
