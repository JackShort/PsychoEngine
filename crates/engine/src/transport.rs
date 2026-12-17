//! A versioned request envelope shared by local CLI, stdio MCP and the optional Unix socket.
use crate::{service::Service,error::{self,Args},registry};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use std::{io::{self,BufRead,Read},path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
const LIMIT:u64=2*1024*1024;
pub fn frame(input:&mut impl BufRead)->Result<Option<Value>>{
    let mut bytes=vec![];
    if input.take(LIMIT+1).read_until(b'\n',&mut bytes)?==0{return Ok(None)}
    if bytes.len() as u64>LIMIT{
        if !bytes.ends_with(b"\n"){input.skip_until(b'\n')?;}
        anyhow::bail!("request exceeds 2 MiB")
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}
pub fn handle(service:&Service,request:&Value)->Value{
    let mut out=json!({"api":world::ENGINE_API,"id":request["id"],"actor":service.actor,"schema":&*registry::DIGEST});
    let response=(||->Result<Value>{
        ensure!(request["api"]==world::ENGINE_API,"incompatible API version");
        ensure!(request["id"].is_string()||request["id"].is_number(),"missing correlation ID");
        ensure!(request["actor"]==service.actor,"local service actor mismatch");
        if request.get("schema").is_some() && request["schema"]!=*registry::DIGEST{
            return error::fault("schema_changed","Refresh describe and sdk.types",json!({"schema":&*registry::DIGEST}))
        }
        let op=request.text("op")?;
        service.call(op,request["args"].clone())
    })();
    match response{
        Ok(v)=>out["result"]=v,
        Err(e)=>out["error"]=error::message(request.opt("op").unwrap_or(""),&e)
    }
    out
}
pub struct Client{
    pub service:Service,
    pub socket:Option<PathBuf>,
}
impl Client{
    pub fn call(&self,op:&str,args:Value)->Result<Value>{
        static COUNTER:AtomicU64=AtomicU64::new(1);
        let id=format!("{}-{}",std::process::id(),COUNTER.fetch_add(1,Ordering::Relaxed));
        let req=json!({"api":world::ENGINE_API,"id":id,"actor":self.service.actor,"schema":&*registry::DIGEST,"op":op,"args":args});
        let out=if let Some(path)=&self.socket{
            remote(path,&req)?
        }else{handle(&self.service,&req)};
        ensure!(out["id"]==id&&out["actor"]==self.service.actor&&out["api"]==world::ENGINE_API,"mismatched response envelope");
        if let Some(e)=out.get("error"){return Err(error::Fault(e.clone()).into())}
        Ok(out.get("result").context("missing response")?.clone())
    }
}
#[cfg(unix)]
fn remote(path:&std::path::Path,request:&Value)->Result<Value>{
    use std::{os::unix::net::UnixStream,io::{Write,BufReader},time::Duration};
    let mut stream=UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(720)))?;
    writeln!(stream,"{request}")?;
    let mut input=BufReader::new(stream);
    let mut line=vec![];
    input.by_ref().take(8*1024*1024).read_until(b'\n',&mut line)?;
    Ok(serde_json::from_slice(&line)?)
}
#[cfg(unix)]
pub fn listen(client:Client)->Result<()>{
    use std::{fs,io::{Write,BufReader},os::unix::{fs::PermissionsExt,net::UnixListener},time::Duration,sync::{Arc,atomic::AtomicUsize}};
    let path=client.socket.context("use daemon --socket /absolute/path.sock")?;
    ensure!(path.is_absolute(),"socket path must be absolute");
    let listener=UnixListener::bind(&path).with_context(||format!("could not bind {}. Choose a fresh socket",path.display()))?;
    fs::set_permissions(&path,fs::Permissions::from_mode(0o600))?;
    eprintln!("Listening on {}",path.display());
    let count=Arc::new(AtomicUsize::new(0));
    for socket in listener.incoming(){
        let Ok(mut socket)=socket else{continue};
        if count.load(Ordering::Acquire)>=16{continue}
        let active=count.clone();active.fetch_add(1,Ordering::Relaxed);
        let service=client.service.clone();
        std::thread::spawn(move||{
            let _=socket.set_read_timeout(Some(Duration::from_secs(30)));
            let _=socket.set_write_timeout(Some(Duration::from_secs(30)));
            let data=match frame(&mut BufReader::new(&socket)){
                Ok(Some(request))=>handle(&service,&request),
                _=>json!({"error":"invalid envelope"})
            };
            let _=writeln!(socket,"{data}");
            active.fetch_sub(1,Ordering::Release);
        });
    }
    Ok(())
}
#[cfg(not(unix))]
fn remote(_path:&std::path::Path,_request:&Value)->Result<Value>{anyhow::bail!("Unix socket transport unavailable, use the local service")}
#[cfg(not(unix))]
pub fn listen(_client:Client)->Result<()>{anyhow::bail!("Unix socket transport unavailable, use MCP stdio")}
pub fn line_io(mut reply:impl FnMut(Result<Value>)->Option<Value>)->Result<()>{
    use io::Write;
    let mut input=io::stdin().lock();let mut out=io::stdout().lock();
    loop{
        let data=match frame(&mut input){Ok(None)=>break,Ok(Some(v))=>Ok(v),Err(e)=>Err(e)};
        if let Some(value)=reply(data){writeln!(out,"{value}")?;out.flush()?;}
    }
    Ok(())
}
