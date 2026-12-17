// Counterfactual for a possible old-color trail at a geometry handoff.
// Compare a continuously moving interrupted flight and a resident replay.
// The two passes use the same renderer, tick-seeded camera and lens jitter.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'
import {installRaster} from './g10-raster.mjs'
const args=Object.fromEntries(process.argv.slice(2).map(v=>v.replace(/^--/,'').split('=')))
const root=fs.realpathSync(args.build),dir=fs.realpathSync(args.sweep),out=path.resolve(args.out)
assert(!out.startsWith(root+path.sep)&&out!==root&&!fs.existsSync(out))
const read=key=>JSON.parse(fs.readFileSync(path.join(dir,key+'.json')))
const summary=read('summary'),s=summary.source,data=read('measurements')
const {width,height,profile}=s
const sha=x=>createHash('sha256').update(x).digest('hex')
assert.equal(profile,args.profile)
assert.equal(summary.core,'pass')
assert(s.mode==='sweep'&&s.jitter&&!s.force&&!s.experimentalOverlay)
assert.equal(sha(fs.readFileSync(path.join(root,'manifest.json'))),s.manifest)
const trace=read('headless')
assert.equal(sha(JSON.stringify(trace)),s.headless)
const schedule=data.network.map(({tick,name,mode})=>({tick,name,mode}))
const trajectory=sha(JSON.stringify(data.cameras))
const candidates=[]
for(const folder of [args.motion,args.other].filter(Boolean)){
  const m=JSON.parse(fs.readFileSync(path.join(folder,'motion.json')))
  assert.equal(m.source.manifest,s.manifest)
  assert.equal(m.trajectory,trajectory)
  const window=m.windows.find(w=>w.title==='saddle')
  for(const probe of ['screen','projected'])for(const p of window[probe].examples){
    if(p.tick>=245&&p.start<=258)candidates.push({...p,probe,profile:m.source.profile})
  }
}
fs.mkdirSync(out,{recursive:true})
const options={width,height,trace,schedule,cameras:data.cameras,candidates}
await fixture(async page=>{
  await page.evaluate(options=>{
    const {width,height}=options
    window.qa={width,height,jitter:true,require:(v,reason)=>{
      if(!v)throw Error(reason+' at tick '+g.tick())
    }}
  },options)
  await page.evaluate(installRaster)
  const stats=await page.evaluate(async({width,height,trace,schedule,cameras,candidates})=>{
    const check=qa.require
    const pages=new Map()
    for(const p of meta.pages.filter(p=>p.id)){
      const res=await fetch('./scenery/'+p.name+'.mesh')
      if(!res.ok)throw Error('Missing geometry input')
      pages.set(p.name,{id:p.id,source:new Uint8Array(await res.arrayBuffer())})
    }
    const color=(a,i)=>[a[4*i],a[4*i+1],a[4*i+2]]
    const map=x=>Math.max(x,0)/(1+Math.max(x,0))
    const delta=(a,b,i)=>Math.max(Math.abs(map(a[i])-map(b[i])),Math.abs(map(a[i+1])-map(b[i+1])),Math.abs(map(a[i+2])-map(b[i+2])))
    const n=width*height
    const results=[],first=new Map()
    const active=new Uint8Array(n),stable=new Uint8Array(n)
    let longest=0,longestStable=0,streaks=0,stableStreaks=0
    const address=(frame,p)=>{
      const i=p.y*width+p.x
      const j=frame.f.jitter,k=frame.f.previousJitter
      return [p.x+width*((j[0]-k[0])*.5-frame.flow[2*i]),p.y+height*((k[1]-j[1])*.5-frame.flow[2*i+1])]
    }
    const read=(frame,p)=>{
      const i=p.y*width+p.x
      return {tag:frame.ids[i],input:color(frame.src,i),output:color(frame.display,i),previous:address(frame,p)}
    }
    for(let run=0;run<2;run++){
      if(run)g.seek(0)
      for(let t=0;t<=258;t++){
        if(t)check(g.advance(1)===t,'advance')
        const event=!run&&schedule.find(v=>v.tick===t)
        if(event){
          const {id,source}=pages.get(event.name)
          const bytes=source.slice(0,event.mode==='truncate'?source.length>>>1:source.length)
          if(event.mode==='corrupt')bytes[bytes.length-1]^=1
          let rejected=false
          try{r.page(id,bytes)}catch{rejected=true}
          check(rejected===(event.mode!=='deliver'),'page validation')
        }
        await draw(cameras[t])
        const frame=JSON.parse(r.report())
        check(frame.tick===t&&Boolean(frame.reset)===(t===0),'unexpected reset')
        check(g.digest()===trace[t],'digest')
        if(t<245)continue
        const {ids}=await qa.meters(),b=await qa.history(true)
        b.ids=ids
        check(g.digest()===trace[t],'observer changed game')
        if(!run){
          first.set(t,b)
          continue
        }
        const a=first.get(t)
        check(a.f.matrix.every((v,j)=>v===b.f.matrix[j]),'unmatched projection')
        let changedIDs=0,above=0,stableAbove=0,unstable=0,peak=0,peakStable=0,peakInput=0
        for(let i=0;i<n;i++){
          changedIDs+=Number(a.ids[i]!==b.ids[i])
          const input=delta(a.src,b.src,4*i),display=delta(a.display,b.display,4*i)
          const moving=input>.01
          peak=Math.max(peak,display);peakInput=Math.max(peakInput,input)
          if(moving)unstable++
          else peakStable=Math.max(peakStable,display)
          if(display>.05){
            above++
            if(!moving)stableAbove++
          }
          if(t===245)continue
          active[i]=display>.05?active[i]+1:0
          stable[i]=!moving&&display>.05?stable[i]+1:0
          longest=Math.max(longest,active[i])
          longestStable=Math.max(longestStable,stable[i])
          if(active[i]===5)streaks++
          if(stable[i]===5)stableStreaks++
        }
        const controls=candidates.map(p=>{
          const i=p.y*width+p.x
          return {x:p.x,y:p.y,interrupted:read(a,p),resident:read(b,p),
            inputDelta:delta(a.src,b.src,4*i),outputDelta:delta(a.display,b.display,4*i)}
        })
        results.push({tick:t,changedIDs,above,stableAbove,unstable,peak,peakStable,peakInput,controls})
        first.delete(t)
      }
    }
    return {results,longest,longestStable,streaks,stableStreaks,digest:g.digest()}
  },options)
  const report={source:s,trajectory,candidates,...stats}
  fs.writeFileSync(path.join(out,'handoff.json'),JSON.stringify(report,null,2)+'\n')
  console.log(profile,stats.results.map(v=>[v.tick,v.changedIDs,v.above,v.stableAbove]),stats.longest,stats.longestStable)
  assert.equal(stats.digest,trace[258])
  assert.equal(stats.results.length,14)
  assert(stats.results[0].changedIDs>0)
  assert(stats.results.slice(1).every(v=>v.changedIDs===0))
  if(args.strict==='1')assert.equal(stats.stableStreaks,0)
},{root,client:'.',content:'.',width,height,compact:profile==='compact'})
