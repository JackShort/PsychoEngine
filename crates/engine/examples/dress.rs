//! Apply a reviewed local list of surface imports to the example through its journal.
use engine::{project,store::Db,surfaces,error::Args};
use anyhow::Result;
use serde_json::{json,Value};
fn main()->Result<()>{
    let file=std::env::args().nth(1).expect("pass a list of imports");
    let plan:Vec<Value>=project::json_file(file)?;
    let root=std::path::Path::new("examples/four-banners").canonicalize()?;
    let db=Db::open(&root,"local")?;
    let opened=db.new_session("local",&json!({"key":"four-banners/local-curation","branch":"main"}),&["read","stage","commit","execute","acquire"].map(String::from))?;
    let session=db.session("local",opened.text("session")?)?;
    let args=json!({"base":session.head,"imports":plan,"message":"Dress the valley with reviewed, free Fab materials","requestKey":world::fingerprint(&(&session.head,&plan))});
    let result=db.edit(&session,"catalog.surfaces",&args,|p|{
        let mut added=vec![];
        for a in &plan{
            if let Some(asset)=p.assets.get(a.text("id")?){
                if asset.settings["provenance"]["digest"]==a["digest"]&&asset.settings["slot"]==a["slot"]&&asset.settings["settings"]==a["settings"]{continue}
            }
            let t=surfaces::import(&root,p,a)?;
            eprintln!("{} -> {} B, triangles {:?}",t["id"],t["asset"]["bytes"],t["skeleton"]["indices"].as_array().map(|v| v.iter().map(|n|n.as_u64().unwrap()/3).collect::<Vec<_>>()));added.push(t["id"].clone());
        }
        Ok(json!({"added":added}))
    })?;
    let head=result.text("revision")?;
    let files=db.sync(&session,&json!({"key":format!("checkout/{head}"),"base":head}))?;
    println!("{files}");Ok(())
}
