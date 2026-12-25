//! How recorded numbers are spelled. `integrity` covers the JSON text of every input,
//! and JavaScript reads 1.0 and writes 1, so a recording must not depend on the difference.
use super::*;
use std::borrow::Cow;

/// Write whole numbers without a decimal point, as JavaScript does.
pub fn portable_numbers(value:&mut Value){
    match value{
        Value::Number(n) if n.is_f64()=>{
            let whole=n.as_f64().filter(|x|x.fract()==0.&&x.abs()<=9_007_199_254_740_991.);
            if let Some(x)=whole{*value=json!(x as i64)}
        }
        Value::Array(list)=>list.iter_mut().for_each(portable_numbers),
        Value::Object(map)=>map.values_mut().for_each(portable_numbers),
        _=>{}
    }
}
/// Whether two commands differ at most in how their numbers are spelled.
pub(super) fn same(a:&Command,b:&Command)->bool{
    let plain=|c:&Command|{let mut c=c.clone();portable_numbers(&mut c.input);c};
    a==b||plain(a)==plain(b)
}
fn decimal(value:&mut Value){
    match value{
        Value::Number(n)=>if let Some(x)=n.as_f64(){*value=json!(x)},
        Value::Array(list)=>list.iter_mut().for_each(decimal),
        _=>{}
    }
}
impl Recording{
    /// Whether nothing was changed since it was recorded.
    pub(super) fn intact(&self)->bool{
        let mut r=self.clone();r.integrity.clear();
        fingerprint(&r)==self.integrity
    }
    /// Undo a JSON tool's rewriting of an older recording. Players used to write
    /// parameters with a decimal point, and the desktop player wrote its axes that way
    /// too. A spelling is used only if it gives back the recorded `integrity`.
    pub fn as_written(&self)->Cow<'_,Self>{
        if self.intact(){return Cow::Borrowed(self)}
        for (axes,params) in [(true,true),(false,true),(true,false)]{
            let mut r=self.clone();
            for fields in r.inputs.iter_mut().filter_map(|c|c.input.as_object_mut()){
                for (key,value) in fields{
                    match key.as_str(){
                        "params"=>if params&&let Some(map)=value.as_object_mut(){map.values_mut().for_each(decimal)},
                        "uiEvents"|"triggers"|"xr"|"v"|"seats"=>{}
                        crate::network_view::VOTERS if value.is_array()=>{}
                        _=>if axes{decimal(value)},
                    }
                }
            }
            if r.intact(){return Cow::Owned(r)}
        }
        Cow::Borrowed(self)
    }
}
