use art::{scene::Geometry,landscape,Vec3};
fn details(g:&Geometry){
 let mut report=Vec::new();
 for c in &g.clusters{
   let mut longest=0.;
   let mut pair=[Vec3::ZERO;2];
   for f in g.mesh.indices[c.coarse[0]as usize..(c.coarse[0]+c.coarse[1])as usize].chunks_exact(3){
     for k in 0..3{
        let a=Vec3::from_array(g.mesh.verts[f[k]as usize].pos);
        let b=Vec3::from_array(g.mesh.verts[f[(k+1)%3]as usize].pos);
        if a.distance(b)>longest{longest=a.distance(b);pair=[a,b]}
     }
   }
   if longest>6.&&c.coarse[2]!=1001{
      report.push((longest,c.coarse[2],pair));
   }
 }
 report.sort_by(|a,b|b.0.total_cmp(&a.0));
 for item in report.iter().take(17){println!("{:?}",item)}
}
fn main(){
 let p=world::fixtures::example();let level=landscape::valley(&p,false); details(&level);
 let scenes=art::props::cook(&p,&Default::default()).unwrap();
 for (meta,bytes) in scenes.index.pages.iter().zip(scenes.pages.iter()){
   let g=Geometry::decode(meta,bytes).unwrap(); details(&g)
 }
}
