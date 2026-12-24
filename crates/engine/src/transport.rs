//! A versioned request envelope shared by local CLI, stdio MCP and the optional local daemon.
//! `protocol` frames one request and one response over any byte stream. The
//! `unix` socket and Windows named `pipe` endpoints only bind, accept and connect.
use crate::{service::Service,error::{self,Args},registry};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use std::{io,path::PathBuf,sync::atomic::{AtomicU64,Ordering}};
pub mod protocol;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as endpoint;
#[cfg(unix)]
pub mod resident;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
use pipe as endpoint;
pub use protocol::frame;
#[cfg(unix)]
thread_local!{
    /// Who waits for the answer of this thread, in the process that stays.
    static CALLER:std::cell::RefCell<Option<std::os::unix::net::UnixStream>> =const{std::cell::RefCell::new(None)};
}
/// A command that is stopped leaves nothing behind. One that runs in the process that stays
/// has to look whether its caller still waits.
pub fn caller_waits()->Result<()>{
    #[cfg(unix)]
    CALLER.with_borrow(|caller|{
        use io::Read;
        let Some(mut stream)=caller.as_ref()else{return Ok(())};
        // It sends nothing after its request, so there is an end to read or nothing yet.
        stream.set_nonblocking(true)?;
        let gone=matches!(stream.read(&mut [0]),Ok(0));
        stream.set_nonblocking(false)?;
        ensure!(!gone,"the caller stopped waiting");
        Ok(())
    })?;
    Ok(())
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
#[cfg(any(unix,windows))]
fn remote(path:&std::path::Path,request:&Value)->Result<Value>{endpoint::connect(path,request)}
/// Serve the registry to other processes of the same OS user: a Unix socket
/// path on Unix, `\\.\pipe\NAME` on Windows. Both speak `protocol`.
#[cfg(any(unix,windows))]
pub fn listen(client:Client)->Result<()>{
    let path=client.socket.context(endpoint::USAGE)?;
    endpoint::listen(client.service,&path)
}
#[cfg(not(any(unix,windows)))]
fn remote(_path:&std::path::Path,_request:&Value)->Result<Value>{anyhow::bail!("local daemon transport unavailable, use the local service")}
#[cfg(not(any(unix,windows)))]
pub fn listen(_client:Client)->Result<()>{anyhow::bail!("local daemon transport unavailable, use MCP stdio")}
pub fn line_io(mut reply:impl FnMut(Result<Value>)->Option<Value>)->Result<()>{
    use io::Write;
    let mut input=io::stdin().lock();let mut out=io::stdout().lock();
    loop{
        let data=match frame(&mut input){Ok(None)=>break,Ok(Some(v))=>Ok(v),Err(e)=>Err(e)};
        if let Some(value)=reply(data){writeln!(out,"{value}")?;out.flush()?;}
    }
    Ok(())
}
