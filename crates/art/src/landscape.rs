//! A tiled valley with analytic ground queries shared by placement and contact constraints.
use super::*;
mod cells;
use crate::scene::{Geometry,CAST,GRASS_ONLY,FIXED,BACKDROP};

pub use world::terrain::{height,normal,smooth,noise,road,stream,channel};

fn tint(a:u32,b:u32,t:f32)->u32{
    let channel=|k:u32|((((a>>k)&255)as f32*(1.-t)+((b>>k)&255)as f32*t).round()as u32)<<k;
    channel(16)|channel(8)|channel(0)
}
/// The ground's first texture coordinate is the way to the nearest path, in
/// half widths of the path. A vertex stores 0 to 1, so it holds the way as a
/// share of this many. `vs_main` in main.wgsl multiplies by the same number.
const PATH_REACH:f32=4.;
fn path_share(t:&world::Terrain,x:f32,z:f32)->f32{(t.road(x,z)/PATH_REACH).min(1.)}
fn tile(t:&world::Terrain,water:&dyn world::plugin::services::WaterField,g:&mut Geometry,x:f32,z:f32,w:f32,n:u32,kind:u32,dice:&mut Dice,id:u32){
    let mut m=Mesh::default();m.tag=id;
    let spacing=w/n as f32;
    let grass_color=to_rgb(&t.turf);
    let sand_color=to_rgb(&t.beach);
    for j in 0..=n{
        for i in 0..=n{
            let edge=i==0||i==n||j==0||j==n;let jitter=if edge{0.}else{spacing*0.1};
            let px=x+i as f32*spacing+dice.f(-jitter,jitter);
            let pz=z+j as f32*spacing+dice.f(-jitter,jitter);
            let pos=t.position(px,pz);
            let far=kind==BACKDROP;
            let k=noise(px*0.085,pz*0.085)*0.4+noise(px*0.31,pz*0.31)*0.17+noise(px*0.035,pz*0.035)*0.38;
            let grass=if k<0.33{0x44814b}else if k<0.45{0x639341}else if k<0.55{0x7da843}else if k<0.61{0x8fa547}else{0xb2aa4b};
            let rgb=if far{shade(0x557745,0.8+0.4*k)}else{shade(grass,dice.f(0.95,1.04))};
            let sand=water.sand_fraction(px,pz,pos.y,k);
            let (rgb,kind,uv)=if t.legacy(){
                let rgb=if sand>0.{tint(rgb,sand_color,sand)}else{rgb};
                (rgb,if far && px.hypot(pz)>90.{CLIFF}else{GROUND},Vec2::ZERO)
            }else{
                let color=tint(grass_color,sand_color,sand);
                (shade(color,0.77+0.49*k),GROUND,vec2(path_share(t,px,pz),sand))
            };
            let a=m.vert(pos,t.normal(px,pz),mat(rgb,kind),uv);
            if j>0&&i>0{
                if (i+j)%2==0{m.face(a-n-2,a-1,a,a-n-1)}
                else{m.face(a-1,a,a-n-1,a-n-2)}
            }
        }
    }
    if kind==BACKDROP {
        for i in 0..=n {
            for index in [i,n*(n+1)+i,i*(n+1),i*(n+1)+n] {
                let old=m.verts[index as usize];let mut v=old;v.pos[1]-=5.;
                let start=m.verts.len()as u32;
                m.verts.push(v);
                if i>0{
                   let step=if index==i||index==n*(n+1)+i{1}else{n+1};
                   m.face(index,start,start-4,index-step)
                }
            }
        }
    }
    g.add(&m,id,0,kind|FIXED|if kind==BACKDROP{0}else{CAST},0);
}
#[allow(clippy::too_many_arguments)]
fn vegetation(t:&world::Terrain,water:&dyn world::plugin::services::WaterField,g:&mut Geometry,x:f32,z:f32,w:f32,density:f32,d:&mut Dice,id:u32,clearings:&crate::clearing::Clearings){
    let mut m=Mesh::default();m.tag=id;
    let mut accents=Mesh::default();accents.tag=id;
    for _ in 0..(w*w*density) as usize{
       let px=x+w*d.unit();let pz=z+w*d.unit();
       let rd=t.road(px,pz);if rd<d.f(0.46,1.7){continue}
       let damp=water.bank(px,pz);if damp< -0.14{continue}
       let amount=noise(px*0.135,pz*0.135)+noise(px*0.48+10.,pz*0.48)*0.54;
       if amount<d.f(0.26,1.){continue}
       let kind=d.unit();
       let wet=damp<1.12;
       let count=if wet{9}else{4};
       let color=if wet{0x92ae55}else if amount>1.{0xbec862}else{d.choose(&[0x91a745,0x96b452,0xa3b950,0xb4b545,0x809f38])};
       let color=if t.legacy(){color}else{tint(color,to_rgb(&t.turf),0.73)};
       let flower=kind<0.08&&amount>0.74;let petals=d.choose(&[0xffe7a3,0xfff6c1,0xffba1f,0xec9c16,0xebe1ff,0xd17f7a]);
       for _ in 0..count{
          let az=d.unit()*TAU;
          let p=t.position(px+d.f(-0.31,0.31),pz+d.f(-0.31,0.31))-Vec3::Y*0.053;
          let h=d.f(0.13,0.31)*if wet{2.6}else{(0.48+amount*0.64).max(0.6)};
          let side=vec3(az.cos(),0.,az.sin())*d.f(0.021,0.065);
          let end=p+vec3(d.f(-0.37,0.7),1.,d.f(-0.47,0.4))*h;
          let c=mat(color,GRASS).shade(d.f(0.84,1.13));
          let a=m.vert(p-side,vec3(0.3,0.75,0.27),c.ao(0.56),Vec2::ZERO);
          m.vert(p+side,vec3(-0.3,0.7,0.31),c.ao(0.56),Vec2::X);
          m.vert(end,Vec3::Y,c.shade(1.18),Vec2::Y);
          m.indices.extend_from_slice(&[a,a+1,a+2]);
          if flower{
             let q=end;let r=d.f(0.03,0.062);
             let n=vec3(0.2,0.78,0.6).normalize();
             accents.quad_n([q-Vec3::X*r,q-Vec3::Z*r+Vec3::Y*r*0.4,q+Vec3::X*r,q+Vec3::Z*r-Vec3::Y*r*0.4],n,mat(petals,TUFT))
          }
       }
       if kind>0.93{
          let p=t.position(px,pz);
          let factor=d.f(0.04,0.13)*(if wet{2.5}else{1.});
          accents.stone(p,vec3(1.38,0.81,1.1)*factor,mat(d.choose(&[0x8a805c,0x82785d,0x928764]),ROCK),d,4)
       }
    }
    clearings.mow(&mut m);clearings.mow(&mut accents);
    g.add(&m,id,0,GRASS_ONLY|FIXED,0);
    g.add(&accents,id,0,GRASS_ONLY|FIXED,0)
}

pub fn pine(m:&mut Mesh,p:Vec3,h:f32,col:u32,d:&mut Dice,near:bool){
   let lean=vec3(d.f(-0.099,0.095),1.,d.f(-0.083,0.079));
   if near{m.frustum(p,p+lean*h*0.771,0.031*h,0.006*h,mat(0x553729,WOOD),5)}
   let levels=if near{5}else{3};let sides=if near{8}else{6};
   let width=d.f(0.106,0.198)*h;let first=d.f(0.09,0.213);
   let init=d.f(0.0,TAU);
   for i in 0..levels{
      let f=i as f32/levels as f32;
      let length=(1.-f*0.82)*width*d.f(0.92,1.14);
      let y=(first+f*(0.98-first))*h;
      let base=p+lean*y;
      let crown=base+lean*h*if near{0.347-f*0.166}else{0.49-f*0.222};
      let c=mat(shade(col,0.69+f*0.52),PINE);
      let mut last=0;let mut root=Vec3::ZERO;let mut last_tip=root;
      let top=m.vert(crown,Vec3::Y,c.shade(1.25),Vec2::Y);
      for j in 0..sides{
        let (x,z)=(TAU*j as f32/sides as f32+f*1.76+init).sin_cos();let r=vec3(x,0.0,z);
        let tip=base+r*length*d.f(0.76,1.16)-Vec3::Y*d.f(-0.03,0.036)*h;
        let k=m.vert(tip,r+Vec3::Y*0.53,c.shade(d.f(0.84,1.064)).ao(0.76),Vec2::ZERO);
        if j!=0{m.indices.extend_from_slice(&[top,last,k])}
        else{root=tip}
        if near&&j%2==1{
           let left=vec3(-z,0.,x)*length*0.49;
           let pivot=base+r*0.12*h*if f>0.45{0.21}else{0.54};
           let peak=pivot+Vec3::Y*h*0.121;
           let color=c.shade(d.f(0.836,1.14));
           m.quad_n([tip-left,tip+r*length*0.27-Vec3::Y*h*0.076,tip+left,peak],(r+Vec3::Y*0.76).normalize(),color)
        }
        last=k;last_tip=tip;
      }
      m.indices.extend_from_slice(&[top,last,top+1]);
      if near{m.triangle(root,base-Vec3::Y*h*0.081,last_tip,c.ao(0.57));}
   }
}
fn forest(g:&mut Geometry,x:f32,z:f32,w:f32,d:&mut Dice,id:u32,density:f32,models:&mut [crate::scene::Prototype]){
    let mut m=Mesh::default();m.tag=id;
    for _ in 0..(w*w*density*0.133)as usize{
       let x=x+d.unit()*w;let z=z+d.unit()*w;
       let radius=x.hypot(z);
       if radius<47.||radius>145.||channel(x,z)<2.||road(x,z)<2.2{continue}
       let ecology=noise(x*0.053+4.,z*0.038);
       if ecology+0.251*noise(x*0.19,z*0.19)<d.f(0.491,0.868){continue}
       let pos=ground(x,z)-Vec3::Y*0.191;
       let near=radius<74.;
       let arboretum=noise(x*0.064+2.,z*0.051);
       let f=d.f(0.68,1.33);
       let h=(1.39+6.16*ecology)*f*if radius>85.{1.45}else{1.};
       let wet=arboretum>0.661;
       if near&&d.unit()<0.29&&arboretum<0.64{
          let c=if arboretum<0.294{d.choose(&[0xb79b37,0x974f29,0xc38031])}else{d.choose(&[0x527f32,0x75952c,0x708a39,0x4f7d39])};
          if near&&let Some(beech)=models.iter_mut().find(|m|m.role=="tree"&&m.scatter){
              let m=Mat4::from_translation(pos)*rot(d.unit()*TAU)*Mat4::from_scale(Vec3::splat(h/6.24));
              let tint=(linear(c)*2.13+Vec3::splat(0.35)).clamp(Vec3::splat(0.53),Vec3::splat(1.23));
              beech.instances.push(crate::scene::Placement::place(m,tint,1003,true));
              continue
          }
          let r=h*0.349;
          if near{m.frustum(pos,pos+Vec3::Y*h*0.573,h*0.041,h*0.023,mat(0x5e4532,WOOD),5)}
          for i in 0..if near{4}else{1}{
             let p=pos+vec3(d.f(-0.81,0.81)*r,h*(0.391+i as f32*0.087),d.f(-0.81,0.81)*r);
             m.stone(p,vec3(r,r*1.08,r*0.946)*d.f(0.69,1.13),mat(shade(c,0.78+0.08*i as f32),LEAF),d,5);
          }
       }else{
          let color=if wet{d.choose(&[0x184d39,0x1f5338,0x305636,0x355e48,0x3b6b45])}
             else{d.choose(&[0x395d35,0x426d39,0x527532,0x4e743b,0x466139,0x215337])};
          if let Some(fir)=models.iter_mut().find(|m|m.role=="pine"&&m.scatter){
              let size=vec3(d.f(0.876,1.14),1.,d.f(0.832,1.08))*(h/7.14);
              let m=Mat4::from_translation(pos)*rot(d.unit()*TAU)*Mat4::from_scale(size);
              let tint=(linear(color)*3.4+Vec3::splat(0.52)).clamp(Vec3::splat(0.48),Vec3::splat(1.39));
              fir.instances.push(crate::scene::Placement::place(m,tint,1003,near||radius<82.));
          }else{pine(&mut m,pos,h,color,d,near);}
       }
       if near&&d.unit()>0.47{
          let r=d.f(0.66,1.81);
          if models.iter().any(|x|x.role=="pine"){thicket(&mut m,pos,r,d,false)}
          else{m.stone(pos,vec3(1.16,0.93,0.83)*r,mat(d.choose(&[0x627638,0x6c7329,0x566c32,0x5a7536,0x6d8c42]),LEAF),d,5)}
       }
    }
    if !models.iter().any(|x|x.role=="rock"){
    for _ in 0..9{
       let x=x+d.unit()*w;let z=z+d.unit()*w;
       let radius=x.hypot(z);if radius<94.||radius>128.{continue}
       let p=ground(x,z)-Vec3::Y*1.26;
       let c=mat(d.choose(&[0x6a736d,0x777566,0x525f59,0x817c69]),CLIFF);
       let r=d.f(1.41,4.63);
       m.stone(p,vec3(1.,d.f(0.84,1.19),0.821)*r,c,d,6)
    }
    }
    g.add(&m,id,0,CAST|FIXED,0);
}
/// Horizon ridges share boundary vertices across wedges. Sample a continuous
/// arc instead of jittering adjacent tiles independently, which leaves cracks.
fn mountains(g:&mut Geometry,d:&mut Dice){
    let shift=d.f(0.,63.);
    for layer in 0..3{
        let strength=layer as f32;
        let seed=shift+strength*27.17;
        let base=106.+56.*strength;
        let rows:u32=16+4*layer;
        let point=|t:f32,u:f32|{
            let x=t.cos();let z=t.sin();
            let ridge=|pitch:f32,bias:f32|1.-(2.*noise(x*pitch+seed+bias,z*pitch+seed-bias*1.17)-1.).abs();
            let a=noise(x*3.15+seed,z*3.15-8.);
            let b=ridge(6.8,u*0.58);
            let c=ridge(14.33,-u*1.21);
            let e=ridge(33.17,u*2.83);
            let f=ridge(96.16,u*3.73);
            let g=ridge(190.21,u*7.21);
            let height=(0.192+0.36*a+0.216*b+0.112*c+0.074*e+0.036*f+0.01*g).powf(2.27)*(48.+43.*strength);
            let slope=smooth(0.0,0.814,u)*0.514+u*0.486;
            let h=-11.+slope*(height+16.)+(c+e-0.92)*2.44*u;
            let r=base+u*(64.+19.*strength)+b*7.+c*5.+e*2.73+u*(f*1.07+0.52*g);
            vec3(x*r,h,z*r)
        };
        for block in 0..16{
            let mut m=Mesh::default();m.tag=1001;
            let n=if layer==0{40}else{53};
            for j in 0..=n{
                let t=((block*n+j)as f32/(n*16)as f32)*TAU;
                for i in 0..=rows{
                    let f=i as f32/rows as f32;
                    let p=point(t,f);
                    let du=point(t+0.0023,f)-point(t-0.0023,f);
                    let dv=point(t,f+0.023)-point(t,f-0.023);
                    let normal=du.cross(dv).normalize_or(Vec3::Y);
                    let masked=noise(p.x*0.071+12.,p.z*0.074+p.y*0.058)*0.68+noise(p.x*0.18,p.z*0.18)*0.32;
                    let snow=p.y>43.+masked*18.&&normal.y>0.31+masked*0.195;
                    let c=if snow{0xbfc4c1}else if p.y>32.||normal.y<0.57{0x596265}else if p.y>17.{0x495753}else{0x344d41};
                    let v=m.vert(p,normal,mat(shade(c,0.694+masked*0.54),CLIFF),vec2(t/TAU,f));
                    if i>0&&j>0{m.face(v-rows-2,v-1,v,v-rows-1)}
                }
            }
            g.add(&m,1001,0,FIXED|BACKDROP,0)
        }
    }
}

fn outcrops(models:&mut [crate::scene::Prototype],d:&mut Dice){
    use crate::scene::Placement;
    for group in models.iter_mut().filter(|m|m.scatter){
        match group.role.as_str(){
           "bluff"|"upland"=>{
               let cliff=group.role=="bluff";
               let count=if cliff{25}else{32};
               for index in 0..count{
                   let angle=(index as f32+d.f(-0.29,0.29))*TAU/count as f32;
                   let (s,c)=angle.sin_cos();
                   let dist=if cliff{d.f(117.,156.)}else{d.f(96.,139.)};
                   let root=ground(dist*s,dist*c)-Vec3::Y*if cliff{d.f(8.,19.)}else{d.f(3.,7.)};
                   let scale=if cliff{vec3(d.f(0.89,2.87),d.f(0.76,1.55),d.f(0.88,1.46))}else{vec3(d.f(0.76,1.66),d.f(0.63,1.27),d.f(0.91,1.72))};
                   let spin=if cliff{angle+PI+(index%2)as f32*PI+d.f(-0.63,0.67)}else{angle+d.unit()*TAU};
                   let m=trs(root,vec3(d.f(-0.053,0.053),spin,d.f(-0.048,0.053)),scale);
                   let tone=if cliff{vec3(0.61,0.686,0.78)}else{vec3(0.692,0.71,0.706)};
                   group.instances.push(Placement::place(m,tone*d.f(0.72,1.14),1001,false));
               }
           }
           "rock"=>{
               for j in 0..171{
                  let angle=d.f(0.0,TAU);
                  let r=d.f(55.,105.);
                  let (x,z)=if j<62{
                       let z=d.f(-45.,46.);
                       (stream(z)+d.choose(&[-1.,1.])*d.f(1.85,3.41),z)
                  }else{(r*angle.cos(),r*angle.sin())};
                  if road(x,z)<1.86||(z+4.).abs()<2.44{continue}
                  let size=if j<62{d.f(0.094,0.421)}else{d.f(0.71,2.56)};
                  let scale=vec3(d.f(0.77,1.28),d.f(0.72,1.23),d.f(0.83,1.29))*size;
                  let m=trs(ground(x,z)-Vec3::Y*0.442*size,vec3(d.f(-0.26,0.26),d.f(0.,TAU),d.f(-0.346,0.236)),scale);
                  group.instances.push(Placement::place(m,vec3(0.741,0.796,0.661)*d.f(0.72,1.24),1003,j<62));
               }
           }
           "coping"=>{
               for (x,z,heading,n) in [(-36.,-24.,1.25,3),(-32.,-37.,-0.13,3),(24.3,24.4,0.389,2),(-25.5,28.65,0.41,2),(30.3,-18.91,1.42,3)]{
                   for j in 0..n{
                      let p=vec3(x,0.,z)+rot(heading).transform_vector3(Vec3::X*(j as f32-1.)*3.27);
                      let m=trs(ground(p.x,p.z)-Vec3::Y*0.234,vec3(0.,heading+d.f(-0.085,0.087),d.f(-0.051,0.051)),vec3(1.,d.f(0.87,1.36),1.));
                      group.instances.push(Placement::place(m,vec3(0.93,0.94,0.89),1003,true))
                   }
               }
           }
           _=>{}
        }
    }
}

pub fn valley(project:&world::Project,compact:bool)->Geometry{valley_instanced(project,compact,&mut [])}
pub fn valley_instanced(project:&world::Project,compact:bool,models:&mut [crate::scene::Prototype])->Geometry{
    let mut g=Geometry::default();let env=&project.game.environment;
    let t=project.game.terrain();
    if t.form==world::Landform::Void{return g}
    let water=world::plugin::services::static_water_field(project,None);
    if let Some(patch)=&t.cell_patch{return cells::ground(t,patch,&*water)}
    let mut d=Dice::new(if t.legacy(){env.terrain_seed}else{t.seed});
    let clearings=crate::clearing::Clearings::of(project);
    for j in -4i32..4{for i in -4i32..4{
        let x=i as f32*16.;let z=j as f32*16.;
        tile(t,&*water,&mut g,x,z,16.,if compact{24}else{32},0,&mut d,1000);
        if i>= -3&&i<3&&j>= -3&&j<3{
            if let Some(looks)=&t.surfaces{
               crate::cover::populate(t,env,&*water,compact,&mut g,i,j,looks,&clearings)
            }else if project.assets.contains_key("grass-tuft"){
               grasses(t,&*water,&mut g,x,z,16.,env.vegetation*if compact{1.74}else{3.26},&mut d,1002,&clearings)
            }else{vegetation(t,&*water,&mut g,x,z,16.,env.vegetation*if compact{1.9}else{3.2},&mut d,1002,&clearings)}
        }
    }}
    for z in -4i32..4{for x in -4i32..4{
       let inside=(-2..2).contains(&x)&&(-2..2).contains(&z);
       if !inside{tile(t,&*water,&mut g,x as f32*32.,z as f32*32.,32.,21,BACKDROP,&mut d,1000)}
       if t.legacy()&&!((-1..1).contains(&x)&&(-1..1).contains(&z)){forest(&mut g,x as f32*32.,z as f32*32.,32.,&mut d,1003,env.vegetation,models)}
    }}
    if t.legacy(){outcrops(models,&mut d);mountains(&mut g,&mut d);}
    // Bodies stand on the ground wherever they go, so it is drawn far past the
    // sheet: rings of tiles, each ring twice as wide as the last and twice as
    // coarse. Around a sea the ground ends where the water takes over.
    else if t.water==world::Water::Dry{
        let steps=if t.form==world::Landform::Flat{4}else{16};
        for ring in 0..RINGS{
            let w=SHEET*(1<<ring)as f32;
            for z in -2i32..2{for x in -2i32..2{
                if !((-1..1).contains(&x)&&(-1..1).contains(&z)){tile(t,&*water,&mut g,x as f32*w,z as f32*w,w,steps,BACKDROP,&mut d,1000)}
            }}
        }
    }
    g
}
/// Half the width in metres of the sheet around the origin, and the rings of
/// coarser ground around it. Each ring doubles the width.
const SHEET:f32=128.;
const RINGS:u32=4;
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn rooted_cards_preserve_texture_and_topology(){
    let ground=vec3(-0.42,0.81,0.37).normalize();
    let basis=blade_side(vec3(0.4,0.,0.3),ground);
    assert!(ground.dot(basis).abs()<1e-6);
    assert!((basis.length()-0.5).abs()<1e-6);
    for class in [29,30,31,44,52,54] {
        let mut m=Mesh::default();
        let atlas=[0.18,0.34,0.29,0.57];
        spray(&mut m,Vec3::ZERO,ground*1.4,basis,ground,atlas,mat(0xffffff,class));
        assert_eq!(m.indices,[0,1,2,0,2,3]);
        assert_eq!(m.verts.len(),4);
        let (a,b,c,d)=(m.verts[0],m.verts[1],m.verts[2],m.verts[3]);
        let [u,v,x,y]=atlas.map(|q|(q*65535.)as u16);
        assert_eq!([a.uv,b.uv,c.uv,d.uv],[[u,y],[x,y],[x,v],[u,v]]);
        let markers=[a,b,c,d].map(|q|q.normal[3]);
        assert_eq!(markers,if class==54{[0;4]}else{[32,127,127,32]});
        assert_eq!([a,b,c,d].map(|q|q.color[3]),[163,163,255,255]);
        let base_width=Vec3::from(a.pos).distance(b.pos.into());
        let tip_width=Vec3::from(c.pos).distance(d.pos.into());
        if class==54{assert!((tip_width-base_width).abs()<1e-6)}
        else{assert!(base_width<tip_width)}
    }
 }
 /// A car that leaves the sheet used to drive over nothing.
 #[test]fn dry_ground_goes_on_past_the_sheet(){
    let mut p=world::fixtures::example();
    let mut ground=|form,water|{
        p.game.terrain=Some(world::Terrain{form,water,..Default::default()});
        let g=valley(&p,false);
        let reach=g.mesh.verts.iter().map(|v|v.pos[0].abs().max(v.pos[2].abs())).fold(0.,f32::max);
        // The share of the wide square that is covered, seen from above.
        let area=g.mesh.indices.chunks_exact(3).map(|t|{
            let [a,b,c]=[0,1,2].map(|k|Vec3::from(g.mesh.verts[t[k]as usize].pos));
            (b-a).cross(c-a).y.abs()*0.5
        }).sum::<f32>();
        (reach,area/(4.*reach*reach),g.mesh.verts.len())
    };
    let end=SHEET*(1<<RINGS)as f32;
    for form in [world::Landform::Flat,world::Landform::Hills]{
        let (reach,covered,_)=ground(form,world::Water::Dry);
        assert_eq!(reach,end);
        assert!((0.99..1.05).contains(&covered),"{form:?} covers {covered}");
    }
    let (flat,sea)=(ground(world::Landform::Flat,world::Water::Dry).2,ground(world::Landform::Flat,world::Water::Sea));
    assert_eq!(sea.0,SHEET);
    assert!(flat-sea.2<2600,"{} vertices of far ground",flat-sea.2);
 }
 #[test]fn terrain(){
    let p=world::fixtures::example();
    for compact in [true,false] {
       let g=valley(&p,compact);
       println!("compact={compact}, terrain {} verts {} triangles {} clusters {} bytes",g.mesh.verts.len(),g.mesh.indices.len()/3,g.clusters.len(),g.size());
       assert!(g.mesh.verts.iter().all(|v|v.pos.iter().all(|x|x.is_finite())));
       assert!(g.mesh.indices.iter().all(|&i|(i as usize)<g.mesh.verts.len()));
    }
 }
}
/// Anchor both corners on the local terrain plane at the authored width.
/// Project by changing only elevation so crossed cards keep their azimuth.
pub(crate) fn blade_side(side:Vec3,ground:Vec3)->Vec3{
    let y=-(ground.x*side.x+ground.z*side.z)/ground.y.max(0.001);
    vec3(side.x,y,side.z).normalize_or_zero()*side.length()
}
/// Upload one foliage atlas section as a surface with smooth, upward-biased
/// normals. Leaf edge coverage and wind are evaluated in both render passes.
pub(crate) fn spray(m:&mut Mesh,base:Vec3,tip:Vec3,side:Vec3,normal:Vec3,uv:[f32;4],color:Surface){
    let [u,v,x,y]=uv;
    let lo=normal+Vec3::Y*0.06;
    let top=normal+Vec3::Y*0.37;
    let grass=matches!(color.class,29..=31|44|52);
    let (foot,leaf)=if grass{
        // A narrow spray fans out from a small tuft. A wide cluster already
        // contains many rooted plants and needs almost its entire base.
        if (tip-base).length_squared()>4.*side.length_squared(){
            (side*0.5,side*1.17)
        }else{
            (side*0.95,side*1.035)
        }
    }else{(side,side)};
    let i=m.vert(base-foot,lo-side*0.12,color.shade(0.67).ao(0.64),vec2(u,y));
    m.vert(base+foot,lo+side*0.12,color.shade(0.67).ao(0.64),vec2(x,y));
    m.vert(tip+leaf,top+side*0.22,color,vec2(x,v));
    m.vert(tip-leaf,top-side*0.22,color,vec2(u,v));
    if grass{
        // Positive SNORM8 values encode the lateral coordinate. A zero
        // still denotes ordinary geometry, including imported cutouts.
        // AO supplies the longitudinal coordinate (163/255 at the root).
        for (vertex,x) in m.verts[i as usize..].iter_mut().zip([32,127,127,32]){
            vertex.normal[3]=x;
        }
    }
    m.face(i,i+1,i+2,i+3)
}
#[allow(clippy::too_many_arguments)]
fn grasses(t:&world::Terrain,water:&dyn world::plugin::services::WaterField,g:&mut Geometry,x:f32,z:f32,w:f32,density:f32,d:&mut Dice,id:u32,clearings:&crate::clearing::Clearings){
    let mut m=Mesh::default();m.tag=id;
    let mut low=Mesh::default();low.tag=id;
    let shapes:[[f32;4];8]=[
        [0.046,0.59,0.59,0.99],[0.021,0.231,0.605,0.426],[0.445,0.409,0.95,0.544],[0.626,0.632,0.98,0.885],
        [0.245,0.023,0.623,0.209],[0.702,0.155,0.948,0.314],[0.703,0.057,0.887,0.163],[0.028,0.473,0.186,0.581]
    ];
    for _ in 0..(w*w*density*1.78)as usize{
        let (px,pz)=(x+d.unit()*w,z+d.unit()*w);
        let road=t.road(px,pz);
        let bank=water.bank(px,pz);
        if bank< -0.01||road<d.f(0.34,1.47){continue}
        let cover=noise(px*0.135,pz*0.135)*0.76+noise(px*0.46+10.,pz*0.42)*0.37+noise(px*0.052,pz*0.037)*0.27;
        if cover<d.f(0.18,0.946){continue}
        let wet=bank<1.17;
        let scale=d.f(0.63,1.47)*(if wet{2.35}else{1.})*(0.47+0.65*cover);
        let p=t.position(px,pz)-Vec3::Y*0.031;
        let hue=noise(px*0.113-5.,pz*0.063);
        let color=if wet{0xacc99b}else if hue<0.29{0xb5ce9f}else if hue<0.6{0xc7cdb5}else if hue<0.763{0xd6cdab}else{0xe8ceb0};
        let az=d.unit()*TAU;
        let height=scale*d.f(0.12,0.241);
        let seed=d.next_u32()as usize;
        let c=mat(color,52).shade(d.f(0.866,1.116));
        let n=t.normal(px,pz);
        for k in 0..if wet||cover>0.867{3}else{2}{
            let angle=az+k as f32*1.63;
            let (sin,cos)=angle.sin_cos();
            let a=vec3(cos,0.,sin);
            let b=vec3(sin,0.,-cos);
            let uv=shapes[(seed+k*3)%shapes.len()];
            let h=height*d.f(0.8,1.34);
            let aspect=((uv[2]-uv[0])/(uv[3]-uv[1])).clamp(1.12,2.43);
            let side=blade_side(a*h*aspect*0.55,n);
            let q=p+b*d.f(-0.099,0.12);
            spray(&mut m,q,q+(n+b*d.f(-0.29,0.31))*h,side,n*0.89+b*0.27,uv,c);
        }
        if d.unit()<0.45{
            let (sin,cos)=(az+2.3).sin_cos();
            let uv=d.choose(&[[0.004,0.037,0.143,0.537],[0.131,0.598,0.39,0.952],[0.445,0.607,0.684,0.96],[0.69,0.246,0.787,0.478]]);
            let side=blade_side(vec3(cos,0.,sin)*height*0.34,n);
            spray(&mut m,p,p+vec3(0.14,1.,0.06)*height*1.27,side,n,uv,mat(color,44));
        }
        if d.unit()<0.038 {
            let a=vec3(az.cos(),0.,az.sin());
            let b=vec3(-a.z,0.,a.x);
            let radius=d.f(0.007,0.015);
            let flower=mat(d.choose(&[0xcdb284,0xf6efd0,0xbc8f45,0xf1e5ae,0xccb4d0,0xa691b8]),TUFT);
            for j in 0..if d.unit()<0.59{3}else{1}{
                let q=p+n*height*(1.17+0.18*j as f32)+b*0.033*j as f32;
                low.quad_n([q-a*radius,q-b*radius+n*0.005,q+a*radius,q+b*radius+n*0.005],n,flower);
            }
        }
        if d.unit()<0.017{
            let r=d.f(0.025,0.124)*if wet{2.7}else{1.};
            low.stone(p,vec3(1.24,0.56,1.)*r,mat(d.choose(&[0x92866b,0x726a57,0xafa99a,0x92887d]),ROCK),d,5);
        }
    }
    clearings.mow(&mut m);clearings.mow(&mut low);
    g.add(&m,id,0,GRASS_ONLY|FIXED,0);
    g.add(&low,id,0,GRASS_ONLY|FIXED,0);
}
pub fn spruce(d:&mut Dice,detail:bool)->Mesh{
    spruce_sheet(d,detail,None)
}
pub(crate) fn spruce_sheet(d:&mut Dice,detail:bool,tips:Option<&[[f32;4];6]>)->Mesh{
    let mut m=Mesh::default();
    let h=8.;
    let trunk=mat(0x988370,50);
    let lean=vec3(d.f(-0.027,0.023),1.,d.f(-0.026,0.023));
    m.frustum(lean*-0.38,lean*7.6,0.18,0.025,trunk,if detail{12}else{6});
    let rings=if detail{16}else{9};
    for k in 0..rings{
        let f=k as f32/rings as f32;
        let y=(0.115+f*0.868)*h;
        let count=(if detail{11.}else{6.}-f*3.1)as u32;
        let init=d.unit()*TAU;
        let width=(1.-f).powf(0.715)*h*0.199*(1.+0.085*(f*20.).cos());
        for j in 0..count{
            let (s,c)=(init+j as f32*TAU/count as f32+d.f(-0.24,0.24)).sin_cos();
            let dir=vec3(c,0.,s);
            let right=vec3(-s,0.,c);
            let start=lean*(y+d.f(-0.12,0.13));
            let length=width*d.f(0.742,1.193);
            let tip=start+dir*length+Vec3::Y*d.f(-0.36+0.39*f,0.02+0.31*f)*length;
            let bright=d.f(0.78,1.032)*(0.82+f*0.232);
            let code=mat(d.choose(&[0xa2c594,0xabc696,0x889c80,0xc3c28b,0x94b98f]),53).shade(bright);
            let i=d.next_u32()%6;
            let x=(i%3)as f32/3.;let v=(i/3)as f32*0.5;
            let uv=tips.map_or([x+0.02,v+0.009,x+0.321,v+0.489],|r|r[i as usize]);
            if detail{
                m.frustum(start,tip,0.024*(1.-f*0.523),0.005,trunk,4);
                for branch in 0..3{
                    let sign=if branch%2==0{1.}else{-1.};
                    let t=0.23+branch as f32*0.18;
                    let a=start.lerp(tip,t);
                    let b=a+(dir*0.85+right*sign*0.51+Vec3::Y*d.f(-0.64,0.24))*length*0.733;
                    let side=(right*sign*0.82+Vec3::Y*d.f(-0.56,0.76))*length*0.292;
                    spray(&mut m,a,b,side,dir*0.56+Vec3::Y*0.426,uv,code.shade(d.f(0.786,1.126)));
                }
            }
            let side=(right+Vec3::Y*d.f(-0.68,0.69))*length*if detail{0.48}else{0.78};
            spray(&mut m,start-dir*0.1,tip+dir*length*0.21,side,Vec3::Y*0.53+dir*0.46,uv,code);
            let (a,b)=if j%2==0{([0.016,0.289,0.407,0.831],0.38)}else{([0.467,0.128,0.894,0.656],0.26)};
            let n=dir*0.78+Vec3::Y*0.45;
            let p=tip-Vec3::Y*b*length-dir*length*0.52;
            spray(&mut m,p,p+dir*length*0.44+Vec3::Y*(length*0.827+0.29),right*(length*0.63+0.061),n,a,mat(0xaac48e,54).shade(bright));
        }
    }
    for i in 0..4{
        let (c,s)=(i as f32*1.243).sin_cos();
        let p=lean*7.23;
        let apex=tips.map_or([0.015,0.013,0.337,0.487],|r|r[0]);
        spray(&mut m,p,lean*h+vec3(s*0.284,d.f(0.0,0.38),c*0.284),vec3(c,0.,-s)*0.346,vec3(s,0.72,c),apex,mat(0xa4bf8c,53))
    }
    m
}
pub fn thicket(m:&mut Mesh,p:Vec3,r:f32,d:&mut Dice,high:bool){
   let count=if high{64}else{16};
   for i in 0..count{
       let (sin,cos)=(i as f32*2.399).sin_cos();let dir=vec3(cos,0.,sin);
       let y=d.f(0.07,0.98);
       let tip=p+(dir*(1.11-y*y)+Vec3::Y*y)*r*d.f(0.64,1.27);
       let base=tip-Vec3::Y*r*0.668-dir*r*0.316;
       let c=mat(d.choose(&[0xbab487,0x8ea181,0xc9c7a4,0xb6b586]),45);
       let uv=d.choose(&[[0.02,0.054,0.327,0.434],[0.374,0.122,0.642,0.434],[0.709,0.032,0.985,0.414],[0.02,0.577,0.506,0.879],[0.513,0.572,0.975,0.897]]);
       let n=dir*0.66+Vec3::Y*0.645;
       spray(m,base,tip,vec3(-sin,d.f(-0.46,0.46),cos)*r*0.426,n,uv,c);
   }
}
