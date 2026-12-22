//! Process-independent registry dispatcher. The local OS user is the trust boundary.
//! A restricted bridge may narrow both the allowed project root and capability ceiling.
use crate::{author,change,pack,project,program,reference,registry,runner,store::{self,Db,Session},error::{Args,id,fault,page}};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use std::{fs,path::{Path,PathBuf},sync::Arc};
use world::Project;
pub const GRANTS:&[&str]=&["read","stage","commit","execute","acquire","native"];
#[derive(Clone)]
pub struct Service{
    pub actor:String,
    pub allowed:Vec<String>,
    pub scope:Option<PathBuf>,
    pub state:PathBuf,
    // Jobs keep a project-only file scope. Only the scheduler supplies the
    // identity of the actor's original private package and asset caches.
    pub(crate) submitted_namespace:Option<String>,
}
impl Service{
    pub fn local()->Self{
        Self{actor:"local".into(),allowed:GRANTS.iter().map(|s|s.to_string()).collect(),scope:None,submitted_namespace:None,
            state:pack::state_root()}
    }
    pub(crate) fn cache_namespace(&self)->Result<String>{
        if let Some(pin)=&self.submitted_namespace{
            ensure!(pin.len()==64 && pin.bytes().all(|v|v.is_ascii_hexdigit()),"invalid job cache identity");
            return Ok(pin.clone())
        }
        Ok(world::fingerprint(&(&self.actor,self.scope.as_ref().map(crate::project::canonical).transpose()?)))
    }
    pub(crate) fn path(&self,path:&Path)->Result<PathBuf>{
        ensure!(path.is_absolute(),"an absolute project path is required");
        let path=if path.exists(){crate::project::canonical(path)?}else{
            let parent=crate::project::canonical(path.parent().context("new project needs a parent directory")?)?;
            parent.join(path.file_name().context("missing folder name")?)
        };
        if let Some(root)=&self.scope{ensure!(path.starts_with(crate::project::canonical(root)?),"project is outside this service's root")}
        Ok(path)
    }
    fn sessions(&self)->Result<PathBuf>{
        store::private_dir(&self.state)?;
        let dir=project::local(&self.state,"sessions")?;
        store::private_dir(&dir)?;Ok(dir)
    }
    fn create(&self,a:&Value)->Result<Value>{
        ensure!(self.allowed.iter().any(|s|s=="commit"),"project creation needs a write grant");
        let root=self.path(Path::new(a.text("path")?))?;
        let template=a.opt("template").unwrap_or("blank");
        let mut p=project::template(template)?;
        if let Some(name)=a.opt("name"){ensure!(!name.is_empty()&&name.len()<=100,"invalid name");p.game.name=name.into();}
        if let Some(k)=a.opt("id"){p.game.id=id(k)?.into();}
        let hash=world::fingerprint(&(&self.actor,store::canonical_request(a)));
        if !root.exists(){fs::create_dir(&root)?}
        let marker=project::local(&root,".engine/created.json")?;
        if marker.exists(){
            let info:Value=project::json_file(&marker)?;
            if info["input"]!=hash&&info["input"]!=world::fingerprint(&(&self.actor,a)){return fault("project_exists","Choose a fresh project folder",json!({}))}
        }else{
            ensure!(fs::read_dir(&root)?.next().is_none(),"project creation requires an empty folder");
            store::private_dir(&project::local(&root,".engine")?)?;
            project::save_json(&marker,&json!({"input":hash}))?;
        }
        // A retry after interruption can fill missing records, never replace a different file.
        if !root.join(".engine/journal.sqlite").exists(){
            for (k,bytes) in crate::source::records(&p)?{
                let path=project::local(&root,&k)?;
                if path.exists(){ensure!(fs::read(&path)?==bytes,"project creation interrupted by an external edit to {k}")}
                else{project::atomic(path,bytes)?}
            }
        }
        let db=Db::open(&root,&self.actor)?;
        store::once(&db.sql,&self.actor,"project.create",a,|sql|{
            let rev=store::head(sql,"main")?;
            Ok(json!({"project":root,"id":p.game.id,"revision":rev,"template":template,"entities":p.scene.entities.len()}))
        })
    }
    fn open(&self,a:&Value)->Result<Value>{
        let root=self.path(Path::new(a.text("project")?))?;
        let db=Db::open(&root,&self.actor)?;
        let mut out=db.new_session(&self.actor,a,&self.allowed)?;
        let sid=out.text("session")?.to_string();
        let link=project::local(&self.sessions()?,&format!("{sid}.json"))?;
        project::save_json(link,&json!({"project":root,"actor":self.actor,"engineVersion":crate::VERSION}))?;
        out["project"]=json!(root);out["schemaDigest"]=json!(&*registry::DIGEST);
        Ok(out)
    }
    pub fn connect(&self,sid:&str)->Result<(Db,Session)>{
        let path=project::local(&self.sessions()?,&format!("{}.json",id(sid)?))?;
        if !path.is_file(){return fault("session_unknown","Use session.list to reconnect",json!({"session":sid}))}
        let info:Value=project::json_file(path)?;
        ensure!(info["actor"]==self.actor,"this session belongs to a different actor");
        let root=self.path(Path::new(info.text("project")?))?;
        ensure!(root.join(".engine/journal.sqlite").is_file(),"session journal is missing");
        let db=Db::open(&root,&self.actor)?;
        let mut s=db.session(&self.actor,sid)?;
        s.grants.retain(|cap|self.allowed.contains(cap));
        Ok((db,s))
    }
    fn list(&self,a:&Value)->Result<Value>{
        let filter=a.opt("project").map(|s|self.path(Path::new(s))).transpose()?;
        let mut out=vec![];
        for e in fs::read_dir(self.sessions()?)?{
            let e=e?;let file=e.file_name();
            let Some(sid)=file.to_str().and_then(|s|s.strip_suffix(".json"))else{continue};
            if let Ok((db,s))=self.connect(sid){
                if (!s.active&&!a.flag("closed"))||filter.as_ref().is_some_and(|root|root!=&db.root){continue}
                let mut item=s.info();item["project"]=json!(db.root);out.push(item)
            }
        }
        out.sort_by(|a,b|a["session"].as_str().cmp(&b["session"].as_str()));
        Ok(json!({"sessions":out,"actor":self.actor,"schemaDigest":&*registry::DIGEST}))
    }
    pub fn call(&self,op:&str,mut a:Value)->Result<Value>{
        id(&self.actor)?;
        let cmd=registry::get(op)?;
        if let Some(o)=a.as_object_mut(){
            for alias in ["key","request_key"]{
                if let Some(key)=o.remove(alias){ensure!(o.insert("requestKey".into(),key).is_none(),"duplicate request key")}
            }
        }
        cmd.validate(&a)?;
        if let Some(def)=crate::plugin::global_author_registry().command(op).cloned(){
            let needs_session=cmd.session()||!matches!(cmd.effect,"read"|"catalog"|"create"|"open");
            if needs_session{
                let (db,s)=self.connect(a.text("session")?)?;
                if !cmd.grant.is_empty(){s.require(cmd.grant)?;}
                let ctx=crate::plugin::AuthorCtx::new(self,Some((&db,&s)));
                return (def.handler)(&ctx,&a)
            }
            let ctx=crate::plugin::AuthorCtx::new(self,None);
            return (def.handler)(&ctx,&a)
        }
        if crate::packages::operation(op){return crate::packages::dispatch(self,op,&a)}
        match op{
            "guide"=>return registry::guide(a.opt("topic").unwrap_or("start")),
            "describe"=>return crate::topics::describe(a.text("name")?),
            "search"=>{
                let mut out=registry::search(&a)?;
                if a.opt("kind").is_none_or(|k|k=="package"){
                    let limit=a.int("limit",8)?.clamp(1,20);
                    if let Ok(pkg)=crate::packages::dispatch(self,"plugin.package.search",&json!({"query":a.text("query")?,"limit":limit}))
                        && let Some(rows)=pkg.get("rows").and_then(Value::as_array)
                        && !rows.is_empty()
                    {
                        out["packages"]=json!(rows);
                        out["packagesTotal"]=pkg["total"].clone();
                    }else{
                        out["packageSearch"]=json!("plugin.package.search");
                    }
                }
                return Ok(out)
            }
            "gpu.validate"=>return serde_json::from_value::<world::graphics::Graph>(a["graph"].clone())?.report().map_err(anyhow::Error::msg),
            "material.presets"=>return crate::materials::presets(&a),
            "material.validate"=>{
                if let Some(sid)=a.opt("session"){
                    let (db,s)=self.connect(sid)?;
                    s.require("read")?;
                    let rev=a.opt("revision").unwrap_or(&s.head);
                    let p=store::read(&db.sql,rev)?;
                    return crate::materials::validate(Some((&p,rev)),&a);
                }
                return crate::materials::validate(None,&a);
            }
            "capabilities"=>return Ok(json!({"actor":self.actor,"grants":self.allowed,"schema":&*registry::DIGEST,"version":crate::VERSION,
                "protocol":world::ENGINE_API,"commands":registry::all_commands().len(),"language":"Psychoscript 0.10.0","targets":["webgpu","headless"],
                "limits":{"callsPerProgram":128,"programHeapMiB":64,"authoring":program::profiles(),"ticks":world::MAX_TICKS,"scriptedTicks":world::MAX_PLAY_TICKS,"networkSeats":crate::network::MAX_SEATS},
                "externalAcquisition":self.allowed.iter().any(|c|c=="acquire"),"publishing":false})),
            "sdk.types"=>return Ok(json!({"schema":&*registry::DIGEST,"declarations":registry::types()})),
            "schema.describe"=>{
                let name=a.text("name")?;
                return match reference::component(name){
                    Ok(v)=>Ok(v),
                    Err(err)=>{
                        if let Some(def)=crate::plugin::global_author_registry().schema(name){Ok(def.describe())}
                        else{Err(err)}
                    }
                }
            },
            "schema.list"=>{
                let mut components:Vec<&str>=reference::COMPONENTS.to_vec();
                let reg=crate::plugin::global_author_registry();
                components.extend(reg.schemas().names());
                return Ok(json!({"components":components,"ops":registry::OPS,"schema":world::ENGINE_API}))
            },
            "rule.explain"=>return Ok(reference::rule(a.text("rule")?)),
            "project.create"=>return self.create(&a),
            "session.open"=>return self.open(&a),
            "session.list"=>return self.list(&a),
            _=>{}
        }
        let (db,s)=self.connect(a.text("session")?)?;
        if op=="session.close"{let receipt=db.close(&s,&a)?;crate::preview::release(&db,&s);return Ok(receipt)}
        s.require(cmd.grant)?;
        match op{
            _ if op.starts_with("native.")=>crate::native_extensions::dispatch(&db,&s,op,&a),
            _ if op.starts_with("library.")=>crate::library::dispatch(self,&db,&s,op,&a),
            _ if op=="project.files"||op.starts_with("dependencies.")=>crate::dependencies::dispatch(&db,&s,op,&a),
            "session.attach"=>{let mut current=s.info();current["project"]=json!(db.root);current["schemaDigest"]=json!(&*registry::DIGEST);Ok(current)}
            _ if op.starts_with("toolset.")=>crate::toolset::dispatch(&db,&s,op,&a),
            "ui.reload"=>crate::ui::reload(&db,&s,&a),
            "ui.test" if a.opt("run").is_some()=>{
                let (rev,run)=runner::read_only_take(&db,&s,a.text("run")?)?;
                ensure!(a.opt("revision").is_none_or(|r|r==rev),"requested revision does not match run");
                let p=store::read(&db.sql,&rev)?;
                crate::ui::inspect(&db,&p,&rev,op,&a,Some(run))
            },
            "scene.audit" if a.opt("run").is_some()=>{
                s.require("execute")?;
                let (rev,run)=runner::read_only_take(&db,&s,a.text("run")?)?;
                ensure!(a.opt("revision").is_none_or(|r|r==rev),"requested revision does not match run");
                let p=store::read(&db.sql,&rev)?;
                crate::audit::scene_audit(&p,&rev,&a,Some(run))
            },
            "npc.spots" if a.opt("run").is_some()=>{
                s.require("execute")?;
                let (rev,run)=runner::read_only_take(&db,&s,a.text("run")?)?;
                ensure!(a.opt("revision").is_none_or(|r|r==rev),"requested revision does not match run");
                let p=store::read(&db.sql,&rev)?;
                crate::npc::spots(&p,&rev,&a,Some(run))
            },
            "plugin.tools"=>crate::packages::cook::discover(self,&db,&s,&a),
            "plugin.cook"=>crate::packages::cook::dispatch(self,&db,&s,&a),
            "audio.render"=>crate::audio::render(&db,&s,&a),
            "plugin.preflight"|"plugin.swap"=>crate::plugins::live::dispatch(&db,&s,op,&a),
            "models.preflight"|"models.swap"=>crate::model::pipeline::prep::dispatch(&db,&s,op,&a),
            _ if op.starts_with("runtime.")=>crate::live::dispatch(&db,&s,op,&a),
            "fab.search"|"fab.inspect"|"fab.sellers"=>crate::fab::catalog(op,&a),
            "fab.policy"=>Ok(crate::fab::policy(&db.root,&s.actor)),
            "fab.sources"|"fab.contents"=>crate::fab::inventory(&db.root,op,&a),
            "fab.files"|"fab.acquire"=>crate::fab::dispatch(&db,&s,op,&a),
            _ if op.starts_with("network.")=>crate::network::dispatch(&db,&s,op,&a),
            "film.render"|"film.resume"=>crate::jobs::dispatch(&db,&s,op,&a),
            _ if op.starts_with("sequence.")||op.starts_with("film.")=>crate::cinema::dispatch(&db,&s,op,&a),
            "branch.fork"=>db.fork(&s,&a),
            "branch.list"=>db.branches(),
            "revision.list"=>db.history(&s,&a),
            "events.read"=>db.events(&a),
            "workspace.status"=>db.status(&s),
            "workspace.import"=>db.import(&s,&a),
            "workspace.sync"=>db.sync(&s,&a),
            "render.capture"|"render.export"|"render.sweep"|"render.close"=>crate::preview::dispatch(&db,&s,op,&a),
            "script.submit"=>crate::jobs::submit_script(&db,&s,&a,self),
            "script.run"=>{
                let agent=self.clone();program::execute(&db,&s,&a,Arc::new(move|name,input|agent.call(name,input)))
            },
            "qa.check"=>runner::qa_check(&db,&s,&a),
            "qa.playtest"=>runner::qa_playtest(&db,&s,&a),
            "profile.triage"=>runner::profile_triage(&db,&s,&a),
            _ if cmd.effect=="run"=>runner::mutate(&db,&s,op,&a),
            _ if op.starts_with("run.")||matches!(op,"physics.query"|"navigation.query"|"water.query"|"play.inspect"|"play.actors"|"play.bindings"|"play.why")||op=="state.diff"||op=="trace.explain"=>runner::inspect(&db,&s,op,&a),
            _ if matches!(cmd.effect,"edit"|"preview")=>{
                db.edit(&s,op,&a,|p|match op{
                    "ui.set"=>crate::ui::set(p,&a),
                    "gpu.install"=>{
                        ensure!(a.flag("clear")!=a.get("graph").is_some(),"Supply either graph or clear:true");
                        p.game.gpu=a.get("graph").cloned().map(serde_json::from_value).transpose()?;
                        if let Some(g)=&p.game.gpu{
                            g.check_project(p).map_err(anyhow::Error::msg)?;
                            g.report().map_err(anyhow::Error::msg)
                        }else{Ok(json!({"enabled":false}))}
                    },
                    "kit.apply"|"kit.remove"=>crate::kit::edit(&db.root,p,op,&a),
                    "fab.import" if matches!(a.opt("kind"),Some("sky"|"audio"|"font"|"image"))=>crate::media::import(&db.root,p,&a),
                    "fab.import"=>crate::surfaces::import(&db.root,p,&a),
                    "models.replace"=>crate::model::pipeline::prep::replace(&db.root,p,&a),
                    "plugin.apply"=>crate::packages::cook::bind(&db,p,&a),
                    "plugin.bake"=>crate::packages::cook::materialize(&db,p,&a),
                    "plugin.animation.bind"=>crate::plugins::animation::bind(&db.root,p,&a),
                    "geometry.fit"=>crate::geometry::fit(&db.root,p,&a),
                    "models.refinement"=>crate::model::pipeline::prep::refinement::configure(&db.root,p,&a),
                    "models.prepare"=>crate::model::pipeline::prep::prepare(&db.root,p,&a),
                    "models.assemble"=>crate::model::pipeline::prep::character::assemble(&db.root,p,&a),
                    "asset.import"=>crate::assets::import(&db.root,p,&a),
                    "material.bake"=>crate::materials::bake(&db.root,p,&a),
                    _=>author::patch(p,op,&a)
                })
            },
            _ if op.starts_with("job.")||op.starts_with("build.")||op=="export.web"||op=="export.native"||op=="publish.plan"=>crate::jobs::dispatch(&db,&s,op,&a),
            "view.arm"=>crate::cinema::camera_arm(&db,&a),
            _ if cmd.effect=="test"||matches!(op,"artifact.list"|"artifact.read"|"evidence.pin"|"view.compare"|"view.records"|"view.buffer"|"material.measure"|"profile.compare")=>crate::evidence::dispatch(&db,&s,op,&a),
            _=>{
                let rev=a.opt("revision").unwrap_or(&s.head);
                let p=store::read(&db.sql,rev)?;
                inspect(&db,&p,rev,op,&a)
            }
        }
    }
}
fn inspect(db:&Db,p:&Project,rev:&str,op:&str,a:&Value)->Result<Value>{
    match op{
        "sdk.libraries"=>{
            let rows=p.game.play.as_ref().and_then(|v|v.sdk.as_ref()).into_iter()
                .flat_map(|v|&v.libraries).map(|(id,key)|json!({"id":id,"script":key,
                    "digest":p.scripts.get(key).map(|s|world::digest(s.as_bytes()))})).collect::<Vec<_>>();
            Ok(json!({"revision":rev,"libraries":rows}))
        },
        "sdk.invoke"=>{
            use world::OrderPolicy;
            let name=id(a.text("id")?)?;
            let method=id(a.text("method")?)?;
            let args=a.get("args").cloned().unwrap_or_else(||json!([]));
            ensure!(args.as_array().is_some_and(|v|v.len()<=32)&&serde_json::to_vec(&args)?.len()<=128*1024,"supply up to 32 JSON arguments within 128 KiB");
            let budget=a.int("budget",100000)?;
            ensure!((64..=250000).contains(&budget),"budget must be 64 to 250000");
            let key=p.game.play.as_ref().and_then(|v|v.sdk.as_ref()).and_then(|v|v.libraries.get(name)).context("unknown gameplay library")?;
            let mut code=world::sdk::library_factories(p).map_err(anyhow::Error::msg)?;
            code.push_str(r#"
                return {step(input){
                    const lib=useLibrary(input.id)
                    if(!Object.keys(lib).includes(input.method)||typeof lib[input.method]!=="function")
                        throw new Error("unknown library method "+input.method)
                    return {result:lib[input.method](...input.args)}
                }}"#);
            let bytecode=world::cook_rules(&code).map_err(anyhow::Error::msg)?;
            let mut vm=world::Rules::new(&bytecode).map_err(anyhow::Error::msg)?;
            let reply=vm.bounded(&json!({"id":name,"method":method,"args":args}),budget).map_err(anyhow::Error::msg)?;
            Ok(json!({"revision":rev,"digest":world::digest(p.scripts[key].as_bytes()),"result":reply["result"]}))
        },
        "particles.inspect"=>{
            let seconds=match a.get("seconds"){None=>0.,Some(n)=>n.as_f64().context("seconds must be numeric")?};
            let mut report=world::particles::inspect(p,seconds).map_err(anyhow::Error::msg)?;
            report["revision"]=json!(rev);
            Ok(report)
        },
        "grade.inspect"=>crate::grading::inspect(p,rev,a),
        "reflection.inspect"=>crate::radiance::reflection_inspect(p,rev,a),
        "sky.inspect"=>crate::radiance::inspect(&db.root,p,rev,a),
        "gpu.inspect"=>{
            let report=p.game.gpu.as_ref().map(|g|g.report()).transpose().map_err(anyhow::Error::msg)?;
            Ok(json!({"revision":rev,"enabled":report.is_some(),"graph":p.game.gpu,"analysis":report}))
        },
        "material.inspect"=>crate::materials::inspect(p,rev,a),
        "project.inspect"=>Ok(json!({"game":p.game,"scene":p.scene.scene,"revision":rev,
            "entities":p.scene.entities.len(),"tree":world::fingerprint(p),
            "scripts":p.scripts.keys().collect::<Vec<_>>(),"routes":p.routes.keys().collect::<Vec<_>>(),
            "recipes":p.scene.recipes.keys().collect::<Vec<_>>(),"assets":p.assets.keys().collect::<Vec<_>>(),
            "materials":p.materials.keys().collect::<Vec<_>>(),"materialInstances":p.material_instances.keys().collect::<Vec<_>>(),
            "materialFunctions":p.material_functions.keys().collect::<Vec<_>>(),
            "kits":p.kits.keys().collect::<Vec<_>>(),"prefabs":p.scene.prefabs.keys().collect::<Vec<_>>() })),
        "project.validate"=>{
            let mut issues:Vec<Value>=p.issues().into_iter()
                .map(|i|serde_json::to_value(i).unwrap_or_else(|_|json!({"message":"validation issue"})))
                .collect();
            crate::plugin::global_author_registry().validate_project(p,&mut issues);
            if issues.is_empty(){
                if let Err(e)=project::validate(p).and_then(|_|crate::plugins::deformation::validate(&db.root,p,None)){issues.push(json!({"rule":"project.compile","message":format!("{e:#}")}))}
            }
            Ok(json!({"verdict":if issues.is_empty(){"pass"}else{"fail"},"issues":issues,"revision":rev,"entities":p.scene.entities.len()}))
        }
        "revision.diff"=>{
            let base=a.text("base")?;let before=store::read(&db.sql,base)?;
            let mut result=page(change::diff(&before,p)?,&format!("{base}-{rev}"),a)?;
            result["invalidated"]=change::invalidated(&before,p)?;
            result["revision"]=json!(rev);Ok(result)
        }
        _ if op.starts_with("ui.")=>crate::ui::inspect(db,p,rev,op,a,None),
        "scene.query"=>author::query(p,rev,a),
        "scene.audit"=>crate::audit::scene_audit(p,rev,a,None),
        "navigation.path"=>runner::path(crate::levels::scope(p,a)?.as_ref(),a),
        _ if op.starts_with("navigation.")=>crate::navigation::authored(p,rev,op,a),
        "terrain.sample"=>runner::terrain(crate::levels::scope(p,a)?.as_ref(),a),
        "water.sample"|"water.inspect"=>crate::water::authored(p,rev,op,a),
        "audio.inspect"=>crate::audio::inspect(&db.root,p,rev,a),
        "animation.inspect"=>crate::animation::inspect(p,rev,a),
        "npc.policy.inspect"=>crate::npc::policy_inspect(p,rev,a),
        "npc.spots"=>crate::npc::spots(p,rev,a,None),
        _ if op.starts_with("level.")=>crate::levels::inspect(p,rev,op,a),
        "plugin.documents"=>crate::packages::cook::documents(p,rev,a),
        "plugin.deformation.inspect"=>crate::plugins::deformation::inspect(&db.root,p,rev,a),
        _ if op.starts_with("plugin.")=>crate::plugins::inspect(p,rev,op,a),
        "geometry.query"|"geometry.sample"=>crate::geometry::inspect_at(&db.root,crate::levels::scope(p,a)?.as_ref(),rev,op,a),
        _ if op.starts_with("geometry.")=>crate::geometry::inspect_at(&db.root,p,rev,op,a),
        "prefab.list"=>{
            let scene_val=serde_json::to_value(&p.scene)?;
            let instances=p.scene.instances.iter().map(|(k,v)|{
                let mut row=json!({"entity":k,"prefab":v.prefab});
                if !v.nodes.is_empty(){row["nodes"]=json!(v.nodes);}
                if !v.overrides.is_empty(){row["overrides"]=json!(v.overrides);}
                if !v.removed.is_empty(){row["removed"]=json!(v.removed);}
                row
            }).collect::<Vec<_>>();
            Ok(json!({"revision":rev,"prefabs":scene_val["prefabs"],"instances":instances}))
        },
        "script.read"=>Ok(json!({"revision":rev,"id":a["id"],"source":p.scripts.get(a.text("id")?).context("unknown script")?})),
        "route.list"=>Ok(json!({"revision":rev,"routes":p.routes.values().collect::<Vec<_>>()})),
        "kit.list"|"kit.describe"|"kit.bundle"=>crate::kit::inspect(p,op,a),
        "kit.generate"=>{
            let mut result=crate::kit::inspect(p,op,a)?;
            result["base"]=json!(rev);Ok(result)
        },
        "fab.credits"=>Ok(json!({"revision":rev,"listings":crate::fab::credits(p)})),
        "models.compatibility"=>crate::model::pipeline::prep::compatibility(&db.root,p,rev,a),
        "models.character"=>crate::model::pipeline::prep::character::character(&db.root,p,rev,a),
        "models.cast"=>crate::model::pipeline::prep::character::cast(p,rev,a),
        "models.mesh"=>crate::model::pipeline::prep::mesh::read(&db.root,p,rev,a),
        "models.inspect"|"models.pose"|"models.match"=>crate::model::pipeline::prep::inspect(&db.root,p,rev,op,a),
        "asset.list"|"asset.inspect"=>crate::assets::inspect(&db.root,p,rev,op,a),
        _=>fault("unknown_operation","Operation has no project handler",json!({"operation":op,"project":db.root}))
    }
}
