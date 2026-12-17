use std::collections::BTreeMap;
fn main()->anyhow::Result<()>{
 let base=std::path::Path::new("examples/four-banners");
 for file in std::env::args().skip(1){
    let meta:serde_json::Value=engine::project::json_file(file)?;
    let (_,archive)=engine::surfaces::local_source(base,meta["digest"].as_str().unwrap())?;
    for (name,data) in engine::surfaces::archive(&archive)?{
        if !name.to_lowercase().ends_with(".fbx"){continue}
        let scene=engine::fbx::load(&data)?;
        for n in &scene.nodes{
            let Some(mesh)=&n.mesh else{continue};
            println!("{} raw {:?}",n.element.name,n.geometry_to_world);
            if !mesh.skin_deformers.is_empty(){
               let c=&mesh.skin_deformers[0].clusters[0];
               let bind=ufbx::matrix_mul(&c.bind_to_world,&c.geometry_to_bone);
               println!("bind {bind:?}");
            }
            let mut areas: BTreeMap<usize,Vec<usize>>=BTreeMap::new();
            let mut parent=(0..mesh.vertices.len()).collect::<Vec<_>>();
            fn top(s:&[usize],mut i:usize)->usize{while s[i]!=i{i=s[i]}i}
            for f in &mesh.faces{
                let a=top(&parent,mesh.vertex_indices[f.index_begin as usize]as usize);
                for k in 1..f.num_indices{
                    let b=top(&parent,mesh.vertex_indices[(f.index_begin+k)as usize]as usize);parent[b]=a;
                }
            }
            for v in 0..parent.len(){areas.entry(top(&parent,v)).or_default().push(v);}
            let mut sections=areas.into_iter().collect::<Vec<_>>();sections.sort_by_key(|(_,x)|std::cmp::Reverse(x.len()));
            println!("{} parts",sections.len());
            for (_,list) in sections.iter().take(15){
                let mut lo=[100000;3];let mut hi=[-100000;3];
                for &i in list{
                   let v=ufbx::transform_position(&n.geometry_to_world,mesh.vertices[i]);
                   let xyz=[v.x*10.,-v.z*10.,v.y*10.];
                   for k in 0..3{lo[k]=lo[k].min(xyz[k].round()as i32);hi[k]=hi[k].max(xyz[k].round()as i32)}
                }
                println!("{} {} {:?} {:?}",list[0],list.len(),lo,hi)
            }
            let mut lo=[100000;2];let mut hi=[-100000;2];
            for v in &mesh.vertex_uv.values{let uv=[v.x,v.y];for k in 0..2{lo[k]=lo[k].min((uv[k]*1000.)as i32);hi[k]=hi[k].max((uv[k]*1000.)as i32)}}
            println!("uv {:?} {:?}",lo,hi);
            if !mesh.skin_deformers.is_empty(){
               for (i,&v) in mesh.vertices.iter().enumerate(){
                  let v=ufbx::transform_position(&n.geometry_to_world,v);
                  if -v.z>19.57&&v.y>10.3&&v.x.abs()<0.53{println!("{i} {:.2} {:.2} {:.2}",v.x,-v.z,v.y)}
               }
            }
        }
    }
 }
 Ok(())
}
