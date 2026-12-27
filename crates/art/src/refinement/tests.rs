use super::*;
use serde_json::json;

fn group() -> Group {
    let root=Node{min:[-1.;3],max:[1.;3],error:0.5,geometry:[0,6,3],children:[1,2]};
    let mut child=Node{geometry:[32,0,3],error:0.,children:[0,0],..root};
    child.max[0]=0.;
    let other=Node{geometry:[32,3,3],min:[0.,-1.,-1.],error:0.,children:[0,0],..root};
    Group{pixels:1.,roots:1,nodes:vec![root,child,other],..Default::default()}
}

#[test]
fn emergency_spans_are_bounded_by_the_foundation_root_and_children(){
    let mut g=group();
    g.support=vec![[9,3]];
    let lengths=BTreeMap::from([(0,12),(32,6)]);
    g.validate([6,3],&lengths).unwrap();
    assert_eq!(g.capacity(),6);
    assert_eq!(g.support_indices(),3);
    let mut vertices=[crate::visual::ModelVertex::default();4];
    let indices=[0,1,2,0,1,2,0,1,2,1,2,3];
    verify(std::slice::from_ref(&g),0,&vertices,&indices).unwrap();
    vertices[3].pos[1]=2.;
    assert!(verify(std::slice::from_ref(&g),0,&vertices,&indices).is_err());
    let before=BTreeMap::from([(0,9),(32,6)]);
    assert!(g.validate([6,3],&before).is_err());
    let wide=BTreeMap::from([(0,24),(32,6)]);
    for spans in [vec![[8,3]],vec![[9,1]],vec![[9,6]],vec![[9,0]],vec![[9,3],[12,3]]]{
        g.support=spans;
        assert!(g.validate([6,3],&wide).is_err());
    }
}

#[test]
fn validate_controls_and_residency_manifest(){
    let options=Settings::resolve(&json!({"clustered":{"pixelError":0.2,"pageKiB":128}})).unwrap().unwrap();
    assert_eq!((options.page_kib,options.leaf_triangles),(128,192));
    assert!(Settings::resolve(&json!({"clustered":false})).unwrap().is_none());
    for invalid in [json!(-1),json!({"leafTriangles":24}),json!({"pixels":2}),json!({"pageKiB":4096}),json!({"pixelError":0})]{
        assert!(Settings::resolve(&json!({"clustered":invalid})).is_err());
    }
    let lengths=BTreeMap::from([(0,9),(32,6),(33,6)]);
    let g=group();
    g.validate([6,3],&lengths).unwrap();
    assert_eq!(g.capacity(),6);
    fn reject(op:impl FnOnce(&mut Group),lengths:&BTreeMap<u32,u32>){
        let mut tree=group();
        op(&mut tree);
        assert!(tree.validate([6,3],lengths).is_err(),"{tree:?}");
    }
    reject(|g|g.nodes[0].geometry[1]=3,&lengths);
    reject(|g|g.nodes[0].geometry[2]=6,&lengths);
    reject(|g|g.nodes[0].children[0]=0,&lengths);
    reject(|g|g.nodes[0].children[1]=1,&lengths);
    reject(|g|g.nodes[2].geometry[0]=33,&lengths);
    reject(|g|g.nodes[1].geometry[1]=u32::MAX,&lengths);
    reject(|g|g.nodes[1].min[0]=-1.1,&lengths);
    reject(|g|g.nodes[1].error=2.,&lengths);
    reject(|g|g.nodes[1].children=[0,2],&lengths);
    reject(|g|g.nodes[1].max[2]=f32::NAN,&lengths);
    let listing=[Page{id:32,visual_indices:6,..Default::default()}];
    let expected=BTreeSet::from([32]);
    assert_eq!(pages(&[group()],&listing,true).unwrap(),expected);
    let page = |id| Page { id, visual_indices: 6, ..Default::default() };
    for ids in [[30, 32, 34], [34, 32, 30], [32, 32, 33]] {
        assert_eq!(pages(&[group()], &ids.map(page), true).unwrap(), expected);
    }
    for ids in [[31, 33], [31, 30], [30, 31]] {
        assert_eq!(pages(&[group()], &ids.map(page), true).unwrap_err(), "unknown cluster page");
    }
    assert!(pages(&[group(),group()],&listing,true).is_err());
    assert!(pages(&[group()],&listing,false).is_err());
    let mut overlap=group();
    overlap.nodes[2].geometry[1]=0;
    assert!(pages(&[overlap],&listing,true).is_err());
    let mut vertices=[crate::visual::ModelVertex::default();3];
    verify(&[group()],32,&vertices,&[0,1,2,0,1,2]).unwrap();
    vertices[1].pos[0]=0.25;
    assert!(verify(&[group()],32,&vertices,&[0,1,2,0,1,2]).is_err());
}

#[cfg(feature="cook")]
pub(crate) mod cooker{
 use super::*;
 use crate::{Vec2,visual::{ModelVertex,Imported,Piece,Stream},scene::{Geometry,Manifest}};

 pub(crate) fn grid() -> Imported {
    grid_of(64,48)
 }
 fn grid_of(wide:u32,high:u32) -> Imported {
    // Corner-expanded input with duplicated positions on a discontinuous
    // UV seam. The two charts have a common, unbroken geometric border.
    let mut source=Imported::default();
    let mesh=&mut source.stream;
    for y in 0..high{
        for x in 0..wide{
            for (dx,dy) in [(0,0),(1,0),(1,1),(1,1),(0,1),(0,0)]{
                let u=(x+dx)as f32/wide as f32;
                let v=(y+dy)as f32/high as f32;
                let height=(u*14.).sin()*(v*12.).cos()*0.02;
                let uv=Vec2::new(if x*2>=wide{2.*u-1.}else{2.*u},v);
                mesh.indices.push(mesh.vertices.len()as u32);
                mesh.vertices.push(ModelVertex::new(Vec3::new(u,v,height),Vec3::Z,uv));
            }
        }
    }
    source.model.source="panels".into();
    source.model.pieces.push(Piece::measure(mesh,0).unwrap());
    source
 }

 /// The grid bent by two joints, the second taking over past a quarter of
 /// its width.
 fn skinned()->Imported{
    let mut source=grid();
    for v in &mut source.stream.vertices{
        let w=((v.pos[0]-0.15)*5.).clamp(0.,1.);
        let second=(w*255.).round() as u8;
        v.joints=[0,1,0,0];
        v.weights=[255-second,second,0,0];
    }
    source.model.pieces[0].skin=Some(0);
    source.model.rig.nodes=vec![Default::default(),Default::default()];
    source.model.rig.skins.push(world::visual::evaluator::Skin{joints:vec![0,1],inverse:vec![crate::Mat4::IDENTITY.to_cols_array();2]});
    source
 }

 /// The next cook takes what it can from the shelf, writes the same files as
 /// one without it, and makes only the model that changed.
 #[test]
 fn a_cook_makes_only_the_model_that_changed(){
    let mut p=scene();
    p.assets.insert("other".into(),p.assets["panels"].clone());
    let mut e=p.scene.entities[0].clone();
    e.id="other".into();
    e.components.visual.as_mut().unwrap().asset=Some("other".into());
    p.scene.entities.push(e);
    let other=|height:f32|{
        let mut m=grid();
        m.stream.vertices.iter_mut().for_each(|v|v.pos[2]*=height);
        m.model.pieces[0]=Piece::measure(&m.stream,0).unwrap();
        m
    };
    let make=|height:f32,shelf:&dyn crate::work::Shelf|{
        let models=BTreeMap::from([("panels".to_owned(),grid()),("other".to_owned(),other(height))]);
        let made=crate::props::cook_with_surfaces(&p,&BTreeMap::new(),models,None,usize::MAX,shelf).unwrap();
        assert_eq!(made.index.visuals.hierarchy.len(),2);
        (serde_json::to_vec(&made.index).unwrap(),made.pages)
    };
    let drawer=crate::work::Drawer::default();
    let fresh=[2.,3.].map(|height|make(height,&crate::work::Bare));
    assert!(fresh[0]!=fresh[1]);
    for (height,counts) in [(2.,(2,0)),(2.,(0,2)),(3.,(1,1)),(2.,(0,2))]{
        assert!(make(height,&drawer)==fresh[usize::from(height==3.)],"{height}");
        assert_eq!(drawer.count(),counts,"{height}");
    }
    // A damaged part is made again.
    drawer.0.lock().unwrap().0.values_mut().for_each(|part|part.truncate(part.len()/2));
    assert!(make(2.,&drawer)==fresh[0]);
    assert_eq!(drawer.count().0,2);
 }

 #[test]
 fn skinned_nodes_bound_every_joint_and_keep_weights_where_the_dominant_joint_changes(){
    let source=skinned();
    let mesh=&source.stream;
    let settings=Settings{leaf_triangles:96,skinned:true,..Default::default()};
    let tree=builder::build(&mesh.vertices,&mesh.indices,200,settings,0,0).unwrap();
    let g=&tree.group;
    assert_eq!(g.bones.len(),g.nodes.len());
    for (i,node) in g.nodes.iter().enumerate(){
        // Each joint's box holds every vertex of the node that it weights.
        for &id in &tree.indices[i]{
            let v=&mesh.vertices[id as usize];
            for (j,w) in v.joints.iter().zip(v.weights){
                if w==0{continue}
                let b=g.bones[i].iter().find(|b|b.0==*j).unwrap();
                assert!((0..3).all(|k|b.1[k]<=v.pos[k]&&v.pos[k]<=b.2[k]));
            }
        }
        for c in node.child_range(){
            assert!(g.bones[c].iter().all(|child|g.bones[i].iter().any(|b|b.contains(child))));
        }
    }
    // Every position where the dominant joint changes along a source edge
    // survives in the roots, and so at every coarser level.
    let dominant=|i:u32|{let v=&mesh.vertices[i as usize];if v.weights[1]>v.weights[0]{1}else{0}};
    let mut kept=BTreeSet::new();
    for f in mesh.indices.chunks_exact(3){
        for k in 0..3{
            let (a,b)=(f[k],f[(k+1)%3]);
            if dominant(a)!=dominant(b){
                kept.insert(mesh.vertices[a as usize].pos.map(f32::to_bits));
                kept.insert(mesh.vertices[b as usize].pos.map(f32::to_bits));
            }
        }
    }
    let roots=tree.indices[..g.roots as usize].iter().flatten().map(|&i|mesh.vertices[i as usize].pos.map(f32::to_bits)).collect::<BTreeSet<_>>();
    assert!(!kept.is_empty()&&kept.is_subset(&roots));
 }

 #[test]
 fn skinned_models_cook_with_bones_and_reject_missing_or_shrunken_ones(){
    let mut manifest=Manifest::default();
    let mut base=Stream::default();
    let models=BTreeMap::from([("panels".to_owned(),skinned())]);
    let details=crate::visual::compile(&scene(),&BTreeMap::new(),models,&mut manifest.visuals,&mut base).unwrap();
    let page=|id,g:&Stream|Page{id,visual_vertices:g.vertices.len()as u32,visual_indices:g.indices.len()as u32,..Default::default()};
    manifest.pages.push(page(0,&base));
    manifest.pages.extend(details.iter().map(|(&id,g)|page(id,g)));
    assert!(manifest.visuals.conventional.is_empty(),"{:?}",manifest.visuals.conventional);
    let g=&manifest.visuals.hierarchy[0];
    assert_eq!((g.bones.len(),g.joints()),(g.nodes.len(),2));
    validate_models(&manifest,&base).unwrap();
    let json=serde_json::to_value(&manifest).unwrap();
    let mut broken:Manifest=serde_json::from_value(json.clone()).unwrap();
    // A parent box that no longer holds its child's.
    let child=broken.visuals.hierarchy[0].nodes[0].children[0] as usize;
    broken.visuals.hierarchy[0].bones[0][0].2[0]=broken.visuals.hierarchy[0].bones[child][0].2[0]-0.01;
    assert!(validate_models(&broken,&base).is_err());
    let mut broken:Manifest=serde_json::from_value(json.clone()).unwrap();
    broken.visuals.hierarchy[0].bones.clear();
    assert!(validate_models(&broken,&base).is_err());
    let mut broken:Manifest=serde_json::from_value(json).unwrap();
    broken.visuals.hierarchy[0].bones[0].push(Bone(7,[0.;3],[0.;3]));
    assert!(validate_models(&broken,&base).is_err());
 }

 #[test]
 fn cutout_levels_keep_their_surface_and_texture_area(){
    // A deeper ripple than the plain grid, so flattening would lose area.
    let mut source=grid();
    for v in &mut source.stream.vertices{
        v.pos[2]=(v.pos[0]*9.).sin()*(v.pos[1]*7.).cos()*0.05;
    }
    let mesh=&source.stream;
    let area=|ids:&[u32]|ids.chunks_exact(3).fold([0f64;2],|s,t|{
        let v=[t[0],t[1],t[2]].map(|i|&mesh.vertices[i as usize]);
        let [a,b,c]=v.map(|v|Vec3::from(v.pos).as_dvec3());
        let [p,q,r]=v.map(|v|glam::dvec2(v.uv[0] as f64,v.uv[1] as f64));
        [s[0]+0.5*(b-a).cross(c-a).length(),s[1]+0.5*(q-p).perp_dot(r-p).abs()]
    });
    let within=|a:[f64;2],b:[f64;2]|(a[0]-b[0]).abs()<=0.015*b[0]&&(a[1]-b[1]).abs()<=0.005*b[1];
    let settings=Settings{leaf_triangles:96,cutout:true,..Default::default()};
    let tree=builder::build(&mesh.vertices,&mesh.indices,200,settings,0,0).unwrap();
    let g=&tree.group;
    let roots=tree.indices[..g.roots as usize].concat();
    // Still a hierarchy, and every level keeps what its children cover.
    assert!(roots.len()*2<mesh.indices.len());
    for (i,node) in g.nodes.iter().enumerate(){
        if node.children[1]==0{continue}
        let children=node.child_range().flat_map(|j|tree.indices[j].iter().copied()).collect::<Vec<_>>();
        assert!(within(area(&tree.indices[i]),area(&children)),"node {i}");
    }
    for (apex,_) in &tree.apex{assert!(within(area(apex),area(&roots)));}
    // Each step's bound holds against the source too, within one per level.
    let depth=g.nodes.iter().map(|n|n.children[1]).filter(|&n|n>0).count().min(8) as f64;
    let [whole,texture]=area(&mesh.indices);
    let [kept,mapped]=area(&roots);
    assert!((kept-whole).abs()<=0.015*depth*whole&&(mapped-texture).abs()<=0.005*depth*texture);
    // Foliage/cutout density measurement classifies all cutout leaves as dense
    // and reports a finite SW visbuffer transition distance.
    let density = builder::ClusterDensity::measure(&mesh.vertices, &tree, true);
    assert!(density.leaf_count > 0 && density.total_leaf_triangles == mesh.indices.len() / 3);
    assert_eq!(density.foliage_dense_leaves, density.leaf_count);
    assert!(density.mean_triangle_area > 0.0 && density.mean_edge_length > 0.0);
    assert!(density.sw_threshold_distance_m > 0.0 && density.sw_threshold_distance_m.is_finite());

    // Dense micro-triangle rigid meshes also cross the micro-triangle density threshold.
    let rigid_density = builder::ClusterDensity::measure(&mesh.vertices, &tree, false);
    assert_eq!(rigid_density.leaf_count, density.leaf_count);
    assert!(rigid_density.foliage_dense_leaves > 0);
 }

 fn boundary(mesh:&Stream, indices:&[u32])->BTreeMap<([u32;3],[u32;3]),i32>{
    let mut edges=BTreeMap::new();
    for face in indices.chunks_exact(3){
       for k in 0..3{
           let key=|i:usize|mesh.vertices[face[i] as usize].pos.map(f32::to_bits);
           let (a,b)=(key(k),key((k+1)%3));
           if a!=b{*edges.entry((a.min(b),a.max(b))).or_default()+=if a<b{1}else{-1}}
       }
    }
    edges.retain(|_,v|*v!=0);
    edges
 }

 #[test]
 fn deterministic_multilevel_cuts_lock_shared_edges_and_restore_all_triangles(){
    let source=grid();
    let mesh=&source.stream;
    let settings=Settings{leaf_triangles:96,..Default::default()};
    let build=|threads|builder::build_on(threads,&mesh.vertices,&mesh.indices,200,settings,0,0).unwrap();
    let tree=build(1);
    let again=build(8);
    assert_eq!(tree.indices,again.indices);
    assert!(!tree.apex.is_empty()&&tree.apex==again.apex);
    assert_eq!(serde_json::to_value(&tree.group).unwrap(),serde_json::to_value(&again.group).unwrap());
    assert_eq!(tree.group.capacity(),mesh.indices.len());
    let root=tree.group.roots as usize;
    assert!(tree.group.nodes.len()>root*5);
    assert!(tree.indices[..root].iter().map(Vec::len).sum::<usize>()<mesh.indices.len()/2);
    let mut bases=vec![];
    let mut leaves=vec![];
    for(i,node)in tree.group.nodes.iter().enumerate(){
        if i<root{bases.extend_from_slice(&tree.indices[i])}
        if node.children[1]==0{
            leaves.extend_from_slice(&tree.indices[i]);
            continue
        }
        let detail=node.child_range().flat_map(|j|tree.indices[j].iter().copied()).collect::<Vec<_>>();
        assert_eq!(boundary(mesh,&tree.indices[i]),boundary(mesh,&detail));
        assert!(detail.len()>=tree.indices[i].len());
    }
    assert_eq!(boundary(mesh,&bases),boundary(mesh,&leaves));
    // The apex keeps the group's outer border exactly, so it meets a
    // neighbour at any level. Each level is coarser and no more exact.
    assert!(!tree.apex.is_empty()&&tree.apex.len()<=MAX_APEX,"the grid simplifies as a whole");
    assert!(tree.apex[0].0.len()*4<=mesh.indices.len());
    let (mut last,mut worst)=(mesh.indices.len(),0f32);
    for (apex,error) in &tree.apex{
        assert_eq!(boundary(mesh,apex),boundary(mesh,&bases));
        assert!(apex.len()*4<=last*3&&*error>=worst);
        (last,worst)=(apex.len(),*error);
    }
    assert!(last<bases.len(),"the last level is coarser than the roots");
    // Each original face appears exactly once in the complete leaf cut.
    // Compare full vertex records, including both copies of the UV seam.
    let faces=|indices:&[u32]|{
        let mut list=indices.chunks_exact(3).map(|f|{
            [f[0],f[1],f[2]].map(|id|bytemuck::bytes_of(&mesh.vertices[id as usize]).to_vec())
        }).collect::<Vec<_>>();
        list.sort_unstable();
        list
    };
    assert_eq!(faces(&leaves),faces(&mesh.indices));
 }

 /// A box with a normal, a texture lane and paint of its own on each face,
 /// so no two faces share a vertex.
 fn crate_box(mesh:&mut Stream,at:Vec3,size:Vec3,lane:f32,paint:u8){
    for axis in 0..3{
        for side in [0.,1.]{
            let (u,v)=(Vec3::AXES[(axis+1)%3],Vec3::AXES[(axis+2)%3]);
            let n=Vec3::AXES[axis]*(side*2.-1.);
            let first=mesh.vertices.len() as u32;
            for (a,b) in [(0.,0.),(1.,0.),(1.,1.),(0.,1.)]{
                let mut vertex=ModelVertex::new(at+size*(Vec3::AXES[axis]*side+u*a+v*b),n,Vec2::new(0.,lane));
                vertex.color=[paint,paint,paint,255];
                mesh.vertices.push(vertex);
            }
            let quad=if side==1.{[0,1,2,0,2,3]}else{[0,2,1,0,3,2]};
            mesh.indices.extend(quad.map(|k|first+k));
        }
    }
 }

 #[test]
 fn hard_edges_and_paint_collapse_while_texture_seams_hold(){
    // Steps of one block each, every face split from its neighbours by its
    // normal and its paint. The two halves differ in texture as well.
    let mut mesh=Stream::default();
    let (w,h)=(48i32,48i32);
    let height=|x:i32,y:i32|if x<0||y<0||x>=w||y>=h{0.}else{1.+((x*7+y*13)%5) as f32*0.004};
    let quad=|mesh:&mut Stream,p:[Vec3;4],lane:f32,paint:u8|{
        let n=(p[1]-p[0]).cross(p[2]-p[0]).normalize();
        let first=mesh.vertices.len() as u32;
        for at in p{
            let mut v=ModelVertex::new(at,n,Vec2::new(0.,lane));
            v.color=[paint,paint,paint,255];
            mesh.vertices.push(v);
        }
        mesh.indices.extend([0,1,2,0,2,3].map(|k|first+k));
    };
    for y in 0..h{
        for x in 0..w{
            let (z,lane,paint)=(height(x,y),if x<w/2{0.}else{256.},90+((x*31+y*17)%90) as u8);
            let c=|a:i32,b:i32,z:f32|Vec3::new((x+a) as f32*0.1,(y+b) as f32*0.1,z);
            quad(&mut mesh,[c(0,0,z),c(1,0,z),c(1,1,z),c(0,1,z)],lane,paint);
            for (a,b,next) in [([1,0],[1,1],height(x+1,y)),([1,1],[0,1],height(x,y+1))]{
                if next!=z{quad(&mut mesh,[c(a[0],a[1],z),c(a[0],a[1],next),c(b[0],b[1],next),c(b[0],b[1],z)],lane,paint)}
            }
        }
    }
    let tree=builder::build(&mesh.vertices,&mesh.indices,64,Settings::default(),0,0).unwrap();
    let (least,error)=tree.apex.last().unwrap();
    assert!(least.len()*12<mesh.indices.len(),"{} of {} indices at {error}",least.len(),mesh.indices.len());
    assert!(*error<0.3);
    for ids in tree.indices.iter().chain(tree.apex.iter().map(|a|&a.0)){
        for face in ids.chunks_exact(3){
            let lane=|k:usize|mesh.vertices[face[k] as usize].uv[1];
            assert!(lane(0)==lane(1)&&lane(1)==lane(2),"a triangle spans two textures");
        }
    }
 }

 #[test]
 fn a_seam_holds_where_the_texture_is_laid_out_once_and_goes_where_it_repeats(){
    // Rows of finely divided flat panels that meet, a chart each. They lie
    // side by side in the texture or all on the same tile.
    let wall=|tiled:bool|{
        let mut mesh=Stream::default();
        let (n,panels)=(8u32,16u32);
        for j in 0..panels*panels{
            let (x,y,first)=(j%panels,j/panels,mesh.vertices.len() as u32);
            for k in 0..=n{
                for i in 0..=n{
                    let (u,v)=(i as f32/n as f32,k as f32/n as f32);
                    let at=Vec2::new(u,v)*0.9+if tiled{Vec2::ZERO}else{Vec2::new(x as f32,y as f32)};
                    mesh.vertices.push(ModelVertex::new(Vec3::new(x as f32+u,y as f32+v,0.),Vec3::Z,at));
                }
            }
            for k in 0..n{
                for i in 0..n{
                    let a=first+k*(n+1)+i;
                    mesh.indices.extend([a,a+1,a+n+2,a+n+2,a+n+1,a]);
                }
            }
        }
        let tree=builder::build(&mesh.vertices,&mesh.indices,64,Settings::default(),0,0).unwrap();
        for ids in &tree.apex{assert_eq!(boundary(&mesh,&ids.0),boundary(&mesh,&mesh.indices),"the rim holds");}
        tree.apex.last().unwrap().0.len()/3
    };
    let (once,tiled)=(wall(false),wall(true));
    assert!(once>=2*16*16,"{once} triangles for 256 charts");
    // The rim alone takes some 510.
    assert!(tiled*5<once*3,"{tiled} triangles on a tile and {once} apart");
 }

 #[test]
 fn a_loose_piece_goes_once_its_size_is_within_the_error(){
    // Boxes from 2 cm to 1 m on a slab, and one far away on its own.
    let mut mesh=Stream::default();
    crate_box(&mut mesh,Vec3::new(0.,0.,-1.),Vec3::new(40.,40.,1.),0.,120);
    let mut sizes=vec![40f32];
    for k in 0..400{
        let size=0.02*50f32.powf((k%40) as f32/39.);
        crate_box(&mut mesh,Vec3::new(1.+(k%20) as f32*1.9,1.+(k/20) as f32*1.9,0.),Vec3::splat(size),0.,60);
        sizes.push(size);
    }
    crate_box(&mut mesh,Vec3::new(20.,20.,30.),Vec3::splat(0.02),0.,200);
    let alone=sizes.len();
    let tree=builder::build(&mesh.vertices,&mesh.indices,64,Settings::default(),0,0).unwrap();
    assert!(tree.apex.last().unwrap().1>=1.,"the levels reach past the largest box");
    let mut dropped=0;
    for (ids,error) in &tree.apex{
        // Twenty-four vertices to a box.
        let mut left=vec![false;alone+1];
        for &i in ids{left[i as usize/24]=true}
        assert!(left[alone],"a piece with nothing near it stays");
        for (k,&size) in sizes.iter().enumerate(){
            // The box's middle side, within rounding.
            assert!(left[k]||size<=error*1.001,"a box of {size} went at {error}");
            dropped+=usize::from(!left[k]);
        }
    }
    assert!(dropped>400);
    // A cutout's pieces are the cards that cover its picture.
    let settings=Settings{cutout:true,..Default::default()};
    if let Some(tree)=builder::build(&mesh.vertices,&mesh.indices,64,settings,0,0){
        let roots=tree.indices[..tree.group.roots as usize].iter().flatten().collect::<Vec<_>>();
        for ids in std::iter::once(roots).chain(tree.apex.iter().map(|a|a.0.iter().collect())){
            let left=ids.into_iter().map(|i|i/24).collect::<std::collections::BTreeSet<_>>();
            assert_eq!(left.len(),alone+1);
        }
    }
 }

 #[test]
 fn a_model_is_clustered_only_when_its_settings_ask(){
    // A connected grid of 81,920 triangles placed eight times, past every
    // size the guidance names.
    let dense=||{
        let mut source=Imported::default();
        let mesh=&mut source.stream;
        let (w,h)=(256u32,160u32);
        for y in 0..=h{
            for x in 0..=w{
                let (u,v)=(x as f32/w as f32,y as f32/h as f32);
                mesh.vertices.push(ModelVertex::new(Vec3::new(u,v,(u*14.).sin()*(v*12.).cos()*0.02),Vec3::Z,Vec2::new(u,v)));
            }
        }
        for y in 0..h{
            for x in 0..w{
                let i=y*(w+1)+x;
                mesh.indices.extend([i,i+1,i+w+2,i+w+2,i+w+1,i]);
            }
        }
        source.model.source="panels".into();
        source.model.pieces.push(Piece::measure(mesh,0).unwrap());
        source
    };
    let compile=|p:&world::Project,model:Imported|{
        let mut m=Manifest::default();
        let mut base=Stream::default();
        let details=crate::visual::compile(p,&BTreeMap::new(),BTreeMap::from([("panels".to_owned(),model)]),&mut m.visuals,&mut base).unwrap();
        (m,base,details)
    };
    let with=|settings:serde_json::Value|{
        let mut p=scene();
        let copy=p.scene.entities[0].clone();
        p.scene.entities=(0..8).map(|k|world::Entity{id:format!("p{k}"),..copy.clone()}).collect();
        p.assets.get_mut("panels").unwrap().settings=settings;
        p
    };
    // With no clustered key it keeps its conventional levels, byte for
    // byte what turning clusters off cooks.
    let (unasked,base,details)=compile(&with(json!({})),dense());
    assert!(unasked.visuals.hierarchy.is_empty());
    assert_eq!(unasked.visuals.conventional[&0],"not requested");
    assert_eq!(unasked.visuals.slots,[0;8]);
    let (off,off_base,off_details)=compile(&with(json!({"clustered":false})),dense());
    assert_eq!(off.visuals.conventional[&0],"disabled");
    assert_eq!(serde_json::to_value(&unasked.visuals.models).unwrap(),serde_json::to_value(&off.visuals.models).unwrap());
    let bytes=|s:&Stream|[bytemuck::cast_slice::<_,u8>(&s.vertices).to_vec(),bytemuck::cast_slice::<_,u8>(&s.indices).to_vec()];
    assert_eq!(bytes(&base),bytes(&off_base));
    assert_eq!(details.keys().collect::<Vec<_>>(),off_details.keys().collect::<Vec<_>>());
    assert!(details.iter().all(|(id,page)|bytes(page)==bytes(&off_details[id])));
    // A small model with no key stays conventional too.
    assert_eq!(compile(&with(json!({})),grid()).0.visuals.conventional[&0],"not requested");
    // Asking builds the hierarchy whatever the size.
    let (asked,_,_)=compile(&with(json!({"clustered":true})),grid());
    assert_eq!(asked.visuals.hierarchy.len(),1);
    assert!(asked.visuals.conventional.is_empty(),"{:?}",asked.visuals.conventional);
    // An invalid request is refused, not quietly dropped.
    let mut m=Manifest::default();
    assert!(crate::visual::compile(&with(json!({"clustered":{"pageKiB":4}})),&BTreeMap::new(),
        BTreeMap::from([("panels".to_owned(),grid())]),&mut m.visuals,&mut Stream::default()).is_err());
 }

 #[test]
 fn auto_clustering_activates_only_when_model_and_scene_meet_advice_thresholds(){
    let dense=||{
        let mut source=Imported::default();
        let mesh=&mut source.stream;
        let (w,h)=(256u32,160u32); // 81,920 tris >= ADVICE_MODEL_TRIANGLES (65,536)
        for y in 0..=h{
            for x in 0..=w{
                let (u,v)=(x as f32/w as f32,y as f32/h as f32);
                mesh.vertices.push(ModelVertex::new(Vec3::new(u,v,(u*14.).sin()*(v*12.).cos()*0.02),Vec3::Z,Vec2::new(u,v)));
            }
        }
        for y in 0..h{
            for x in 0..w{
                let i=y*(w+1)+x;
                mesh.indices.extend([i,i+1,i+w+2,i+w+2,i+w+1,i]);
            }
        }
        source.model.source="panels".into();
        source.model.pieces.push(Piece::measure(mesh,0).unwrap());
        source
    };
    let compile=|p:&world::Project,model:Imported|{
        let mut m=Manifest::default();
        let mut base=Stream::default();
        let _=crate::visual::compile(p,&BTreeMap::new(),BTreeMap::from([("panels".to_owned(),model)]),&mut m.visuals,&mut base).unwrap();
        m
    };
    let with=|copies:usize,settings:serde_json::Value|{
        let mut p=scene();
        let copy=p.scene.entities[0].clone();
        p.scene.entities=(0..copies).map(|k|world::Entity{id:format!("p{k}"),..copy.clone()}).collect();
        p.assets.get_mut("panels").unwrap().settings=settings;
        p
    };
    // Small model with clustered:"auto" stays conventional even with many copies.
    let small=compile(&with(8,json!({"clustered":"auto"})),grid());
    assert!(small.visuals.hierarchy.is_empty());
    assert_eq!(small.visuals.conventional[&0],"below cluster threshold");
    // Dense model placed once (81,920 < 262,144 scene dense tris) stays conventional.
    let light=compile(&with(1,json!({"clustered":"auto"})),dense());
    assert!(light.visuals.hierarchy.is_empty());
    assert_eq!(light.visuals.conventional[&0],"below cluster threshold");
    // Dense model placed four times (327,680 >= 262,144) automatically clusters.
    let heavy=compile(&with(4,json!({"clustered":"auto"})),dense());
    assert_eq!(heavy.visuals.hierarchy.len(),1);
    assert!(heavy.visuals.conventional.is_empty(),"{:?}",heavy.visuals.conventional);
 }

 #[test]
 fn a_scenery_prototype_is_clustered_only_when_its_settings_ask(){
    let sheet=|w:u32,h:u32|{
        let mut mesh=crate::Mesh::default();
        for y in 0..=h{
            for x in 0..=w{
                let (u,v)=(x as f32/w as f32,y as f32/h as f32);
                mesh.verts.push(crate::Vertex{pos:[u,v,(u*14.).sin()*(v*12.).cos()*0.02],normal:[0,0,127,0],
                    color:[200;4],finish:[0;4],uv:[(u*65535.)as u16,(v*65535.)as u16],tag:0});
            }
        }
        for y in 0..h{
            for x in 0..w{
                let i=y*(w+1)+x;
                mesh.indices.extend([i,i+1,i+w+2,i+w+2,i+w+1,i]);
            }
        }
        mesh
    };
    let cook=|settings:serde_json::Value,high:&crate::Mesh|{
        prototype(
            &settings,
            high,
            &sheet(16,12),
            0x700000,
            1,
            4,
            0,
            0,
            &mut Budget::default(),
            crate::scene::MAX_VERTICES / 2,
            crate::scene::MAX_INDICES / 2,
        ).unwrap().ok()
    };
    // No key keeps the conventional pair whatever the size, as does false.
    let big=sheet(256,160);
    assert!(cook(json!({"role":"wall"}),&big).is_none());
    assert!(cook(json!({"role":"wall","clustered":false}),&big).is_none());
    // Asking builds the hierarchy.
    let (_,_,group)=cook(json!({"role":"wall","clustered":true}),&sheet(64,48)).expect("an asked-for hierarchy");
    assert!(group.nodes.len()>group.roots as usize);
 }

 fn scene() -> world::Project{
    let mut p=world::fixtures::example();
    p.assets.clear();
    p.assets.insert("panels".into(),serde_json::from_value(json!({
        "digest":"","format":"model","source":"fixture","license":"original",
        "settings":{"clustered":{"pageKiB":48,"leafTriangles":96}}
    })).unwrap());
    p.scene.entities=serde_json::from_value(json!([
      {"id":"a","name":"A","components":{"Visual":{"kind":"model","asset":"panels"}}},
      {"id":"b","name":"B","components":{"Visual":{"parts":[{"kind":"model","asset":"panels"}]}}}
    ])).unwrap();
    p
 }
 fn cook(p:&world::Project)->(Manifest,Stream,BTreeMap<u32,Stream>){
    cook_of(p,grid())
 }
 fn cook_of(p:&world::Project,panels:Imported)->(Manifest,Stream,BTreeMap<u32,Stream>){
    let mut m=Manifest::default();
    let mut base=Stream::default();
    let mut models=BTreeMap::from([("panels".to_owned(),panels)]);
    let details=crate::visual::compile(p,&BTreeMap::new(),std::mem::take(&mut models),&mut m.visuals,&mut base).unwrap();
    let page=|id,g:&Stream|Page{id,visual_vertices:g.vertices.len()as u32,visual_indices:g.indices.len()as u32,..Default::default()};
    m.pages.push(page(0,&base));
    m.pages.extend(details.iter().map(|(&id,g)|page(id,g)));
    (m,base,details)
 }

 #[test]
 fn ordered_pages_have_one_owner_and_repeated_instances_share_storage(){
    let (manifest,base,details)=cook(&scene());
    assert_eq!(manifest.visuals.slots,[0,0]);
    assert_eq!(manifest.visuals.hierarchy.len(),1);
    assert!(details.len()>2);
    let roundtrip:Manifest=serde_json::from_slice(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    validate_models(&roundtrip,&base).unwrap();
    // The apex follows the roots in the foundation and fails validation
    // anywhere else, or when it is no coarser than they are.
    let levels=&roundtrip.visuals.hierarchy[0].apex;
    let apex=*levels.last().expect("an apex below the roots");
    assert_eq!(apex.first+apex.count,base.indices.len() as u32);
    for change in [|a:&mut Apex|a.first-=3,|a:&mut Apex|a.count+=3,|a:&mut Apex|a.error=-1.,|a:&mut Apex|a.count=0] {
        let mut broken:Manifest=serde_json::from_value(serde_json::to_value(&roundtrip).unwrap()).unwrap();
        change(broken.visuals.hierarchy[0].apex.last_mut().unwrap());
        assert!(validate_models(&broken,&base).is_err());
    }
    // Levels follow each other, each coarser and no more exact.
    if levels.len()>1{
        let mut broken:Manifest=serde_json::from_value(serde_json::to_value(&roundtrip).unwrap()).unwrap();
        broken.visuals.hierarchy[0].apex.swap(0,1);
        assert!(validate_models(&broken,&base).is_err());
    }
    for(id,stream)in details.into_iter().rev(){
        let geometry=Geometry{visuals:stream,..Default::default()};
        let (page,mut bytes)=geometry.encode(id,"cluster",id);
        let data=Geometry::decode(&page,&bytes).unwrap().visuals;
        verify(&roundtrip.visuals.hierarchy,id,&data.vertices,&data.indices).unwrap();
        // Checking a page by itself says the same, and other pages' vertices fail both ways.
        let contents=Contents::new(&roundtrip.visuals.hierarchy);
        contents.verify(&roundtrip.visuals.hierarchy,id,&data.vertices,&data.indices).unwrap();
        let moved=data.vertices.iter().map(|v|{let mut v=*v;v.pos[1]+=1e3;v}).collect::<Vec<_>>();
        assert!(verify(&roundtrip.visuals.hierarchy,id,&moved,&data.indices).is_err());
        assert!(contents.verify(&roundtrip.visuals.hierarchy,id,&moved,&data.indices).is_err());
        contents.verify(&roundtrip.visuals.hierarchy,u32::MAX,&moved,&data.indices).unwrap();
        *bytes.last_mut().unwrap()^=1;
        assert!(Geometry::decode(&page,&bytes).is_err());
    }
 }

 /// A rippled sheet a hundred metres wide with two triangles to a square.
 fn sheet_of(side:u32)->Imported{
    let mut source=Imported::default();
    let mesh=&mut source.stream;
    for y in 0..=side{
        for x in 0..=side{
            let (u,v)=(x as f32/side as f32,y as f32/side as f32);
            let height=(u*37.).sin()*(v*29.).cos()*1.5+(u*211.).sin()*(v*173.).sin()*0.1;
            mesh.vertices.push(ModelVertex::new(Vec3::new(u*100.,v*100.,height),Vec3::Z,Vec2::new(u,v)));
        }
    }
    for y in 0..side{
        for x in 0..side{
            let i=y*(side+1)+x;
            mesh.indices.extend([i,i+1,i+side+2,i+side+2,i+side+1,i]);
        }
    }
    source.model.source="panels".into();
    source.model.pieces.push(Piece::measure(mesh,0).unwrap());
    source
 }

 #[test]
 fn a_large_model_keeps_one_true_level_and_the_coarser_ones_and_streams_the_rest(){
    for skin in [false,true]{
        let mut source=sheet_of(192);
        if skin{
            for v in &mut source.stream.vertices{(v.joints,v.weights)=([0;4],[255,0,0,0]);}
            let skinned=skinned();
            source.model.rig=skinned.model.rig;
            source.model.pieces[0].skin=Some(0);
        }
        let mut m=Manifest::default();
        let mut base=Stream::default();
        let models=BTreeMap::from([("panels".to_owned(),source)]);
        let details=crate::visual::compile(&scene(),&BTreeMap::new(),models,&mut m.visuals,&mut base).unwrap();
        let page=|id,g:&Stream|Page{id,visual_vertices:g.vertices.len()as u32,visual_indices:g.indices.len()as u32,..Default::default()};
        m.pages.push(page(0,&base));
        m.pages.extend(details.iter().map(|(&id,g)|page(id,g)));
        validate_models(&m,&base).unwrap();
        for (&id,g) in &details{verify(&m.visuals.hierarchy,id,&g.vertices,&g.indices).unwrap();}
        let g=&m.visuals.hierarchy[0];
        assert!(g.streams_roots());
        // The model's own range is the finest level that stays.
        let kept=g.kept().collect::<Vec<_>>();
        let piece=&m.visuals.models[0].pieces[0];
        assert_eq!((piece.first,piece.count),(kept[0].first,kept[0].count));
        assert_eq!(piece.one_joint,skin,"a joint carries whole triangles of what has joints");
        let size=(Vec3::from(piece.max)-Vec3::from(piece.min)).length();
        if skin{
            // Nothing else is drawn from it, so its size alone counts.
            assert!(kept.iter().map(|a|a.count/3).sum::<u32>()<=pages::KEPT_TRIANGLES as u32||kept.len()==1);
        }else{
            assert!(kept[0].error<=size*0.01);
            assert!(kept.len()==1||kept[1].error>size*0.01||kept.iter().map(|a|a.count/3).sum::<u32>()<=pages::KEPT_TRIANGLES as u32);
        }
        assert!(base.indices.len()/3*16<192*192*2,"{} stay",base.indices.len()/3);
        // Every finer level has a page of its own.
        let alone=g.apex.iter().filter(|a|a.page!=0).collect::<Vec<_>>();
        assert!(!alone.is_empty());
        for a in &alone{assert_eq!((a.first,a.count),(0,details[&a.page].indices.len() as u32));}
        assert_eq!(g.coarse_pages().filter(|p|alone.iter().any(|a|a.page==*p)).count(),alone.len());
        // A level that says it stays elsewhere, or roots without one, fail.
        for change in [|g:&mut Group|g.apex.last_mut().unwrap().page=g.apex[0].page,|g:&mut Group|g.apex.retain(|a|a.page!=0),
            |g:&mut Group|g.apex[0].first=3,|g:&mut Group|g.nodes[0].geometry=[0,0,3]]{
            let mut broken:Manifest=serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
            change(&mut broken.visuals.hierarchy[0]);
            assert!(validate_models(&broken,&base).is_err());
        }
        // Vertices out of place are found in a level's page as well.
        let level=&details[&alone[0].page];
        let moved=level.vertices.iter().map(|v|{let mut v=*v;v.pos[1]+=1e3;v}).collect::<Vec<_>>();
        assert!(Contents::new(&m.visuals.hierarchy).verify(&m.visuals.hierarchy,alone[0].page,&moved,&level.indices).is_err());
    }
 }

 #[test]
 fn solid_parts_that_touch_lose_detail_apart_from_one_another(){
    // A wall of blocks that touch, each a closed box with finely divided
    // sides and a joint of its own.
    let mut mesh=Stream::default();
    let (n,wide,high)=(12u32,8u16,5u16);
    for j in 0..wide*high{
        let at=Vec3::new((j%wide) as f32,0.,(j/wide) as f32);
        for axis in 0..3{
            for side in [0.,1.]{
                let (u,v)=(Vec3::AXES[(axis+1)%3],Vec3::AXES[(axis+2)%3]);
                let first=mesh.vertices.len() as u32;
                for b in 0..=n{
                    for a in 0..=n{
                        let p=at+Vec3::AXES[axis]*side+u*(a as f32/n as f32)+v*(b as f32/n as f32);
                        let mut vertex=ModelVertex::new(p,Vec3::AXES[axis]*(side*2.-1.),Vec2::ZERO);
                        (vertex.joints,vertex.weights)=([j,0,0,0],[255,0,0,0]);
                        mesh.vertices.push(vertex);
                    }
                }
                for b in 0..n{
                    for a in 0..n{
                        let i=first+b*(n+1)+a;
                        let quad=if side==1.{[0,1,n+2,0,n+2,n+1]}else{[0,n+2,1,0,n+1,n+2]};
                        mesh.indices.extend(quad.map(|k|i+k));
                    }
                }
            }
        }
    }
    let settings=Settings{leaf_triangles:96,skinned:true,..Default::default()};
    let coarse=mesh.indices.len()/30;
    let tree=builder::build(&mesh.vertices,&mesh.indices,coarse,settings,0,0).unwrap();
    let joint=|i:u32|mesh.vertices[i as usize].joints[0];
    let sizes=tree.apex.iter().map(|a|(a.0.len()/3,a.1)).collect::<Vec<_>>();
    // The sides that touch hold nothing up: few triangles do with little error.
    assert!(sizes.iter().any(|a|a.0<=coarse/3&&a.1<0.2),"{sizes:?}");
    let (least,error)=tree.apex.last().unwrap();
    for ids in tree.indices.iter().chain(tree.apex.iter().map(|a|&a.0)){
        assert!(ids.chunks_exact(3).all(|f|joint(f[0])==joint(f[1])&&joint(f[1])==joint(f[2])));
    }
    let left=least.iter().map(|&i|joint(i)).collect::<BTreeSet<_>>();
    assert!(*error>=1.||left.len()==usize::from(wide*high),"no block goes before it is too small to see");
 }

 #[test]
 fn model_roots_keep_the_original_range_before_optional_source_faces(){
    // Small enough for its roots to stay in the foundation.
    let (mut manifest,mut base,_)=cook_of(&scene(),grid_of(48,36));
    let forest=&mut manifest.visuals.hierarchy[0];
    assert!(!forest.streams_roots());
    // Drop the apex, which would otherwise follow any support spans.
    if let Some(apex)=forest.apex.first().copied(){
        forest.apex.clear();
        base.indices.truncate(apex.first as usize);
        manifest.pages[0].visual_indices=base.indices.len() as u32;
    }
    let roots=forest.roots as usize;
    let regular=manifest.visuals.models[0].pieces[0].count;
    assert!(forest.support.is_empty());
    let selected=forest.nodes[..roots].iter().position(|node|{
        node.child_range().map(|j|forest.nodes[j].geometry[2]).sum::<u32>()>=node.geometry[2]+3
    }).unwrap();
    // The fixture has a continuous silhouette. Insert a known in-bounds
    // triangle to exercise packing, validation and tampering independently
    // from any changes in the simplified surface or sampling strategy.
    let first=forest.nodes[selected].geometry[1] as usize;
    forest.support=vec![[0,0];roots];
    forest.support[selected]=[base.indices.len() as u32,3];
    base.indices.extend_from_within(first..first+3);
    manifest.pages[0].visual_indices+=3;
    assert_eq!(regular+3,base.indices.len() as u32);
    manifest.visuals.validate(&base).unwrap();
    validate_models(&manifest,&base).unwrap();
    manifest.visuals.hierarchy[0].support[selected][0]-=3;
    assert!(validate_models(&manifest,&base).is_err());
    manifest.visuals.hierarchy[0].support.clear();
    assert!(manifest.visuals.validate(&base).is_err());
 }

 #[test]
 fn moving_placements_keep_the_hierarchy_and_translucent_ones_fall_back(){
    let still=cook(&scene());
    let mut p=scene();
    // A simulation-driven copy and a copy under a kinematic parent share
    // the static copy's forest and pages.
    p.scene.entities[0].components.driver=Some(serde_json::from_value(json!({})).unwrap());
    let mut child=p.scene.entities[1].clone();
    child.id="c".into();
    child.parent=Some("d".into());
    p.scene.entities.push(child);
    p.scene.entities.push(serde_json::from_value(json!({"id":"d","name":"D","components":{
        "Body":{"kind":"kinematic"}}})).unwrap());
    let (manifest,base,details)=cook(&p);
    assert!(manifest.visuals.conventional.is_empty(),"{:?}",manifest.visuals.conventional);
    assert_eq!(manifest.visuals.slots,[0,0,0]);
    assert_eq!(serde_json::to_value(&manifest.visuals.hierarchy).unwrap(),serde_json::to_value(&still.0.visuals.hierarchy).unwrap());
    assert_eq!(details.keys().collect::<Vec<_>>(),still.2.keys().collect::<Vec<_>>());
    assert!(details.iter().all(|(id,page)|bytemuck::cast_slice::<_,u8>(&page.indices)==bytemuck::cast_slice::<_,u8>(&still.2[id].indices)));
    validate_models(&manifest,&base).unwrap();
    // A clip poses joints or moves nodes: the hierarchy follows either.
    p.scene.entities.truncate(2);
    p.scene.entities[0].components.driver=None;
    p.scene.entities[0].components.visual.as_mut().unwrap().clip=Some("wave".into());
    assert_eq!(super::super::pages::Models::new(&p,&BTreeMap::new(),&crate::work::Bare).cook_reason("panels"),Some("clustered"));
    p.scene.entities[0].components.visual.as_mut().unwrap().clip=None;
    p.scene.entities[1].components.visual.as_mut().unwrap().opacity=0.5;
    assert_eq!(cook(&p).0.visuals.conventional[&0],"transparent");
    // An opaque material program keeps the hierarchy. One that blends or moves
    // vertices cannot be drawn from it, so the whole mesh ships instead.
    p.scene.entities[1].components.visual.as_mut().unwrap().opacity=1.;
    let paint=|p:&mut world::Project,m:serde_json::Value|{
        p.materials.insert("paint".into(),serde_json::from_value(m).unwrap());
        p.scene.entities[1].components.visual.as_mut().unwrap().parts[0].material=Some("paint".into());
    };
    let surface="var o = oe_surface(p); return o;";
    paint(&mut p,json!({"surface":surface}));
    assert!(cook(&p).0.visuals.conventional.is_empty());
    paint(&mut p,json!({"surface":surface,"blend":"translucent"}));
    assert_eq!(cook(&p).0.visuals.conventional[&0],"transparent");
    paint(&mut p,json!({"vertex":"var o = oe_vertex(v); return o;","maxDisplacementMeters":0.5}));
    assert_eq!(cook(&p).0.visuals.conventional[&0],"displaced");
    p.scene.entities[1].components.visual.as_mut().unwrap().parts[0].material=None;
    p.assets.get_mut("panels").unwrap().settings=json!({"clustered":false});
    assert_eq!(cook(&p).0.visuals.conventional[&0],"disabled");
 }

 #[test]
 fn native_target_lifts_browser_clustering_and_page_limits() {
    let mut web_project = scene();
    web_project.game.budgets = Some(serde_json::from_value(json!({"profile": "web"})).unwrap());
    assert_eq!(Limits::for_project(&web_project), Limits::PORTABLE);

    let mut native_project = scene();
    native_project.game.budgets = Some(serde_json::from_value(json!({"profile": "desktop"})).unwrap());
    assert_eq!(Limits::for_project(&native_project), Limits::NATIVE);

    let asset_settings = web_project.assets["panels"].settings.clone();
    // Near the portable 1056 page ID ceiling: web/portable refuses clustering with
    // "page budget", while desktop-native continues past 1056 into NATIVE_MAX_PAGE_ID.
    let mut web_models = Models::new(&web_project, &BTreeMap::from([("panels".into(), grid())]), &crate::work::Bare);
    let mut web_data = grid();
    let mut web_groups = vec![];
    let mut web_pages = BTreeMap::new();
    let web_reason = web_models
        .cook("panels", &asset_settings, 0, 0, PORTABLE_MAX_PAGE_ID - 1, &mut web_data, &mut web_groups, &mut web_pages)
        .unwrap();
    assert_eq!(web_reason, "page budget");
    assert!(web_pages.is_empty());

    let mut native_models = Models::new(&native_project, &BTreeMap::from([("panels".into(), grid())]), &crate::work::Bare);
    let mut native_data = grid();
    let mut native_groups = vec![];
    let mut native_pages = BTreeMap::new();
    let native_reason = native_models
        .cook("panels", &asset_settings, 0, 0, PORTABLE_MAX_PAGE_ID - 1, &mut native_data, &mut native_groups, &mut native_pages)
        .unwrap();
    assert_eq!(native_reason, "clustered");
    assert!(native_pages.keys().any(|&id| id >= PORTABLE_MAX_PAGE_ID));
 }
}

#[test]
fn transient_faces_cannot_spend_another_roots_capacity() {
    // Root 0 has a two-face terminal budget. Root 1's immediate
    // children hold four, but its full cut holds five.
    let n = |geometry, children: [u32; 2]| Node {
        geometry,
        children,
        min: [-1.; 3],
        max: [1.; 3],
        error: if children[1] == 0 { 0. } else { 1. },
    };
    let mut g = Group {
        pixels: 1.,
        roots: 2,
        support: vec![[0, 0], [12, 12]],
        nodes: vec![
            n([0, 6, 3], [2, 2]),
            n([0, 9, 3], [4, 2]),
            n([32, 0, 3], [0, 0]),
            n([32, 3, 3], [0, 0]),
            n([33, 0, 6], [6, 2]),
            n([33, 6, 6], [0, 0]),
            n([34, 0, 6], [0, 0]),
            n([34, 6, 3], [0, 0]),
        ],
        ..Group::default()
    };
    let lengths = BTreeMap::from([(0, 48), (32, 6), (33, 12), (34, 9)]);
    g.validate([6, 6], &lengths).unwrap();
    assert_eq!(g.capacity(), 21);
    assert_eq!(g.terminal_indices(0), 6);
    assert_eq!(g.terminal_indices(1), 15);

    // The same aggregate count is unsafe on the wrong branch.
    g.support = vec![[12, 6], [18, 6]];
    assert!(g.validate([6, 6], &lengths).is_err());
    g.support = vec![[0, 0], [12, 15]];
    // Six triangles would fit in this enlarged branch's terminal
    // allocation. Its first split has four, so at most five are legal.
    let enlarged = BTreeMap::from([(0, 48), (32, 6), (33, 12), (34, 12)]);
    g.nodes[7].geometry[2] = 6;
    assert_eq!(g.terminal_indices(1), 18);
    assert_eq!(
        g.validate([6, 6], &enlarged).unwrap_err(),
        "cluster fallback exceeds the first split budget"
    );
    // The converse also holds. Five fit the split limit, yet four
    // terminal triangles cannot back that allocation.
    g.support = vec![[0, 0], [12, 12]];
    g.nodes[6].geometry[2] = 3;
    g.nodes[7].geometry = [34, 3, 3];
    assert_eq!(g.terminal_indices(1), 12);
    assert_eq!(
        g.validate([6, 6], &lengths).unwrap_err(),
        "cluster fallback exceeds its terminal allocation"
    );
    g.nodes[6].geometry[2] = 6;
    g.nodes[7].geometry = [34, 6, 3];

    // Only emergency support may exceed a child's ordinary cut.
    g.support.clear();
    g.nodes[1].geometry[2] = 15;
    assert!(g.validate([6, 18], &lengths).is_err());
    g.nodes[1].geometry[2] = 3;
    g.support = vec![[0, 0], [12, 12]];
    g.nodes[4].children = [1, 2];
    assert!(g.validate([6, 6], &lengths).is_err());
}
