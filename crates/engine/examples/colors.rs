use engine::{project,surfaces};
fn main()->anyhow::Result<()>{
 for name in std::env::args().skip(1){
    let a:serde_json::Value=project::json_file(name)?;
    let (_,bytes)=surfaces::local_source(std::path::Path::new("examples/four-banners"),a["digest"].as_str().unwrap())?;
    for(n,b) in surfaces::archive(&bytes)?{
       if !["Base_color","Opacity","_B-O.","_Opacity","_Albedo","_A.","_B.","BasicColor"].iter().any(|x|n.contains(x)){continue}
       let m=surfaces::rgba(&b)?;
       let mut l=[0u64;4];let mut total=0;
       for p in m.pixels().step_by(13){if p[3]>32{for i in 0..4{l[i]+=p.0[i]as u64}total+=1}}
       println!("{} {:?} {:?}",n,l.map(|x|x/total.max(1)),m.dimensions());
       if !n.contains("Base_color")&&!n.contains("BasicColor"){
          for j in 0..16{
           for i in 0..48{
             let mut sum=0;
             for t in 0..16{
               let pix=m.get_pixel((i*4+t%4)*m.width()/(48*4),(j*4+t/4)*m.height()/(16*4));
               sum+=pix[if n.contains("Opacity"){0}else{3}]as usize;
             }
             print!("{}",b" .,-+!#@$"[sum/500]as char);
           }
           println!()
          }
       }
    }
 }
 Ok(())
}
