// Measure the actual submitted palettes, including camera-only switches.
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import {fixture} from "./harness.mjs"

const [base,out,override]=process.argv.slice(2)
const root=path.dirname(base),client=path.basename(base)
const proof=JSON.parse(fs.readFileSync(path.join(out,"native.json")))
const placements=proof.placements
const riders=placements.filter(p=>p.kind==="human"&&p.partner)
  .map(r=>[r.tag,placements.find(p=>p.entity===r.partner).tag])
const tolerance=.00002

for(const compact of [false,true]){
  const profile=compact?"compact":"standard"
  const width=compact?576:800,height=compact?324:450
  await fixture(async page=>{
    await page.evaluate(riders=>{
      g.reset(world.game.seed,255)
      const units=JSON.parse(g.ledger()).units
      const radius=([tag])=>Math.hypot(...units[tag-1].p)
      const [pilot,horse]=riders.sort((a,b)=>radius(a)-radius(b))[0]
      const delta=(a,b)=>Math.max(...a.map((x,i)=>Math.abs(x-b[i])))
      const decode=()=>{
        const packet=JSON.parse(g.ledger()).passive.extensions["cast-probe"].channels.attachments
        if(packet.tick!==g.tick())throw Error("stale attachments")
        const bytes=Uint8Array.from(atob(packet.data),s=>s.charCodeAt(0)).buffer
        if(bytes.byteLength!==240*96)throw Error("wrong attachment count")
        return Array.from({length:240},(_,i)=>{
          const words=new Uint32Array(bytes,96*i,24)
          const coords=new Float32Array(bytes,96*i,24)
          const xyz=start=>Array.from(coords.slice(start,start+3))
          return {tag:words[0],entity:words[1],asset:words[2],node:words[3],
            tick:words[4],prior:words[5],source:words[6],owner:words[7],
            root:xyz(8),point:xyz(11),previous:xyz(14),lastRoot:xyz(17),
            flags:words[20],detail:words[21],hash:words[22],observed:words[23]}
        })
      }
      window.crowd=async(tick,close,all)=>{
        const costs=[]
        while(tick>g.tick()){
          const start=performance.now(),n=g.tick()
          g.advance(1)
          costs.push(performance.now()-start)
          if(g.tick()===n)throw Error("simulation stalled at "+n)
        }
        if(g.tick()!==tick)throw Error("simulation did not commit tick "+tick)
        const rows=decode()
        const [x,y,z]=rows.find(r=>r.tag===pilot).root
        const inv=1/Math.max(Math.hypot(x,z),1)
        const camera=close?{eye:[x+(2.6*z-2.8*x)*inv,y+.55,z-(2.8*z+2.6*x)*inv],
          target:[x,y-.36,z],fov:41}
          :{eye:[0,84,77],target:[0,1,0],fov:61}
        const digest=g.digest()
        await draw({...camera,alpha:1,audit:true,jitter:false,cut:true,clearGi:true,seconds:tick/60},3)
        const {cast}=JSON.parse(r.report())
        if(close&&!cast.actors.some(a=>a.tag===pilot&&a.status==="submitted"))
          throw Error("selected rider outside the close view")
        const windows=all?[[1,100],[101,200],[10001,10200]]:[[pilot,pilot],[horse,horse]]
        const floats=new Float32Array(1)
        const bits=new Uint32Array(floats.buffer)
        let compared=0,max=0,readRows=0,verified=0
        for(const [low,high] of windows){
          const sample=await r.diagnosticFrame(g,JSON.stringify({low,high,passes:["ids"],overlays:[]}))
          const {pose}=JSON.parse(sample.report)
          if(pose.jointRowsOmitted)throw Error("partial joint sample")
          const entries=new Map(pose.joints.map(j=>[[j.tag,j.node].join("."),j.world]))
          readRows+=entries.size
          for(const row of rows){
            if(row.tag<low||row.tag>high)continue
            const root=entries.get(row.tag+".0")
            const edit=entries.get(row.tag+"."+row.node)
            if(!root||!edit)throw Error("missing placement "+row.tag+" ("+low+".."+high+")")
            max=Math.max(max,delta(root,row.root),delta(edit,row.point))
            let hash=0,sampled=row.node===0?1:2
            const n=row.tag>10000?32:30
            const stride=tick===1||row.detail===2?1:row.detail===1?6:n
            for(let j=1;j<n;j++){
              if(j===row.node||j%stride!==0)continue
              for(const v of entries.get(row.tag+"."+j)){
                floats[0]=v
                hash=Math.imul(((hash<<7)|(hash>>>25))^bits[0],16777619)
              }
              sampled++
            }
            if((hash>>>0)!==row.hash||row.observed!==sampled)throw Error("palette hash "+row.tag+" @"+tick)
            verified+=sampled
            compared++
          }
        }
        if(g.digest()!==digest)throw Error("camera changed simulation")
        return {tick,digest,compared,max,readRows,verified,rows,costs,tiers:cast.tiers,people:cast.soldiers,
          mounts:cast.mounts,seat:cast.seatDriftM,foot:cast.penetrationM,close}
      }
    },riders)
    const at=(t,close,all)=>page.evaluate(([t,c,a])=>crowd(t,c,a),[t,close,all])
    const byTag=new Map(placements.map(p=>[p.tag,p]))
    const results=[]
    let last=null,saved,max=0
    for(const t of [1,2,8,9,34,35,56,57,70]){
      const all=t===1||t===70
      const close=[8,9,34,35,56,57].includes(t)
      const record=await at(t,close,all)
      const {rows,...measures}=record
      assert.equal(record.digest,proof.frames[t],"native digest @"+t)
      assert.equal(record.people,200)
      assert.equal(record.mounts,40)
      assert.equal(new Set(rows.map(r=>r.tag)).size,240)
      assert.equal(record.compared,all?240:2)
      assert.equal(record.readRows,all?7280:62)
      assert.ok(record.max<tolerance,JSON.stringify(measures))
      assert.ok(record.seat<.001,JSON.stringify(measures))
      max=Math.max(max,record.max)

      let observed=0
      const lod=[0,0,0]
      for(const row of rows){
        const p=byTag.get(row.tag)
        assert.equal(row.entity,p.entityKey)
        assert.equal(row.asset,p.assetKey)
        assert.equal(row.source,t)
        assert.equal(row.tick,t)
        assert.equal(row.prior,t-1)
        assert.ok(row.owner)
        if(last?.tick===t-1){
          const prev=last.rows.find(r=>r.tag===row.tag)
          assert.deepEqual(row.previous,prev.point)
          assert.deepEqual(row.lastRoot,prev.root)
        }
        observed+=row.observed
        lod[row.detail]++
      }
      assert.deepEqual(lod,[112,112,16])
      if(all)assert.equal(record.verified,observed)
      if(t===1)assert.equal(observed,7280)
      else assert.ok(observed>1000&&observed<2500)
      if(t===1||t===9)await page.screenshot({path:path.join(out,profile+(close?"-rider.png":"-overview.png"))})
      if(t===8)saved=await page.evaluate(()=>g.save())
      if(t===35){
        const switched=await at(t,false,true)
        assert.deepEqual(switched.rows,rows)
        assert.equal(switched.compared,240)
        assert.ok(switched.max<tolerance)
        max=Math.max(max,switched.max)
      }
      results.push({...measures,observed,lod})
      last=record
    }
    assert.ok(results.some(r=>r.close&&r.tiers[0]>0&&r.tiers[1]>0&&r.tiers[2]>0))
    assert.ok(results.some(r=>!r.close&&r.tiers[0]===0&&r.tiers[2]>=240))
    await page.evaluate(data=>g.restore(data),saved)
    const again=await at(70,false,true)
    assert.equal(again.digest,last.digest)
    assert.deepEqual(again.rows,last.rows)
    assert.ok(again.max<tolerance)
    const elapsed=results.flatMap(r=>r.costs).slice(8).sort((a,b)=>a-b)
    const summary={profile,max,ticks:results.length,count:again.compared,restore:8,
      warmCpuMs:{ticks:elapsed.length,p50:elapsed[Math.floor(.50*elapsed.length)],
        p95:elapsed[Math.floor(.95*elapsed.length)]}}
    console.log(JSON.stringify(summary))
    fs.writeFileSync(path.join(out,profile+".json"),JSON.stringify({...summary,results},null,2))
  },{root,client:override||client,content:client,width,height,compact})
}

