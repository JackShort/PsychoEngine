// Compare guest-published tick transforms with the exact draw submissions.
// Test both before and after loading geometry refinement pages.
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import {fixture} from "./harness.mjs"

const [base,out]=process.argv.slice(2)
const native=JSON.parse(fs.readFileSync(path.join(out,"native.json")))
const root=path.dirname(base),client=path.basename(base)
const metadata=native.bindings.binding
const diff=(a,b)=>Math.max(...a.map((x,i)=>Math.abs(x-b[i])))

for(const compact of [false,true]){
  const profile=compact?"compact":"standard"
  const width=compact?576:800,height=compact?324:450
  await fixture(async page=>{
    await page.evaluate(()=>{
      g.reset(world.game.seed,0)
      window.readPose=async (tick,alpha=1)=>{
        if(g.tick()<tick)g.advance(tick-g.tick())
        if(g.tick()!==tick)throw Error("did not reach the requested pose tick")
        const pose=name=>{
          const bytes=JSON.parse(g.ledger()).play.extensions.observer.channels[name]
          if(bytes.tick!==tick)throw Error("stale pose publication")
          const buffer=Uint8Array.from(atob(bytes.data),s=>s.charCodeAt(0)).buffer
          if(buffer.byteLength!==528)throw Error("wrong pose record stride")
          return [0,176,352].map(off=>{
            const [now,before,flags,node]=new Uint32Array(buffer,off+160,4)
            return {now,before,flags,node,words:[...new Uint32Array(buffer,off,8)],
              current:[...new Float32Array(buffer,off+32,16)],
              previous:[...new Float32Array(buffer,off+96,16)]}
          })
        }
        const solved=pose("solved"),incoming=pose("incoming")
        const digest=g.digest()
        await draw({eye:[.35,1.55,4.45],target:[.075,1.13,0],fov:33,alpha,
          audit:true,jitter:false,cut:true,clearGi:true,seconds:tick/60},3)
        const visuals=JSON.parse(r.report()).geometry.visuals
        const ids=["pilot","nested"].map(id=>{
          const v=visuals.audit.find(x=>x.id===id)
          if(!v||v.status!=="submitted")throw Error(id+" not submitted: "+JSON.stringify(v))
          return v.tag
        })
        const observation=await r.diagnosticFrame(g,JSON.stringify({
          low:Math.min(...ids),high:Math.max(...ids),passes:["albedo"],overlays:[]}))
        const report=JSON.parse(observation.report)
        if(digest!==g.digest()||!report.pose.available||report.pose.jointRowsOmitted)
          throw Error("diagnostic changed the pose or produced incomplete joint records")
        const rendered=solved.map(({node},i)=>{
          const tag=ids[i===2?1:0]
          const row=report.pose.joints.find(v=>v.tag===tag&&v.node===node)
          if(!row)throw Error("no matching observed joint "+tag+"/"+node)
          return {name:row.name,world:row.world,matrix:row.matrix}
        })
        const packet=JSON.parse(g.ledger()).play.extensions.control?.channels.stages
        let stages
        if(packet){
          if(packet.tick!==tick)throw Error("stale joint publication")
          const buffer=Uint8Array.from(atob(packet.data),c=>c.charCodeAt(0)).buffer
          if(buffer.byteLength!==3360)throw Error("unexpected joint stride")
          stages=Array.from({length:12},(_,i)=>{
            const u=new Uint32Array(buffer,280*i,70),f=new Float32Array(buffer,280*i,70)
            const sample=report.pose.joints.find(v=>v.tag===ids[0]&&v.node===u[45])
            if(!sample)throw Error("no drawn joint "+u[45])
            return {version:u[0],stage:u[1],words:[...u.slice(2,10)],
              current:[...f.slice(10,26)],previous:[...f.slice(26,42)],
              tick:u[42],prior:u[43],flags:u[44],node:u[45],
              translation:[...f.slice(46,49)],rotation:[...f.slice(49,53)],scale:[...f.slice(53,56)],
              priorLocal:[...f.slice(56,66)],observed:u[66],source:u[67],before:u[68],after:u[69],
              drawn:sample.world}
          })
        }
        return {tick,digest,solved,incoming,rendered,stages}
      }
    })
    const rows=[]
    let checkpoint,maxPosition=0,maxMatrix=0,maxPrior=0,interpolation
    const at=t=>page.evaluate(tick=>readPose(tick),t)
    for(const t of [1,2,17,18,43,44,71,72,95,96,120,121,128]){
      if(t===17)await page.evaluate(()=>Promise.all(meta.pages.slice(1).map(p=>load(p.id))))
      const row=await at(t)
      assert.equal(row.digest,native.samples[t].digest)
      if(t===43)checkpoint=await page.evaluate(()=>g.save())
      const last=rows.at(-1)
      for(const [i,s] of row.solved.entries()){
        const r=row.rendered[i]
        assert.deepEqual(s.words,metadata.meshWords)
        assert.equal(s.now,t)
        assert.equal(s.before,t-1)
        assert.equal((s.flags&8),0)
        assert.equal((row.incoming[i].flags&8),8)
        assert.deepEqual(s.previous,row.incoming[i].previous)
        if(last?.tick===t-1){
          assert.deepEqual(s.previous,last.solved[i].current)
          maxPrior=Math.max(maxPrior,diff(s.previous,last.rendered[i].matrix??s.previous))
        }
        maxPosition=Math.max(maxPosition,diff(r.world,s.current.slice(12,15)))
        if(i!==0)maxMatrix=Math.max(maxMatrix,diff(r.matrix,s.current))
      }
      assert(diff(row.incoming[1].current,row.solved[1].current)>.0001,"body did not move")
      if(native.joints){
        const joints=row.stages,active=t<70||t>95
        assert.equal(joints.length,12)
        for(const [i,j] of joints.entries()){
          assert.equal(j.node,native.joints[Math.floor(i/3)])
          assert.equal(j.version,1)
          assert.equal(j.stage,1+(i%3))
          assert.equal(j.tick,t)
          assert.equal(j.prior,t-1)
          assert.equal(j.source,t)
          assert.equal(j.observed,t)
          assert.deepEqual(j.words,metadata.meshWords)
          if(last?.tick===t-1){
            const old=last.stages[i]
            assert.deepEqual(j.previous,old.current)
            assert.deepEqual(j.priorLocal,[...old.translation,...old.rotation,...old.scale])
          }
          if(j.stage===3)maxPosition=Math.max(maxPosition,diff(j.drawn,j.current.slice(12,15)))
          if(!active&&j.stage===3)assert.deepEqual(j.current,joints[i-1].current)
        }
        assert.equal(joints[2].before,active?native.samples[2].query.detail.owner:0)
        assert.equal(joints[8].after,joints[2].before)
        assert(diff(joints[3].rotation,joints[4].rotation)>.001)
        assert.deepEqual(joints[8].current,row.solved[0].current)
        assert.deepEqual(joints[11].current,row.solved[1].current)
        assert.equal(joints[11].flags&20,20)
        if(t===96){
          const prior=await page.evaluate(()=>readPose(96,0))
          const half=await page.evaluate(()=>readPose(96,.5))
          const a=prior.stages[2].drawn,b=half.stages[2].drawn,c=joints[2].drawn
          interpolation={prior:diff(a,joints[2].previous.slice(12,15)),
            midpoint:diff(b,a.map((x,i)=>(x+c[i])*.5)),distance:diff(a,c)}
          assert(interpolation.prior<.00002&&interpolation.midpoint<.001&&interpolation.distance>.03,
            "failed pelvis interpolation "+JSON.stringify(interpolation))
          assert.equal(prior.digest,row.digest)
          assert.equal(half.digest,row.digest)
        }
      }
      if(t===44)await page.screenshot({path:path.join(out,profile+".png")})
      rows.push(row)
    }
    assert(maxPosition<.00002&&maxMatrix<.00002&&maxPrior<.00002,
      JSON.stringify({maxPosition,maxMatrix,maxPrior}))
    await page.evaluate(saved=>g.restore(saved),checkpoint)
    const replay=await at(128)
    assert.deepEqual(replay,rows.at(-1))
    const proof={profile,maxPosition,maxMatrix,maxPrior,ticks:rows.length,restore:43,interpolation}
    console.log(JSON.stringify(proof))
    fs.writeFileSync(path.join(out,profile+".json"),JSON.stringify({...proof,rows},null,2))
  },{root,client,content:client,width,height,compact})
}
