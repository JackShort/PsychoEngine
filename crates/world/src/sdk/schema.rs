//! Closed, bounded data contracts for persistent state, messages and component values.
//! Unknown schema keywords are errors, so a misspelled validation rule cannot silently vanish.
use crate::{Result,valid_id};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use std::collections::{BTreeMap,BTreeSet};

#[derive(Clone,Debug,Default,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Schema {
    #[serde(rename="type")]
    pub kind:String,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub properties:BTreeMap<String,Schema>,
    #[serde(skip_serializing_if="BTreeSet::is_empty")]
    pub required:BTreeSet<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub items:Option<Box<Schema>>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub minimum:Option<f64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub maximum:Option<f64>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub max_items:Option<usize>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub max_length:Option<usize>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub default:Option<Value>,
    #[serde(rename="enum",skip_serializing_if="Vec::is_empty")]
    pub choices:Vec<Value>,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub nullable:bool,
}
/// Where a value stands. Only an error writes it out.
#[derive(Clone,Copy)]
pub(super) enum Path<'a>{Root(&'a str),Field(&'a Path<'a>,&'a str),Item(&'a Path<'a>,usize)}
impl std::fmt::Display for Path<'_>{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        match self{
            Self::Root(name)=>f.write_str(name),
            Self::Field(of,name)=>write!(f,"{of}.{name}"),
            Self::Item(of,i)=>write!(f,"{of}[{i}]"),
        }
    }
}
impl Schema{
    pub fn definition(&self,path:&str,depth:usize)->Result<()>{
        if depth>12||self.properties.len()>4096||self.choices.len()>4096{return Err(format!("{path}: schema budget exceeded"))}
        let error=|msg:&str|Err(format!("{path}: {msg}"));
        if !self.required.iter().all(|k|self.properties.contains_key(k)){return error("unknown required property")}
        if self.kind!="object"&&!self.properties.is_empty(){return error("properties require an object schema")}
        if self.kind!="array"&&(self.items.is_some()||self.max_items.is_some()){return error("items and maxItems require an array schema")}
        if self.kind!="string"&&self.max_length.is_some(){return error("maxLength requires a string")}
        if !matches!(self.kind.as_str(),"number"|"integer")&&(self.minimum.is_some()||self.maximum.is_some()){return error("bounds require a numeric schema")}
        if self.minimum.zip(self.maximum).is_some_and(|(a,b)|a>b){return error("reversed bounds")}
        match self.kind.as_str(){
            "object"=>for (k,s) in &self.properties{
                if !valid_id(k){return error("invalid field ID")}
                s.definition(&format!("{path}.{k}"),depth+1)?
            },
            "array"=>{
                if self.max_items.unwrap_or(1024)>crate::budgets::SAFE_MAX_COUNT{return error("collection exceeds safe element limit")}
                self.items.as_deref().ok_or_else(||format!("{path}: array needs items"))?.definition(&format!("{path}[]"),depth+1)?
            }
            "number"|"integer"|"boolean"|"string"|"ref"|"vec2"|"vec3"|"quat"|"null"=>{},
            _=>return error("expected a supported schema type"),
        }
        if let Some(v)=&self.default{self.check(path,&mut v.clone())?;}
        Ok(())
    }
    pub fn check(&self,path:&str,v:&mut Value)->Result<()>{self.check_at(Path::Root(path),v)}
    fn check_at(&self,path:Path,v:&mut Value)->Result<()>{
        if v.is_null()&&self.nullable{return Ok(())}
        if !self.choices.is_empty()&&!self.choices.contains(v){return Err(format!("{path}: value is not in the declared enum"))}
        let valid=match self.kind.as_str(){
            "boolean"=>v.is_boolean(),
            "null"=>v.is_null(),
            "string"=>v.as_str().is_some_and(|s|s.len()<=self.max_length.unwrap_or(4096)),
            "number"|"integer"=>v.as_f64().is_some_and(|n|n.is_finite()&&
                (self.kind=="number"||(n.fract()==0.&&n.abs()<=9007199254740991.))&&
                self.minimum.is_none_or(|min|n>=min)&&self.maximum.is_none_or(|max|n<=max)),
            "ref"=>serde_json::from_value::<super::Handle>(v.clone()).is_ok_and(|h|valid_id(&h.world)&&valid_id(&h.id)&&h.generation>0),
            "vec2"|"vec3"|"quat"=>{
                let n=if self.kind=="vec2"{2}else if self.kind=="vec3"{3}else{4};
                v.as_array().is_some_and(|a|a.len()==n&&a.iter().all(|x|x.as_f64().is_some_and(f64::is_finite))
                    &&(n!=4||(a.iter().map(|x|x.as_f64().unwrap().powi(2)).sum::<f64>()-1.).abs()<0.001))
            },
            "array"=>{
                let Some(a)=v.as_array_mut() else{return Err(format!("{path}: expected array"))};
                if a.len()>self.max_items.unwrap_or(1024){return Err(format!("{path}: too many items"))}
                let s=self.items.as_deref().ok_or("array needs item schema")?;
                for(i,x) in a.iter_mut().enumerate(){s.check_at(Path::Item(&path,i),x)?}
                true
            },
            "object"=>{
                let Some(obj)=v.as_object_mut()else{return Err(format!("{path}: expected object"))};
                for(k,x) in obj.iter_mut(){
                    let s=self.properties.get(k).ok_or_else(||format!("{path}.{k}: undeclared property"))?;
                    s.check_at(Path::Field(&path,k),x)?;
                }
                // All of them are declared, so as many as that are all.
                if obj.len()<self.properties.len(){for(k,s)in &self.properties{
                    if obj.contains_key(k){continue}
                    if let Some(mut d)=s.default.clone(){s.check_at(Path::Field(&path,k),&mut d)?;obj.insert(k.clone(),d);}
                    else if self.required.contains(k){return Err(format!("{path}.{k}: missing required property"))}
                }}
                true
            },
            _=>false
        };
        if !valid{return Err(format!("{path}: expected {} within declared bounds",self.kind))}
        Ok(())
    }
    pub fn value(&self,path:&str,source:&Value)->Result<Value>{
        self.take(Path::Root(path),source.clone())
    }
    /// The same for a value that nobody else needs.
    pub(super) fn take(&self,path:Path,mut v:Value)->Result<Value>{
        if v.is_null()&&self.kind=="object"&&!self.nullable{v=self.default.clone().unwrap_or_else(||json!({}))}
        self.check_at(path,&mut v)?;
        Ok(v)
    }
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn nested_defaults_and_bounds(){
        let s:Schema=serde_json::from_value(json!({"type":"object","properties":{"items":{"type":"array","maxItems":1,
            "items":{"type":"object","properties":{"x":{"type":"number","minimum":1,"default":2}}}}},"required":["items"]})).unwrap();
        s.definition("save",0).unwrap();
        assert_eq!(s.value("save",&json!({"items":[{}]})).unwrap(),json!({"items":[{"x":2}]}));
        for value in [json!({}),json!({"items":[{},{}]}),json!({"items":[{"x":0}]}),json!({"items":[],"surprise":5})]{
            assert!(s.value("save",&value).is_err())
        }
    }
}
