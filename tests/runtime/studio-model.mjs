/** A small model for the list: a box of 0.8 by 1.1 by 0.6 m that stands on its point. */
export function chair(height=1.1){
  const lo=[-.4,0,-.3],hi=[.4,height,.3],faces=[]
  for(const axis of [0,1,2])for(const side of [0,1]){
    const [j,k]=[0,1,2].filter(i=>i!==axis),quad=[[0,0],[1,0],[1,1],[0,1]].map(([a,b])=>{const p=[];p[axis]=side?hi[axis]:lo[axis];p[j]=a?hi[j]:lo[j];p[k]=b?hi[k]:lo[k];return p})
    const flip=(side===1)!==(axis!==1),n=[0,0,0];n[axis]=side?1:-1
    faces.push({quad:flip?[...quad].reverse():quad,n})
  }
  const pos=new Float32Array(faces.flatMap(f=>f.quad.flat())),nor=new Float32Array(faces.flatMap(f=>f.quad.flatMap(()=>f.n)))
  const idx=new Uint16Array(faces.flatMap((_,i)=>[0,1,2,0,2,3].map(v=>v+i*4)))
  const bin=Buffer.concat([pos,nor,idx].map(a=>Buffer.from(a.buffer)))
  const json={asset:{version:'2.0'},scene:0,scenes:[{nodes:[0]}],nodes:[{mesh:0}],materials:[{pbrMetallicRoughness:{baseColorFactor:[.2,.5,.8,1],metallicFactor:0}}],
    meshes:[{primitives:[{attributes:{POSITION:0,NORMAL:1},indices:2,material:0}]}],buffers:[{byteLength:bin.length}],
    bufferViews:[{buffer:0,byteOffset:0,byteLength:288},{buffer:0,byteOffset:288,byteLength:288},{buffer:0,byteOffset:576,byteLength:72}],
    accessors:[{bufferView:0,componentType:5126,count:24,type:'VEC3',min:lo,max:hi},{bufferView:1,componentType:5126,count:24,type:'VEC3'},{bufferView:2,componentType:5123,count:36,type:'SCALAR'}]}
  const text=Buffer.from(JSON.stringify(json)),pad=Buffer.concat([text,Buffer.alloc((4-text.length%4)%4,32)]),head=Buffer.alloc(20),mid=Buffer.alloc(8)
  head.write('glTF',0);head.writeUInt32LE(2,4);head.writeUInt32LE(28+pad.length+bin.length,8);head.writeUInt32LE(pad.length,12);head.write('JSON',16)
  mid.writeUInt32LE(bin.length,0);mid.write('BIN\0',4)
  return Buffer.concat([head,pad,mid,bin])
}
