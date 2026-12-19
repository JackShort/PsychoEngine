use anyhow::{Result,Context,ensure,bail};
use engine::{error::{self,Args},jobs,mcp::Bridge,pack,project,registry,service::{Service,GRANTS},transport::{self,Client}};
use serde_json::{Value,json};
use std::{io::{self,Read,Write},path::{Path,PathBuf},env,fs};

mod fork;
mod installation;

const HELP:&str=r#"PsychoEngine · agent-first game engine for Rust, WebGPU and Psychoscript

  pe guide psychoengine                Learn the agent workflow and preview API
  pe guide [topic]                    Start with a short workflow
  pe search "find a blocked banner"   Find commands
  pe describe scene.patch             Inspect a JSON schema
  pe project.create --path /work/game --template blank --key create-1
  pe session.open --project /work/game --key open-1
  pe --session ID project.inspect
  pe --session ID scene.query '{"component":"Light","limit":3}'
  pe --session ID script.run program.psy --key run-1
  pe --session ID session.close --key close-1

Pass one JSON object, --args FILE, '-' for stdin, or typed flags. JSON is the default.
Use --pretty for indented output. Use --request-key or --key to retry a mutation.
Pass --root DIR, --actor NAME or --grants read,stage,commit,execute to narrow a service.
 
  pe mcp [--session <id>] [--tools fab,view] [--direct] [--no-output-schema]
  pe daemon --socket /absolute/path.sock
  pe --socket /absolute/path.sock session.list
  pe dev.route [project] --route ID   Run a route from disk
  pe cook [project] --output dist/core
  pe export [project] --output dist/web [--compressed-only] [--max-file-bytes N]
    [--profile portable|static-10mib|static-25mib]
  pe verify [folder]                 Verify a web player or collection
  pe verify --hosted [folder] [--profile PROFILE] [--max-file-bytes N]
  pe serve [folder] [--port 4178]     Serve a verified player or collection locally
  pe fab.accept --session ID          Record a human's Fab decision locally
  pe registry add ID --source DIR --key register-1
  pe plugin search QUERY              Search verified offline snapshots
  pe plugin inspect ID               Inspect documentation and permissions
  pe plugin tools ID --session SID     Discover installed package methods
  pe plugin cook ID --session SID --method METHOD --sha256 HASH --key ID
  pe plugin create ID --path DIR --key new-1
  pe plugin <install|test|update|remove|rollback|list|publish> [ID]
  pe guide packages                   Installation, tests and release staging
  pe fork <init|status|build|verify|compare|pin|rollback|run> --path DIR
  pe api                                Export the command schemas and script declarations
  pe doctor                             Verify the active runtime and report missing dependencies
  pe version                            Report SDK and API versions
  pe versions                           List installed versions
  pe skill                              Locate the bundled agent skill
  pe cache warm                         Verify or prepare the shared WebAssembly transfer
  pe browser [status|install|verify]     Inspect or prepare browser automation
  pe install VERSION                    Install and select a signed release
  pe update                             Select the latest stable release
  pe rollback                           Return to the previous installation
  pe pin VERSION                        Pin an installed version for this game
  pe unpin                              Use the active version in this game
"#;

fn read_stdin()->Result<String>{
    let mut out=String::new();io::stdin().take(2*1024*1024+1).read_to_string(&mut out)?;
    ensure!(out.len()<=2*1024*1024,"stdin exceeds 2 MiB");Ok(out)
}
fn read_file(path:&str)->Result<String>{
    if path=="-"{return read_stdin()}
    ensure!(fs::metadata(path)?.len()<=2*1024*1024,"input exceeds 2 MiB");
    Ok(fs::read_to_string(path)?)
}
fn merge(data:&mut Value,other:Value)->Result<()>{
    let obj=other.as_object().context("expected an arguments object")?;
    for(k,v)in obj{
        ensure!(data.get(k).is_none(),"duplicate argument {k}");
        data[k]=v.clone()
    }
    Ok(())
}
fn camel(key:&str)->String{
    let mut out=String::new();let mut cap=false;
    for c in key.chars(){
        if c=='-'||c=='_'{cap=true;continue}
        out.push(if cap{c.to_ascii_uppercase()}else{c});cap=false
    }
    if out=="heapMib" {return "heapMiB".into()}
    out
}
fn positional(op:&str,value:&str)->Result<Value>{
    if value.starts_with('{')||value=="-"&&!matches!(op,"script.run"|"script.submit"){
        let text=if value=="-"{read_stdin()?}else{value.into()};
        return Ok(serde_json::from_str(&text)?)
    }
    let key=match op{
        _ if op.starts_with("fork.")=>"path",
        "guide"=>"topic","search"|"fab.search"|"fab.sellers"=>"query","describe"|"schema.describe"=>"name","rule.explain"=>"rule",
        "session.open"=>"project","project.create"|"serve"|"verify"|"export.web"|"export.native"=>"path","route.play"=>"route",
        "cook"|"export"|"dev.route"=>"project",
        "job.wait"|"job.status"|"job.cancel"=>"job","fab.inspect"=>"uid","fab.contents"=>"digest",
        "script.run"|"script.submit"=>return Ok(json!({"source":read_file(value)?})),
        "plugin.package.search"=>"query","plugin.package.rollback"=>"to",
        "plugin.package.publish"=>"path","registry.remove"=>"id",
        "registry.add" if value.starts_with("github:") || value.contains('/')=>"source",
        "registry.add"=>"id",
        _ if op.starts_with("plugin.package.")&&(value.contains('/')||value=="."||value.ends_with(".zip"))=>"path",
        "plugin.preflight"|"plugin.swap"|"plugin.budget"|"plugin.bind"|"plugin.tools"|"plugin.cook"|"plugin.apply"|"plugin.bake"|"plugin.documents"=> "id",
        _ if op.starts_with("plugin.package.")=>"id",
        _=>bail!("unexpected positional argument. Use --help or describe")
    };
    Ok(json!({(key):value}))
}
fn typed(op:&str,key:&str,text:&str)->Result<Value>{
    let spec=registry::get(op).ok().map(|c|c.input()).unwrap_or(Value::Null);
    let kind=spec["properties"][key].opt("type");
    if kind==Some("array")&&!text.trim_start().starts_with('[')&&matches!(key,"fields"|"tags"|"capabilities"|"domains"){
        return Ok(json!(text.split(',').collect::<Vec<_>>()))
    }
    if matches!(key,"port"|"maxFileBytes")||matches!(kind,Some("array"|"integer"|"object"|"number"|"boolean"))||(op=="export"&&key=="compressedOnly")||(op=="verify"&&key=="hosted"){
        return serde_json::from_str(text).with_context(||format!("expected JSON for --{key}"))
    }
    if spec["properties"].get(key).is_some()&&kind.is_none(){
        return Ok(serde_json::from_str(text).unwrap_or_else(|_|json!(text)))
    }
    Ok(json!(text))
}
fn execute(mut raw:Vec<String>,op:&mut String,pretty:&mut bool)->Result<Option<Value>>{
    #[cfg(unix)]
    if raw.as_slice()==["__pe_activation_guard"]{
        installation::activation_guard()?;
        return Ok(None)
    }
    if let Some(value)=installation::launch(&mut raw)?{
        *op="rollback".into();
        *pretty=raw.iter().any(|s|s=="--pretty");
        return Ok(Some(value))
    }
    if raw.first().is_some_and(|x|x=="api"){
        *op="api".to_owned();
        ensure!(raw[1..].iter().all(|s|matches!(s.as_str(),"--pretty"|"--json")),"use pe api [--pretty]");
        *pretty=raw.iter().any(|s|s=="--pretty");
        return Ok(Some(json!({"schema":&*registry::DIGEST,"engine":env!("CARGO_PKG_VERSION"),
            "commands":registry::COMMANDS.iter().map(registry::Command::describe).collect::<Vec<_>>(),
            "declarations":registry::types(),"topics":registry::guide("start")?["sections"],"playerCache":pack::WIRE_FORMAT})))
    }
    if raw.first().is_some_and(|x|x=="cache"){
        *op="cache".to_owned();
        let args=raw[1..].iter().map(String::as_str).filter(|s|!matches!(*s,"--pretty"|"--json")).collect::<Vec<_>>();
        ensure!(args==["warm"],"use pe cache warm");
        *pretty=raw.iter().any(|s|s=="--pretty");
        return Ok(Some(pack::warm_player()?))
    }
    if raw.first().is_some_and(|x|x=="browser"){
        *op="browser".to_owned();
        let args:Vec<_>=raw[1..].iter().filter(|s|!matches!(s.as_str(),"--pretty"|"--json")).collect();
        ensure!(args.len()<=1,"use pe browser status, install or verify");
        *pretty=raw.iter().any(|s|s=="--pretty");
        return Ok(Some(engine::browser::manage(args.first().map(|s|s.as_str()).unwrap_or("status"))?))
    }
    if let Some(first)=raw.first() {
        *op=first.clone();
        if let Some(value)=installation::run(&raw)?{
            *pretty=raw.iter().any(|s|s=="--pretty");
            return Ok(Some(value))
        }
        op.clear();
    }
    if raw.first().is_some_and(|x|x=="__network"){
        ensure!(raw.len()==1,"invalid network worker");
        engine::network::serve()?;return Ok(None)
    }
    if raw.first().is_some_and(|x|x=="relay"){
        engine::network::run_relay_cli(&raw[1..])?;return Ok(None)
    }
    if raw.first().is_some_and(|x|x=="__worker"){
        ensure!(raw.len()==6,"invalid build worker");
        jobs::worker(Path::new(&raw[1]),&raw[2],&raw[3],&raw[4],&raw[5])?;return Ok(None)
    }
    let mut client=Client{service:Service::local(),socket:env::var_os("ENGINE_SOCKET").map(PathBuf::from)};
    let mut data=json!({});let mut domains=vec![];let mut output=true;
    let mut args=raw.into_iter().peekable();
    while let Some(arg)=args.next(){
        match arg.as_str(){
            "-h"|"--help"|"help"=>{print!("{HELP}");return Ok(None)}
            "--version"|"-V" if !engine::packages::operation(op)=>return Ok(Some(json!({"engine":env!("CARGO_PKG_VERSION"),"api":world::ENGINE_API,"schema":&*registry::DIGEST}))),
            "--json"=>continue,"--pretty"=>{*pretty=true;continue}
            "--no-output-schema"=>{output=false;continue},
            "--direct"=>{domains.push("*".to_string());continue}
            _=>{}
        }
        if let Some(flag)=arg.strip_prefix("--"){
            let (k,fixed)=flag.split_once('=').map_or((flag,None),|(a,b)|(a,Some(b)));
            let key=camel(k);
            let key=if matches!(op.as_str(),"export"|"export.web"|"verify")&&key=="profile"{
                "deliveryProfile".to_owned()
            }else{key};
            let is_bool=(op=="export"&&matches!(key.as_str(),"compressedOnly"|"app"))||(op=="verify"&&key=="hosted")||registry::get(op).is_ok_and(|c|c.input()["properties"][&key]["type"]=="boolean");
            let text=if let Some(v)=fixed{v.to_string()}
                else if op=="verify"&&key=="hosted"&&args.peek().is_none_or(|n|!matches!(n.as_str(),"true"|"false")){"true".into()}
                else if is_bool&&args.peek().is_none_or(|n|n.starts_with("--")){"true".into()}
                else{args.next().with_context(||format!("missing value for --{k}"))?};
            match key.as_str(){
                "root"=>client.service.scope=Some(fs::canonicalize(text)?),
                "actor"=>client.service.actor=error::id(&text)?.to_string(),
                "socket"=>client.socket=Some(text.into()),
                "tools"=>domains.extend(text.split(',').map(String::from)),
                "grants"=>{
                    let grants=text.split(',').collect::<Vec<_>>();
                    ensure!(grants.contains(&"read")&&grants.iter().all(|s|GRANTS.contains(s)),"unknown grant or missing read grant");
                    client.service.allowed=grants.iter().map(|x|x.to_string()).collect()
                }
                "args"=>merge(&mut data,serde_json::from_str(&read_file(&text)?)?)?,
                _=>merge(&mut data,json!({(&key):typed(op,&key,&text)?}))?
            }
        }else if op.is_empty(){*op=arg}
        else if op=="fork"{*op=format!("fork.{arg}")}
        else if op=="plugin"{*op=if matches!(arg.as_str(),"run"|"budget"|"bind"|"subjects"|"tools"|"cook"|"apply"|"bake"|"documents"){format!("plugin.{arg}")}else{format!("plugin.package.{arg}")}}
        else if op=="registry"{*op=format!("registry.{arg}")}
        else if op=="registry.add" && data.get("id").is_some()&&!arg.starts_with('{')&&arg!="-"{
            merge(&mut data,json!({"source":arg}))?
        }
        else{merge(&mut data,positional(op,&arg)?)?}
    }
    if op.is_empty(){print!("{HELP}");return Ok(None)}
    if engine::packages::operation(op){engine::packages::cli_paths(&mut data)?;}
    if client.socket.is_some()&&op!="daemon"{
        ensure!(client.service.scope.is_none()&&client.service.allowed.len()==GRANTS.len(),"configure scope and grants on the daemon")
    }
    match op.as_str(){
        name if name.starts_with("fork.")=>{
            ensure!(client.socket.is_none()&&client.service.scope.is_none()&&client.service.allowed.len()==GRANTS.len()
                    &&data.get("session").is_none(),"fork operations require an unrestricted, direct local CLI");
            Ok(Some(fork::execute(name,&data)?))
        }
        "daemon"=>{transport::listen(client)?;Ok(None)}
        "mcp"=>{Bridge::new(client,domains,output,data.opt("session")).run()?;Ok(None)}
        "serve"|"verify"=>{
            let dir=Path::new(data.opt("path").unwrap_or_else(||if Path::new("dist/web").is_dir(){"dist/web"}else{"target/play"})).canonicalize()?;
            ensure!(client.service.scope.as_ref().is_none_or(|r|dir.starts_with(r)),"game outside service root");
            if op=="verify"{
                if data.flag("hosted"){
                    let options=pack::ExportOptions::from_args(&data)?;
                    let mut result=pack::verify_hosted(&dir,options)?;
                    if let Some(profile)=data.get("deliveryProfile"){result["deliveryProfile"]=profile.clone();}
                    return Ok(Some(result))
                }
                ensure!(data.get("deliveryProfile").is_none()&&data.get("maxFileBytes").is_none(),
                    "use verify --hosted when checking file size constraints");
                return Ok(Some(engine::collection::verify(&dir)?))
            }
            pack::serve(&dir,data.int("port",4178)?.try_into()?)?;Ok(None)
        }
        "fab.accept"=>{
            ensure!(client.socket.is_none(),"record agreement with the local CLI");
            let (db,s)=client.service.connect(data.text("session")?)?;
            s.require("acquire")?;
            eprintln!("Project {}\n{}",db.root.display(),engine::fab::ACCEPT);
            let answer=if let Some(s)=data.opt("answer"){s.to_string()}else{let mut line=String::new();io::stdin().read_line(&mut line)?;line};
            ensure!(matches!(answer.trim().to_lowercase().as_str(),"yes"|"i agree")||answer.trim()==engine::fab::ACCEPT,"acceptance was not recorded");
            Ok(Some(engine::fab::consent(&db.root,&s.actor,engine::fab::ACCEPT)?))
        }
        "cook"|"export"|"dev.route"=>{
            ensure!(client.socket.is_none()&&data.get("session").is_none(),"use build.create, export.web or route.play for a session");
            ensure!(client.service.allowed.iter().any(|g|g=="execute"),"running a local project needs execute");
            let root=Path::new(data.opt("project").unwrap_or(".")).canonicalize()?;
            ensure!(client.service.scope.as_ref().is_none_or(|r|root.starts_with(r)),"project outside service root");
            ensure!(root.join("game.json").is_file(),"choose a project directory containing game.json");
            let p=project::read(&root)?;
            if op=="dev.route"{
                let name=match data.opt("route"){
                    Some(id)=>id,
                    None if p.routes.len()==1=>p.routes.keys().next().unwrap().as_str(),
                    None=>bail!("choose --route from {:?}",p.routes.keys().collect::<Vec<_>>())
                };
                return Ok(Some(project::play(&p,&project::compile(&p)?,p.routes.get(name).context("unknown route")?)?))
            }
            let output=data.opt("output").unwrap_or(if op=="cook"{"dist/core"}else{"dist/web"});
            let folder=project::local(&root,output)?;
            let target=data.opt("target").unwrap_or("web");
            ensure!(op=="export"&&matches!(target,"web"|"webgpu"|"native")||target=="web","target must be web or native");
            let mut result=if op=="cook"{
                project::cook_for(&p,&root,&folder)?
            }else if target=="native"{
                // The same sealed build as the web export, staged beside the
                // destination and packed with the desktop player.
                let player=pack::native_player()?;
                ensure!(!folder.exists(),"destination exists. Choose an unused directory");
                let staged=project::local(&root,&format!("{}.web",output.trim_end_matches('/')))?;
                ensure!(!staged.exists(),"{} is in the way. Remove it or choose another output",staged.display());
                let web=pack::export_for_with_options(&p,&root,&staged,pack::ExportOptions::default())?;
                fs::create_dir_all(&folder)?;
                let options=pack::NativeOptions{
                    icon:data.opt("icon").map(|icon|fs::read(project::local(&root,icon)?).with_context(||format!("cannot read the icon {icon}"))).transpose()?,
                    app:data["app"]==true||data["app"]=="true",
                };
                let made=pack::export_native(&staged,&folder,&player,&options);
                fs::remove_dir_all(&staged)?;
                let mut out=made.inspect_err(|_|{let _=fs::remove_dir_all(&folder);})?;
                out["executable"]=json!(folder.join(out.text("executable")?));
                if let Some(app)=out.opt("app").map(|a|folder.join(a)){out["app"]=json!(app)}
                out["build"]=web["build"].clone();
                out
            }else{
                let options=pack::ExportOptions::from_args(&data)?;
                pack::export_for_with_options(&p,&root,&folder,options)?
            };
            if op=="export"&&let Some(profile)=data.get("deliveryProfile"){result["deliveryProfile"]=profile.clone();}
            result["path"]=json!(folder);
            Ok(Some(result))
        }
        _=>Ok(Some(client.call(op,data)?))
    }
}
fn main(){
    jobs::enable_cli_workers();
    let mut op=String::new();let mut pretty=false;
    let result=execute(env::args().skip(1).collect(),&mut op,&mut pretty);
    let failed=result.is_err();
    let data=match result{Ok(None)=>return,Ok(Some(v))=>v,Err(e)=>error::message(&op,&e)};
    let mut out=io::stdout().lock();
    let _=if pretty{serde_json::to_writer_pretty(&mut out,&data)}else{serde_json::to_writer(&mut out,&data)};
    let _=writeln!(&mut out);drop(out);
    if failed{std::process::exit(1)}
}
