export function plugin(path,read){
  const points=new Float32Array(path.flatMap(p=>[...p,0]))
  const segments=path.length-1
  const shared=`const segments=${segments}u;
  // Match the 1.8 degree optical push in the page. Matrix row length
  // gives the focal scale independently of camera pitch.
  fn focal()->f32 {
    return length(vec3f(oe.clip[0].y,oe.clip[1].y,oe.clip[2].y));
  }
  fn remaining()->f32 {
    let degrees=atan(1./focal())*114.591559;
    return f32(segments)*clamp((degrees-61.68)/1.8,0.,1.);
  }
  fn point(t:f32)->vec3f {
    let i=min(u32(t),segments-1u);
    return mix(points[i].xyz,points[i+1u].xyz,t-f32(i));
  }
  `
  const pathBinding={resource:'rope',name:'points'}
  return {
    version:'1.0.0',abi:2,profile:'simulation-v2',targets:['headless','web'],imports:[],
    capabilities:['gpu.frame','gpu.scene','gpu.storage','gpu.render','gpu.materials'],
    limits:{fuel:0,memoryPages:0,hostCalls:0,outputs:0},
    gpu:{abi:1,budget:{bytes:8192,invocations:0,vertices:54*segments+25*6+6},
      resources:{rope:{kind:'buffer',format:'vec4f',bytes:points.byteLength,
        data:Buffer.from(points.buffer).toString('base64')}},
      passes:[
        {id:'lightfield',stage:'post',vertices:3,
          bindings:[pathBinding,{resource:'@scene',name:'scene'},{resource:'@albedo:relight',name:'gains'},
            {resource:'@clamp',name:'bilinear'}],source:shared+read('lightfield.wgsl')},
        {id:'contact',stage:'draw',depth:'test',blend:'alpha',vertices:6,instances:segments,
          bindings:[pathBinding],source:shared+read('shadow.wgsl')},
        {id:'braid',stage:'draw',depth:'write',vertices:48,instances:segments,
          bindings:[pathBinding],source:shared+read('braid.wgsl')},
        {id:'embers',stage:'draw',depth:'write',vertices:6,instances:25,
          bindings:[pathBinding],source:shared+read('embers.wgsl')},
        {id:'spill',stage:'post',vertices:3,
          bindings:[pathBinding,{resource:'@scene',name:'scene'},{resource:'@normals',name:'normals'}],
          source:shared+read('spill.wgsl')}
      ]}
  }
}
