// Small ambient and low-frequency projected contact for flat, distant pedestrian surfaces.
struct Shade {
 @builtin(position) p:vec4f,
 @location(0) at:vec2f,
 @location(1) fade:f32,
}
@vertex fn vs_main(@builtin(vertex_index) vi:u32,@builtin(instance_index) ii:u32)->Shade{
 var out:Shade;
 if(ii>=u32(records[0].x)){out.p=vec4f(4.,4.,4.,1.);return out;}
 let k=ii*4u+1u;
 let root=records[k];
 if(root.w==3.||root.w==4.){out.p=vec4f(4.,4.,4.,1.);return out;}
 let scale=records[k+2u].w;
 let anchor=root.xyz-records[k+3u].xyz*(1.-oe.clock.w)+vec3f(0.,-.886*scale,0.);
 let xy=array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(1.,1.),vec2f(1.,1.),vec2f(-1.,1.),vec2f(-1.,-1.))[vi%6u];
 let long=vi>=6u;
 let mask=clamp((oe.sun.y-.08)*2.,0.,1.);
 let direction=-normalize(oe.sun.xz+vec2f(1e-5,0.));
 let offset=select(0.,.59,long);
 let width=select(.48,.33,long);
 let dx=direction*(xy.x*select(.49,.99,long)+offset)+vec2f(-direction.y,direction.x)*width*xy.y;
 out.p=oe.clip*vec4f(anchor+vec3f(dx.x,0.,dx.y)*scale,1.);
 out.at=xy;
 out.fade=select(.62,mask*.34,long);
 return out;
}
@fragment fn fs_main(a:Shade)->OESurface{
 var o:OESurface;
 o.color=vec4f(.027,.019,.024,(1.-smoothstep(.05,1.,dot(a.at,a.at)))*a.fade);
 o.motion=vec4f(0.);
 return o;
}
