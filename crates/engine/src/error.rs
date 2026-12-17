//! Errors crossing a transport carry the same machine-readable code and recovery hint.
use anyhow::Result;
use serde_json::{Value,json};
use std::fmt;

#[derive(Debug)]
pub struct Fault(pub Value);
impl fmt::Display for Fault {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{write!(f,"{}",self.0)}
}
impl std::error::Error for Fault{}
pub fn fault<T>(code:&str, message:&str, mut detail:Value)->Result<T>{
    detail["code"]=json!(code);detail["message"]=json!(message);
    Err(Fault(detail).into())
}
pub fn message(op:&str,e:&anyhow::Error)->Value{
    let mut v=if let Some(err)=e.downcast_ref::<Fault>(){err.0.clone()}else{
        let s=format!("{e:#}");
        match serde_json::from_str::<Vec<world::Issue>>(&s){
            Ok(issues)=>json!({"code":"validation_failed","message":"Fix the source records and retry","issues":issues}),
            _=>json!({"code":"invalid_request","message":s})
        }
    };
    v["ok"]=json!(false);v["operation"]=json!(op);v
}
pub trait Args {
    fn text(&self,key:&str)->Result<&str>;
    fn opt(&self,key:&str)->Option<&str>;
    fn int(&self,key:&str,default:u32)->Result<u32>;
    fn flag(&self,key:&str)->bool;
}
impl Args for Value{
    fn text(&self,key:&str)->Result<&str>{self.opt(key).filter(|s|!s.is_empty()).ok_or_else(||anyhow::anyhow!("expected a nonempty string for {key}"))}
    fn opt(&self,key:&str)->Option<&str>{self.get(key).and_then(Value::as_str)}
    fn int(&self,key:&str,default:u32)->Result<u32>{
        match self.get(key){Some(v)=>u32::try_from(v.as_u64().ok_or_else(||anyhow::anyhow!("expected a positive integer for {key}"))?).map_err(Into::into),None=>Ok(default)}
    }
    fn flag(&self,key:&str)->bool{self.get(key).is_some_and(|v| v==true)}
}
pub fn id(name:&str)->Result<&str>{
    anyhow::ensure!(world::valid_id(name),"invalid ID {name:?}");Ok(name)
}
pub fn small(v:&Value)->Value{
    let b=serde_json::to_vec(v).unwrap_or_default();
    if b.len()>1024{json!({"digest":world::digest(&b),"bytes":b.len(),"abbreviated":true})}else{v.clone()}
}
/// Cursor ownership follows a logical query across CLI, MCP and scripts.
/// Canonicalize just the request, never the ordered objects in game state.
/// Removing keys by swap after sorting can reorder the remaining properties.
pub fn page_query(a: &Value, omit: &[&str]) -> Value {
    let mut query = crate::store::canonical_request(a);
    if let Some(object) = query.as_object_mut() {
        object.retain(|key, _| key != "cursor" && !omit.contains(&key.as_str()));
    }
    query
}

pub fn page(mut items:Vec<Value>,bind:&str,a:&Value)->Result<Value>{
    let total=items.len();
    let mut start=0;
    if let Some(token)=a.opt("cursor"){
        let Some((owner,index))=token.rsplit_once(':') else{anyhow::bail!("invalid cursor")};
        if owner!=bind{return fault("cursor_expired","Read the current revision or tick again",json!({"current":bind}))}
        start=index.parse::<usize>()?;anyhow::ensure!(start<=total,"invalid cursor position");
    }
    let limit=a.int("limit",25)?.clamp(1,250)as usize;
    let mut size=0;let mut n=0;
    for row in items.iter().skip(start).take(limit){
        let length=serde_json::to_vec(row)?.len();if n>0&&size+length>65536{break}
        size+=length;n+=1;
    }
    let end=start+n;
    let rows:Vec<_>=items.drain(start..end).collect();
    Ok(json!({"rows":rows,"total":total,"source":bind,"truncated":end<total,"cursor":(end<total).then(||format!("{bind}:{end}"))}))
}
#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn page_keys_canonicalize_nested_filters_without_changing_the_source() {
        let base = json!({"table":"actors","spec":[{"low":-1,"high":2}],"fields":["clip","id"],"limit":1});
        let next = json!({"limit":2,"cursor":"token","fields":["clip","id"],"spec":[{"high":2.0,"low":-1}],"table":"actors"});
        let saved = next.to_string();
        let digest = |v: &Value| world::fingerprint(&page_query(v, &["limit"]));
        assert_eq!(digest(&base), digest(&next));
        assert_ne!(page_query(&base,&[]), page_query(&next,&[]));
        assert_eq!(next.to_string(), saved);
        let mut changed = next;
        changed["fields"] = json!(["id", "clip"]);
        assert_ne!(digest(&base), digest(&changed));
        changed["fields"] = base["fields"].clone();
        changed["spec"][0]["high"] = json!(2.000001);
        assert_ne!(digest(&base), digest(&changed));
    }
}
