export function plugin(path,read){
  const points=new Float32Array(path.flatMap(p=>[...p,0]))
  const segments=path.length-1
  const shared=`const segments=${segments}u;
  fn remaining()->f32 {
    return f32(segments)*(1.-controls[0].x);
  }
  fn point(t:f32)->vec3f {
    let i=min(u32(t),segments-1u);
    return mix(points[i].xyz,points[i+1u].xyz,t-f32(i));
  }
  `
  const inputs=[{resource:'rope',name:'points'},{resource:'@params',name:'controls'}]
  return {
    version:'1.0.0',abi:2,profile:'simulation-v2',targets:['headless','web'],imports:[],
    capabilities:['gpu.frame','gpu.scene','gpu.storage','gpu.render','gpu.materials'],
    limits:{fuel:0,memoryPages:0,hostCalls:0,outputs:0},
    gpu:{abi:1,budget:{bytes:8192,invocations:0,vertices:54*segments+25*6+6},
      resources:{rope:{kind:'buffer',format:'vec4f',bytes:points.byteLength,
        data:Buffer.from(points.buffer).toString('base64')}},
      passes:[
        {id:'lightfield',stage:'post',vertices:3,
          bindings:[...inputs,{resource:'@scene',name:'scene'},{resource:'@albedo:relight',name:'gains'},
            {resource:'@clamp',name:'bilinear'}],source:shared+read('lightfield.wgsl')},
        {id:'contact',stage:'draw',depth:'test',blend:'alpha',vertices:6,instances:segments,
          bindings:inputs,source:shared+read('shadow.wgsl')},
        {id:'braid',stage:'draw',depth:'write',vertices:48,instances:segments,
          bindings:inputs,source:shared+read('braid.wgsl')},
        {id:'embers',stage:'draw',depth:'write',vertices:6,instances:25,
          bindings:inputs,source:shared+read('embers.wgsl')},
        {id:'spill',stage:'post',vertices:3,
          bindings:[...inputs,{resource:'@scene',name:'scene'},{resource:'@normals',name:'normals'}],
          source:shared+read('spill.wgsl')}
      ]}
  }
}
