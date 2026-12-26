//! The command line and MCP host. A program names its plugins and calls [`launch`]:
//! `src/bin/engine.rs` with all of the engine's own, and the one that
//! `pe build --custom --target pe` writes with a game's.
use anyhow::{Result,Context,ensure,bail};
use engine::{desktop,error::{self,Args},jobs,mcp::Bridge,pack,project,registry::{self,read_file},service::{Service,GRANTS},transport::{self,Client}};
use serde_json::{Value,json};
use std::{fs,io::{self,Write},path::{Path,PathBuf},env};

mod custom_build;
mod fork;
mod installation;

const HELP:&str=r#"PsychoEngine · agent-first game engine for Rust, WebGPU and Psychoscript

  pe guide psychoengine                Learn the agent workflow and preview API
  pe guide [topic]                    Start with a short workflow
  pe guide model --text               Print the text of a guide instead of JSON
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
  pe daemon --socket \\.\pipe\NAME      On Windows, a named pipe for this user
  pe dev.route [project] --route ID   Run a route from disk
  pe cook [project] --output dist/core
  pe export [project] --output dist/web [--compressed-only] [--max-file-bytes N]
    [--profile portable|static-10mib|static-25mib] [--debug-draw]
    --target native writes a desktop game [--icon PNG] [--app]
  pe zip [folder] [--output FILE.zip]   Put an exported desktop game into one zip and check it
  pe verify [folder]                 Verify a web player or collection
  pe verify --hosted [folder] [--profile PROFILE] [--max-file-bytes N]
  pe serve [folder] [--port 4178]     Serve a verified player or collection locally
  pe play [project] [--edit]          Launch a live WebGPU game (--edit enables F1 live-edit studio)
  pe relay [--bind 0.0.0.0:7777]      Forward multiplayer rooms for hosts behind NAT
  pe host --project DIR [--help]      Run one multiplayer room as a dedicated server
  pe mesh <coordinator|shard|proxy>   Run a Layer 2 multi-server world mesh node
  pe proxy --bind ADDR --coordinator  Run a Layer 2 edge replication WebSocket proxy
  pe fab.accept --session ID          Record a human's Fab decision locally
  pe fork <init|status|build|verify|compare|pin|rollback|run> --path DIR
  pe build --custom [project] --target <web|desktop|pe> --output DIR [--plugins IDS] [--add-plugin CRATE=PATH] [--compile] [--release] [--speed]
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

/// What a custom build links.
fn linked(package:&str)->Value{
    json!({"target":"pe","package":package,"engine":engine::VERSION,"api":world::ENGINE_API,"schema":&*registry::DIGEST,
        "simPlugins":world::plugin::global_sim_registry().ids(),"authorPlugins":engine::plugin::global_author_registry().ids()})
}

/// The commands that belong to a plugin crate rather than to the engine. A custom build
/// without that crate says so.
#[cfg(feature="network")]
fn network(command:&str,args:&[String])->Result<()>{
    match command{
        "relay"=>pe_network::run_relay_cli(args),
        "host"=>pe_network::run_host_cli(args),
        "mesh"=>pe_network::run_mesh_cli(args),
        "proxy"=>pe_network::run_proxy_cli(args),
        _=>{ensure!(args.is_empty(),"invalid network worker");pe_network::serve()}
    }
}
#[cfg(not(feature="network"))]
fn network(command:&str,_:&[String])->Result<()>{
    bail!("this program was built without the network plugin, which pe {command} needs. Add it with --plugins")
}
#[cfg(feature="importers")]
fn accept_fab(client:&Client,data:&Value)->Result<Value>{
    let (db,s)=client.service.connect(data.text("session")?)?;
    s.require("acquire")?;
    eprintln!("Project {}\n{}",db.root.display(),pe_importers::fab::ACCEPT);
    let answer=if let Some(s)=data.opt("answer"){s.to_string()}else{let mut line=String::new();io::stdin().read_line(&mut line)?;line};
    ensure!(matches!(answer.trim().to_lowercase().as_str(),"yes"|"i agree")||answer.trim()==pe_importers::fab::ACCEPT,"acceptance was not recorded");
    pe_importers::fab::consent(&db.root,&s.actor,pe_importers::fab::ACCEPT)
}
#[cfg(not(feature="importers"))]
fn accept_fab(_:&Client,_:&Value)->Result<Value>{
    bail!("this program was built without the importers plugin, which fab.accept needs. Add it with --plugins")
}

fn execute(mut raw:Vec<String>,op:&mut String,pretty:&mut bool,package:Option<&str>)->Result<Option<Value>>{
    if let Some(name)=package&&raw.first().is_some_and(|x|x=="--plugins"||x=="plugins"){
        *op="plugins".into();
        *pretty=raw.iter().any(|s|s=="--pretty");
        return Ok(Some(linked(name)))
    }
    if raw.as_slice()==["__audio"]{
        engine::audio::isolated::serve()?;return Ok(None)
    }
    #[cfg(any(unix,windows))]
    if let [name,at]=raw.as_slice()&&name=="__resident"{
        transport::resident::serve(at.into())?;return Ok(None)
    }
    #[cfg(any(unix,windows))]
    if raw.as_slice()==["__stay"]{
        // Calls that go to a daemon stay with it.
        let own=env::var_os("ENGINE_SOCKET").is_none();
        return Ok(Some(own.then(||transport::resident::offer(&Service::local())).flatten().unwrap_or(Value::Null)))
    }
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
        return Ok(Some(json!({"schema":&*registry::DIGEST,"engine":engine::VERSION,
            "commands":registry::all_commands().iter().map(registry::Command::describe).collect::<Vec<_>>(),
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
    if let Some(command)=raw.first().filter(|x|matches!(x.as_str(),"__network"|"relay"|"host"|"mesh"|"proxy")).cloned(){
        if command!="__network"{*op=command.clone();}
        network(&command,&raw[1..])?;return Ok(None)
    }
    if raw.first().is_some_and(|x|x=="__worker"){
        ensure!(raw.len()==6,"invalid build worker");
        jobs::worker(Path::new(&raw[1]),&raw[2],&raw[3],&raw[4],&raw[5])?;return Ok(None)
    }
    if custom_build::is_invocation(&raw){
        *op="build.custom".to_owned();
        return custom_build::execute_cli(&raw,pretty);
    }
    let mut client=Client{service:Service::local(),socket:env::var_os("ENGINE_SOCKET").map(PathBuf::from)};
    let parsed=match registry::parse_cli(raw,op,pretty)?{
        registry::CliAction::Help=>{print!("{HELP}");return Ok(None)}
        registry::CliAction::Version=>return Ok(Some(package.map(linked).unwrap_or_else(||json!({"engine":engine::VERSION,"api":world::ENGINE_API,"schema":&*registry::DIGEST})))),
        registry::CliAction::Run(run)=>run,
    };
    if let Some(scope)=parsed.scope{client.service.scope=Some(scope);}
    if let Some(actor)=parsed.actor{client.service.actor=actor;}
    if let Some(socket)=parsed.socket{client.socket=Some(socket);}
    if let Some(allowed)=parsed.allowed{client.service.allowed=allowed;}
    let data=parsed.data;let domains=parsed.domains;let output=parsed.output;
    if op.is_empty(){
        if let Some(name)=package{return Ok(Some(linked(name)))}
        print!("{HELP}");return Ok(None)
    }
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
            let dir=project::canonical(data.opt("path").unwrap_or_else(||if Path::new("dist/web").is_dir(){"dist/web"}else{"target/play"}))?;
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
        "zip"=>{
            ensure!(client.socket.is_none()&&data.get("session").is_none(),"use export.zip for a session");
            ensure!(client.service.allowed.iter().any(|g|g=="execute"),"writing a zip needs execute");
            let folder=project::canonical(data.opt("path").unwrap_or("dist/native")).context("choose the folder of an exported desktop game")?;
            let mut output=data.opt("output").map(std::path::absolute).transpose()?;
            if let Some(root)=&client.service.scope{
                // The zip lies beside the folder unless it is told where to go.
                ensure!(folder.starts_with(root)&&folder!=*root,"folder outside service root");
                if let Some(to)=&mut output{
                    let inside=to.strip_prefix(root).ok().and_then(Path::to_str).context("output outside service root")?;
                    *to=project::local(root,inside)?;
                }
            }
            Ok(Some(desktop::archive::write(&folder,output.as_deref())?))
        }
        "fab.accept"=>{
            ensure!(client.socket.is_none(),"record agreement with the local CLI");
            Ok(Some(accept_fab(&client,&data)?))
        }
        "play"=>{
            ensure!(client.socket.is_none(),"use runtime.open over a daemon socket");
            ensure!(client.service.allowed.iter().any(|g|g=="execute"),"playing a project needs execute");
            let root=project::canonical(data.opt("project").unwrap_or("."))?;
            ensure!(client.service.scope.as_ref().is_none_or(|r|root.starts_with(r)),"project outside service root");
            ensure!(root.join("game.json").is_file(),"choose a project directory containing game.json");
            let editable=data.flag("edit");
            let visible=!data.flag("headless");
            let key_base=format!("play-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis());
            let sess=client.call("session.open",json!({"project":root,"branch":"main","requestKey":format!("{key_base}-sess")}))?;
            let sid=sess.text("session")?.to_string();
            let rev=sess.text("revision")?.to_string();
            let build_job=client.call("build.create",json!({"session":sid,"revision":rev,"requestKey":format!("{key_base}-build")}))?;
            const PLAY_BUILD_TIMEOUT_MS:u64=3_600_000;
            let build_id=if let Some(b)=build_job.opt("build"){
                b.to_string()
            }else{
                let job=build_job.text("id")?.to_string();
                let deadline=std::time::Instant::now()+std::time::Duration::from_millis(PLAY_BUILD_TIMEOUT_MS);
                let waited=loop{
                    let remaining=deadline.saturating_duration_since(std::time::Instant::now()).as_millis() as u64;
                    let slice=remaining.clamp(1,PLAY_BUILD_TIMEOUT_MS);
                    let status=client.call("job.wait",json!({"session":sid,"job":job,"timeoutMs":slice}))?;
                    match status.opt("state"){
                        Some("queued"|"running"|"interrupted") if std::time::Instant::now()<deadline=>continue,
                        _=>break status,
                    }
                };
                if waited.opt("state")==Some("failed"){
                    bail!("build failed: {}",waited["error"]);
                }
                ensure!(waited.opt("state")==Some("succeeded"),"build job {} did not finish within {} ms (state: {})",job,PLAY_BUILD_TIMEOUT_MS,waited.opt("state").unwrap_or("unknown"));
                waited["result"].text("build")?.to_string()
            };
            let mut open_args=json!({
                "session":sid,
                "build":build_id,
                "visible":visible,
                "controls":true,
                "editable":editable,
                "requestKey":format!("{key_base}-open")
            });
            if let Some(w)=data.get("width"){open_args["width"]=w.clone();}
            if let Some(h)=data.get("height"){open_args["height"]=h.clone();}
            if let Some(p)=data.get("profile"){open_args["profile"]=p.clone();}
            let opened=client.call("runtime.open",open_args)?;
            let instance=opened.text("instance")?.to_string();
            let attached=client.call("runtime.attach",json!({
                "session":sid,
                "instance":instance,
                "access":"control",
                "requestKey":format!("{key_base}-attach")
            }))?;
            Ok(Some(json!({
                "project":root,
                "session":sid,
                "revision":rev,
                "build":build_id,
                "instance":instance,
                "attachment":attached["attachment"],
                "visible":visible,
                "editable":editable,
                "status":attached["status"]
            })))
        }
        "cook"|"export"|"dev.route"=>{
            ensure!(client.socket.is_none()&&data.get("session").is_none(),"use build.create, export.web or route.play for a session");
            ensure!(client.service.allowed.iter().any(|g|g=="execute"),"running a local project needs execute");
            let root=project::canonical(data.opt("project").unwrap_or("."))?;
            ensure!(client.service.scope.as_ref().is_none_or(|r|root.starts_with(r)),"project outside service root");
            ensure!(root.join("game.json").is_file(),"choose a project directory containing game.json");
            let p=project::read(&root)?;
            if op=="dev.route"{
                let name=match data.opt("route"){
                    Some(id)=>id,
                    None if p.routes.len()==1=>p.routes.keys().next().unwrap().as_str(),
                    None=>bail!("choose --route from {:?}",p.routes.keys().collect::<Vec<_>>())
                };
                return Ok(Some(project::check_and_play(&p,p.routes.get(name).context("unknown route")?)?))
            }
            let output=data.opt("output").unwrap_or(if op=="cook"{"dist/core"}else{"dist/web"});
            let folder=project::local(&root,output)?;
            let target=data.opt("target").unwrap_or("web");
            let web=matches!(target,"web"|"webgpu");
            ensure!(op=="export"||target=="web","target must be web");
            let mut result=if op=="cook"{
                project::cook_for(&p,&root,&folder)?
            }else if !web{
                let options=pack::NativeOptions{
                    root:root.clone(),
                    icon:data.opt("icon").map(str::to_string),
                    app:data["app"]==true||data["app"]=="true",
                };
                // Before the build, which can take minutes.
                options.picture(p.game.release.as_ref())?;
                // The same sealed build as the web export, staged beside the
                // destination and packed with the desktop player.
                let player=desktop::find(desktop::Target::parse(Some(target))?)?;
                ensure!(!folder.exists(),"destination exists. Choose an unused directory");
                let staged=project::local(&root,&format!("{}.web",output.trim_end_matches('/')))?;
                ensure!(!staged.exists(),"{} is in the way. Remove it or choose another output",staged.display());
                let web=pack::export_for_with_options(&p,&root,&staged,pack::ExportOptions::default())?;
                fs::create_dir_all(&folder)?;
                let made=pack::export_native(&staged,&folder,&player,&options);
                fs::remove_dir_all(&staged)?;
                let mut out=made.inspect_err(|_|{let _=fs::remove_dir_all(&folder);})?;
                out["executable"]=json!(folder.join(out.text("executable")?));
                if let Some(app)=out.opt("app").map(|a|folder.join(a)){out["app"]=json!(app)}
                out["build"]=web["build"].clone();
                let warnings:Vec<_>=[&web,&out].into_iter().filter_map(|v|v["warnings"].as_array()).flatten().cloned().collect();
                if !warnings.is_empty(){out["warnings"]=json!(warnings);}
                desktop::check_place(&mut out);
                out
            }else{
                let options=pack::ExportOptions::from_args(&data)?;
                let mut result=pack::export_for_with_options(&p,&root,&folder,options)?;
                if pack::debug_draw_requested(&data)?{
                    pack::mark_debug_draw(&folder,options.max_file_bytes)?;
                    result["debugDraw"]=json!(true);
                }
                result
            };
            if op=="export"&&let Some(profile)=data.get("deliveryProfile"){result["deliveryProfile"]=profile.clone();}
            result["path"]=json!(folder);
            Ok(Some(result))
        }
        "guide" if parsed.text=>{
            let guide=client.call(op,data)?;
            // A command's description has no text of its own.
            let Some(text)=guide["guide"].as_str()else{return Ok(Some(guide))};
            let _=writeln!(io::stdout(),"{text}");Ok(None)
        }
        #[cfg(any(unix,windows))]
        _=>Ok(Some(transport::resident::call(&client,op,data)?)),
        #[cfg(not(any(unix,windows)))]
        _=>Ok(Some(client.call(op,data)?))
    }
}
/// Windows gives a child every inheritable handle, even when its own output is
/// discarded. A build worker or preview would then hold this command's output
/// open, and a caller that reads to the end would wait for it.
#[cfg(windows)]
fn keep_output_from_workers(){
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT,SetHandleInformation};
    for handle in [io::stdin().as_raw_handle(),io::stdout().as_raw_handle(),io::stderr().as_raw_handle()]{
        // A missing or console handle has nothing to keep open.
        unsafe{SetHandleInformation(handle,HANDLE_FLAG_INHERIT,0)};
    }
}

/// Register all compiled-in Tier 1 plugins (`SimPlugin`, `AuthorPlugin`, etc.)
/// once at CLI startup before command discovery or dispatch.
#[cfg(feature = "stock")]
pub fn register_plugins() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
    pe_network::register_all();
    pe_cinema::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_pcg::register_all();
    pe_ui::register_all();
    pe_importers::register_all();
    pe_modeler::register_all();
    pe_fluid_studio::register_all();
    pe_light_baker::register_all();
    pe_terrain::register_all();
}

/// Runs one command of the command line, with the plugins that `register` adds. A custom
/// build gives the name of its package, and answers `--plugins`, `--version` and a call
/// without a command with what it links.
pub fn launch(register:fn(),package:Option<&str>){
    engine::checkpoint::pin();
    register();
    #[cfg(windows)]
    keep_output_from_workers();
    jobs::enable_cli_workers();
    let mut op=String::new();let mut pretty=false;
    let result=execute(env::args().skip(1).collect(),&mut op,&mut pretty,package);
    let failed=result.is_err();
    let data=match result{Ok(None)=>return,Ok(Some(v))=>v,Err(e)=>error::message(&op,&e)};
    let mut out=io::stdout().lock();
    let _=if pretty{serde_json::to_writer_pretty(&mut out,&data)}else{serde_json::to_writer(&mut out,&data)};
    let _=writeln!(&mut out);drop(out);
    if failed{std::process::exit(1)}
}
