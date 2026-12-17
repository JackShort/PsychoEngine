fn main()->anyhow::Result<()>{
 let base=std::path::Path::new("examples/four-banners");
 for file in std::env::args().skip(1){
    let meta:serde_json::Value=engine::project::json_file(file)?;
    let (_,archive)=engine::surfaces::local_source(base,meta["digest"].as_str().unwrap())?;
    for (name,data) in engine::surfaces::archive(&archive)?{
        if name.to_lowercase().ends_with(".fbx"){let v=engine::fbx::inspect(&data)?;println!("{v}")}
    }
 }
 Ok(())
}
