// Run after tests/e2e/illumination.py. Inspect the actual plugin attachment on a
// standalone build. Keep the animated authored lamps distinct from synthetic
// photometry samples in the same light buffers.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export,client='app-'+receipt.build
const source=await readFile(path.join(root,client,'player_bg.wasm'))
const proof={build:receipt.build,player:createHash('sha256').update(source).digest('hex'),profiles:{}}
const zero=[0,0,0]
// Readings are half floats, which hold eleven bits. Bright ones may be a step off.
const close=(a,b,abs=.002)=>{
  check.equal(a.length,b.length)
  for(const [i,x]of a.entries())check(Math.abs(x-b[i])<=Math.max(abs,Math.abs(b[i])/1024),'observed '+a+' expected '+b)
}
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const width=compact?512:800,height=compact?288:450
 const out=path.join(folder,profile)
 await mkdir(out,{recursive:true})
 const rows=proof.profiles[profile]={}
 await fixture(async(page,errors)=>{
  await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    window.inspectLight=async(tick,options)=>{
       g.advance(tick-g.tick())
       const digest=g.digest()
       const cam={eye:[0,1.5,4],target:[0,1.5,-1],fov:48,jitter:false,alpha:1,scale:1,
                  effects:false,cut:true,seconds:g.tick()/60,...options}
       await draw(cam,8)
       const report=JSON.parse(r.report())
       const graph=JSON.parse(r.frame_graph())
       const snapshot=await r.diagnosticHistory(g)
       const data=new Float16Array(snapshot.input.buffer,snapshot.input.byteOffset,snapshot.input.byteLength/2)
       const row=Array.from({length:12},(_,i)=>Array.from(data.slice(i*4,i*4+3)))
       const stage=graph.stages.find(s=>s.name==='plugin.resonance.studs')
       const pass=report.extensions.packages[0].passes[0]
       if(g.digest()!==digest)throw Error('presentation changed the game')
       const local=report.localShadows
       return {tick,digest,frame:report.extensions.frame,stage,cost:report.extensions.lighting,
               mode:pass.lighting,executed:pass.executed,row,
               layers:{used:local.pluginLayers,resolution:local.pluginResolution,
                       stage:(local.timings??[]).some(t=>t.stage==='plugin')}}
    }
  })
  const read=async(tag,tick,options={},show=false)=>{
    const r=rows[tag]=await page.evaluate(a=>inspectLight(...a),[tick,options])
    const {row,stage,cost,mode}=r
    console.log(profile,tag,row.slice(0,4))
    check(r.executed)
    check.equal(cost.bytes,1200)
    check.equal(cost.sunFilterTaps,compact?1:4)
    check.equal(cost.proxyVisitLimit,128)
    check.deepEqual(mode,{version:1,local:true,directional:true})
    for(const v of ['shadowNear','shadowFar','plugin.scene'])check(stage.reads.includes(v),v)
    check.equal(stage.reads.includes('localShadows'),cost.localShadowMaps)
    // Mapped faces reach the plugin through the copied fixed layers.
    check.equal(r.layers.used>0,cost.localShadowMaps)
    check.equal(r.layers.resolution,compact?128:256)
    for(const v of ['lights','scene BVH','plugin.lighting'])check(stage.bufferGroups.includes(v),v)
    for(const column of [5,10,11])close(row[column],zero)
    close(row[9],[1,1,1])
    if(show)await page.screenshot({path:path.join(out,tag+'.png')})
    return row
  }
  const blocked=await read('blocked',8,{},true)
  const open=await read('open',36,{},true)
  const tinted=await read('tinted',66,{},true)
  const returned=await read('return',96)
  const moved=await read('moved',117,{},true)
  for(const r of [blocked,open,tinted,returned,moved])close(r[6],zero)
  for(const r of [blocked,returned]){
    check(r[1][0]<.01&&r[1][1]<.01)
    close(r[0],zero)
  }
  for(const r of [open,tinted]){
    close(r[1].slice(0,2),[1,1])
    close(r[2],[3.5,1.5,2.4])
    close(r[3],[1,8.4,1],.005)
  }
  check(open[0][0]>1&&tinted[0][2]>3*tinted[0][0])
  close(moved[2],[2.9,1.5,2.4])
  check(rows.open.cost.localShadowMaps)
  console.log(profile,'plugin layers',rows.open.layers)
  const empty=await read('empty',118,{lights:[]})
  close(empty[0],zero)
  close(empty[3],[0,0,1])
  check.equal(rows.empty.cost.localSources,0)
  check(!rows.empty.cost.localShadowMaps)
  const lamp={pos_radius:[0,1.5,2.01,6],color_watts:[1,.5,.25,32]}
  const point=await read('point',118,{lights:[lamp]})
  close(point[0],[2,1,.5])
  close(point[6],zero)
  close(point[8],[0,0,1])
  close(point[3],[1,6,1])
  const box={min:[-1,.1,.4,0],max:[1,3,.7,0],albedo:[.5,.5,.5,-.25]}
  const partial=await read('partial',118,{lights:[lamp],boxes:[box]})
  close(partial[0],[1.5,.75,.375])
  close(partial[1].slice(1),[.75,1])
  const opaque=await read('opaque',118,{lights:[lamp],boxes:[{...box,albedo:[.5,.5,.5,0]}]})
  close(opaque[0],zero)
  const cone={...lamp,direction:[Math.sqrt(.19),0,-.9,.84],cone:[.96,0,0,0]}
  close((await read('cone',118,{lights:[cone]}))[0],[1,.5,.25])
  close((await read('outside',118,{lights:[{...cone,direction:[1,0,0,.84]}]}))[0],zero)
  const packed=await read('eight',118,{lights:Array(9).fill(lamp)})
  close(packed[0],[16,8,4])
  close(packed[4],[2,1,.5])
  const all=Array(96).fill({...box,albedo:[.25,.25,.25,-.001]})
  const limited=await read('clipped',118,{lights:[lamp],boxes:all})
  check.equal(limited[3][2],0)
  check(limited[1][1]>.9&&limited[1][1]<1)
  const rebound=await read('restored',118,{lights:[lamp]})
  check.deepEqual(rebound,point)
  check.deepEqual(errors,[])
 },{root,client,content:client,width,height,compact})
 await writeFile(path.join(folder,'photometry.json'),JSON.stringify(proof,null,2)+'\n')
}
console.log('Shadow and lamp queries passed',proof.build,proof.player)
