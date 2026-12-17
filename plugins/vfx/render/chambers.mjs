import {strict as check} from 'node:assert'
import {writeFile} from 'node:fs/promises'
import path from 'node:path'

export async function checkChambers(page,inputs,output,receipt,profile){
  await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(32,0)
    g.advance(45)
    globalThis.chamber = async(x,alpha=1)=>{
      const camera={eye:[x,1.46,3],target:[x,1.41,0],fov:56,alpha,jitter:false,
                    seconds:g.tick()/60,effects:false,cut:true,clearGi:true}
      await draw(camera)
      const b=await r.extensionData('vfx','counters',0,0,96*4,1)
      const report=JSON.parse(r.report())
      return {camera,counters:[...new Uint32Array(b.buffer,b.byteOffset,96)],
              tick:g.tick(),digest:g.digest(),frame:r.frame_number(),ext:report.extensions}
    }
  })
  const views={}
  for(const [room,x] of Object.entries(inputs.rooms)){
    const row=await page.evaluate(x=>chamber(x),x)
    await page.screenshot({path:path.join(output,room+'.png')})
    views[room]=row
    const c=row.counters
    console.log(profile,room,c.slice(2,8),c.slice(80,96))
    check.equal(c[0],row.tick)
    check.equal(c[1],row.frame)
    check.equal(c[2],inputs.count)
    if(inputs.control){
      check.equal(c[3],0)
      continue
    }
    check.equal(c[8],1)
    check.equal(c[9],1)
    check.equal(c[15],0)
    check.equal(c[82],388)
    check.equal(c[83],382)
    check.equal(c[84],2)
    check.equal(c[95],0)
    if(room==='blank')check.equal(c[3],0)
    if(room==='portal'||room==='lights'){
      check.equal(c[86],19)
      check.equal(c[88],profile==='compact'?8:16)
      check.equal(c[88]+c[89],c[86])
    }
    if(room==='portal'||room==='meshes'){
      check.equal(c[80],34)
      check.ok(c[81]>0 && c[81]<34)
    }
    if(room==='distortion'||room==='portal')check.equal(c[87],1)
    if(room==='decal'||room==='portal')check.equal(c[85],1)
    if(room==='sprites'||room==='portal')check.equal(c[7],171)
    if(room==='palette')check.deepEqual(c.slice(91,95),[1,1,1,0])
    if(room==='diagnose')check.equal(c[11],1)
  }
  const save=report=>writeFile(path.join(output,'chambers.json'),
    JSON.stringify({build:receipt.build,profile,views,inputs,...report},null,2))
  if(inputs.control)return save({})
  const links=await page.evaluate(async()=>{
    const read=async(name,words,bytes=0,format='u')=>{
      const raw=await r.extensionData('vfx',name,bytes,0,4*words,1)
      const View=format==='u'?Uint32Array:Float32Array
      return [...new View(raw.buffer,raw.byteOffset,words)]
    }
    return {edges:await read('links',388*2),spans:await read('lengths',388*2,0,'f'),
            pose:await read('pose',388*4,0,'f')}
  })
  // CPU reference over the interleaved ordering of two instances per view,
  // each with an independent break. Compare every knot to its neighbors.
  const last=new Map()
  const arcs=[]
  for(let i=0;i<388;i++){
    const flags=inputs.flags[i],key=flags>>>16 & 4095
    const left=flags&2048?2048:(last.get(key)??2048)
    check.equal(links.edges[2*i],left)
    if(left<2048){
      check.equal(links.edges[2*left+1],i)
      const gaps=[0,1,2].map(k=>links.pose[4*left+k]-links.pose[4*i+k])
      arcs[i]=arcs[left]+Math.hypot(...gaps)
    }else arcs[i]=0
    last.set(key,i)
  }
  const arcError=Math.max(...arcs.map((value,i)=>Math.abs(value-links.spans[2*i+1])))
  check.ok(arcError<.00003,'accumulated arc error '+arcError)
  const positions=await page.evaluate(async({x,count})=>{
    const positions=[]
    for(const alpha of [0,.5,1]){
      await chamber(x,alpha)
      const raw=await r.extensionData('vfx','pose',(count-2)*16,0,32,1)
      positions.push([...new Float32Array(raw.buffer,raw.byteOffset,8)])
    }
    return positions
  },{x:inputs.rooms.diagnose,count:inputs.count})
  for(let j=0;j<2;j++){
    check.equal(positions[j][0],positions[j+1][0],'paused row must stay fixed')
    check.ok(Math.abs(positions[j+1][4]-positions[j][4]-.1)<.00001)
  }
  await save({positions,arcError,links})
}
