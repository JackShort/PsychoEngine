// Load only the sealed web export. Test every pose, then restore mid-take,
// continue, scrub out of order and compare to the uninterrupted digest.
import assert from "node:assert/strict"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join,resolve} from "node:path"
import {createHash} from "node:crypto"
import {pathToFileURL} from "node:url"
const {fixture}=await import(pathToFileURL(join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=resolve(process.argv[2])
const read=async name=>JSON.parse(await readFile(join(folder,name+".json"),"utf8"))
const [take,info]=await Promise.all([read("cache"),read("playback")])
assert.equal(take.integrity,info.cache)
assert.deepEqual(info.plugins,[])
assert.equal(info.bodies,0)
const root=join(folder,info.export),client="app-"+info.build
const dest=join(folder,"browser")
await mkdir(dest,{recursive:true})
const cuts=take.transitions.slice(1).map(x=>x.tick)
const checkpoint=Math.max(1,(cuts[0]??take.end)-5)
const witnesses=[...new Set([0,...cuts.flatMap(t=>[t-1,t,Math.min(take.end,t+12)]),take.end])]
const sha=bytes=>createHash("sha256").update(bytes).digest("hex")
await fixture(async(page,errors)=>{
 const summary=await page.evaluate(async ({take,checkpoint})=>{
   await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
   let maximum=0,compared=0
   const digests=[],save=g.tick()
   if(save!==0)throw Error("Expected tick zero")
   for(let tick=0;tick<=take.end;tick++){
      if(tick&&g.advance(1)!==tick)throw Error("Unexpected end "+tick)
      const play=JSON.parse(g.ledger()).play
      const poses=take.frames[tick].poses
      if(Object.keys(play.physics?.bodies??{}).length||Object.keys(play.extensions??{}).length)
          throw Error("Cached playback must not run physics or extensions")
      if(play.state.sourceTick!==tick)throw Error("Wrong playback clock")
      for(const id of take.ids){
        const actual=play.poses[id],wanted=poses[id]
        if(!actual||actual.visible!==!!wanted)throw Error("Visibility "+id+" at "+tick)
        if(!wanted)continue
        const delta=Math.hypot(...actual.translation.map((x,i)=>x-wanted[i]))
        const angle=Math.min(...[1,-1].map(s=>Math.hypot(...actual.rotation.map((x,i)=>x-s*wanted[i+3]))))
        if(!(delta<1e-5&&angle<1e-5))throw Error("Pose mismatch "+id+" at "+tick)
        maximum=Math.max(maximum,delta,angle)
        compared++
      }
      digests.push(g.digest())
      if(tick===checkpoint)window.midpoint=g.save()
   }
   g.restore(midpoint)
   let restored=0
   for(let tick=checkpoint;tick<=take.end;tick++){
      if(tick>checkpoint)g.advance(1)
      if(tick!==g.tick()||g.digest()!==digests[tick])throw Error("Restore mismatch "+tick)
      restored++
   }
   return {digests,maximum,compared,restored}
 },{take,checkpoint})
 const frames=[]
 for(const tick of [...witnesses].reverse().concat(witnesses.at(-1))){
    const row=await page.evaluate(async t=>{
       if(g.seek(t)!==t)throw Error("Seek failed at "+t)
       const digest=g.digest(),camera=JSON.parse(g.game_camera(1))
       await draw({...camera,alpha:1,jitter:false,cut:true,clearGi:true,seconds:t/60},8)
       if(digest!==g.digest())throw Error("Drawing changed the committed state")
       const report=JSON.parse(r.report())
       return {tick:t,digest,frame:report.frame,visible:report.geometry.visuals.visible,
               profile:report.profile,device:report.device}
    },tick)
    assert.equal(row.digest,summary.digests[tick])
    assert.ok(row.visible>0)
    const raw=await page.screenshot({path:join(dest,"t"+tick+".png")})
    frames.push({...row,sha256:sha(raw)})
 }
 const result={build:info.build,cache:info.cache,checkpoint,frames,...summary,errors}
 await writeFile(join(dest,"report.json"),JSON.stringify(result,null,2))
 assert.deepEqual(errors,[])
 console.log(info.build,summary.compared,"visible poses,",summary.restored,"restored ticks,",
             frames.length,"seeks, max delta",summary.maximum)
},{root,client,content:client,width:960,height:540})
