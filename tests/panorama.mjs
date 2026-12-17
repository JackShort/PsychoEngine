// Run against a standalone game containing a 4096 background. The same
// committed scene and draw pipeline supply every pixel, including controls.
import assert from 'node:assert/strict'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const [,,folder,out,profile='standard']=process.argv
assert(folder&&out&&['compact','standard'].includes(profile))
const compact=profile==='compact', root=path.resolve(folder)
const manifest=JSON.parse(await readFile(path.join(root,'manifest.json')))
const client='app-'+manifest.build
const sky=manifest.files['world.sky'],image=manifest.files['background.sky']
assert(image&&!image.startup&&sky.startup)
await mkdir(out,{recursive:true})
const [width,height]=compact?[960,540]:[1920,1080]
const result={build:manifest.build,profile,width,height,base:sky.sha256,detail:image.sha256}
await fixture(async(page)=>{
  const rows=result.tests=await page.evaluate(async({client,compact})=>{
    const {prepare_background}=await import('./'+client+'/player.js')
    for(const p of meta.pages.slice(1))await load(p.id)
    const read=async n=>new Uint8Array(await(await fetch(client+'/'+n)).arrayBuffer())
    const [base,extra]=await Promise.all(['world.sky','background.sky'].map(read))
    const check=(fn,msg)=>{
      try{fn()}catch(e){if(msg&&!String(e).includes(msg))throw e;return String(e)}
      throw Error('Expected refusal '+msg)
    }
    const start=JSON.parse(r.report()).sky
    const errors=[check(()=>prepare_background(extra.slice(0,-1)),'invalid panorama')]
    const packet=prepare_background(extra)
    const status=()=>JSON.parse(r.report()).sky
    if(compact){
      errors.push(check(()=>r.backgroundSlice(packet,0),'Standard panorama'))
      return {start,errors,after:status()}
    }
    if(!start.background.detail)throw Error('Full fixture did not require background')
    r.sky(base)
    const fallback=status()
    errors.push(check(()=>r.backgroundSlice(packet.subarray(1),0),'length'))
    packet[19]^=1
    errors.push(check(()=>r.backgroundSlice(packet,0),'does not match'))
    packet[19]^=1
    const first=r.backgroundSlice(packet,0), pending=status()
    errors.push(check(()=>r.backgroundSlice(packet,0),'in progress'))
    errors.push(check(()=>r.backgroundSlice(packet,first+1),'out-of-order'))
    errors.push(check(()=>r.backgroundSlice(packet.subarray(),first),'out-of-order'))
    r.sky(base)
    errors.push(check(()=>r.backgroundSlice(packet,first),'no pending'))
    g.advance(16)
    const camera=JSON.parse(g.game_camera(1))||JSON.parse(g.hud()).play?.camera
    const cam={...camera,cut:true,clearGi:true,alpha:1,jitter:false,effects:false,seconds:16/60,scale:1,debug:0}
    const digest=g.digest()
    const hash=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),b=>b.toString(16).padStart(2,'0')).join('')
    const capture=async()=>{
      await draw({...cam,debug:4},2)
      const ids=await r.objectIds()
      await draw(cam,12)
      const frame=await r.diagnosticHistory(g)
      // Only the forward target can isolate surface lighting from the
      // background. The later pass may reflect a sky pixel on a ship, or
      // filter a neighbouring sky texel along its silhouette.
      const [w,h]=JSON.parse(frame.report).internal
      if(w*h!==ids.length)throw Error('inconsistent readback dimensions')
      const forward=await r.linearPixels(0,0,w,h)
      const motion=new Uint16Array(frame.motion.buffer,frame.motion.byteOffset,frame.motion.byteLength/2)
      const pixels=new Uint16Array(frame.input.buffer,frame.input.byteOffset,frame.input.byteLength/2)
      const observation={digest:g.digest(),sky:status(),ids:await hash(ids),hdr:await hash(frame.input),forward:await hash(forward)}
      if(g.digest()!==digest)throw Error('a draw advanced gameplay')
      let changed=0,receiverChanges=0,receiverPixels=0,skyPixels=0,forwardChanges=0,forwardSkyChanges=0,edgeChanges=0,glossyChanges=0
      if(window.previous){
        for(let n=0;n<ids.length;n++){
          const j=4*n
          const delta=pixels[j]!==previous[j]||pixels[j+1]!==previous[j+1]||pixels[j+2]!==previous[j+2]
          const k=n*3
          const light=forward[k]!==firstLight[k]||forward[k+1]!==firstLight[k+1]||forward[k+2]!==firstLight[k+2]
          if(ids[n]===0){
            skyPixels++
            if(delta)changed++
            if(light)forwardSkyChanges++
          }else{
            receiverPixels++
            if(light)forwardChanges++
            if(!delta)continue
            receiverChanges++
            let edge=false
            for(let b=-1;b<=1;b++)for(let a=-1;a<=1;a++){
              if(n%w+a>=0&&n%w+a<w&&ids[n+a+b*w]===0)edge=true
            }
            if(edge)edgeChanges++
            // Positive half values have monotonically ordered bits.
            // 0x311f is the first half above 0.16, the reflection threshold.
            else if(motion[j+3]>=0x311f)glossyChanges++
          }
        }
        Object.assign(observation,{changed,receiverChanges,receiverPixels,skyPixels,forwardChanges,forwardSkyChanges,edgeChanges,glossyChanges})
      }else {window.previous=pixels.slice();window.firstLight=forward}
      return observation
    }
    window.processRows=async count=>{
      const times=[],statusList=[]
      for(let i=0;i<count;i++){
        const t=performance.now()
        window.offset=r.backgroundSlice(packet,window.offset??0)
        times.push(performance.now()-t)
        const s=status().background
        if(s.uploadRows!==window.offset||s.detail!==!window.offset)throw Error('early or missing publication')
        statusList.push(window.offset)
      }
      return {times,statusList,frame:await capture()}
    }
    window.backToBase=async()=>{r.sky(base);return await capture()}
    return {start,errors,fallback,first,pending,digest,cam,base:await capture()}
  },{client,compact})
  if(compact){
    assert.equal(rows.start.background.width,1024)
    assert.equal(rows.after.background.detailBytes,0)
    assert.equal(rows.after.bytes,rows.start.bytes)
    return
  }
  const picture=async name=>page.screenshot({path:path.join(out,name+'.png')})
  await picture('base')
  assert.equal(rows.first,64)
  assert.equal(rows.start.background.width,4096)
  assert.equal(rows.fallback.background.width,2048)
  assert.equal(rows.pending.bytes-rows.fallback.bytes,32<<20)
  assert.equal(rows.pending.background.packetBytes,(32<<20)+36)
  result.partial=await page.evaluate(()=>processRows(31))
  await picture('pending')
  result.detailFrame=await page.evaluate(()=>processRows(1))
  await picture('detail')
  result.restored=await page.evaluate(()=>backToBase())
  await picture('restored')
}, {root,client,content:client,compact,width,height,scale:1})
await writeFile(path.join(out,'draw.json'),JSON.stringify(result,null,2))
if(!compact){
  const ref=result.tests.base, fine=result.detailFrame.frame
  for(const other of [result.partial.frame,fine,result.restored]){
    assert.equal(other.ids,ref.ids)
    assert.equal(other.digest,ref.digest)
    assert.equal(other.sky.mode,ref.sky.mode)
    assert.equal(other.sky.diffuseBands,ref.sky.diffuseBands)
  }
  assert.equal(result.partial.frame.sky.background.width,2048)
  assert.equal(result.partial.frame.sky.background.uploadRows,1984)
  assert.deepEqual(result.restored.sky,ref.sky)
  assert.equal(result.restored.hdr,ref.hdr)
  assert.equal(result.partial.frame.hdr,ref.hdr)
  assert.equal(fine.sky.background.width,4096)
  assert.equal(fine.sky.background.packetBytes,0)
  assert.equal(fine.sky.bytes-ref.sky.bytes,32<<20)
  assert(fine.changed>0)
  assert.equal(result.partial.frame.forward,ref.forward)
  assert.equal(result.restored.forward,ref.forward)
  assert(fine.forwardSkyChanges>0)
  assert.equal(fine.forwardChanges,0)
  assert.equal(fine.edgeChanges+fine.glossyChanges,fine.receiverChanges)
}
console.log(profile,'sky checks passed',result.build)
