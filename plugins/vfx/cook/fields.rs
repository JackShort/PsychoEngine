use super::*;
pub type Object=serde_json::Map<String,Value>;
pub fn obj<'a>(v:&'a Value,what:&str)->Check<&'a Object>{
    v.as_object().ok_or_else(||format!("{what}: expected object, got {}",brief(v)))
}
pub fn brief(v:&Value)->String{v.to_string().chars().take(96).collect()}
pub fn fields(v:&Value,fields:&str)->Check<()>{
    let map=obj(v,"fields")?;
    for k in map.keys(){
        if !fields.split_whitespace().any(|f|f==k){return Err(format!("{k}: unknown field, allowed fields {fields}"))}
    }
    Ok(())
}
pub fn string<'a>(v:&'a Value,k:&str)->Check<&'a str>{
    v[k].as_str().ok_or_else(||format!("{k}: expected a string, got {}",brief(&v[k])))
}
pub fn name(s:&str)->Check<&str>{
    if s.len()>63||s.is_empty()||!s.as_bytes()[0].is_ascii_alphabetic()
        ||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.-".contains(&b))||key(s)==0{
        Err(format!("invalid identifier {s:?}"))
    }else{Ok(s)}
}
pub fn text<'a>(v:&'a Value,k:&str,d:&'a str)->Check<&'a str>{
    if v.get(k).is_none(){Ok(d)}else{string(v,k)}
}
pub fn flag(v:&Value,k:&str)->Check<bool>{
    v.get(k).map_or(Ok(false),|x|x.as_bool().ok_or_else(||format!("{k}: expected boolean")))
}
pub fn selector(v:&Value,k:&str,choices:&str,d:&str)->Check<u32>{
    let s=text(v,k,d)?;
    choices.split_whitespace().position(|x|x==s).map(|x|x as u32)
        .ok_or_else(||format!("{k}: expected one of {choices}, got {s:?}"))
}
pub fn float(v:&Value,id:&str,low:f32,high:f32)->Check<f32>{
    v.as_f64().map(|n|n as f32).filter(|n|(low..=high).contains(n))
        .ok_or_else(||format!("{id}: expected a number in [{low},{high}], got {}",brief(v)))
}
pub fn num(v:&Value,k:&str,d:f32,low:f32,high:f32)->Check<f32>{
    v.get(k).map_or(Ok(d),|x|float(x,k,low,high))
}
pub fn uint(v:&Value,k:&str,d:u32,low:u32,high:u32)->Check<u32>{
    let n=v.get(k).map_or(Some(d as f64),Value::as_f64);
    n.filter(|n| (*n>=low as f64 && *n<=high as f64)&&(*n as u32 as f64)==*n)
        .map(|n|n as u32).ok_or_else(||format!("{k}: expected integer {low}..{high}, got {}",brief(&v[k])))
}
pub fn arr<'a>(v:&'a Value,k:&str,lo:usize,hi:usize)->Check<&'a [Value]>{
    if lo==0&&v.get(k).is_none(){return Ok(&[])}
    v[k].as_array().filter(|a|(lo..=hi).contains(&a.len())).map(|s|s.as_slice())
      .ok_or_else(||format!("{k}: expected {lo}..{hi} entries, got {}",brief(&v[k])))
}
pub fn vector<const N:usize>(x:&Value,k:&str)->Check<[f32;N]>{
    let a=x.as_array().filter(|a|a.len()==N).ok_or_else(||format!("{k}: expected vec{N}, got {}",brief(x)))?;
    let mut v=[0.;N];
    for i in 0..N{v[i]=float(&a[i],k,-1e5,1e5)?;}
    Ok(v)
}
pub fn xyz(v:&Value,k:&str,d:Vec3)->Check<Vec3>{
    v.get(k).map_or(Ok(d),|x|vector(x,k))
}
pub fn color(x:&Value)->Check<Vec4>{
    let c=if let Some(s)=x.as_str(){
        let s=s.strip_prefix('#').filter(|s|(s.len()==6||s.len()==8)&&s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or("sRGB literals require #rrggbb or #rrggbbaa")?;
        std::array::from_fn(|i|{
            if i*2>=s.len(){return 1.}
            let v=u8::from_str_radix(&s[i*2..i*2+2],16).unwrap() as f32/255.;
            if i==3{v}else if v<=0.04045{v/12.92}else{((v+0.055)/1.055).powf(2.4)}
        })
    }else{vector(x,"linear color")?};
    if c.iter().any(|n|*n<0.||*n>256.)||c[3]>1.{return Err("expected nonnegative HDR color with alpha <=1".into())}
    Ok(c)
}
pub fn seconds(x:&Value,k:&str)->Check<u32>{
    let d=num(x,k,0.,0.,86400.)?;
    let n=(60.*d).round();
    if (n/60.-d).abs()>0.0001{return Err(format!("{k}: expected time on a 60 Hz tick boundary"))}
    Ok(n as u32)
}
