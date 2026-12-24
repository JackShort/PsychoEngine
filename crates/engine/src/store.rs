//! Local, journal-first authoring. Process restarts share the same WAL and idempotency receipts.
use super::{change,pieces,project,source,error::{Args,fault,id,page}};
use rusqlite::{Connection,OptionalExtension,Transaction,TransactionBehavior,params};
use anyhow::{Result,ensure,Context};
use std::{fs,path::{Path,PathBuf},time::{Duration,SystemTime,UNIX_EPOCH},collections::BTreeSet};
use serde_json::{Value,json};
use world::{Project,fingerprint,digest};
use source::Snapshot;

pub fn now()->i64{SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64}
pub fn token(db:&Connection,prefix:&str)->Result<String>{
    let s:String=db.query_row("select lower(hex(randomblob(16)))",[],|r|r.get(0))?;
    Ok(format!("{prefix}_{s}"))
}
pub fn request(a:&Value)->Result<&str>{
    let Some(key)=a.opt("requestKey").or_else(||a.opt("key")).or_else(||a.opt("request_key")) else{return fault("request_key_required","Provide a unique requestKey. Reuse it for the identical retry",json!({}))};
    ensure!(!key.trim().is_empty()&&key.len()<=192&&!key.chars().any(char::is_control),"invalid requestKey");
    Ok(key)
}
pub fn private_dir(dir:&Path)->Result<()>{
    if !dir.exists(){
        fs::create_dir_all(dir)?;
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir,fs::Permissions::from_mode(0o700))?;
        }
    }
    ensure!(fs::symlink_metadata(dir)?.file_type().is_dir(),"expected a real local directory");Ok(())
}
pub struct Db{pub root:PathBuf,pub sql:Connection}
pub struct Session{pub id:String,pub branch:String,pub actor:String,pub grants:Vec<String>,pub head:String,pub active:bool}
impl Session{
    pub fn require(&self,cap:&str)->Result<()>{
        if !self.active{return fault("session_closed","Session is already closed",json!({"session":self.id}))}
        if !self.grants.iter().any(|x|x==cap){return fault("capability_denied","Session does not hold this grant",json!({"capability":cap}))}
        Ok(())
    }
    pub fn info(&self)->Value{
        json!({"session":self.id,"branch":self.branch,"revision":self.head,"capabilities":self.grants,"actor":self.actor,"active":self.active,
            "schema":world::ENGINE_API,"api":crate::VERSION})
    }
}
pub fn transaction(db:&Connection)->Result<Transaction<'_>>{
    Ok(Transaction::new_unchecked(db,TransactionBehavior::Immediate)?)
}
pub fn event(db:&Connection,kind:&str,actor:&str,data:&Value)->Result<i64>{
    db.execute("insert into events(kind,who,data,created) values(?,?,?,?)",params![kind,actor,data.to_string(),now()])?;
    Ok(db.last_insert_rowid())
}
/// A project as the journal records it: its JSON text and the digest of that.
struct Tree{digest:String,text:Vec<u8>}
impl Tree{
    fn new(p:&Project)->Result<Self>{let text=serde_json::to_vec(p)?;Ok(Self{digest:digest(&text),text})}
}
fn revision(db:&Connection,actor:&str,msg:&str,tree:&Tree,parent:Option<&str>,merge:Option<&str>)->Result<String>{
    pieces::store(db,&tree.digest,&tree.text)?;let tree=&tree.digest;
    let rev=if parent.is_none(){format!("r_{}",&tree[..32])}else{token(db,"r")?};
    db.execute("insert into revisions(id,tree,parent,merged,actor,message,created) values(?,?,?,?,?,?,?)",params![rev,tree,parent,merge,actor,msg,now()])?;
    Ok(rev)
}
/// The digest of a revision's project tree.
pub fn tree(db:&Connection,rev:&str)->Result<String>{
    db.query_row("select tree from revisions where id=?",[rev],|r|r.get(0))
      .optional()?.with_context(||format!("unknown revision {rev}"))
}
pub use pieces::size as tree_size;
pub fn read(db:&Connection,rev:&str)->Result<Project>{
    Ok(serde_json::from_slice(&pieces::load(db,&tree(db,rev)?)?)?)
}
pub fn head(db:&Connection,name:&str)->Result<String>{
    db.query_row("select head from branches where name=?",[name],|r|r.get(0)).optional()?.with_context(||format!("unknown branch {name}"))
}
/// Equivalent transport objects can arrive in different key orders. Keep
/// serialized game state untouched, including ordered Psychoscript objects.
pub fn canonical_request(input:&Value)->Value{
    let mut v=input.clone();
    world::portable_numbers(&mut v);
    v.sort_all_objects();
    v
}
pub fn request_hash(input:&Value)->String{fingerprint(&canonical_request(input))}
pub fn receipt(db:&Connection,actor:&str,op:&str,key:&str,input:&Value)->Result<Option<Value>>{
    let prev:Option<(String,String)>=db.query_row("select input,result from receipts where actor=? and operation=? and request_key=?",params![actor,op,key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((hash,result))=prev{
        if hash!=request_hash(input)&&hash!=fingerprint(input){return fault("request_key_mismatch","This requestKey already belongs to different input",json!({"key":key,"operation":op}))}
        Ok(Some(serde_json::from_str(&result)?))
    }else{Ok(None)}
}
/// The callback, its sequenced events, and its response are committed together.
/// No unverified change is made to the working files in this transaction.
pub fn once(db:&Connection,actor:&str,op:&str,a:&Value,work:impl FnOnce(&Connection)->Result<Value>)->Result<Value>{
    let tx=transaction(db)?;let key=request(a)?;let hash=request_hash(a);
    if let Some(result)=receipt(&tx,actor,op,key,a)?{return Ok(result)}
    let mut result=work(&tx)?;let ts=now();
    let uid=token(&tx,"op")?;
    result["receipt"]=json!({"id":uid,"key":key,"created":ts,"retainUntil":ts+86400});
    let text=serde_json::to_string(&result)?;ensure!(text.len()<=64*1024*1024,"receipt over limit");
    tx.execute("insert into receipts values(?,?,?,?,?,?)",params![actor,op,key,hash,text,ts])?;
    tx.commit()?;Ok(result)
}
impl Db {
    pub fn open(root:&Path,actor:&str)->Result<Self>{
        let root=crate::project::canonical(root)?;
        ensure!(project::local(&root,"game.json")?.is_file(),"expected game.json in project");
        let private=project::local(&root,".engine")?;
        private_dir(&private)?;
        let mut sql=Connection::open(project::for_library(project::local(&root,".engine/journal.sqlite")?))?;
        sql.busy_timeout(Duration::from_secs(12))?;
        let version:i64=sql.pragma_query_value(None,"user_version",|r|r.get(0))?;
        ensure!((0..=pieces::FORMAT).contains(&version),"journal format {version} is newer than this engine. Open the project with the engine that saved it, or a later one");
        if version<3{sql.execute_batch(include_str!("storage.sql"))?}
        else{sql.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;}
        let tx=sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ready:bool=tx.query_row("select exists(select 1 from checkout)",[],|r|r.get(0))?;
        if !ready{
            let files=source::inspect(&root)?;
            let p=project::read(&root)?;
            crate::assets::archive(&root,&p)?;
            source::clean(&files,&source::inspect(&root)?)?;
            let rev=revision(&tx,actor,"Imported local project",&Tree::new(&p)?,None,None)?;
            tx.execute("insert into branches(name,head) values('main',?)",[&rev])?;
            tx.execute("insert into checkout(id,revision,files) values(1,?,?)",params![rev,serde_json::to_string(&files)?])?;
            event(&tx,"project.initialized",actor,&json!({"revision":rev,"branch":"main"}))?;
        }
        tx.commit()?;
        Ok(Self{root,sql})
    }
    pub fn session(&self,actor:&str,sid:&str)->Result<Session>{
        let rec=self.sql.query_row("select branch,grants,head,closed is null from sessions s join branches b on b.name=s.branch where s.id=? and s.actor=?",params![sid,actor],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?))).optional()?;
        let Some((branch,grants,head,active))=rec else{return fault("session_unknown","No such local session for this actor",json!({"session":sid}))};
        Ok(Session{id:sid.into(),actor:actor.into(),branch,head,grants:serde_json::from_str(&grants)?,active})
    }
    pub fn new_session(&self,actor:&str,a:&Value,allowed:&[String])->Result<Value>{
        let mut grants:Vec<String>=match a.get("capabilities"){Some(v)=>serde_json::from_value(v.clone())?,None=>allowed.iter().filter(|s|!matches!(s.as_str(),"acquire"|"native")).cloned().collect()};
        ensure!(grants.contains(&"read".into())&&grants.iter().all(|s|allowed.contains(s)),"requested capabilities outside service grants");
        grants.sort();grants.dedup();
        once(&self.sql,actor,"session.open",a,|db|{
            let sid=token(db,"s")?;
            let branch=a.opt("branch").unwrap_or("new");
            let name=if branch=="new"{
                let rev=match a.opt("revision"){Some(v)=>v.into(),None=>head(db,a.opt("from").unwrap_or("main"))?};
                read(db,&rev)?;
                let target=format!("private-{}",&sid[2..]);
                db.execute("insert into branches values(?,?,?)",params![target,rev,actor])?;
                target
            }else{
                id(branch)?;let _=head(db,branch)?;
                ensure!(a.get("revision").is_none(),"a revision may be selected when opening a new branch");
                let owner:Option<String>=db.query_row("select owner from branches where name=?",[branch],|r|r.get(0))?;
                ensure!(owner.as_deref().is_none_or(|s|s==actor),"branch is private to a different writer");
                branch.to_string()
            };
            db.execute("insert into sessions(id,actor,branch,grants,opened) values(?,?,?,?,?)",
                params![sid,actor,name,serde_json::to_string(&grants)?,now()])?;
            let record=self.session(actor,&sid)?;
            let out=record.info();
            event(db,"session.opened",actor,&out)?;
            Ok(out)
        })
    }
    pub fn close(&self,s:&Session,a:&Value)->Result<Value>{
        once(&self.sql,&s.actor,"session.close",a,|db|{
            db.execute("update sessions set closed=coalesce(closed,?) where id=?",params![now(),s.id])?;
            db.execute("update runs set stopped=? where session=? and stopped is null",params![now(),s.id])?;
            db.execute("update jobs set state='cancelled',updated=?,lease=null where session=? and state in ('queued','running')",params![now(),s.id])?;
            event(db,"session.closed",&s.actor,&json!({"session":s.id}))?;
            Ok(json!({"session":s.id,"closed":true,"revision":head(db,&s.branch)?}))
        })
    }
    pub fn fork(&self,s:&Session,a:&Value)->Result<Value>{
        once(&self.sql,&s.actor,"branch.fork",a,|db|{
            check_active(db,s)?;
            let name=id(a.text("name")?)?;
            ensure!(name!="new","reserved branch name");
            let rev=match a.opt("revision"){Some(v)=>v.into(),None=>head(db,&s.branch)?};read(db,&rev)?;
            let owner=(!a.flag("shared")).then_some(&s.actor);
            db.execute("insert into branches values(?,?,?)",params![name,rev,owner])?;
            let result=json!({"branch":name,"owner":owner,"revision":rev});
            event(db,"branch.created",&s.actor,&result)?;
            Ok(result)
        })
    }
    pub fn branches(&self)->Result<Value>{
        let mut q=self.sql.prepare("select name,head,owner from branches order by name")?;
        let rows=q.query_map([],|r|Ok(json!({"branch":r.get::<_,String>(0)?,"revision":r.get::<_,String>(1)?,"owner":r.get::<_,Option<String>>(2)?})))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"branches":rows}))
    }
    pub fn history(&self,s:&Session,a:&Value)->Result<Value>{
        let pinned=a.opt("revision").unwrap_or(&s.head);
        let mut q=self.sql.prepare("with recursive lineage(id) as (select ?1 union select parent from revisions join lineage on revisions.id=lineage.id where parent is not null union select merged from revisions join lineage on revisions.id=lineage.id where merged is not null) select r.id,parent,merged,tree,actor,message,created from revisions r join lineage on r.id=lineage.id order by sequence desc")?;
        let items=q.query_map([pinned],|r|Ok(json!({"revision":r.get::<_,String>(0)?,"parent":r.get::<_,Option<String>>(1)?,"merged":r.get::<_,Option<String>>(2)?,"tree":r.get::<_,String>(3)?,"actor":r.get::<_,String>(4)?,"message":r.get::<_,String>(5)?,"time":r.get::<_,i64>(6)?})))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!items.is_empty(),"unknown revision");page(items,pinned,a)
    }
    pub fn events(&self,a:&Value)->Result<Value>{
        let after=a.int("after",0)?;let cap=a.int("limit",32)?.clamp(1,250);
        let mut q=self.sql.prepare("select sequence,kind,who,data,created from events where sequence>? order by sequence limit ?")?;
        let mut items=vec![];let mut cursor=after;let mut rows=q.query(params![after,cap+1])?;
        while let Some(row)=rows.next()?{
            if items.len()==cap as usize{return Ok(json!({"rows":items,"after":cursor,"more":true,"gap":false}))}
            cursor=row.get(0)?;
            let payload:Value=serde_json::from_str(&row.get::<_,String>(3)?)?;
            items.push(json!({"seq":cursor,"kind":row.get::<_,String>(1)?,"actor":row.get::<_,String>(2)?,"data":payload,"time":row.get::<_,i64>(4)?}));
        }
        Ok(json!({"rows":items,"after":cursor,"more":false,"gap":false}))
    }
}
pub fn check_active(db:&Connection,s:&Session)->Result<()>{
    let open:bool=db.query_row("select closed is null from sessions where id=? and actor=?",params![s.id,s.actor],|r|r.get(0))?;
    if !open{return fault("session_closed","Session is already closed",json!({}))}
    Ok(())
}
fn expected(db:&Connection,s:&Session,a:&Value)->Result<String>{
    check_active(db,s)?;
    let base=a.text("base")?;
    let current=head(db,&s.branch)?;
    if current!=base{
        let paths=if let Ok(old)=read(db,base){
            change::diff(&old,&read(db,&current)?)?.into_iter().take(32).map(|row|row["path"].clone()).collect()
        }else{Vec::new()};
        return fault("revision_conflict","The target branch advanced",json!({"rule":"edit.expected_head","base":base,"head":current,"paths":paths,"retry":"read_then_rebase"}))
    }
    Ok(current)
}
pub(crate) fn ancestor(db:&Connection,ours:&str,theirs:&str)->Result<String>{
    let mut q=db.prepare("select id,parent,merged from revisions order by sequence desc")?;
    let mut rows=q.query([])?;
    let mut l=BTreeSet::from([ours.to_string()]);let mut r=BTreeSet::from([theirs.to_string()]);
    while let Some(row)=rows.next()?{
        let current:String=row.get(0)?;
        if l.contains(&current)&&r.contains(&current){return Ok(current)}
        for v in [row.get::<_,Option<String>>(1)?,row.get::<_,Option<String>>(2)?].into_iter().flatten(){
            if l.contains(&current){l.insert(v.clone());}
            if r.contains(&current){r.insert(v);}
        }
    }
    anyhow::bail!("unrelated histories")
}
fn publish(db:&Connection,s:&Session,base:&str,merged:Option<&str>,tree:&Tree,msg:&str)->Result<Value>{
    ensure!(msg.len()<=400,"commit message exceeds 400 bytes");
    let rev=revision(db,&s.actor,msg,tree,Some(base),merged)?;
    let n=db.execute("update branches set head=? where name=? and head=?",params![rev,s.branch,base])?;
    ensure!(n==1,"stale branch head");
    let mut out=json!({"branch":s.branch,"revision":rev,"base":base,"merged":merged,"tree":tree.digest});
    out["sequence"]=json!(event(db,"revision.committed",&s.actor,&out)?);
    Ok(out)
}
impl Db{
    /// Validate one isolated tree before attempting compare-and-swap. This keeps the
    /// SQLite write lock out of the compiler. An intervening edit invalidates the CAS.
    pub fn edit(&self,s:&Session,op:&str,a:&Value,apply:impl FnOnce(&mut Project)->Result<Value>)->Result<Value>{
        let preview=op=="scene.plan"||a.flag("dryRun");
        let staged=op=="tx.stage"||a.flag("stage");
        s.require("stage")?;
        if !preview{
            if !staged{s.require("commit")?}
            let key=request(a)?;
            if let Some(old)=receipt(&self.sql,&s.actor,op,key,a)?{return Ok(old)}
        }
        let base=expected(&self.sql,s,a)?;
        let original=read(&self.sql,&base)?;
        let mut p=original.clone();let mut merged:Option<String>=None;
        let details=match op{
            "branch.merge"=>{
                let other=match a.opt("revision"){Some(v)=>v.to_string(),None=>head(&self.sql,a.text("from")?)?};
                ensure!(other!=base,"branch already at the requested revision");
                let common=ancestor(&self.sql,&base,&other)?;
                ensure!(common!=other,"source is already an ancestor");
                let mut out=json!({"common":common});
                p=self.merge_trees(s,a,(&common,&read(&self.sql,&common)?),(&base,&original),(&other,&read(&self.sql,&other)?),&mut out)?;
                merged=Some(other);out
            },
            "revision.revert"=>{
                let target=a.text("revision")?;
                ensure!(ancestor(&self.sql,&base,target)?==target,"revision isn't in this branch");
                let before=self.sql.query_row("select parent from revisions where id=?",[target],|r|r.get::<_,Option<String>>(0))?.context("root revision cannot be reverted")?;
                let mut out=json!({"reverted":target});
                p=self.merge_trees(s,&json!({"dryRun":preview,"undo":before}),(target,&read(&self.sql,target)?),(&base,&original),(&before,&read(&self.sql,&before)?),&mut out)?;
                out
            },
            "tx.commit"=>{
                ensure!(!staged,"cannot restage a commit");
                let k=a.text("stageId")?;
                let (tree,m):(String,Option<String>)=self.sql.query_row("select tree,merged from stages where id=? and session=? and base=?",params![k,s.id,base],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.context("unknown or stale stage for this session")?;
                p=serde_json::from_slice(&pieces::load(&self.sql,&tree)?)?;merged=m;json!({"stageId":k})
            },
            _=>{
                let details=apply(&mut p)?;
                crate::plugin::global_author_registry().finish_edit(&self.root,&mut p)?;
                details
            }
        };
        project::validate(&p)?;
        let rows=change::diff(&original,&p)?;let tree=Tree::new(&p)?;
        let mut result=json!({"base":base,"changes":rows.len(),"diff":rows.iter().take(16).collect::<Vec<_>>(),
            "truncated":rows.len()>16,"invalidated":change::invalidated(&original,&p,&rows)?,"entities":p.scene.entities.len(),"details":details,"tree":tree.digest});
        if preview{result["dryRun"]=json!(true);return Ok(result)}
        once(&self.sql,&s.actor,op,a,|db|{
            expected(db,s,a)?;
            if staged{
                pieces::store(db,&tree.digest,&tree.text)?;let stage=token(db,"st")?;
                db.execute("insert into stages values(?,?,?,?,?,?)",params![stage,s.id,tree.digest,base,merged,now()])?;
                result["stageId"]=json!(stage);
                event(db,"transaction.staged",&s.actor,&json!({"stageId":stage,"session":s.id,"base":base}))?;
            }else if rows.is_empty()&&merged.is_none(){
                result["revision"]=json!(base);result["unchanged"]=json!(true)
            }else{
                let commit=publish(db,s,&base,merged.as_deref(),&tree,a.opt("message").unwrap_or(op))?;
                result.as_object_mut().unwrap().extend(commit.as_object().unwrap().clone());
            }
            Ok(result)
        })
    }
    /// Returns the merged project, with what plugins say about it in `told`.
    fn merge_trees(&self,s:&Session,a:&Value,base:(&str,&Project),ours:(&str,&Project),theirs:(&str,&Project),told:&mut Value)->Result<Project>{
        let point=|(revision,project)|crate::plugin::Point{project,revision};
        let merge=crate::plugin::Merge{db:self,session:s,args:a,base:point(base),ours:point(ours),theirs:point(theirs)};
        let (p,more)=crate::plugin::global_author_registry().merge(merge)?;
        told.as_object_mut().unwrap().extend(more);
        Ok(p)
    }
    pub fn status(&self,s:&Session)->Result<Value>{
        let (rev,old,pending)=checkout(&self.sql)?;let disk=source::inspect(&self.root)?;
        Ok(json!({"checkout":"main","revision":rev,"head":head(&self.sql,"main")?,"active":s.branch,"branchHead":s.head,
            "disk":fingerprint(&disk),"dirty":source::changes(&old,&disk),"pending":pending.map(|(r,_)|r)}))
    }
    pub fn import(&self,s:&Session,a:&Value)->Result<Value>{
        ensure!(s.branch=="main","only main owns these files");
        let task=|db:&Connection|{
            let base=expected(db,s,a)?;
            let (rev,old,pending)=checkout(db)?;
            ensure!(pending.is_none(),"checkout incomplete, finish workspace.sync first");
            let disk=source::inspect(&self.root)?;
            ensure!(a.text("disk")?==fingerprint(&disk),"disk changed. Read workspace.status first");
            let p=project::read(&self.root)?;
            source::clean(&disk,&source::inspect(&self.root)?)?;
            project::validate(&p)?;
            let prior=read(db,&base)?;let original=read(db,&rev)?;
            let candidate=change::merge(&original,&prior,&p)?;
            project::validate(&candidate)?;
            let rows=change::diff(&prior,&candidate)?;
            let mut result=json!({"base":base,"revision":base,"changedFiles":source::changes(&old,&disk),"changes":rows.len(),"diff":rows.iter().take(16).collect::<Vec<_>>()});
            if a.flag("dryRun"){result["dryRun"]=json!(true);return Ok(result)}
            // Disk represents the external branch, not necessarily the merged tree.
            // Record it as such so sync will still materialize outstanding journal edits.
            let external=if p==original{rev}else{revision(db,&s.actor,"External source snapshot",&Tree::new(&p)?,Some(&rev),None)?};
            if candidate!=prior{
                let result2=publish(db,s,&base,Some(&external),&Tree::new(&candidate)?,a.opt("message").unwrap_or("workspace.import"))?;
                result.as_object_mut().unwrap().extend(result2.as_object().unwrap().clone());
            }
            let synced=if candidate==p{result.text("revision")?}else{external.as_str()};
            db.execute("update checkout set revision=?, files=? where id=1",params![synced,serde_json::to_string(&disk)?])?;
            result["syncNeeded"]=json!(candidate!=p||disk.get("game.lock")!=Some(&digest(&source::records(&p)?["game.lock"])));
            Ok(result)
        };
        if a.flag("dryRun"){task(&self.sql)}else{once(&self.sql,&s.actor,"workspace.import",a,task)}
    }
    /// Rewrite the trees that older engines saved whole, and give the freed
    /// space back. Interrupted, it keeps what it has done and can run again.
    pub fn compact(&self,s:&Session,a:&Value)->Result<Value>{
        let op="workspace.compact";
        if let Some(old)=receipt(&self.sql,&s.actor,op,request(a)?,a)?{return Ok(old)}
        check_active(&self.sql,s)?;
        let bytes=||->Result<u64>{["journal.sqlite","journal.sqlite-wal"].iter().map(|f|{
            let path=project::local(&self.root,&format!(".engine/{f}"))?;
            Ok(if path.exists(){fs::metadata(path)?.len()}else{0})
        }).sum()};
        let before=bytes()?;let trees=pieces::convert(&self.sql)?;
        self.sql.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .context("the journal is in use, so its free space stays in the file. Run workspace.compact again with a new requestKey")?;
        let after=bytes()?;
        once(&self.sql,&s.actor,op,a,|_|Ok(json!({"trees":trees,"bytesBefore":before,"bytesAfter":after})))
    }
    pub fn sync(&self,s:&Session,a:&Value)->Result<Value>{
        ensure!(s.branch=="main","only main owns these files");
        let op="workspace.sync";let key=request(a)?;
        let tx=transaction(&self.sql)?;
        if let Some(old)=receipt(&tx,&s.actor,op,key,a)?{return Ok(old)}
        let (rev,old,pending)=checkout(&tx)?;
        check_active(&tx,s)?;
        if let Some((target,_))=pending{
            ensure!(a.text("base")?==target,"a checkout of {target} must be resumed first");
        }else{
            let target=expected(&tx,s,a)?;
            source::clean(&old,&source::inspect(&self.root)?)?;
            let new=source::next(&read(&tx,&rev)?,&read(&tx,&target)?,&old)?;
            tx.execute("update checkout set pending_revision=?,pending_files=? where id=1",params![target,serde_json::to_string(&new)?])?;
        }
        tx.commit()?;
        once(&self.sql,&s.actor,op,a,|db|{
            check_active(db,s)?;
            let (rev,old,pending)=checkout(db)?;
            let Some((target,new))=pending else{ensure!(rev==a.text("base")?,"checkout target changed");return Ok(json!({"revision":rev,"paths":[]}))};
            ensure!(a.text("base")?==target,"checkout target changed");
            let p=read(db,&target)?;
            crate::assets::checkout(&self.root,&p)?;
            source::apply(&self.root,&old,&new,&p)?;
            ensure!(project::read(&self.root)?==p,"source files do not reproduce the committed revision");
            db.execute("update checkout set revision=?,files=?,pending_revision=null,pending_files=null where id=1",params![target,serde_json::to_string(&new)?])?;
            let result=json!({"revision":target,"paths":source::changes(&old,&new),"disk":fingerprint(&new),"head":head(db,"main")?});
            event(db,"workspace.synced",&s.actor,&result)?;Ok(result)
        })
    }
}
type Checkout=(String,Snapshot,Option<(String,Snapshot)>);
fn checkout(db:&Connection)->Result<Checkout>{
    let (rev,files,pending,data):(String,String,Option<String>,Option<String>)=db.query_row(
        "select revision,files,pending_revision,pending_files from checkout where id=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let pending=match(pending,data){(Some(r),Some(d))=>Some((r,serde_json::from_str(&d)?)),(None,None)=>None,_=>anyhow::bail!("incomplete checkout intent")};
    Ok((rev,serde_json::from_str(&files)?,pending))
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
