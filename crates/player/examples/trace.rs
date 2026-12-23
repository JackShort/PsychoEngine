//! Print the authoritative state at each tick of an input ledger for native/Wasm comparisons.
//! It lives here to run with the plugins of the browser player.
use std::{env,fs,io::{self,BufWriter,Write},path::PathBuf};
use world::{Run,Project,Recording};

fn main() -> Result<(),Box<dyn std::error::Error>> {
    player::register_plugins();
    let mut args=env::args().skip(1);
    let root=PathBuf::from(args.next().ok_or("expected app directory")?);
    let path=args.next().ok_or("expected replay or evidence")?;
    let project:Project=serde_json::from_slice(&fs::read(root.join("world.json"))?)?;
    let code=fs::read(root.join("orders.psbc"))?;
    let source:serde_json::Value=serde_json::from_slice(&fs::read(path)?)?;
    let request:Recording=serde_json::from_value(source.get("recording").unwrap_or(&source).clone())?;
    let mut game=Run::new(&project,&code,request.seed,request.seat)?;
    for cmd in request.inputs {game.enqueue(cmd)?;}
    let mut out=BufWriter::new(io::stdout());
    loop {
        serde_json::to_writer(&mut out,&game.state)?;
        writeln!(out)?;
        if game.state.tick>=request.ticks||game.state.result.is_some(){break}
        game.step()?;
    }
    Ok(())
}
