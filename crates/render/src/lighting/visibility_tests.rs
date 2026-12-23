//! What a probe may light, tested on the GPU with the shaders' own functions:
//! a probe in a closed room reaches every corner of it and nothing past a wall.
use crate::gpu::{buf, empty, group};
use std::task::{Context, Poll, Waker};
use wgpu::{self as w, BufferUsages as B};

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// The source between two marks.
fn part<'a>(source: &'a str, from: &str, to: &str) -> &'a str {
    let start = source.find(from).unwrap();
    &source[start..start + source[start..].find(to).unwrap()]
}

#[test]
fn a_probe_lights_its_room_up_to_the_corners_and_nothing_past_the_walls() {
    let instance = w::Instance::default();
    let Ok(adapter) = block_on(instance.request_adapter(&w::RequestAdapterOptions {
        power_preference: w::PowerPreference::HighPerformance,
        ..Default::default()
    })) else {
        return;
    };
    let Ok((d, q)) = block_on(adapter.request_device(&w::DeviceDescriptor::default())) else { return };
    let light = include_str!("../shaders/light.wgsl");
    let trace = include_str!("../shaders/probes.wgsl");
    let source = [
        part(light, "struct Probe {", "@group"),
        part(light, "fn probe_visibility(", "fn observed("),
        part(trace, "fn probe_ray(", "@compute"),
        "const TAU=6.2831853;fn sq(x:f32)->f32{return x*x;}
@group(0) @binding(0) var<storage,read_write> out:array<f32>;
// A room of 16 by 2.9 by 16 m, seen by a probe at `o` with rays as long as a fine one's.
fn seen(o:vec3f)->Probe{
    var a=vec3f(0.);var b=a;var mu=a;var mv=a;var su=a;var sv=a;
    for(var j=0u;j<3000u;j++){
        let r=probe_ray(j,3000u,.5,0.);
        let t=max((vec3f(-8.,0.,-8.)-o)/r,(vec3f(8.,2.9,8.)-o)/r);
        let depth=min(11.,min(t.x,min(t.y,t.z)));
        let k=probe_weights(r);
        a+=k[0];b+=k[1];mu+=depth*k[0];mv+=depth*k[1];su+=sq(depth)*k[0];sv+=sq(depth)*k[1];
    }
    mu/=a;su/=a;mv/=b;sv/=b;
    var p:Probe;
    p.sh1=vec4u(0u,0u,pack2x16float(mu.xy),pack2x16float(vec2f(mu.z,mv.x)));
    p.vis=vec4u(pack2x16float(mv.yz),pack2x16float(su.xy),pack2x16float(vec2f(su.z,sv.x)),pack2x16float(sv.yz));
    return p;
}
fn share(p:Probe,o:vec3f,at:vec3f)->f32{let d=at-o;return probe_visibility(p,normalize(d),length(d));}
@compute @workgroup_size(1) fn main(){
    // Lookups lean .14 m off the surface they light.
    let low=vec3f(-7.2,1.4,-7.2);let near=seen(low);
    let under=vec3f(.3,2.85,-2.);let high=seen(under);
    var least=1.;var past=0.;
    for(var i=0u;i<=8u;i++){for(var j=0u;j<=8u;j++){
        let u=f32(i)/8.;let v=f32(j)/8.;
        // The floor, a wall and their corner within a cell of the probe.
        least=min(least,share(near,low,vec3f(mix(-7.86,-6.2,u),.14,mix(-7.86,-6.2,v))));
        least=min(least,share(near,low,vec3f(-7.86,mix(.14,2.4,u),mix(-7.86,-6.2,v))));
        // The next room, past a wall .3 m thick, and the floor above.
        past=max(past,share(near,low,vec3f(-8.44,mix(.14,2.4,u),mix(-7.86,-6.2,v))));
        past=max(past,share(high,under,vec3f(under.x+1.2*u,3.34,under.z+1.2*v)));
    }}
    out[0]=least;out[1]=past;
}",
    ]
    .concat();
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("probe visibility test"),
        source: w::ShaderSource::Wgsl(source.into()),
    });
    let pipe = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let (out, back) = (empty(&d, "out", B::STORAGE | B::COPY_SRC, 8), empty(&d, "back", B::MAP_READ | B::COPY_DST, 8));
    let bind = group(&d, &pipe, &[buf(0, &out)]);
    let mut e = d.create_command_encoder(&Default::default());
    {
        let mut pass = e.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    e.copy_buffer_to_buffer(&out, 0, &back, 0, 8);
    q.submit([e.finish()]);
    back.map_async(w::MapMode::Read, .., |r| r.unwrap());
    d.poll(w::PollType::wait_indefinitely()).unwrap();
    let [least, past]: [f32; 2] = bytemuck::pod_read_unaligned(&back.get_mapped_range(..).unwrap());
    assert!(least > 0.99, "a point in the room keeps {least} of the light");
    assert!(past < 0.01, "{past} of the light passes a wall");
}
