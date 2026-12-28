//! Reusable device resources. Layouts are reflected per shader entry point.
use wgpu as w;
use w::{Buffer,Device,Texture,TextureView,TextureFormat as F,TextureUsages as T,BufferUsages as B,ShaderModule};
#[path="forward_features.rs"] mod forward_features;
pub use forward_features::ForwardFeatures;
pub const DEPTH:F=F::Depth32Float;
pub const HDR:F=F::Rgba16Float;
/// Cloud density and erosion use the same sampler as 2D tiles. Their third
/// coordinate is world Z, which runs through negative and positive periods.
pub fn tile_sampler() -> w::SamplerDescriptor<'static> {
    w::SamplerDescriptor {
        label: Some("tile"),
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        mipmap_filter: w::MipmapFilterMode::Linear,
        address_mode_u: w::AddressMode::Repeat,
        address_mode_v: w::AddressMode::Repeat,
        #[cfg(fault = "cloud_z_clamp")]
        address_mode_w: w::AddressMode::ClampToEdge,
        #[cfg(not(fault = "cloud_z_clamp"))]
        address_mode_w: w::AddressMode::Repeat,
        ..Default::default()
    }
}
pub fn empty(d:&Device,name:&str,usage:B,n:usize)->Buffer{
 d.create_buffer(&w::BufferDescriptor{label:Some(name),size:n.max(4).next_multiple_of(4)as u64,usage,mapped_at_creation:false})
}
pub fn upload<T:bytemuck::Pod>(d:&Device,name:&str,usage:B,src:&[T])->Buffer{
 // Not wgpu's create_buffer_init: it panics on a lost device, which the caller finds out about by itself.
 let bytes:&[u8]=bytemuck::cast_slice(src);
 let buffer=d.create_buffer(&w::BufferDescriptor{label:Some(name),size:bytes.len().max(4).next_multiple_of(4)as u64,usage,mapped_at_creation:true});
 if let Ok(mut to)=buffer.get_mapped_range_mut(..){to.slice(..bytes.len()).copy_from_slice(bytes)}else{return buffer}
 buffer.unmap();
 buffer
}
#[derive(Clone)]
pub struct Image{pub texture:Texture,pub view:TextureView,pub bytes:usize,pub name:&'static str,pub width:u32,pub height:u32}
impl Image{
 pub fn new(d:&Device,name:&'static str,width:u32,height:u32,format:F)->Self{
   Self::with_usage(d,name,width,height,format,T::empty())
 }
 pub fn storage(d:&Device,name:&'static str,width:u32,height:u32,format:F)->Self{
   let texture=d.create_texture(&w::TextureDescriptor{label:Some(name),
      size:w::Extent3d{width,height,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:w::TextureDimension::D2,
      format,usage:T::TEXTURE_BINDING|T::STORAGE_BINDING,view_formats:&[],texture_binding_view_dimension:None});
   let view=texture.create_view(&Default::default());
   let bpp=match format{F::Rgba32Uint|F::Rgba32Float=>16,HDR|F::Rgba16Uint=>8,_=>4};
   Self{texture,view,bytes:(width*height*bpp)as usize,name,width,height}
 }
 pub fn with_usage(d:&Device,name:&'static str,width:u32,height:u32,format:F,extra:T)->Self{
   let usage=extra|if format==F::R32Float{T::STORAGE_BINDING|T::TEXTURE_BINDING}else{T::TEXTURE_BINDING|T::RENDER_ATTACHMENT|T::COPY_SRC};
   let texture=d.create_texture(&w::TextureDescriptor{label:Some(name),
      size:w::Extent3d{width,height,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:w::TextureDimension::D2,
      format,usage,view_formats:&[],texture_binding_view_dimension:None});
   let view=texture.create_view(&Default::default());
   let bpp=match format{F::Rgba32Uint|F::Rgba32Float=>16,HDR|F::Rgba16Uint=>8,F::R8Unorm=>1,_=>4};
   Self{texture,view,bytes:(width*height*bpp)as usize,name,width,height}
 }
}
pub fn grain_map(d:&Device,queue:&w::Queue)->TextureView{
    let n=256;
    let texture=d.create_texture(&w::TextureDescriptor{label:Some("tiling material noise"),
      size:w::Extent3d{width:n,height:n,depth_or_array_layers:1},mip_level_count:9,sample_count:1,dimension:w::TextureDimension::D2,
      format:F::Rgba8Unorm,usage:T::COPY_DST|T::TEXTURE_BINDING,view_formats:&[],texture_binding_view_dimension:None});
    let mut pixels=vec![0u8;(n*n*4)as usize];
    let wrap=|x:i32,y:i32,freq:i32,seed:i32|{
       let a=x.rem_euclid(freq);let b=y.rem_euclid(freq);(world::mix((seed*231741+a*9731+b*974371)as u32)>>24)as f32
    };
    for z in 0..n{for x in 0..n{
       let noise=|freq:i32,seed:i32|{
          let u=x as f32*freq as f32/n as f32;let v=z as f32*freq as f32/n as f32;
          let i=u as i32;let j=v as i32;
          let a=art::landscape::smooth(0.,1.,u.fract());let b=art::landscape::smooth(0.,1.,v.fract());
          let p=|dx,dy|wrap(i+dx,j+dy,freq,seed);
          (p(0,0)*(1.-a)+p(1,0)*a)*(1.-b)+(p(0,1)*(1.-a)+p(1,1)*a)*b
       };
       let start=((x+n*z)*4)as usize;
       for k in 0..4{
          let shift=k*17;
          let c=match k{
             0|1=>noise(31,shift)*0.46+noise(84,shift+1)*0.35+noise(256,shift+2)*0.19,
             2=>noise(8,shift)*0.48+noise(23,shift+1)*0.27+noise(71,shift+2)*0.16+noise(175,shift+3)*0.09,
             _=>noise(176,89)*0.42+noise(253,96)*0.58
          };
          pixels[start+k as usize]=((c-127.)*1.26+127.)as u8;
       }
    }}
    for mip in 0..9{
       let size=n>>mip;
       queue.write_texture(w::TexelCopyTextureInfo{texture:&texture,mip_level:mip,origin:w::Origin3d::ZERO,aspect:w::TextureAspect::All},
         &pixels[..(size*size*4)as usize],w::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(size*4),rows_per_image:Some(size)},
         w::Extent3d{width:size,height:size,depth_or_array_layers:1});
       for y in 0..size/2{for x in 0..size/2{
          for k in 0..4{
             let i=((x+y*size)*8+k)as usize;
             pixels[((x+y*size/2)*4+k)as usize]=((pixels[i]as u32+pixels[i+4]as u32+pixels[i+size as usize*4]as u32+pixels[i+size as usize*4+4]as u32)/4)as u8
          }
       }}
    }
    texture.create_view(&Default::default())
}
#[path="shader_source.rs"] pub mod shader_source;
#[cfg(not(target_arch="wasm32"))]
pub use crate::pipeline_batch::{CompileRecord,compute,module,module_timed,render,render_timed};
/// The browser's own calls group its pipelines, so nothing is grouped here.
#[cfg(target_arch="wasm32")]
pub use ungrouped::{CompileRecord,compute,module,module_timed,render,render_timed};
#[cfg(target_arch="wasm32")]
mod ungrouped{
 use wgpu as w;
 #[derive(Clone,Copy,Debug,Default,PartialEq)]
 pub struct DxilStats{pub hits:u64,pub misses:u64,pub unsigned_skipped:u64,pub compile_ms:f64,pub read_ms:f64}
 #[derive(Clone,Copy,Debug,Default,PartialEq)]
 pub struct CompileRecord{pub elapsed_ms:f64,pub dxil:DxilStats}
 pub fn module(d:&w::Device,name:&str,code:String)->w::ShaderModule{d.create_shader_module(w::ShaderModuleDescriptor{label:Some(name),source:w::ShaderSource::Wgsl(code.into())})}
 pub fn module_timed(d:&w::Device,name:&str,code:String)->(w::ShaderModule,CompileRecord){
  let start=crate::timestamp();
  let m=module(d,name,code);
  (m,CompileRecord{elapsed_ms:(crate::timestamp()-start).max(0.),dxil:DxilStats::default()})
 }
 pub fn render(d:&w::Device,m:&w::ShaderModule,_:String,make:impl Fn(&w::Device,&w::ShaderModule)->w::RenderPipeline)->w::RenderPipeline{make(d,m)}
 pub fn render_timed(d:&w::Device,m:&w::ShaderModule,_:String,make:impl Fn(&w::Device,&w::ShaderModule)->w::RenderPipeline)->(w::RenderPipeline,CompileRecord){
  let start=crate::timestamp();
  let p=make(d,m);
  (p,CompileRecord{elapsed_ms:(crate::timestamp()-start).max(0.),dxil:DxilStats::default()})
 }
 pub fn compute(d:&w::Device,m:&w::ShaderModule,_:String,make:impl Fn(&w::Device,&w::ShaderModule)->w::ComputePipeline)->w::ComputePipeline{make(d,m)}
}
pub fn shader(d:&Device,name:&str,src:&str,lighting:bool)->ShaderModule{
 let code=shader_source::link(src,lighting);
 module(d,name,code)
}
pub fn shader_f16(d:&Device,name:&str,src:&str,lighting:bool)->ShaderModule{
 let f16=d.features().contains(w::Features::SHADER_F16);
 let code=shader_source::link_with_f16(src,lighting,f16);
 module(d,name,code)
}
pub fn cs(d:&Device,shader:&ShaderModule,entry:&str)->w::ComputePipeline{
 let name=entry.to_owned();
 compute(d,shader,name.clone(),move|d,m|d.create_compute_pipeline(&w::ComputePipelineDescriptor{label:Some(&name),layout:None,module:m,entry_point:Some(&name),compilation_options:Default::default(),cache:None}))
}
const VERTS:[w::VertexAttribute;6]=w::vertex_attr_array![0=>Float32x3,1=>Snorm8x4,2=>Unorm8x4,3=>Uint8x4,4=>Unorm16x2,5=>Uint32];
const OBJECT:[w::VertexAttribute;5]=w::vertex_attr_array![6=>Float32x4,7=>Float32x4,8=>Float32x4,9=>Float32x4,10=>Float32x4];
// Models read their vertices from storage binding 60 and their instances from
// 15. The one attribute is a portable instance index at location 6, for
// indirect cluster draws without INDIRECT_FIRST_INSTANCE.
const MODEL_INSTANCE_ID:[w::VertexAttribute;1]=w::vertex_attr_array![6=>Uint32];
pub fn raster(d:&Device,module:&ShaderModule,vs:&str,fs:Option<&str>,formats:&[F],depth:bool)->w::RenderPipeline{
 raster_with_constants(d,module,vs,fs,formats,depth,&[])
}
pub fn raster_timed(d:&Device,module:&ShaderModule,vs:&str,fs:Option<&str>,formats:&[F],depth:bool)->(w::RenderPipeline,CompileRecord){
 raster_with_constants_timed(d,module,vs,fs,formats,depth,&[])
}
pub fn forward_surface(d:&Device,module:&ShaderModule,vs:&str,fs:&str,formats:&[F],features:ForwardFeatures)->w::RenderPipeline{
 raster_with_constants(d,module,vs,Some(fs),formats,true,&features.constants())
}
/// The program that shades the thin G-buffer. See `TOLD` in main.wgsl.
pub fn custom_resolve(d:&Device,module:&ShaderModule,formats:&[F],features:ForwardFeatures)->w::RenderPipeline{
 let [absent]=features.constants();
 raster_with_constants(d,module,"fullscreen",Some("custom_resolve"),formats,true,&[absent,("TOLD",1.)])
}
/// A pass over the screen that finds out about the light on the thin G-buffer.
pub fn told_light(d:&Device,module:&ShaderModule,fs:&str,formats:&[F],features:ForwardFeatures)->w::RenderPipeline{
 raster_with_constants(d,module,"fullscreen",Some(fs),formats,false,&features.constants())
}
pub fn forward_surface_timed(d:&Device,module:&ShaderModule,vs:&str,fs:&str,formats:&[F],features:ForwardFeatures)->(w::RenderPipeline,CompileRecord){
 raster_with_constants_timed(d,module,vs,Some(fs),formats,true,&features.constants())
}
pub fn viewmodel_blend_timed(d:&Device,module:&ShaderModule,formats:&[F],features:ForwardFeatures)->(w::RenderPipeline,CompileRecord){
 let recipe=format!("viewmodel transparent {formats:?} {:?}",features.constants());
 let formats=formats.to_vec();
 render_timed(d,module,recipe,move|d,module|viewmodel_blend_now(d,module,&formats,features))
}
pub fn viewmodel_blend(d:&Device,module:&ShaderModule,formats:&[F],features:ForwardFeatures)->w::RenderPipeline{
 viewmodel_blend_timed(d,module,formats,features).0
}
fn viewmodel_blend_now(d:&Device,module:&ShaderModule,formats:&[F],features:ForwardFeatures)->w::RenderPipeline{
 let buffers=[
  Some(w::VertexBufferLayout{array_stride:4,step_mode:w::VertexStepMode::Instance,attributes:&MODEL_INSTANCE_ID}),
 ];
 let targets:Vec<_>=formats.iter().enumerate().map(|(slot,&format)|{
  let blend=slot<2;
  Some(w::ColorTargetState{
   format,
   blend:blend.then_some(w::BlendState::ALPHA_BLENDING),
   write_mask:if blend{w::ColorWrites::RED|w::ColorWrites::GREEN|w::ColorWrites::BLUE}else{w::ColorWrites::empty()},
  })
 }).collect();
 let constants=features.constants();
 d.create_render_pipeline(&w::RenderPipelineDescriptor{
  label:Some("viewmodel transparent"),
  layout:None,
  vertex:w::VertexState{module,entry_point:Some("visual"),compilation_options:Default::default(),buffers:&buffers},
  primitive:w::PrimitiveState{topology:w::PrimitiveTopology::TriangleList,cull_mode:None,..Default::default()},
  depth_stencil:Some(w::DepthStencilState{
   format:DEPTH,
   depth_write_enabled:Some(false),
   depth_compare:Some(w::CompareFunction::GreaterEqual),
   stencil:Default::default(),
   bias:Default::default(),
  }),
  multisample:Default::default(),
  fragment:Some(w::FragmentState{
   module,
   entry_point:Some("transparent_held"),
   compilation_options:w::PipelineCompilationOptions{constants:&constants,..Default::default()},
   targets:&targets,
  }),
  multiview_mask:None,
  cache:None,
 })
}
fn raster_with_constants(d:&Device,module:&ShaderModule,vs:&str,fs:Option<&str>,formats:&[F],depth:bool,constants:&[(&'static str,f64)])->w::RenderPipeline{
 raster_with_constants_timed(d,module,vs,fs,formats,depth,constants).0
}
pub fn raster_with_constants_timed(d:&Device,module:&ShaderModule,vs:&str,fs:Option<&str>,formats:&[F],depth:bool,constants:&[(&'static str,f64)])->(w::RenderPipeline,CompileRecord){
 let recipe=format!("{vs} {fs:?} {formats:?} {depth} {constants:?}");
 let (vs,fs,formats,constants)=(vs.to_owned(),fs.map(str::to_owned),formats.to_vec(),constants.to_vec());
 render_timed(d,module,recipe,move|d,m|raster_now(d,m,&vs,fs.as_deref(),&formats,depth,&constants))
}
fn raster_now(d:&Device,module:&ShaderModule,vs:&str,fs:Option<&str>,formats:&[F],depth:bool,constants:&[(&str,f64)])->w::RenderPipeline{
 let shadow=matches!(vs,"terrain_near"|"terrain_far"|"visual_near"|"visual_far");let sky=fs==Some("sky");
 let gas=matches!(fs,Some("gas_scene"|"gas_layer"));
 let layer=matches!(fs,Some("dust_layer"|"gas_layer"));let particles=layer||fs==Some("dust")||gas;
 let depth_only=fs==Some("solid_depth");
 let vis_resolve=fs==Some("vis_resolve");
 let custom_resolve=fs==Some("custom_resolve");
 let custom_gbuf=matches!(fs,Some("custom_gbuf_model"|"custom_gbuf_surface"));
 let tells=matches!(fs,Some("custom_shade"|"custom_bounce"|"custom_lamps"));
 // Layers on surfaces gather colour times opacity, and in alpha what still shows through.
 let gathers=fs==Some("custom_layer_model");
 // Soft shadows add up what each layer takes and at what depth.
 let haze=fs==Some("custom_haze_model");
 let prepass=depth_only||matches!(fs,Some("coverage"|"solid_coverage"));let shaded=matches!(fs,Some("surface"|"model_surface"|"deep_surface"|"living_surface"|"hair_surface"|"coat_surface"));let transparent=matches!(fs,Some("transparent"|"transparent_plain"));
 let model=[Some(w::VertexBufferLayout{array_stride:4,step_mode:w::VertexStepMode::Instance,attributes:&MODEL_INSTANCE_ID})];
 let vertex=[Some(w::VertexBufferLayout{array_stride:art::VERTEX_BYTES as u64,step_mode:w::VertexStepMode::Vertex,attributes:&VERTS}),Some(w::VertexBufferLayout{array_stride:80,step_mode:w::VertexStepMode::Instance,attributes:&OBJECT})];
 let targets:Vec<_>=formats.iter().enumerate().map(|(slot,&format)|{
     // Transparent surfaces also blend their distance into the veil.
     let blend=slot<2&&(particles||transparent)||slot==2&&transparent||gathers||haze;
     // Optional tags follow exact coverage. Opaque surfaces write shading
     // normals. Transparency cannot blend over or replace either signal.
     // Visibility buffer resolve writes color, motion, and all active signals
     // when a SW-rasterized pixel passes the Reverse-Z Greater depth test.
     // Deferred custom resolve writes color, motion, normals, scatter, and
     // indirect while preserving R32Uint coverage tags (`ColorWrites::empty()`).
     let hides=layer&&slot==1;
     let writes=if depth_only{false}else if vis_resolve||custom_gbuf||gathers||tells||haze{true}else if slot<2{!prepass}else if format==F::R32Uint{prepass}else{shaded||custom_resolve||transparent};
     // The opaque colour's alpha holds the share that ambient occlusion may
     // darken. A blended surface scales it by what it lets through, so the
     // composite darkens only the opaque light seen behind it.
     // The particle layer's alpha holds the same share, for the scene behind it.
     let share=(transparent||layer)&&slot==0||gathers;
     let alpha=w::BlendComponent{src_factor:w::BlendFactor::Zero,dst_factor:w::BlendFactor::OneMinusSrcAlpha,operation:w::BlendOperation::Add};
     // The second target gathers the opacity that things in front hide.
     let sum=w::BlendComponent{src_factor:w::BlendFactor::One,dst_factor:w::BlendFactor::One,operation:w::BlendOperation::Add};
     let gather=w::BlendComponent{src_factor:w::BlendFactor::OneMinusDst,dst_factor:w::BlendFactor::One,operation:w::BlendOperation::Add};
     Some(w::ColorTargetState{format,blend:blend.then_some(if haze{w::BlendState{color:sum,alpha:sum}}else if hides{w::BlendState{color:gather,alpha:gather}}else if gas{w::BlendState{alpha,..w::BlendState::PREMULTIPLIED_ALPHA_BLENDING}}else if share{w::BlendState{alpha,..w::BlendState::ALPHA_BLENDING}}else{w::BlendState::ALPHA_BLENDING}),
        write_mask:if !writes{w::ColorWrites::empty()}else if blend&&!share&&!haze{w::ColorWrites::RED|w::ColorWrites::GREEN|w::ColorWrites::BLUE}else{w::ColorWrites::ALL}})
 }).collect();
 d.create_render_pipeline(&w::RenderPipelineDescriptor{label:Some(if vs=="fullscreen"{fs.unwrap_or(vs)}else{vs}),layout:None,
   vertex:w::VertexState{module,entry_point:Some(vs),compilation_options:Default::default(),buffers:if vs=="fullscreen"||vs=="diagnostic_stroke"||particles{&[]}else if vs.starts_with("visual"){&model}else if vs=="scenery"||vs.starts_with("terrain_"){&vertex}else{&vertex[..1]}},
   primitive:w::PrimitiveState{topology:if fs==Some("diagnostic_wire"){w::PrimitiveTopology::LineList}else{w::PrimitiveTopology::TriangleList},cull_mode:None,..Default::default()},
   depth_stencil:depth.then_some(w::DepthStencilState{format:DEPTH,depth_write_enabled:Some(vis_resolve||(!sky&&!shaded&&!transparent&&!custom_resolve&&!custom_gbuf&&!gathers)),
     depth_compare:Some(if shadow{w::CompareFunction::LessEqual}else if vis_resolve{w::CompareFunction::Greater}else if custom_resolve{w::CompareFunction::Always}else if shaded||custom_gbuf{w::CompareFunction::Equal}else{w::CompareFunction::GreaterEqual}),stencil:Default::default(),
     bias:if shadow{w::DepthBiasState{constant:2,slope_scale:1.1,clamp:0.}}else{Default::default()}}),
   multisample:Default::default(),fragment:fs.map(|name|w::FragmentState{module,entry_point:Some(name),compilation_options:w::PipelineCompilationOptions{constants,..Default::default()},targets:&targets}),
   multiview_mask:None,cache:None
 })
}
pub fn screen(d:&Device,m:&ShaderModule,name:&str,fmt:F)->w::RenderPipeline{raster(d,m,"fullscreen",Some(name),&[fmt],false)}

pub trait Bind{fn layout(&self)->w::BindGroupLayout;}
impl Bind for w::RenderPipeline{fn layout(&self)->w::BindGroupLayout{self.get_bind_group_layout(0)}}
impl Bind for w::ComputePipeline{fn layout(&self)->w::BindGroupLayout{self.get_bind_group_layout(0)}}
pub fn group(d:&Device,p:&impl Bind,entries:&[w::BindGroupEntry<'_>])->w::BindGroup{
    d.create_bind_group(&w::BindGroupDescriptor{label:None,layout:&p.layout(),entries})
}
pub fn buf(binding:u32,v:&Buffer)->w::BindGroupEntry<'_>{w::BindGroupEntry{binding,resource:v.as_entire_binding()}}
/// All of a buffer behind its first `from` bytes.
pub fn behind(binding:u32,v:&Buffer,from:usize)->w::BindGroupEntry<'_>{w::BindGroupEntry{binding,resource:w::BindingResource::Buffer(w::BufferBinding{buffer:v,offset:from as u64,size:None})}}
pub fn tex(binding:u32,v:&TextureView)->w::BindGroupEntry<'_>{w::BindGroupEntry{binding,resource:w::BindingResource::TextureView(v)}}
pub fn sample(binding:u32,v:&w::Sampler)->w::BindGroupEntry<'_>{w::BindGroupEntry{binding,resource:w::BindingResource::Sampler(v)}}

pub fn attach(view:&TextureView,load:bool)->Option<w::RenderPassColorAttachment<'_>>{
 Some(w::RenderPassColorAttachment{view,depth_slice:None,resolve_target:None,ops:w::Operations{load:if load{w::LoadOp::Load}else{w::LoadOp::Clear(w::Color::BLACK)},store:w::StoreOp::Store}})
}
/// Clear forward-Z shadow depth to 1.0 (far).
pub fn z_attach_shadow(view:&TextureView)->Option<w::RenderPassDepthStencilAttachment<'_>>{
 Some(w::RenderPassDepthStencilAttachment{view,depth_ops:Some(w::Operations{load:w::LoadOp::Clear(1.),store:w::StoreOp::Store}),stencil_ops:None})
}
/// Clear Reverse-Z scene depth to 0.0 (far).
pub fn z_attach_scene(view:&TextureView)->Option<w::RenderPassDepthStencilAttachment<'_>>{
 Some(w::RenderPassDepthStencilAttachment{view,depth_ops:Some(w::Operations{load:w::LoadOp::Clear(0.),store:w::StoreOp::Store}),stencil_ops:None})
}
pub fn z_load(view:&TextureView)->Option<w::RenderPassDepthStencilAttachment<'_>>{
 Some(w::RenderPassDepthStencilAttachment{view,depth_ops:Some(w::Operations{load:w::LoadOp::Load,store:w::StoreOp::Store}),stencil_ops:None})
}
pub fn dispatch(e:&mut w::CommandEncoder,name:&str,p:&w::ComputePipeline,bindings:&w::BindGroup,x:u32,y:u32,timestamp_writes:Option<w::ComputePassTimestampWrites<'_>>){
 dispatch_3d(e,name,p,bindings,x,y,1,timestamp_writes)
}
pub fn dispatch_3d(e:&mut w::CommandEncoder,name:&str,p:&w::ComputePipeline,bindings:&w::BindGroup,x:u32,y:u32,z:u32,timestamp_writes:Option<w::ComputePassTimestampWrites<'_>>){
 let mut pass=e.begin_compute_pass(&w::ComputePassDescriptor{label:Some(name),timestamp_writes});
 pass.set_pipeline(p);pass.set_bind_group(0,bindings,&[]);if x!=0&&y!=0&&z!=0{pass.dispatch_workgroups(x,y,z)}
}
pub fn quad(e:&mut w::CommandEncoder,name:&str,p:&w::RenderPipeline,bindings:&w::BindGroup,view:&TextureView,timestamp_writes:Option<w::RenderPassTimestampWrites<'_>>){
 let mut pass=e.begin_render_pass(&w::RenderPassDescriptor{label:Some(name),timestamp_writes,color_attachments:&[attach(view,false)],..Default::default()});
 pass.set_pipeline(p);pass.set_bind_group(0,bindings,&[]);pass.draw(0..3,0..1)
}
