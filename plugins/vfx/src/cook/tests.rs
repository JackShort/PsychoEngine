use super::*;
fn run(method:&str,args:Value)->Check<Value>{execute(method,&args,&Files::new()).map(|x|x.0)}
#[test]fn waterfall(){
    for (slots,dropped,live) in [(384,0,288),(64,1200,64)]{
        let a=json!({"preset":"waterfall","params":{"flow":2},"changes":[{"path":"emitters/spray/capacity","value":slots}]});
        let data=run("report",a).unwrap();
        let e=&data["measurement"]["emitters"];
        println!("{e}");
        assert_eq!(e["drops"]["admitted"],640);
        assert_eq!(e["drops"]["firstContacts"],530);
        assert_eq!(e["spray"]["firstChildTick"].as_u64().unwrap(),1+e["drops"]["firstContactTick"].as_u64().unwrap());
        assert_eq!(e["spray"]["dropped"],dropped);assert_eq!(e["spray"]["live"],live);
        assert_eq!(data["warnings"].as_array().unwrap().is_empty(),dropped==0);
    }
}

#[cfg(test)]
#[path="../modules/contract.rs"]
mod contract;
// A script sorts nothing and writes 1 for 1.0, so neither may change what a document is.
#[test]fn documents_survive_a_script(){
    fn scripted(v:&Value)->Value{match v{
        Value::Object(m)=>m.iter().rev().map(|(k,v)|(k.clone(),scripted(v))).collect::<serde_json::Map<_,_>>().into(),
        Value::Array(a)=>a.iter().map(scripted).collect(),
        Value::Number(n) if n.as_f64().unwrap().fract()==0.=>json!(n.as_f64().unwrap() as i64),
        _=>v.clone()}}
    let args=json!({"preset":"waterfall","seconds":3,"params":{"flow":2}});
    let (report,products)=execute("baseline",&args,&Files::new()).unwrap();
    let saved:Vec<_>=["source","baseline"].iter().map(|id|{
        let doc=serde_json::from_slice(&products.iter().find(|p|p.id==*id).unwrap().data).unwrap();
        (id.to_string(),serde_json::to_vec(&scripted(&doc)).unwrap())}).collect();
    let files:Files=saved.into_iter().collect();
    let args=json!({"seconds":3,"params":{"flow":2},"thresholds":[{"path":"/emitters/spray/dropped","maxDelta":0}]});
    let (again,_)=execute("check",&args,&files).unwrap();
    assert_eq!(again["digest"],report["digest"]);
    assert_eq!(again["comparison"]["pass"],true);
}
#[test]fn editable_presets(){
    for label in assets::describe()["presets"].as_array().unwrap(){
        let report=run("report",json!({"preset":label,"seconds":1.1})).unwrap_or_else(|e|panic!("{label}: {e}"));
        for em in report["measurement"]["emitters"].as_object().unwrap().values(){
            assert_eq!(em["customErrors"],0);
            assert_eq!(em["invalidParticles"],0);
            if label!="wheel-spray" {assert_ne!(em["admitted"],0,"{label}")}
        }
    }
}
#[test]fn conflict_aware_variant(){
    let parent=assets::document("create",&json!({"preset":"waterfall"}),&Files::new()).unwrap();
    let local=assets::document("derive",&json!({"preset":"waterfall","expected":digest(&parent),
        "id":"rapids","changes":[{"path":"emitters/spray/capacity","value":320}]}),&Files::new()).unwrap();
    let local=assets::document("patch",&json!({"effect":local,"expected":digest(&local),
        "changes":[{"path":"emitters/drops/init/width","value":0.07}]}),&Files::new()).unwrap();
    let mut upstream=parent.clone();
    upstream["seed"]=json!(61);upstream["emitters"][1]["capacity"]=json!(360);
    let values=[&local,&parent,&upstream].map(|v|serde_json::to_vec(v).unwrap());
    let files:Files=["source","before","parent"].into_iter().zip(values.into_iter()).map(|(k,v)|(k.into(),v)).collect();
    let mut args=json!({"expected":digest(&local),"parentDigest":digest(&upstream)});
    let (decision,p)=execute("rebase",&args,&files).unwrap();
    assert!(p.is_empty());
    assert_eq!(decision["merge"]["conflicts"][0]["path"],"emitters/spray/capacity");
    for (k,n) in [("local",320),("parent",360)]{
        args["resolutions"]=json!({"0":k});
        let (report,files)=execute("rebase",&args,&files).unwrap();
        assert_eq!(report["merge"]["applicable"],true);
        let doc:Value=serde_json::from_slice(&files[0].data).unwrap();
        assert_eq!(doc["seed"],61);assert_eq!(doc["emitters"][1]["capacity"],n);
        assert_eq!(doc["emitters"][0]["init"]["width"],0.07);
    }
}
#[test]
fn independent_effects_share_resources() -> Check<()> {
    let a=json!({"id":"forge","members":[
        {"id":"mill","preset":"waterfall"},{"id":"hearth","preset":"campfire"},
        {"id":"second","preset":"campfire"},{"id":"path","preset":"trail"}
    ]});
    let doc=library::compose(&a,&Files::new())?;
    let linked=lower::compile(&doc)?;
    let source=&doc["members"][1]["source"];
    let single=lower::compile(source)?;
    assert_eq!(linked.members.len(),4);
    assert_eq!(linked.slots,640+2*276+256);
    let reference=observe::measure(&single,&json!({"seed":72}))?;
    let measured=observe::measure(&linked,&json!({"member":"hearth","seed":72}))?;
    for (id,expected) in reference["emitters"].as_object().unwrap(){
        let mut qualified=expected.clone();
        qualified["key"]=json!(key(&format!("hearth.{id}")));
        assert_eq!(measured["emitters"][format!("hearth.{id}")],qualified,"{id}");
    }
    assert!(measured["emitters"]["mill.drops"].is_null());
    let mut runtime=Box::new(sim::State::EMPTY);
    let p=&linked.plan;
    assert_eq!(runtime.play(p,1,42,[0.;3],0).status,sim::REJECTED);
    let h=runtime.start(p,key("hearth"),2,0,[0.;3],0).handle;
    assert_ne!(h,0);
    let z=runtime.start(p,key("second"),3,0,[3.,0.,0.],0).handle;
    assert_ne!(z,h);assert_ne!(z,0);
    assert_eq!(runtime.set(p,h,key("second.intensity"),[0.;4]).status,sim::REJECTED);
    assert_eq!(runtime.burst(p,h,5,key("mill.drops"),1).status,sim::REJECTED);
    assert_eq!(runtime.set(p,z,key("second.intensity"),[0.;4]).status,sim::ACCEPTED);
    for tick in 1..=70{runtime.step(p,tick,&mut sim::Empty)}
    let count=|label|runtime.stats(linked.emitter(label).unwrap() as usize).live;
    assert_eq!(count("mill.drops"),0);
    assert!(count("hearth.fire")>50);
    assert_eq!(count("second.fire"),0);
    assert_eq!(runtime.inspect(h).unwrap().effect,key("hearth"));
    assert_eq!(p.param_members[linked.params["second.intensity"] as usize],key("second"));
    let mut damaged=doc.clone();
    damaged["members"][1]["source"]["emitters"][0]["spawn"]["rate"]["param"]=json!("second.intensity");
    assert!(lower::compile(&damaged).is_err());
    let mut oversized=doc;
    oversized["members"][0]["source"]["emitters"][1]["capacity"]=json!(1100);
    assert!(lower::compile(&oversized).is_err());
    Ok(())
}
#[test]fn portal_layout_compatibility(){
    let doc:Value=serde_json::from_str(include_str!("../../tests/portal-cost.json")).unwrap();
    let s=lower::compile(&doc).unwrap();
    let mut state=Box::new(sim::State::EMPTY);
    assert_eq!(state.play(&s.plan,91,3,[0.;3],0).status,sim::ACCEPTED);
    for tick in 1..=240 {
        state.step(&s.plan,tick,&mut sim::Empty);
        if matches!(tick,90|120|240) {
            // repr(C), initialized arrays of four-byte words only.
            let bytes=unsafe{std::slice::from_raw_parts((&*state as *const sim::State).cast::<u8>(),sim::STATE_BYTES)};
            let (legacy,casts)=bytes.split_at(403624);
            // The scene casts, and how far the origin of a streamed world has moved.
            assert_eq!(casts,&[0u8;128+12]);
            let mut old=legacy.to_vec();
            for i in sim::pre_library_offsets().into_iter().rev(){
                assert_eq!(&old[i..i+4],&[0;4]);
                old.drain(i..i+4);
            }
            assert_eq!(old.len(),403560);
            if let Ok(dir)=std::env::var("VFX_LAYOUT_TRACE"){
                std::fs::write(format!("{dir}/{tick}.v2"),bytes).unwrap();
                std::fs::write(format!("{dir}/{tick}.v1"),old).unwrap();
            }
        }
    }
}
fn field_asset()->Value{
    json!({"type":"vectorField","data":{"origin":[0,0,0],"spacing":1,"dimensions":[2,2,2],
        "values":[[0,0,0],[4,0,0],[0,8,0],[4,8,0],[0,0,12],[4,0,12],[0,8,12],[4,8,12]]}})
}
fn field_fixture()->Value{
    json!({"schema":1,"id":"frost","dependencies":[{"id":"flow","type":"vectorField","file":"field","optional":true,
            "fallback":{"type":"vectorField","data":{"dimensions":[1,1,1],"values":[[0,-4,0]]}},"digest":digest(&field_asset())}],
        "resources":{"fade":{"type":"curve","data":{"keys":[[0,1],[1,0]]}},
            "ice":{"type":"gradient","data":{"keys":[[0,"#5599ee"],[1,"#ffffff"]]}},
            "source":{"type":"mask","data":{"points":[[0.5,0.5,0.5]],"weights":[1]}}},
        "emitters":[{"id":"snow","capacity":64,"shape":{"asset":"source"},"init":{"life":1},
          "spawn":{"bursts":[{"time":0,"count":1}]},
          "update":[{"id":"push","type":"vectorField","asset":"flow"},
                    {"id":"hue","type":"colorOverLife","asset":"ice"},{"id":"alpha","type":"opacityOverLife","asset":"fade"}],
          "render":[{"type":"sprite"}]}]})
}
#[test]fn resources_are_typed_sealed_and_interpolated(){
    let doc=field_fixture();
    let data=serde_json::to_vec_pretty(&field_asset()).unwrap();
    let files=Files::from([("field".into(),data.clone())]);
    for (files,accel,missing) in [(&files,[2.,4.,6.],false),(&Files::new(),[0.,-4.,0.],true)]{
        let (read,_)=execute("read",&json!({"effect":doc}),files).unwrap();
        assert_eq!(read["resources"].as_array().unwrap().len(),4);
        assert_eq!(read["warnings"].as_array().unwrap().len(),missing as usize);
        let src=&read["source"];
        let plan=lower::compile(src).unwrap().plan;
        assert_eq!(plan.emitters[0].modules[0].mode,2);
        let mut state=Box::new(sim::State::EMPTY);
        state.play(&plan,7,9,[0.;3],0);
        for tick in 1..=2{state.step(&plan,tick,&mut sim::Empty);}
        let p=state.particle(&plan,0,0).unwrap();
        for (d,expected) in accel.into_iter().enumerate(){
            assert!((p.body.velocity[d]*60.-expected).abs()<1e-5,"velocity: {:?}",p.body.velocity);
        }
        let library=assets::package(src,&read);
        let imported=run("read",json!({"effect":library})).unwrap();
        assert_eq!(&imported["source"],src);
        let joined=run("compose",json!({"id":"dual","members":[{"id":"light","effect":src},{"id":"dark","effect":src}]})).unwrap();
        assert_eq!(joined["resources"].as_array().unwrap().len(),8);
        assert_eq!(joined["warnings"].as_array().unwrap().len(),2*missing as usize);
    }
}
#[test]fn asset_failures_do_not_downgrade_required_data(){
    let mut doc=field_fixture();
    let wrong=serde_json::to_vec(&doc["dependencies"][0]["fallback"]).unwrap();
    let files=Files::from([("field".into(),wrong.clone())]);
    assert!(execute("validate",&json!({"effect":doc}),&files).err().unwrap().contains("dependencies.flow.digest"));
    for (pointer,new,reason) in [
        ("/emitters/0/update/2/asset",json!("ice"),"expected curve"),
        ("/emitters/0/shape/asset",json!("missing"),"missing"),
        ("/dependencies/0/fallback/data/dimensions",json!([2,2,2]),"values"),
        ("/dependencies/0/fallback/data/dimensions",json!([4,4,2]),"remaining points"),
        ("/dependencies/0/digest",json!("abc"),"SHA-256"),
        ("/resources/ice/data/keys/0/1",json!("#abc"),"sRGB"),
        ("/resources/source/data/weights",json!([-1]),"weight"),
    ]{
        let mut edited=doc.clone();*edited.pointer_mut(pointer).unwrap()=new;
        let error=run("validate",json!({"effect":edited})).unwrap_err();
        assert!(error.contains(reason),"{pointer} {error}");
    }
    let d=doc["dependencies"][0].as_object_mut().unwrap();
    d.remove("optional");d.remove("fallback");
    assert!(run("validate",json!({"effect":doc})).unwrap_err().contains("missing required vectorField"))
}
#[test]fn policies_curves_and_optional_surface(){
    let doc=json!({"schema":1,"id":"coal","seed":98,"seedPolicy":"fixed","quality":"fixed",
        "params":{"power":{"type":"enum","values":["low","high"],"default":"high"}},
        "emitters":[{"id":"heat","capacity":10,"init":{"life":1,"velocity":[1,-1,0]},
            "spawn":{"bursts":[{"time":0,"count":1}]},
            "update":[{"id":"drag","type":"dragOverLife","keys":[[0,60],[1,60]]},
                      {"id":"angle","type":"rotationOverLife","keys":[[0,-1],[1,59]]},
                      {"id":"cool","type":"temperatureOverLife","keys":[[0,12000],[1,1800]]},
                      {"id":"pool","type":"collide","surface":"water","fallback":"plane","planeY":-2}],
            "render":[{"type":"mesh"}]}]});
    let s=lower::compile(&doc).unwrap();
    let mut state=Box::new(sim::State::EMPTY);
    let id=state.play(&s.plan,3,245,[0.;3],0).handle;
    assert_eq!(state.inspect(id).unwrap().seed,98);
    assert_eq!(state.quality(id,sim::Policy::default()).status,sim::REJECTED);
    assert_eq!(sheet::control(&s,"power",&json!("high")).unwrap().1[0],1.);
    assert!(sheet::control(&s,"power",&json!("ulta")).is_err());
    state.step(&s.plan,1,&mut sim::Empty);
    let p=state.particle(&s.plan,0,0).unwrap();
    assert_eq!(p.body.rotation,-1.);
    assert!(p.tint[0]<p.tint[2]);
    state.step(&s.plan,2,&mut sim::Empty);
    let p=state.particle(&s.plan,0,0).unwrap();
    assert!((p.body.rotation).abs()<1e-5);
    assert!((p.body.velocity[0]-0.5).abs()<1e-5);
    assert_eq!(state.stats(0).surface_misses,1);
    let mut falls=assets::document("read",&json!({"preset":"waterfall"}),&Files::new()).unwrap();
    let collide=&mut falls["emitters"][0]["update"][1];
    assert_eq!(collide["type"],"collide");
    collide["surface"]=json!("water");
    let dry=run("report",json!({"effect":falls})).unwrap();
    assert_eq!(dry["measurement"]["emitters"]["drops"]["contacts"],0);
    falls["emitters"][0]["update"][1]["fallback"]=json!("plane");
    let plane=run("report",json!({"effect":falls})).unwrap();
    let base=run("report",json!({"preset":"waterfall"})).unwrap();
    assert_eq!(plane["measurement"]["timeline"],base["measurement"]["timeline"]);
    assert_ne!(plane["measurement"]["emitters"]["drops"]["surfaceMisses"],0);
}
fn collision_case(surface:&str)->Value{
    json!({"id":"strike","emitters":[{"id":"pebbles","capacity":4,
        "init":{"life":1,"velocity":[0,-12,0]},
        "shape":{"type":"point","at":[0.5,0.65,0.5]},
        "spawn":{"bursts":[{"time":0,"count":1}]},
        "update":[{"id":"hit","type":"collide","surface":surface,"response":"bounce",
          "radius":0.05,"restitution":1,"friction":0,"maxContacts":1}],
        "render":[{"type":"mesh"}]}]})
}
#[test]
fn trilinear_distance_surface_and_scene_agree_on_bounce(){
    let field=json!({"type":"distanceField","data":{"dimensions":[2,2,2],
        "values":[-0.5,-0.5,0.5,0.5,-0.5,-0.5,0.5,0.5]}});
    execute("resource",&json!({"resource":field}),&Files::new()).unwrap();
    let mut sdf=collision_case("sdf");
    sdf["resources"]=json!({"rock":field});
    sdf["emitters"][0]["update"][0]["asset"]=json!("rock");
    let mut scene=collision_case("scene");
    scene["emitters"][0]["update"][0]["mask"]=json!(0x80000001u32);
    struct Mock;
    impl sim::Environment for Mock{
        fn sweep(&mut self,previous:Vec3,next:Vec3,m:&Module,_:u32)->Option<sim::Surface>{
            assert!(previous[1]>0.5&&next[1]<0.5);
            assert_eq!(m.b,[1.,0.,1.,32768.]);
            Some(sim::Surface{point:[0.,0.5,0.],normal:[0.,1.,0.],wet:1,..Default::default()})
        }
    }
    for doc in [&sdf,&scene]{
        let p=lower::compile(doc).unwrap().plan;
        assert!(sim::valid(&p));
        let mut state=Box::new(sim::State::EMPTY);
        state.play(&p,1,1,[0.;3],0);
        for tick in 1..=4 {state.step(&p,tick,&mut Mock);}
        let sample=state.particle(&p,0,0).unwrap();
        assert!((sample.body.velocity[1]-12.).abs()<1e-4);
        assert_eq!(state.stats(0).contacts,1);
        assert_eq!(state.stats(0).surface_misses,0);
        assert!((state.stats(0).last_contact[1]-0.5).abs()<1e-5);
        assert_eq!(state.stats(0).last_normal,[0.,1.,0.]);
    }
    let mut p=lower::compile(&sdf).unwrap().plan;
    p.points[0][0][0]=60000.;
    assert!(!sim::valid(&p));
    sdf["resources"]["rock"]["data"]["dimensions"]=json!([5,5,5]);
    assert!(lower::compile(&sdf).err().unwrap().contains("only 32 free"));
    scene["emitters"][0]["update"][0]["mask"]=json!(0);
    assert!(lower::compile(&scene).err().unwrap().contains("mask"));
}
#[test]
fn documentation_is_discoverable_and_matches_guest(){
    let guide=run("describe",json!({})).unwrap();
    let topics=guide["topics"].as_array().unwrap();
    assert!(topics.len()>=14);
    for k in topics{
        let d=run("describe",json!({"topic":k})).unwrap();
        assert_eq!(guide["topics"],d["topics"]);
        if k!="overview"{assert!(d["details"].is_object());assert_eq!(&d["topic"],k)}
        if k=="runtime"{assert_eq!(d["details"]["methods"]["stats"]["mode"],"query")}
        if k=="asset"{run("validate",json!({"effect":d["details"]["example"]})).unwrap();}
        if k=="quality"{
            let m:Value=serde_json::from_str(include_str!("../manifest.json")).unwrap();
            assert_eq!(m["simulation"]["stateBytes"],d["details"]["limits"]["checkpoint"]);
        }
    }
    assert!(run("describe",json!({"topic":"unknown"})).is_err());
}
#[test]
fn contact_capacity_and_unavailable_are_separate(){
    for cap in [128,129]{
        let mut e=collision_case("scene");
        e["emitters"][0]["capacity"]=json!(cap);
        let r=run("explain",json!({"effect":e,"seconds":0.25})).unwrap();
        let w=r["warnings"].as_array().unwrap();
        assert_eq!(r["budget"]["sceneCasts"]["upperBound"],cap);
        assert_eq!(w.iter().any(|m|m["rule"]=="scene.castLimit"),cap>128);
        assert!(r["measurement"]["causes"].as_array().unwrap().iter().any(|c|c["rule"]=="contact.unavailable"));
        assert_eq!(r["measurement"]["emitters"]["pebbles"]["castLimited"],0);
    }
}
#[test]
fn fallback_keeps_the_cue_and_restores_old_rows(){
    let mut e=collision_case("plane");
    let m=&mut e["emitters"][0];
    m["capacity"]=json!(128);
    m["init"]=json!({"life":2,"velocity":[0.1,0.,0.]});
    m["spawn"]=json!({"rate":60});
    m["fallback"]=json!({"through":1,"render":[{"type":"sprite","appearance":"flipbook"}],"minimumRatePercent":25});
    let s=lower::compile(&e).unwrap();
    let p=&s.plan;
    let mut state=Box::new(sim::State::EMPTY);
    let h=state.play(p,1,4,[0.;3],0).handle;
    let directive=|pixels|sim::Policy{pixels,..Default::default()};
    assert_eq!(state.quality(h,directive(0.)).status,sim::ACCEPTED);
    for tick in 1..=60{state.step(p,tick,&mut sim::Empty)}
    let stats=state.stats(0);
    assert_eq!((stats.admitted,stats.quality_dropped,stats.dropped),(15,45,0));
    let mut rows=[[0;16];128];
    assert_eq!(state.rows(p,&mut rows),15);
    let id=rows[0][15];
    assert_eq!(rows[0][14]&0xf03f,0x5001);
    state.quality(h,directive(8.05));
    assert_eq!(state.inspect(h).unwrap().quality.tier,1);
    state.quality(h,directive(9.3));
    assert_eq!(state.inspect(h).unwrap().quality.tier,2);
    assert_eq!(state.rows(p,&mut rows),15);
    assert_eq!(rows[0][15],id);
    assert_eq!(rows[0][14]&63,2);
    state.quality(h,directive(100.));
    for tick in 61..=90{state.step(p,tick,&mut sim::Empty)}
    assert_eq!(state.stats(0).admitted,45);
    let mut ribbon=e.clone();
    ribbon["emitters"][0]["fallback"]=json!({"through":1,"render":[{"type":"ribbon"}],"trailPercent":33});
    let ribbon=lower::compile(&ribbon).unwrap();
    state.quality(h,directive(2.));
    state.rows(&ribbon.plan,&mut rows);
    assert_eq!(rows[0][14]&63,4);
    assert_eq!(rows[0][11],0);
    assert_eq!(f32::from_bits(rows[44][11]),1.);
    assert_eq!(state.particle(p,0,0).unwrap().tint[3],1.);
    for invalid in [json!({"render":[{"type":"light"}]}),
        json!({"through":3,"render":[{"type":"sprite"}]}),
        json!({"minimumRatePercent":101,"render":[{"type":"sprite"}]}),
        json!({"trailPercent":0,"render":[{"type":"ribbon"}]}),
        json!({"trailPercent":50,"render":[{"type":"sprite"}]})]{
        e["emitters"][0]["fallback"]=invalid;
        assert!(lower::compile(&e).is_err());
    }
}
#[test]
fn comfort_preserves_fixed_quality_and_motion(){
    let mut e=collision_case("plane");
    e["quality"]=json!("fixed");
    e["emitters"][0]["render"]=json!([{"type":"light"},{"type":"distortion","blend":"add"}]);
    let p=lower::compile(&e).unwrap().plan;
    let mut regular=Box::new(sim::State::EMPTY);
    let mut quiet=Box::new(sim::State::EMPTY);
    let start=|s:&mut sim::State|s.play(&p,91,11,[0.;3],0).handle;
    let h=start(&mut regular);
    assert_eq!(start(&mut quiet),h);
    assert_eq!(quiet.comfort(h+1,true).status,sim::EXPIRED);
    assert_eq!(quiet.comfort(h,true).status,sim::ACCEPTED);
    assert_eq!(quiet.quality(h,Default::default()).status,sim::REJECTED);
    for tick in 1..=48 {
        for s in [&mut regular,&mut quiet]{s.step(&p,tick,&mut sim::Empty)}
        let mut a=[[0u32;16];1];let mut b=a;
        assert_eq!(regular.rows(&p,&mut a),1);
        assert_eq!(quiet.rows(&p,&mut b),1);
        assert_eq!(&a[0][..8],&b[0][..8]);
        assert_eq!(a[0][15],b[0][15]);
        assert_eq!(b[0][14]&255,1);
        assert!(f32::from_bits(b[0][11])<=0.55);
        for n in 8..11{assert!(f32::from_bits(b[0][n])<=0.56)}
    }
    assert_eq!(quiet.comfort(h,false).status,sim::ACCEPTED);
    let raw=|s:&sim::State|unsafe{std::slice::from_raw_parts((s as *const sim::State).cast::<u8>(),sim::STATE_BYTES).to_vec()};
    assert!(raw(&regular)==raw(&quiet));
}
#[test]
fn stateless_random_access_matches_fixed_step_births() {
    let mut doc=json!({"schema":1,"id":"drift","seed":9217,"emitters":[{
        "id":"pollen","capacity":16,"spawn":{"bursts":[{"time":0,"count":8}]},
        "shape":{"type":"sphere","at":[0.5,0.,0.],"radius":1.2},
        "init":{"life":2.,"width":0.12,"velocity":[0.,2.,0.],"spread":[0.1,0.3,0.5]},
        "update":[{"id":"g","type":"gravity","value":[0.,-9.81,0.]},
           {"id":"turn","type":"rotationOverLife","keys":[[0,-1],[1,3]]},
           {"id":"fade","type":"opacityOverLife","keys":[[0,0],[0.3,1],[1,0]]}],
        "render":[{"type":"sprite"}]}]});
    let p=lower::compile(&doc).unwrap().plan;
    let mut state=Box::new(sim::State::EMPTY);
    let origin=[5.,1.,0.2];
    assert_ne!(state.play(&p,1,630,origin,0).handle,0);
    for n in 0..120{
        state.step(&p,n+1,&mut sim::Empty);
        for i in 0..8 {
            let got=sim::sample_motion(&p,0,630,i,origin,n).unwrap();
            let expected=state.particle(&p,0,i as usize).unwrap();
            assert_eq!(got.origin,expected.origin);
            assert_eq!(got.tint,expected.tint);
            assert_eq!(got.body.rotation,expected.body.rotation);
            for (a,b) in [(got.body.position,expected.body.position),(got.body.previous,expected.body.previous),
                          (got.body.velocity,expected.body.velocity)]{
                for d in 0..3 {assert!((a[d]-b[d]).abs()<0.00005,"t={n} d={d} {a:?} {b:?}")}
            }
        }
    }
    assert_eq!(sim::sample_motion(&p,0,630,2,origin,120).err(),Some(sim::SampleError::Expired));
    let args=json!({"effect":doc,"emitter":"pollen","position":origin,"seed":630,"ordinal":2,"ages":[15,0,119,15,120,4294967295u32]});
    let packet=run("sample",args).unwrap();
    let data=&packet["samples"];
    assert_eq!(data["simulationSteps"],0);
    assert_eq!(data["rows"][0],data["rows"][3]);
    assert_eq!(data["rows"][1]["previous"],data["rows"][1]["origin"]);
    assert_eq!(data["rows"][4]["alive"],false);
    assert_eq!(data["rows"][5]["alive"],false);
    let error=run("sample",json!({"preset":"waterfall","emitter":"drops","ages":[0]})).unwrap_err();
    assert!(error.contains("emitters.drops.update[1]"),"{error}");
    let error=run("sample",json!({"preset":"campfire","emitter":"glow","ages":[0.25]})).unwrap_err();
    assert!(error.contains("ages[0]"));
    doc["emitters"][0]["space"]=json!("local");
    assert!(run("sample",json!({"effect":doc,"emitter":"pollen","ages":[12]})).unwrap_err().contains("space:"));
}
