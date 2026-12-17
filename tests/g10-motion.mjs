// Replay the same trajectory without diagnostic holds. Consecutive frame
// readbacks qualify persistent old foreground colors on moving edges.
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
import {fixture} from './harness.mjs'
import {installRaster} from './g10-raster.mjs'
import {installTrails} from './g10-trails.mjs'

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
fs.mkdirSync(out,{recursive:true})
const proof={source:s,schedule,trajectory:sha(JSON.stringify(data.cameras)),windows:[],status:'incomplete'}
const write=()=>fs.writeFileSync(path.join(out,'motion.json'),JSON.stringify(proof,null,2)+'\n')
const options={width,height,trace,schedule,cameras:data.cameras,
  cast:data.opening.identity.map(v=>v[0]),
  arcade:data.requiredRegions.filter(v=>v.pages.includes(1)).map(v=>v.tag)}
await fixture(async page=>{
  await page.evaluate(async options=>{
    const {width,height,trace,schedule,cameras,cast,arcade}=options
    const bytes=new Map()
    for(const p of meta.pages.filter(p=>p.id)){
      const response=await fetch('./scenery/'+p.name+'.mesh')
      if(!response.ok)throw Error('Missing test geometry')
      bytes.set(p.name,{id:p.id,source:new Uint8Array(await response.arrayBuffer())})
    }
    const check=(value,reason)=>{if(!value)throw Error(reason+' at tick '+g.tick())}
    window.qa={width,height,jitter:true,require:check,cast:new Set(cast),arcade:new Set(arcade)}
    async function step(t){
      if(t)check(g.advance(1)===t,'advance')
      const event=schedule.find(v=>v.tick===t)
      if(event){
        const {id,source}=bytes.get(event.name)
        const data=source.slice(0,event.mode==='truncate'?source.length>>>1:source.length)
        if(event.mode==='corrupt')data[data.length-1]^=1
        let rejected=false
        try{r.page(id,data)}catch{rejected=true}
        check(rejected===(event.mode!=='deliver'),'page acceptance')
      }
      await draw(cameras[t])
      const frame=JSON.parse(r.report())
      check(frame.frame===t+1&&frame.tick===t&&Boolean(frame.reset)===(t===0),'motion discontinuity')
      check(g.digest()===trace[t],'digest')
    }
    qa.measure=async(title,from,to)=>{
      for(let t=r.frame_number();t<from;t++)await step(t)
      const screen=qa.startTrails(false),projected=qa.startTrails(true)
      const report={title,from,to,screen:screen.stats,projected:projected.stats,bytes:0,links:0}
      let prior
      for(let t=from;t<=to;t++){
        await step(t)
        const {ids}=await qa.meters()
        const frame=await qa.history(true)
        frame.ids=ids
        if(prior){
          check(frame.previous.length===prior.output.length&&frame.previous.every((v,k)=>v===prior.output[k]),'broken history')
          check(frame.f.previousJitter.every((v,k)=>v===prior.f.jitter[k]),'previous phase')
          screen.advance(prior,frame)
          projected.advance(prior,frame)
          report.bytes+=frame.previous.length
          report.links++
        }
        check(g.digest()===trace[t],'diagnostic changed game')
        prior=frame
      }
      report.digest=g.digest()
      return report
    }
  },options)
  await page.evaluate(installRaster)
  await page.evaluate(installTrails)
  for(const window of [['river',45,68],['cloth',143,173],['approach',189,210],['saddle',230,268]]){
    const row=await page.evaluate(args=>qa.measure(...args),window)
    assert.equal(row.digest,trace[row.to])
    proof.windows.push(row)
    write()
    console.log(row.title,row.links,row.screen.cast.peak,row.projected.cast.peak,row.projected.arcade.peak)
  }
  const all=proof.windows.flatMap(v=>[v.screen,v.projected])
  const domains=all.flatMap(t=>[t.cast,t.arcade,t.other])
  proof.links=proof.windows.reduce((s,v)=>s+v.links,0)
  proof.peak=Math.max(...domains.map(v=>v.peak))
  proof.five=domains.reduce((s,v)=>s+v.atFive,0)
  proof.status=proof.five?'residuals':'pass'
  write()
  assert.equal(proof.links,112)
  assert(all.every(v=>v.samples+v.outside>0))
  assert(all.some(v=>v.cast.highContrast>0&&v.arcade.highContrast>0))
  if(args.strict==='1')assert.equal(proof.five,0)
},{root,client:'.',content:'.',width,height,compact:profile==='compact'})
