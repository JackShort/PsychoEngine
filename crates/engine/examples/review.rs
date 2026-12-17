use engine::fab;
fn main()->anyhow::Result<()>{
   let root=std::path::Path::new("examples/four-banners").canonicalize()?;
   let mut args=std::env::args().skip(1);
   let op=args.next().unwrap();let actor="local";
   let result=match op.as_str(){
      "consent"=>fab::consent(&root,actor,&args.next().unwrap())?,
      "fab.inspect"|"fab.search"=>fab::catalog(&op,&serde_json::from_str(&args.next().unwrap())?)?,
      "files"|"acquire"=>fab::acquire(&root,actor,&serde_json::from_str(&args.next().unwrap())?,op=="acquire")?,
      _=>anyhow::bail!("choose a command")
   };
   println!("{result}");Ok(())
}
