//! Private, content-addressed evidence. Reports and screenshots never enter exported games.
use crate::{error::{self,Args,page},image::{Image,measure::{difference,pixels,tone}},jobs,pack,project,runner,store::{self,Db,Session,now}};
use anyhow::{Result,Context,ensure,bail};
use base64::{Engine,engine::general_purpose::STANDARD};
use rusqlite::{params,Connection,OptionalExtension};
use serde_json::{Value,json};
use std::{fs,io::Write,path::{Path,PathBuf},process::Stdio,thread,time::{Instant,Duration}};
const CAP:usize=512*1024*1024;
#[path="diagnostics/mod.rs"]mod diagnostics;
pub(crate) use diagnostics::guide as diagnostic_guide;
pub use diagnostics::layers;

fn file(db:&Db,hash:&str)->Result<PathBuf>{
    ensure!(hash.len()==64&&hash.bytes().all(|c|c.is_ascii_hexdigit()),"bad evidence digest");
    project::local(&db.root,&format!(".engine/evidence/{hash}"))
}
struct Blob{
    id:String,digest:String,kind:String,size:usize,meta:Value
}
impl Blob{
    fn make(db:&Db,kind:&str,data:&[u8],meta:Value)->Result<Self>{
        ensure!(!data.is_empty()&&data.len()<=CAP,"evidence size exceeds budget");
        let digest=world::digest(data);
        let path=file(db,&digest)?;
        if path.exists(){ensure!(world::digest(&fs::read(path)?)==digest,"private artifact is corrupted")}
        else{project::atomic(path,data)?}
        let id=format!("ev_{}",&world::fingerprint(&(&digest,kind,&meta))[..32]);
        Ok(Self{id,digest,kind:kind.into(),size:data.len(),meta})
    }
    fn save(&self,sql:&Connection,rev:&str)->Result<()>{
        sql.execute("insert or ignore into artifacts(id,digest,kind,size,created,revision,metadata) values(?,?,?,?,?,?,?)",
            params![self.id,self.digest,self.kind,self.size,now(),rev,self.meta.to_string()])?;
        Ok(())
    }
}
pub fn retain(db:&Db,rev:&str,kind:&str,data:&[u8],meta:Value)->Result<Value>{
    let blob=Blob::make(db,kind,data,meta)?;
    blob.save(&db.sql,rev)?;
    descriptor(db,&blob.id)
}
pub fn descriptor(db:&Db,id:&str)->Result<Value>{
    let (mut v,raw)=db.sql.query_row("select digest,kind,size,created,revision,pinned,metadata from artifacts where id=?",[id],|r|Ok((
        json!({"id":id,"digest":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"bytes":r.get::<_,usize>(2)?,
            "created":r.get::<_,i64>(3)?,"revision":r.get::<_,String>(4)?,"pinned":r.get::<_,bool>(5)?}),r.get::<_,String>(6)?)))
        .optional()?.context("no such project artifact")?;
    v["metadata"]=serde_json::from_str(&raw)?;
    v["retained"]=json!("local until explicitly removed");
    Ok(v)
}
pub fn bytes(db:&Db,item:&Value)->Result<Vec<u8>>{
    let hash=item.text("digest")?;
    let path=file(db,hash)?;
    ensure!(fs::metadata(&path)?.len()<=CAP as u64,"artifact exceeds size budget");
    let data=fs::read(path)?;
    ensure!(data.len() as u64==item["bytes"]&&world::digest(&data)==hash,"artifact checksum failed");Ok(data)
}
fn read(db:&Db,a:&Value)->Result<Value>{
    let mut item=descriptor(db,a.text("id")?)?;
    let raw=bytes(db,&item)?;
    if item["kind"]=="application/json"&&raw.len()<=512*1024&&a.get("offset").is_none()&&a.get("bytes").is_none(){
        item["encoding"]=json!("json");item["data"]=serde_json::from_slice(&raw)?;
    }else{
        let start=a.int("offset",0)?as usize;
        let count=a.int("bytes",65536)?.clamp(1,262144)as usize;
        ensure!(start<=raw.len(),"offset beyond artifact length");
        let end=(start+count).min(raw.len());
        item["offset"]=json!(start);item["next"]=json!((end<raw.len()).then_some(end));
        item["encoding"]=json!("base64");item["data"]=json!(STANDARD.encode(&raw[start..end]));
    }
    Ok(item)
}
fn list(db:&Db,a:&Value)->Result<Value>{
    let mut stmt=db.sql.prepare("select id from artifacts where (? is null or kind=?) and (? is null or revision=?) order by rowid desc")?;
    let ids=stmt.query_map(params![a.opt("kind"),a.opt("kind"),a.opt("revision"),a.opt("revision")],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let bind=world::fingerprint(&ids);
    let rows=ids.iter().map(|id|descriptor(db,id)).collect::<Result<Vec<_>>>()?;
    page(rows,&bind,a)
}
fn pin(db:&Db,s:&Session,a:&Value)->Result<Value>{
    store::once(&db.sql,&s.actor,"evidence.pin",a,|sql|{
        store::check_active(sql,s)?;let id=a.text("id")?;
        ensure!(sql.execute("update artifacts set pinned=? where id=?",params![a.flag("pinned"),id])?==1,"unknown evidence");
        let result=json!({"id":id,"pinned":a.flag("pinned")});
        store::event(sql,"evidence.pin",&s.actor,&result)?;
        Ok(result)
    })
}
fn report(db:&Db,id:&str)->Result<Value>{
    let item=descriptor(db,id)?;
    ensure!(item["kind"]=="application/json","expected evidence report");
    Ok(serde_json::from_slice(&bytes(db,&item)?)?)
}
fn png(db:&Db,id:&str)->Result<(Image,Value)>{
    let mut item=descriptor(db,id)?;
    if item["kind"]=="application/json"{
        let v:Value=serde_json::from_slice(&bytes(db,&item)?)?;
        item=descriptor(db,v.text("image")?)?;
    }
    ensure!(item["kind"]=="image/png","expected PNG capture");
    Ok((Image::decode(&bytes(db,&item)?)?,item["metadata"].clone()))
}
fn region(a:&Value,img:&Image)->Result<[u32;4]>{
    let r=match a.get("region"){
        Some(v)=>serde_json::from_value(v.clone())?,None=>[0,0,img.w,img.h]
    };
    let [x,y,w,h]=r;
    ensure!(x<img.w&&y<img.h&&w>0&&h>0&&w<=img.w-x&&h<=img.h-y,"region [x,y,width,height] exceeds image");
    Ok(r)
}
/// An artifact, or a PNG in the project by its path.
fn picture(db:&Db,name:&str)->Result<(Image,Value,bool)>{
    if name.starts_with("ev_"){let (image,meta)=png(db,name)?;return Ok((image,meta,false))}
    let (image,meta)=external_png(db,name).with_context(||format!("`{name}` is neither the ID of a capture nor the path of a PNG in the project"))?;
    Ok((image,meta,true))
}
fn measure(db:&Db,a:&Value)->Result<Value>{
    let (image,..)=picture(db,a.text("artifact")?)?;
    let bounds=region(a,&image)?;
    let mut out=tone(&image,bounds).json();
    out["region"]=json!(bounds);out["pixels"]=json!(bounds[2]*bounds[3]);out["space"]=json!("display sRGB 0-255");
    Ok(out)
}
fn compare_sweep(l:&Value,r:&Value,mismatches:&mut Vec<&'static str>)->Value{
    let tile=|v:&Value| v["operation"]=="render.sweep" && v["sample"].is_object();
    if !tile(l) && !tile(r){return Value::Null}
    if !tile(l) || !tile(r){
        mismatches.push("operation");
        return json!({"unavailable":"expected two retained sweep tiles"})
    }
    let mut missing=Vec::new();
    for (left,right,fields) in [
        (&l["capture"],&r["capture"],&["profile","device","browser","jitter","resolution","exposure"][..]),
        (&l["sample"],&r["sample"],&["tick","lens","internal","seed","seat","commandDigest"][..]),
    ]{
        for &k in fields{
            if left[k].is_null() || right[k].is_null(){missing.push(k)}
            if left[k]!=right[k]{mismatches.push(k)}
        }
    }
    if l["quality"]!=r["quality"] && !mismatches.contains(&"profile"){mismatches.push("profile")}
    if !missing.is_empty(){mismatches.push("missingCaptureMetadata")}
    let side=|v:&Value|json!({"build":v["build"],"candidate":v["candidate"],"sha256":v["sample"]["sha256"],
        "label":v["sample"]["label"],"digest":v["sample"]["digest"],"tick":v["sample"]["tick"],"frame":v["sample"]["frame"]});
    json!({"left":side(l),"right":side(r),"missing":missing,"matched":mismatches.is_empty()})
}
fn external_png(db:&Db,rel:&str)->Result<(Image,Value)>{
    let path=project::local(&db.root,rel)?;
    let data=fs::read(&path)?;
    let image=Image::decode(&data)?;
    let meta=json!({"operation":"external.reference","path":rel,"sha256":world::digest(&data)});
    Ok((image,meta))
}
fn analyze_region(left:&Image,right:&Image,bounds:[u32;4])->Value{
    let mut out=difference(left,right,bounds);
    let [x0,y0,w,h]=bounds;
    let luma=|img:&Image,x:u32,y:u32|{
        let p=img.pixels[(x+y*img.w)as usize];
        (f64::from(p[0])*0.2126+f64::from(p[1])*0.7152+f64::from(p[2])*0.0722)/255.
    };
    let (mut dot,mut nl,mut nr)=(0.,0.,0.);
    if w>=2&&h>=2{
        for y in y0..y0+h-1{
            for x in x0..x0+w-1{
                let glx=luma(left,x+1,y)-luma(left,x,y);
                let gly=luma(left,x,y+1)-luma(left,x,y);
                let grx=luma(right,x+1,y)-luma(right,x,y);
                let gry=luma(right,x,y+1)-luma(right,x,y);
                dot+=glx*grx+gly*gry;
                nl+=glx*glx+gly*gly;
                nr+=grx*grx+gry*gry;
            }
        }
    }
    let edge_alignment=if nl>1e-9&&nr>1e-9{dot/(nl*nr).sqrt()}
        else if nl<=1e-9&&nr<=1e-9{1.}else{0.};
    out["edgeAlignment"]=json!(edge_alignment);
    out
}
fn compare(db:&Db,a:&Value)->Result<Value>{
    ensure!(a.opt("right").is_some()!=a.opt("reference").is_some(),"provide either right (artifact ID) or reference (project-relative PNG path)");
    let (l,lm,own)=picture(db,a.text("left")?)?;
    let (r,rm,external)=if let Some(rel)=a.opt("reference"){
        let (img,meta)=external_png(db,rel)?;(img,meta,true)
    }else{
        picture(db,a.text("right")?)?
    };
    let external=external||own;
    ensure!((l.w,l.h)==(r.w,r.h),"The pictures are {}x{} and {}x{}. Both need one size: capture again with the same resolution",l.w,l.h,r.w,r.h);
    let bounds=region(a,&l)?;let n=f64::from(bounds[2]*bounds[3]);
    let threshold=a["threshold"].as_f64().unwrap_or(2.);
    ensure!((0.0..=255.0).contains(&threshold),"threshold must be an sRGB code difference from 0 to 255");
    let mut mae=0.;let mut peak=0u8;let mut changed=0;
    let include_alpha=!external&&(lm["operation"]=="view.diagnose"||rm["operation"]=="view.diagnose");
    let mut alpha_changed=0;let mut alpha_sum=0.;
    for (p,q) in pixels(&l,bounds).zip(pixels(&r,bounds)){
        let mut high=0;
        for c in 0..3{let d=p[c].abs_diff(q[c]);mae+=f64::from(d);high=high.max(d);}
        let alpha=p[3].abs_diff(q[3]);
        alpha_sum+=f64::from(alpha);
        if f64::from(alpha)>threshold{alpha_changed+=1}
        if include_alpha{high=high.max(alpha)}
        peak=peak.max(high);
        if f64::from(high)>threshold{changed+=1;}
    }
    let mut mismatches=if external{vec!["externalReference"]}else{
        ["profile","camera","tick","debug","label"].into_iter().filter(|k|lm[*k]!=rm[*k]).collect::<Vec<_>>()
    };
    let sweep=if external{Value::Null}else{compare_sweep(&lm,&rm,&mut mismatches)};
    let scopes=if external{Value::Null}else{diagnostics::compare_conditions(&lm,&rm,&mut mismatches)};
    let analysis=analyze_region(&l,&r,bounds);
    let mut out=json!({"verdict":if changed==0{"pass"}else{"fail"},"region":bounds,"conditionsMatch":mismatches.is_empty(),"mismatches":mismatches,
        "sweep":sweep,"scopes":scopes,"analysis":analysis,"difference":{"meanAbsolute":mae/(n*3.),"alphaMeanAbsolute":alpha_sum/n,"alphaChanged":alpha_changed,
            "includeAlpha":include_alpha,"peak":peak,"threshold":threshold,"changed":changed,"fraction":f64::from(changed)/n}});
    if external{
        out["externalReference"]=json!(true);
        out["reference"]=rm;
    }
    Ok(out)
}
fn compare_profiles(db:&Db,a:&Value)->Result<Value>{
    let l=report(db,a.text("left")?)?;let r=report(db,a.text("right")?)?;
    ensure!(l["operation"]=="profile.measure"&&r["operation"]=="profile.measure","expected performance reports");
    let keys=["profile","adapter","viewport","browser","settings","platform","harness","profileHarness"];
    let mismatch=keys.iter().filter(|k|l[**k].is_null()||r[**k].is_null()||l[**k]!=r[**k]).collect::<Vec<_>>();
    let mut diff=json!({});
    if mismatch.is_empty(){
        for (k,v) in l["metrics"].as_object().context("missing performance data")?{
            if let (Some(x),Some(y))=(v.as_f64(),r["metrics"][k].as_f64()){diff[k]=json!(y-x)}
        }
    }
    let changes=["build","seal","module","revision"].into_iter()
        .filter(|k|l[*k]!=r[*k]).map(|k|(k.to_string(),json!([l[k],r[k]]))).collect::<serde_json::Map<_,_>>();
    Ok(json!({"comparable":mismatch.is_empty(),"mismatches":mismatch,"changes":changes,"differences":diff}))
}
fn finalize_report(
    db: &Db,
    path: &std::path::Path,
    build: &str,
    input: &Value,
    out: &mut Value,
    blobs: &mut Vec<Blob>,
) -> Result<()> {
    if let Some(rows) = out.get("captures").and_then(Value::as_array).cloned() {
        ensure!(rows.len() <= 1024, "capture count exceeded");
        let mut refs = json!({});
        let mut total = 0u64;
        for item in rows {
            let label = error::id(item.text("label")?)?;
            let source = project::local(path, item.text("file")?)?;
            let (kind, max) = if item["type"] == "video/webm" {
                ("video/webm", CAP)
            } else {
                ("image/png", CAP)
            };
            ensure!(fs::metadata(&source)?.len() <= max as u64, "capture too large");
            let data = fs::read(source)?;
            total = total.saturating_add(data.len() as u64);
            ensure!(total <= 2 * 1024 * 1024 * 1024, "capture budget exceeded");
            if kind == "image/png" {
                Image::decode(&data)?;
            }
            let meta = if input["operation"] == "view.diagnose" && out["presentation"].is_object() {
                diagnostics::metadata(out, input, "context", label)
            } else {
                json!({"label":label,"build":build,"camera":out["camera"],"profile":out["profile"],"tick":out["tick"],"debug":item["debug"],"operation":input["operation"]})
            };
            let blob = Blob::make(db, kind, &data, meta)?;
            refs[label] = json!(blob.id);
            if kind == "image/png" && out.get("image").is_none() {
                out["image"] = json!(blob.id);
            }
            blobs.push(blob);
        }
        out["captures"] = refs;
    }
    if input["operation"] == "view.diagnose"
        && matches!(out.opt("verdict"), Some("pass" | "fail"))
        && out["presentation"].is_object()
    {
        diagnostics::process(db, path, input, out, blobs)?;
    }
    Ok(())
}

/// Let the player take a recording that another version of the engine made.
fn fit(db: &Db, revision: &str, dir: &Path, input: &mut Value) -> Result<()> {
    if input["recording"].is_object()
        && let Some(r) = runner::fitting(db, revision, dir, &serde_json::from_value(input["recording"].clone())?)?
    {
        input["args"]["recordingDigest"] = json!(r.integrity);
        input["recordingText"] = json!(serde_json::to_string(&r)?);
        input["recording"] = json!(r);
    }
    Ok(())
}
fn native_diagnose(
    db: &Db,
    s: &Session,
    revision: &str,
    resolved: &crate::preview::ResolvedBackend,
    input: &mut Value,
    blobs: &mut Vec<Blob>,
) -> Result<Value> {
    let profile = input["args"].opt("profile").unwrap_or("standard").to_owned();
    let width = input["args"].int("width", 640)?;
    let height = input["args"].int("height", 360)?;
    let target = crate::preview::prepare_native_diagnose(
        db,
        s,
        revision,
        &input["args"],
        &profile,
        width,
        height,
    )?;
    input["args"]["build"] = json!(target.build);
    fit(db, revision, &target.dir, input)?;
    let path = project::local(&db.root, &format!(".engine/work/{}", store::token(&db.sql, "probe")?))?;
    store::private_dir(&path)?;
    let outcome = (|| -> Result<Value> {
        let mut req = json!({
            "mode": "diagnose",
            "build": target.build,
            "seal": target.seal,
            "dir": target.dir,
            "work": path,
            "width": width,
            "height": height,
            "compact": profile == "compact",
            "profile": profile,
            "fingerprints": target.fingerprints,
            "args": input["args"],
        });
        if input["recording"].is_object() {
            req["recording"] = input["recording"].clone();
            let text = input
                .get("recordingText")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| input["recording"].to_string());
            project::atomic(path.join("recording.json"), text.as_bytes())?;
            req["recordingFile"] = json!("recording.json");
        }
        let reply = crate::preview::send_diagnose(db, s, resolved, req, &mut |_| {
            store::check_active(&db.sql, s)
        })?;
        let report_file = reply.opt("reportFile").unwrap_or("report.json");
        let mut out: Value = project::json_file(project::local(&path, report_file)?)?;
        ensure!(
            out.is_object() && matches!(out.opt("verdict"), Some("pass" | "fail" | "unavailable" | "error")),
            "invalid native diagnostic report"
        );
        out["seal"] = json!(target.seal);
        out["build"] = json!(target.build);
        out["runner"] = json!("native");
        out["backend"] = json!("native");
        for key in ["warm", "loaded", "reloaded"] {
            if out.get(key).is_none()
                && let Some(v) = reply.get(key)
            {
                out[key] = v.clone();
            }
        }
        finalize_report(db, &path, &target.build, input, &mut out, blobs)?;
        Ok(out)
    })();
    let _ = fs::remove_dir_all(path);
    outcome
}

/// What went wrong, out of the messages of a script that stopped.
fn harness_fault(log:&str)->String{
    let lines:Vec<&str>=log.lines().map(str::trim).filter(|l|!l.is_empty()).collect();
    // The runtime prints the place first, then the error, then the stack.
    let error=lines.iter().position(|l|l.split_once(':').is_some_and(|(kind,_)|kind.split(' ').next().is_some_and(|k|k.ends_with("Error"))));
    let text=match error{
        Some(i)=>lines[i..].iter().take_while(|l|!l.starts_with("at ")).take(4).copied().collect::<Vec<_>>().join(" "),
        None=>lines.last().map_or_else(||"it gave no message".into(),|l|(*l).to_owned())
    };
    text.chars().take(600).collect()
}
/// Another way to measure, for a machine without the browser.
fn instead(input:&Value)->&'static str{
    match input.opt("operation"){
        Some("profile.measure"|"profile.forward"|"gi.cost")=>" view.diagnose with backend native has the GPU time of each pass of a frame in forwardStats.timing, and needs no browser.",
        _=>""
    }
}
fn browser(db:&Db,build:&str,input:&Value,blobs:&mut Vec<Blob>)->Result<Value>{
    let dir=jobs::locate(db,build)?;
    let seal=pack::verify(&dir)?;
    let path=project::local(&db.root,&format!(".engine/work/{}",store::token(&db.sql,"probe")?))?;
    fs::create_dir_all(&path)?;
    let outcome=(||->Result<Value>{
        let root=crate::project::canonical(pack::root())?;
        let script=root.join("tests/runtime/measure.mjs");
        ensure!(script.is_file(),"{} is missing, so nothing can be measured in the browser. It comes with a released engine and with a full checkout.{}",script.display(),instead(input));
        // A file and not a pipe, so that a long message cannot block it.
        let log=path.join("harness.log");
        let mut child=crate::browser::command().with_context(||format!("No browser to measure with.{}",instead(input)))?.current_dir(&root)
            .arg(&script).arg(&dir).arg(&path)
            .stdout(Stdio::null()).stderr(fs::File::create(&log)?).stdin(Stdio::piped()).spawn()
            .context("browser diagnostics require Node.js and Playwright")?;
        let mut stdin=child.stdin.take().unwrap();
        // One that stopped at once says why in its log.
        let sent=stdin.write_all(&serde_json::to_vec(input)?);drop(stdin);
        let deadline=Instant::now()+Duration::from_secs(180+u64::from(input["args"].int("seconds",0)?));
        loop{
            if let Some(status)=child.try_wait()?{
                if !path.join("report.json").is_file()&&!status.success(){
                    let log=fs::read(&log).unwrap_or_default();
                    bail!("The browser harness stopped with {status}: {}{}",harness_fault(&String::from_utf8_lossy(&log)),instead(input))
                }
                sent?;
                break
            }
            if Instant::now()>=deadline{let _=child.kill();let _=child.wait();bail!("browser diagnostic timed out")}
            thread::sleep(Duration::from_millis(30))
        }
        let mut out:Value=project::json_file(project::local(&path,"report.json")?)?;
        ensure!(out.is_object()&&matches!(out.opt("verdict"),Some("pass"|"fail"|"unavailable"|"error")),"invalid browser report");
        out["seal"]=seal["manifestSha256"].clone();
        finalize_report(db,&path,build,input,&mut out,blobs)?;
        Ok(out)
    })();
    let _=fs::remove_dir_all(path);
    outcome
}
fn validate_lighting_trial(a:&Value)->Result<()>{
    let n=a.int("pairs",48)?;
    ensure!((16..=256).contains(&n)&&n.is_multiple_of(2),"GI timing needs an even 16 to 256 pairs");
    let scale=a.get("scale").map_or(Some(1.0),Value::as_f64).context("expected a numeric scale")?;
    ensure!((0.46..=2.0).contains(&scale),"GI scale must be 0.46 to 2.0");
    ensure!(a.int("width",1920)?<=8192&&a.int("height",1080)?<=8192,"GI timing is limited to 8192x8192");
    Ok(())
}
fn validate_forward_trial(a:&Value)->Result<()>{
    let n=a.int("pairs",8)?;
    ensure!((4..=64).contains(&n)&&n.is_multiple_of(2),"forward timing needs an even 4 to 64 pairs");
    let scale=a.get("scale").map_or(Some(1.0),Value::as_f64).context("expected a numeric scale")?;
    ensure!((0.46..=2.0).contains(&scale),"forward scale must be 0.46 to 2.0");
    ensure!(a.int("width",1920)?<=8192&&a.int("height",1080)?<=8192,"forward timing is limited to 8192x8192");
    if let Some(features)=a.get("features"){
        let list=features.as_array().context("expected an array of shading feature names")?;
        ensure!(!list.is_empty()&&list.len()<=16,"specify 1 to 16 shading features");
        for item in list{
            let name=item.as_str().context("feature names must be strings")?;
            ensure!(matches!(name,
                "meshTracing"|"softShadows"|"localSoftShadows"|"ambientOcclusion"|"sunDetail"|"lightClusters"
                |"shadowCascades"|"localShadowMaps"|"areaLights"|"lightProfiles"|"refraction"|"decals"
                |"subsurface"|"strands"|"occlusionMaps"|"parallax"|"anisotropy"|"decalMaps"|"eyes"
                |"layerBlend"|"skinMaps"|"vertexTangents"|"wrinkles"
            ),"unknown shading feature {name}");
        }
    }
    Ok(())
}
pub fn validate_workload(a:&Value)->Result<()>{
    if let Some(hz)=a.get("frameLimit"){
        ensure!(matches!(hz.as_u64(),Some(30|40|60|90|120|144|165|240|360)),"profile frameLimit must be 30, 40, 60, 90, 120, 144, 165, 240 or 360");
    }
    if let Some(scale)=a.get("scale"){
        ensure!(scale.as_f64().is_some_and(|s|(0.46..=2.0).contains(&s)),"profile scale must be 0.46 to 2.0");
    }
    if let Some(start)=a.get("start"){error::id(start.as_str().context("expected a starting UI node")?)?;}
    if let Some(steps)=a.get("actions"){
        let actions=steps.as_array().context("expected a schedule of input actions")?;
        ensure!(actions.len()<=128,"use at most 128 profile actions");
        let mut prev=0.;
        for action in actions{
            let t=action["at"].as_f64().context("each action needs a fractional at")?;
            ensure!((prev..=1.).contains(&t),"profile actions must be in order between 0 and 1");
            prev=t;
            let fields=["node","key","down","up"].into_iter().filter(|k|action.get(*k).is_some()).collect::<Vec<_>>();
            ensure!(fields.len()==1,"each action needs one of node, key, down or up");
            error::id(action.text(fields[0])?)?;
        }
    }
    Ok(())
}
/// Play a route in the desktop player's own process, on the sealed build.
fn desktop(db:&Db,build:&str,route:&Value)->Result<Value>{
    let dir=jobs::locate(db,build)?;
    jobs::plays_here(db,build)?;
    let seal=pack::verify_originals(&dir)?;
    let path=project::local(&db.root,&format!(".engine/work/{}",store::token(&db.sql,"probe")?))?;
    fs::create_dir_all(&path)?;
    let outcome=(||->Result<Value>{
        fs::write(path.join("route.json"),serde_json::to_vec(route)?)?;
        let mut child=std::process::Command::new(crate::desktop::local()?).arg(&dir)
            .arg("--route").arg(path.join("route.json")).arg("--report").arg(path.join("report.json"))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
            .context("the desktop runner needs the native player, run scripts/native.sh")?;
        let deadline=Instant::now()+Duration::from_secs(180);
        loop{
            if let Some(status)=child.try_wait()?{
                ensure!(status.success(),"the desktop player could not play the route");
                break
            }
            if Instant::now()>=deadline{let _=child.kill();let _=child.wait();bail!("desktop route timed out")}
            thread::sleep(Duration::from_millis(30))
        }
        let mut out:Value=project::json_file(project::local(&path,"report.json")?)?;
        ensure!(out.is_object()&&matches!(out.opt("verdict"),Some("pass"|"fail")),"invalid desktop report");
        out["seal"]=seal["manifestSha256"].clone();
        Ok(out)
    })();
    let _=fs::remove_dir_all(path);
    outcome
}
fn run(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    let key=store::request(a)?;
    if let Some(response)=store::receipt(&db.sql,&s.actor,op,key,a)?{return Ok(response)}
    let revision=runner::resolve(db,s,a)?;
    let p=store::read(&db.sql,&revision)?;
    let mut blobs=Vec::new();
    ensure!(a.opt("profile").is_none_or(|t|matches!(t,"compact"|"standard")),"choose compact or standard");
    ensure!(a.int("ticks",0)?<=world::MAX_PLAY_TICKS&&a.int("tick",0)?<=world::MAX_PLAY_TICKS,"diagnostic exceeds work limits");
    for dim in ["width","height"]{ensure!((64..=16384).contains(&a.int(dim,720)?),"capture dimension must be 64 to 16384 pixels")}
    if op=="profile.measure"{validate_workload(a)?;}
    if op=="gi.cost"{validate_lighting_trial(a)?;}
    if op=="profile.forward"{validate_forward_trial(a)?;}
    let mut clean=a.clone();
    let obj=clean.as_object_mut().unwrap();
    obj.remove("session");obj.remove("requestKey");
    let mut input=json!({"operation":op,"args":clean});
    if op=="view.diagnose"{diagnostics::request(db,s,&revision,&mut input)?}
    let mut result=if op=="route.play"{
        let mut route=if let Some(name)=a.opt("route"){p.routes.get(name).context("unknown route")?.clone()}else{a["route"].clone()};
        ensure!(route.is_object(),"expected a named or inline test");
        for field in ["seed","ticks"]{if let Some(value)=a.get(field){route[field]=value.clone()}}
        // Every runner records the same commands, whichever way the route spells them.
        if let Some(commands)=route.get_mut("commands"){world::portable_numbers(commands)}
        let mut native=if let Some(build)=a.opt("build"){
            let (sealed,code,_)=jobs::simulation(db,build)?;
            project::play(&sealed,&code,&route)?
        }else{project::check_and_play(&p,&route)?};
        match a.opt("runner").unwrap_or("native"){
            "native"=>{native["routeInput"]=route;native}
            other@("browser"|"desktop")=>{
                if !route["recording"].is_null()
                    &&let Some(r)=runner::fitting(db,&revision,&jobs::locate(db,a.text("build")?)?,&serde_json::from_value(route["recording"].clone())?)?{
                    route["recording"]=json!(r);
                }
                input["route"]=route.clone();
                if !route["recording"].is_null(){
                    let r:world::Recording=serde_json::from_value(route["recording"].clone())?;
                    input["route"]["recordingText"]=json!(serde_json::to_string(&r.as_written())?);
                }
                let mut out=if other=="desktop"{desktop(db,a.text("build")?,&route)?}else{browser(db,a.text("build")?,&input,&mut blobs)?};
                if out["verdict"]=="pass"{
                    let mut checks=native["checks"].take();
                    let items=checks.as_array_mut().unwrap();
                    for field in ["status","receipts","recording"]{
                        // JSON.stringify writes a whole-valued JS number such as 54.0 as 54.
                        // Canonicalize the JSON transport only. Digests stay bit-exact.
                        world::portable_numbers(&mut native[field]);
                        world::portable_numbers(&mut out[field]);
                        items.push(json!({"assert":format!("native.{field}"),"expected":world::fingerprint(&native[field]),
                           "observed":world::fingerprint(&out[field]),"pass":native[field]==out[field]}))
                    }
                    if items.iter().any(|c|c["pass"]!=true){out["verdict"]=json!("fail")}
                    out["checks"]=checks;
                    out["routeInput"]=route;
                }
                out
            }
            _=>bail!("runner must be native, browser or desktop")
        }
    }else if op=="view.diagnose"{
        let resolved=crate::preview::resolve_backend(a)?;
        match resolved.backend{
            crate::preview::Backend::Native=>{
                native_diagnose(db,s,&revision,&resolved,&mut input,&mut blobs)?
            }
            crate::preview::Backend::Browser=>{
                if let Some(explicit)=input["args"].opt("build")
                    && crate::preview::is_stage_id(explicit)
                {
                    bail!("native preview stage {explicit} cannot be rendered by the browser backend; omit build or use backend: \"native\"");
                }
                let build_id=if let Some(explicit)=input["args"].opt("build"){
                    explicit.to_owned()
                }else{
                    crate::preview::build(db,s,a,&revision)?
                };
                input["args"]["build"]=json!(build_id);
                fit(db,&revision,&jobs::locate(db,&build_id)?,&mut input)?;
                let mut out=browser(db,&build_id,&input,&mut blobs)?;
                out["backend"]=json!("browser");
                if let Some(reason)=resolved.fallback{
                    out["backendFallback"]=json!(reason);
                }
                out
            }
        }
    }else{
        browser(db,a.text("build")?,&input,&mut blobs)?
    };
    let native=result["backend"]=="native"||result["runner"]=="desktop";
    let backend=if native{crate::preview::Backend::Native}else{crate::preview::Backend::Browser};
    if let Some(told)=result.opt("reason").and_then(|said|crate::preview::other_scripts(said,backend)){bail!(told)}
    let effective_build=result.get("build").filter(|v|!v.is_null()).cloned().unwrap_or_else(||a["build"].clone());
    result["operation"]=json!(op);result["revision"]=json!(revision);result["build"]=effective_build.clone();
    result["request"]=input["args"].clone();
    if op=="view.diagnose"{
        result["assets"]=Value::Array(p.assets.iter().map(|(id,v)|json!({"id":id,"digest":v.digest,"format":v.format,"bytes":v.bytes})).collect());
    }
    let meta=json!({"operation":op,"build":effective_build,"verdict":result["verdict"],"profile":result["profile"],"captures":result["captures"]});
    let doc=Blob::make(db,"application/json",&serde_json::to_vec(&result)?,meta)?;
    let mut summary=json!({"evidence":doc.id});
    for k in ["verdict","runner","backend","backendFallback","warm","loaded","reloaded","revision","build","profile","tick","route","checks","status","image","captures","cause","reason","error","visibleFraction","occluders","metrics","pacing","gpuPasses","qualityRelief","breakdown","baseline","counters","explainedGpuMs","residualGpuMs","summary","browser","adapter","viewport","probe","geometry"]{
        if let Some(v)=result.get(k){
            if v.to_string().len()<=32768{summary[k]=v.clone()}
        }
    }
    if op=="view.diagnose"{diagnostics::summary(&result,&mut summary)}
    blobs.push(doc);
    store::once(&db.sql,&s.actor,op,a,|sql|{
        store::check_active(sql,s)?;
        for blob in &blobs{blob.save(sql,&revision)?;}
        store::event(sql,"evidence.created",&s.actor,&json!({"operation":op,"evidence":summary["evidence"],"verdict":summary["verdict"],"revision":revision}))?;
        Ok(summary)
    })
}
pub fn dispatch(db:&Db,s:&Session,op:&str,a:&Value)->Result<Value>{
    match op{
        "artifact.read"=>read(db,a),"artifact.list"=>list(db,a),"evidence.pin"=>pin(db,s,a),
        "material.measure"=>measure(db,a),"view.compare"=>compare(db,a),"profile.compare"=>compare_profiles(db,a),
        "view.buffer"=>diagnostics::buffer(db,a),"view.records"=>diagnostics::records(db,a),"view.sheet"=>diagnostics::sheet(db,s,a),
        _=>run(db,s,op,a)
    }
}
#[test]
fn sweep_comparison_requires_matching_clocks_and_camera(){
    let a=json!({"operation":"render.sweep","quality":"standard","capture":{"profile":{"quality":"standard","warmup":4},
        "device":{"backend":"WebGPU"},"browser":"fixture","jitter":false,"exposure":1,"resolution":[120,90]},
        "sample":{"tick":16,"lens":{"fov":50},"internal":[120,90],"seed":1,"seat":0,"commandDigest":"d","frame":2}});
    let mut b=a.clone();
    b["sample"]["frame"]=json!(44);
    b["candidate"]=json!("different-simulation");
    let mut fields=vec![];
    assert_eq!(compare_sweep(&a,&b,&mut fields)["matched"],true);
    for (parent,key) in [("sample","tick"),("sample","lens"),("sample","commandDigest"),("capture","exposure"),("capture","device")]{
        let mut changed=b.clone();
        changed[parent][key]=json!(12);
        fields.clear();
        assert_eq!(compare_sweep(&a,&changed,&mut fields)["matched"],false);
        assert_eq!(fields,[key]);
    }
    fields.clear();
    b.as_object_mut().unwrap().remove("capture");
    assert_eq!(compare_sweep(&b,&b,&mut fields)["matched"],false);
    assert!(fields.contains(&"missingCaptureMetadata"));
}
#[test]
fn forward_trial_validates_pairs_scale_and_feature_names(){
    assert!(validate_forward_trial(&json!({})).is_ok());
    assert!(validate_forward_trial(&json!({"pairs":8,"scale":0.66,"features":["meshTracing","softShadows","sunDetail"]})).is_ok());
    assert!(validate_forward_trial(&json!({"pairs":7})).is_err());
    assert!(validate_forward_trial(&json!({"pairs":2})).is_err());
    assert!(validate_forward_trial(&json!({"scale":0.2})).is_err());
    assert!(validate_forward_trial(&json!({"features":["notARealToggle"]})).is_err());
    assert!(validate_forward_trial(&json!({"features":[]})).is_err());
}
#[test]
fn measurement_accepts_only_public_fixed_cadences(){
    assert!(validate_workload(&json!({})).is_ok());
    for hz in [30,40,60,90,120,144,165,240,360]{
        assert!(validate_workload(&json!({"frameLimit":hz})).is_ok());
    }
    for bad in [json!(null),json!("90"),json!(60.5),json!(0),json!(50),json!(500)]{
        assert!(validate_workload(&json!({"frameLimit":bad})).is_err());
    }
}
#[test]
fn reference_analysis_separates_exposure_and_framing_shifts(){
    let make=|offset:u32,scale:f64|{
        let (w,h)=(16u32,16u32);
        let mut pixels=vec![[20u8,20,20,255];(w*h)as usize];
        for y in 4..12{
            for x in (4+offset)..(8+offset).min(w){
                let v=(100.*scale).clamp(0.,255.) as u8;
                pixels[(x+y*w)as usize]=[v,v,v,255];
            }
        }
        Image{w,h,pixels}
    };
    let base=make(0,1.0);
    let brighter=make(0,2.0);
    let shifted=make(4,1.0);

    let same=analyze_region(&base,&base,[0,0,16,16]);
    assert!(same["exposureStops"].as_f64().unwrap().abs()<1e-6);
    assert!((same["edgeAlignment"].as_f64().unwrap()-1.0).abs()<1e-6);

    // Exposure offset keeps edge alignment ~1.0 while reporting positive stops
    let exp=analyze_region(&brighter,&base,[0,0,16,16]);
    assert!(exp["exposureStops"].as_f64().unwrap()>0.4);
    assert!((exp["edgeAlignment"].as_f64().unwrap()-1.0).abs()<1e-5);

    // Framing shift drops edge alignment sharply while exposure stops stay ~0
    let frame=analyze_region(&shifted,&base,[0,0,16,16]);
    assert!(frame["exposureStops"].as_f64().unwrap().abs()<1e-6);
    assert!(frame["edgeAlignment"].as_f64().unwrap()<0.3);
}
#[test]
fn pictures_of_the_project_can_be_measured_by_their_paths()->Result<()>{
    use crate::service::{GRANTS,Service};
    let root=std::env::temp_dir().join(store::token(&Connection::open_in_memory()?,"engine_pictures")?);
    fs::create_dir(&root)?;let root=root.canonicalize()?;
    let service=Service{actor:"ada".into(),allowed:GRANTS.iter().filter(|g|!matches!(**g,"acquire"|"native")).map(|g|g.to_string()).collect(),
        scope:Some(root.clone()),state:root.join("state"),submitted_namespace:None};
    let path=root.join("game");
    service.call("project.create",json!({"path":path,"template":"blank","id":"lab","requestKey":"create"}))?;
    let session=service.call("session.open",json!({"project":path,"requestKey":"open"}))?["session"].clone();
    fs::create_dir_all(path.join("assets"))?;
    for (name,code,edge) in [("dim",100u8,32u32),("lit",137,32),("small",100,16)]{
        let mut out=vec![];
        let mut writer=png::Encoder::new(&mut out,edge,edge);writer.set_color(png::ColorType::Rgb);
        writer.write_header()?.write_image_data(&vec![code;(edge*edge*3)as usize])?;
        fs::write(path.join(format!("assets/{name}.png")),out)?;
    }
    let call=|op:&str,mut a:Value|{a["session"]=session.clone();service.call(op,a)};
    let out=call("view.compare",json!({"left":"assets/lit.png","right":"assets/dim.png"}))?;
    // Code 137 is twice the light of code 100.
    assert!((out["analysis"]["exposureStops"].as_f64().unwrap()-1.).abs()<0.03,"{out}");
    assert_eq!((&out["externalReference"],&out["difference"]["peak"]),(&json!(true),&json!(37)));
    let one=call("material.measure",json!({"artifact":"assets/lit.png","region":[0,0,8,8]}))?;
    assert_eq!((&one["rgb"][1],&one["pixels"]),(&json!(137.),&json!(64)));
    let told=|a:Value|format!("{:#}",call("view.compare",a).unwrap_err());
    assert!(told(json!({"left":"assets/lit.png","right":"assets/none.png"})).contains("assets/none.png"));
    assert!(told(json!({"left":"assets/lit.png","right":"assets/small.png"})).contains("16x16"));
    assert!(told(json!({"left":"../out.png","right":"assets/dim.png"})).contains("neither"));
    fs::remove_dir_all(root)?;
    Ok(())
}
#[test]
fn a_harness_that_stopped_gives_its_own_reason(){
    let node="file:///e/measure.mjs:11\nif(args.build!==manifest.build)throw Error('Build pin does not match manifest')\n   ^\n\nError: Build pin does not match manifest\n    at file:///e/measure.mjs:11:41\n    at run (node:internal:1:2)\n\nNode.js v22.1.0\n";
    assert_eq!(harness_fault(node),"Error: Build pin does not match manifest");
    let missing="node:internal/modules:275\n  throw new ERR_MODULE_NOT_FOUND(\n\nError [ERR_MODULE_NOT_FOUND]: Cannot find module '/x/harness.mjs'\nimported from /x/measure.mjs\n    at finalize";
    assert_eq!(harness_fault(missing),"Error [ERR_MODULE_NOT_FOUND]: Cannot find module '/x/harness.mjs' imported from /x/measure.mjs");
    assert_eq!(harness_fault("first\n\nillegal hardware instruction\n"),"illegal hardware instruction");
    assert_eq!(harness_fault(""),"it gave no message");
    assert!(harness_fault(&format!("TypeError: {}","x".repeat(5000))).len()<=600);
}
