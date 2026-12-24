use super::*;
use crate::error::message;
use std::sync::{Arc,Barrier};
struct Temp(PathBuf);
impl Temp{
    fn new()->Result<Self>{
        let dir=std::env::temp_dir().join(token(&Connection::open_in_memory()?,"engine_fixture")?);
        fs::create_dir(&dir)?;
        project::write(&dir,&world::fixtures::example())?;
        Ok(Self(dir))
    }
}
impl Drop for Temp{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
fn session(db:&Db,actor:&str,branch:&str)->Result<Session>{
    let grants=["read","stage","commit","execute"].map(String::from);
    let args=json!({"branch":branch,"key":format!("open/{branch}")});
    let first=db.new_session(actor,&args,&grants)?;
    assert_eq!(first,db.new_session(actor,&args,&grants)?);
    let session=db.session(actor,first.text("session")?)?;
    assert!(db.session("stranger",&session.id).is_err());Ok(session)
}
fn edit(db:&Db,s:&Session,a:&Value,v:f32)->Result<Value>{
    db.edit(s,"test",a,|p|{p.game.environment.fog=v;Ok(json!({}))})
}
#[test]fn single_receipt_after_concurrent_retry()->Result<()>{
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;let s=session(&db,"ada","main")?;
    let barrier=Arc::new(Barrier::new(3));
    let workers:Vec<_>=(0..2).map(|_|{
        let barrier=barrier.clone();let root=dir.0.clone();let sid=s.id.clone();
        std::thread::spawn(move||->Result<Value>{
            let db=Db::open(&root,"ada")?;let s=db.session("ada",&sid)?;
            barrier.wait();edit(&db,&s,&json!({"base":s.head,"key":"retry","fog":2}),2.)
        })
    }).collect();
    barrier.wait();
    let out=workers.into_iter().map(|w|w.join().unwrap()).collect::<Result<Vec<_>>>()?;
    assert_eq!(out[0],out[1]);
    assert_eq!(db.sql.query_row("select count(*) from receipts where operation='test'",[],|r|r.get::<_,i64>(0))?,1);
    let err=edit(&db,&s,&json!({"base":s.head,"key":"retry","fog":3}),3.).unwrap_err();
    assert_eq!(message("x",&err)["code"],"request_key_mismatch");
    assert_eq!(db.history(&db.session("ada",&s.id)?,&json!({}))?["total"],2);
    Ok(())
}
#[test]fn reject_racing_writers_rollback_transaction_and_retry()->Result<()>{
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;
    let a=session(&db,"ada","main")?;let b=session(&db,"bea","main")?;
    let request=json!({"base":a.head,"key":"crash"});
    let err=once(&db.sql,&a.actor,"test",&request,|sql|{
        let p=read(sql,&a.head)?;
        publish(sql,&a,&a.head,None,&Tree::new(&p)?,"uncommitted")?;
        anyhow::bail!("simulated interruption")
    });
    assert!(err.is_err());assert_eq!(head(&db.sql,"main")?,a.head);
    drop(db);let db=Db::open(&dir.0,"ada")?;
    let result=edit(&db,&a,&request,1.5)?;
    let stale=edit(&db,&b,&request,1.7).unwrap_err();let data=message("test",&stale);
    assert_eq!(data["code"],"revision_conflict");assert_eq!(data["head"],result["revision"]);
    assert_eq!(data["paths"],json!(["/game/environment/fog"]));
    let later=edit(&db,&b,&json!({"base":result["revision"],"key":"second"}),2.)?;
    let undo=db.edit(&a,"revision.revert",&json!({"base":later["revision"],"key":"undo","revision":result["revision"]}),|_|unreachable!());
    assert_eq!(message("test",&undo.unwrap_err())["code"],"merge_conflict");
    assert_eq!(head(&db.sql,"main")?,later["revision"]);
    Ok(())
}
#[test]fn recover_partial_sync_and_import_external_changes()->Result<()>{
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;
    let a=session(&db,"ada","main")?;
    let result=db.edit(&a,"scene.patch",&json!({"base":a.head,"key":"edits"}),|p|{
        p.game.environment.fog=1.3;
        p.scene.entities[0].name="New".into();
        p.routes.insert("probe".into(),json!({"id":"probe","ticks":10}));
        Ok(json!({}))
    })?;
    let rev=result.text("revision")?;
    let (prior,old,_)=checkout(&db.sql)?;
    let changed=read(&db.sql,rev)?;
    let files=source::next(&read(&db.sql,&prior)?,&changed,&old)?;
    db.sql.execute("update checkout set pending_revision=?, pending_files=?",params![rev,serde_json::to_string(&files)?])?;
    project::save_json(dir.0.join("game.json"),&changed.game)?;
    drop(db);let db=Db::open(&dir.0,"ada")?;
    let args=json!({"base":rev,"key":"sync1"});
    let complete=db.sync(&a,&args)?;
    assert_eq!(complete,db.sync(&a,&args)?);
    assert_eq!(project::read(&dir.0)?,changed);
    let mut external=changed.clone();external.game.name="Disk".into();
    project::save_json(dir.0.join("game.json"),&external.game)?;
    let later=edit(&db,&a,&json!({"base":rev,"key":"parallel"}),2.)?;
    let error=db.sync(&a,&json!({"base":later["revision"],"key":"external"})).unwrap_err();
    assert_eq!(message("sync",&error)["code"],"disk_conflict");
    let status=db.status(&a)?;
    let merged=db.import(&a,&json!({"base":later["revision"],"key":"import","disk":status["disk"]}))?;
    assert_eq!(merged["syncNeeded"],true);
    db.sync(&a,&json!({"base":merged["revision"],"key":"sync2"}))?;
    let reloaded=project::read(&dir.0)?;
    assert_eq!(reloaded.game.name,"Disk");assert_eq!(reloaded.game.environment.fog,2.);
    assert_eq!(db.status(&a)?["dirty"],json!([]));
    // A project saved while battles existed still opens, and its empty list of armies is dropped.
    let game=read(&db.sql,&a.head)?.game;let mut old=serde_json::to_value(&game)?;
    assert!(old.get("armies").is_none());old["armies"]=json!([]);
    assert_eq!(serde_json::from_value::<world::Game>(old.clone())?,game);
    old["armies"]=json!([{"id":"red"}]);
    assert!(serde_json::from_value::<world::Game>(old).unwrap_err().to_string().contains("battle mode"));
    Ok(())
}
#[test]fn staged_branch_merge_and_revert()->Result<()>{
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;
    let a=session(&db,"ada","main")?;let b=session(&db,"bea","new")?;
    let st=edit(&db,&b,&json!({"base":b.head,"key":"plan","stage":true}),2.)?;
    assert_eq!(head(&db.sql,&b.branch)?,b.head);
    let private=db.edit(&b,"tx.commit",&json!({"base":b.head,"stageId":st["stageId"],"key":"commit"}),|_|unreachable!())?;
    assert_ne!(private["revision"],a.head);
    let main=db.edit(&a,"test",&json!({"base":a.head,"key":"main"}),|p|{p.game.name="Valley".into();Ok(json!({}))})?;
    let both=db.edit(&a,"branch.merge",&json!({"base":main["revision"],"from":b.branch,"key":"merge"}),|_|unreachable!())?;
    assert_eq!(both["merged"],private["revision"]);
    let merged=read(&db.sql,both.text("revision")?)?;
    assert_eq!(merged.game.environment.fog,2.);assert_eq!(merged.game.name,"Valley");
    let undo=db.edit(&a,"revision.revert",&json!({"base":both["revision"],"revision":private["revision"],"key":"undo"}),|_|unreachable!())?;
    assert_eq!(read(&db.sql,undo.text("revision")?)?,read(&db.sql,main.text("revision")?)?);
    let closed=db.close(&b,&json!({"key":"close"}))?;
    assert_eq!(closed,db.close(&b,&json!({"key":"close"}))?);
    assert!(db.session("bea",&b.id)?.require("read").is_err());
    Ok(())
}
#[test]fn large_projects_share_their_pieces_and_old_journals_shrink()->Result<()>{
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;let mut s=session(&db,"ada","main")?;
    let version=|db:&Db|db.sql.pragma_query_value(None,"user_version",|r|r.get::<_,i64>(0));
    // Small projects keep the format that older engines read.
    s.head=edit(&db,&s,&json!({"base":s.head,"key":"small"}),1.)?.text("revision")?.into();
    assert_eq!(version(&db)?,3);
    let stored=|db:&Db,table:&str|db.sql.query_row(&format!("select coalesce(sum(length(bytes)),0) from {table}"),[],|r|r.get::<_,i64>(0));
    let grow=db.edit(&s,"test",&json!({"base":s.head,"key":"grow"}),|p|{
        for i in 0..6000{
            let name=format!("copy_{i}");let tags=[world::digest(name.as_bytes())];
            p.scene.entities.push(serde_json::from_value(json!({"id":name,"name":name,"tags":tags,"components":{"Transform":{"translation":[i,0,0]}}}))?);
        }
        Ok(json!({}))
    })?;
    assert_eq!(version(&db)?,pieces::FORMAT);
    let whole=serde_json::to_vec(&read(&db.sql,grow.text("revision")?)?)?;
    assert_eq!(grow["tree"],digest(&whole));assert!(whole.len()>1_000_000,"{}",whole.len());
    let (trees,cuts)=(stored(&db,"trees")?,stored(&db,"pieces")?);
    let mut head=grow.text("revision")?.to_string();
    for i in 0..4{
        head=db.edit(&s,"test",&json!({"base":head,"key":format!("step{i}")}),|p|{p.scene.entities[1000*i+9].name="Moved".into();Ok(json!({}))})?.text("revision")?.into();
    }
    let new=stored(&db,"trees")?-trees+stored(&db,"pieces")?-cuts;
    assert!(new<cuts/2,"four steps added {new} bytes to {cuts}");
    // As an older engine saved it: every tree whole.
    let texts=db.sql.prepare("select digest from trees")?.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for digest in &texts{db.sql.execute("update trees set bytes=? where digest=?",params![pieces::load(&db.sql,digest)?,digest])?;}
    db.sql.execute_batch("drop table pieces; pragma user_version=3;")?;
    drop(db);let db=Db::open(&dir.0,"ada")?;
    assert_eq!(serde_json::to_vec(&read(&db.sql,grow.text("revision")?)?)?,whole);assert_eq!(version(&db)?,3);
    let history=db.history(&db.session("ada",&s.id)?,&json!({}))?;
    let args=json!({"key":"compact"});let small=db.compact(&s,&args)?;
    assert_eq!(small["trees"],5);assert_eq!(small,db.compact(&s,&args)?);
    assert!(small["bytesAfter"].as_u64()<small["bytesBefore"].as_u64().map(|n|n/2),"{small}");
    for digest in &texts{assert_eq!(*digest,world::digest(&pieces::load(&db.sql,digest)?));}
    assert_eq!(history,db.history(&db.session("ada",&s.id)?,&json!({}))?);
    // An engine that doesn't know the format says so.
    db.sql.execute_batch("pragma user_version=5;")?;drop(db);
    assert!(Db::open(&dir.0,"ada").err().unwrap().to_string().contains("newer than this engine"));
    Ok(())
}
#[test]fn author_program_reuses_context_and_completed_calls()->Result<()>{
    use std::sync::atomic::{AtomicUsize,Ordering};
    let dir=Temp::new()?;let db=Db::open(&dir.0,"ada")?;
    let s=session(&db,"ada","main")?;
    let seen=Arc::new(AtomicUsize::new(0));let count=seen.clone();let root=dir.0.clone();
    let invoke:crate::program::Host=Arc::new(move|op,args|{
        let db=Db::open(&root,"ada")?;let s=db.session("ada",args.text("session")?)?;
        let n=count.fetch_add(1,Ordering::Relaxed);
        if n==1{anyhow::bail!("lost reply")}
        match op{
            "scene.patch"=>db.edit(&s,op,&args,|p|crate::author::patch(p,op,&args)),
            "scene.query"=>crate::author::query(&read(&db.sql,&s.head)?,&s.head,&args),
            _=>anyhow::bail!("unexpected call")
        }
    });
    let expected_entities=read(&db.sql,&s.head)?.scene.entities.len();
    let script=json!({"session":s.id,"requestKey":"test","source":r#"
        const change = await call("scene.patch", {base:ctx.revision, requestKey:ctx.task+"/fog",
            ops:[{op:"game.set", field:"environment.fog", value:1.8}]})
        const entities = await call("scene.query", {limit: 10})
        return { revision:change.revision, entities:entities.rows.map(e=>e.name), first:ctx.revision }
    "#});
    let first=crate::program::execute(&db,&s,&script,invoke.clone());
    assert!(first.is_err());assert_eq!(seen.load(Ordering::Relaxed),2,"{first:?}");
    let again=crate::program::execute(&db,&s,&script,invoke.clone())?;
    assert_eq!(again["result"]["entities"].as_array().unwrap().len(),expected_entities);
    assert_eq!(again["result"]["first"],s.head);
    assert_eq!(again["result"]["revision"],head(&db.sql,"main")?);
    assert_eq!(again,crate::program::execute(&db,&s,&script,invoke)?);
    assert_eq!(seen.load(Ordering::Relaxed),3);
    Ok(())
}

#[test]
fn large_scene_sync_retains_byte_conflicts_and_ordinary_record_limits() -> Result<()> {
    let dir = Temp::new()?;
    let db = Db::open(&dir.0, "ada")?;
    let s = session(&db, "ada", "main")?;
    let expected = read(&db.sql, &s.head)?;
    let name = format!("scenes/{}.scene.json", expected.game.scene);
    let scene = dir.0.join(&name);
    let mut bytes = fs::read(&scene)?;
    // Model the expansion of formatted mesh arrays without a huge scene fixture.
    bytes.resize(32 * 1024 * 1024 + 1, b' ');
    fs::write(&scene, &bytes)?;
    let status = db.status(&s)?;
    assert_eq!(status["dirty"], json!([name]));
    assert_eq!(source::inspect(&dir.0)?[&name], digest(&bytes));
    assert_eq!(project::read(&dir.0)?, expected);
    let input = json!({"base":s.head, "key":"oversized", "disk":status["disk"]});
    db.import(&s, &input)?;
    let rev = edit(&db, &s, &json!({"base":s.head,"key":"fog"}), 1.5)?;
    let args = json!({"base":rev["revision"],"key":"sync"});
    db.sync(&s, &args)?;
    assert_eq!(db.status(&s)?["dirty"], json!([]));
    assert_eq!(fs::read(&scene)?, bytes);
    *bytes.last_mut().unwrap() = b'\n';
    fs::write(&scene, &bytes)?;
    let err = db.sync(&s, &json!({"base":rev["revision"],"key":"again"})).unwrap_err();
    assert_eq!(message("sync", &err)["code"], "disk_conflict");
    // Large project metadata and generic JSON now stream cleanly past the legacy 32 MiB threshold.
    assert!(project::json_file::<Value>(&scene).is_ok());
    fs::create_dir_all(dir.0.join("documents"))?;
    fs::write(dir.0.join("documents/padded.json"), &bytes)?;
    assert_eq!(source::inspect(&dir.0)?["documents/padded.json"], digest(&bytes));
    Ok(())
}

#[test]
fn cooked_world_is_separate_from_small_metadata() -> Result<()> {
    let dir = Temp::new()?;
    let path = dir.0.join("world.json");
    let expected = world::fixtures::example();
    let mut bytes = serde_json::to_vec(&expected)?;
    // A normal cook stores the scene and physics in the world. Whitespace
    // crosses the small-record threshold without a giant mesh in the test.
    bytes.resize(32 * 1024 * 1024 + 1, b' ');
    fs::write(&path, &bytes)?;
    // Both generic json_file and cooked_world now stream past the legacy 32 MiB threshold.
    assert!(project::json_file::<Value>(&path).is_ok());
    let decoded: world::Project = project::cooked_world(&dir.0)?;
    assert_eq!(decoded, expected);
    // A reader that only wants the game must still consume the entire document.
    #[derive(serde::Deserialize)]
    struct Header { game: Value }
    let header: Header = project::cooked_world(&dir.0)?;
    // Compare with the wire representation. Serializing an f32 directly into
    // a Value instead widens it to f64 before writing the short JSON decimal.
    let game: Value = serde_json::from_slice(&serde_json::to_vec(&expected.game)?)?;
    assert_eq!(header.game, game);
    fs::write(&path, br#"{"game":{}, "scene":{} }[]"#)?;
    assert!(project::cooked_world::<Header>(&dir.0).is_err());
    Ok(())
}

#[test]
fn a_large_scenery_index_reads_like_a_small_one() -> Result<()> {
    let dir = Temp::new()?;
    let index = art::props::cook(&world::fixtures::example(), &Default::default()).map_err(anyhow::Error::msg)?.index;
    let mut bytes = serde_json::to_vec(&index)?;
    // A city names tens of thousands of pieces and their light boxes.
    bytes.resize(32 * 1024 * 1024 + 1, b' ');
    fs::write(dir.0.join("scenery.json"), &bytes)?;
    let read: art::scene::Manifest = project::cooked(&dir.0, "scenery.json")?;
    assert_eq!(serde_json::to_value(&read)?, serde_json::to_value(&index)?);
    assert!(project::cooked::<Value>(&dir.0, "../scenery.json").is_err());
    Ok(())
}
/// Windows programs meet files past 260 characters only if they ask for them in a special way.
#[test]
fn a_project_lies_as_deep_as_it_likes() -> Result<()> {
    let top = std::env::temp_dir().join(format!("engine-deep-{}", std::process::id()));
    let folder = (0..5).fold(top.clone(), |at, i| at.join(format!("{i} tief für 日本 {}", "x".repeat(50))));
    std::fs::create_dir_all(&folder)?;
    let mut service = crate::service::Service::local();
    service.state = top.join("state");
    let path = folder.join("game");
    assert!(path.as_os_str().len() > 300);
    service.call("project.create", json!({"path":path,"template":"blank","requestKey":"new"}))?;
    let open = service.call("session.open", json!({"project":path,"requestKey":"open"}))?;
    let ops = json!([{"op":"game.set","field":"environment.sunStrength","value":3.2}]);
    let made = service.call("scene.patch", json!({"session":open["session"],"base":open["revision"],"ops":ops,"requestKey":"sun"}))?;
    let run = service.call("run.start", json!({"session":open["session"],"revision":made["revision"],"seat":0,"requestKey":"run"}))?;
    let step = json!({"session":open["session"],"run":run["run"],"expectedTick":0,"ticks":40,"requestKey":"step"});
    assert_eq!(service.call("run.step", step)?["tick"], 40);
    std::fs::remove_dir_all(top)?;
    Ok(())
}
