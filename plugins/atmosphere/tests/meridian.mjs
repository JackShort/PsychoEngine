// Compare the public game, simulation and the actual displayed WebGPU frame.
import {readFile, writeFile, mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {fixture,serve,openGPU}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2]??'meridian')
const loadJson=async name=>JSON.parse(await readFile(resolve(folder,name+'.json')))
const record=await loadJson('route'), commands=await loadJson('commands')
const root=resolve(folder,record.build), client='app-'+record.build
const compact=Boolean(process.env.COMPACT)
const target=resolve(folder,compact?'compact':'standard')
const width=compact?768:1120, height=width*9/16
const hash=b=>createHash('sha256').update(b).digest('hex')
await mkdir(target,{recursive:true})
await fixture(async page=>{
  const machine=await page.evaluate(async cmd=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(world.game.seed,0)
    for(const c of cmd)g.command(JSON.stringify(c))
    window.capture=async t=>{
      g.advance(t-g.tick())
      if(t!==g.tick())throw Error(g.status())
      const digest=g.digest(),camera=JSON.parse(g.game_camera(1))
      const cam={...camera,alpha:1,seconds:4/60,jitter:false}
      await draw({...cam,clearGi:true,cut:true},3)
      const report=JSON.parse(r.report())
      const graph=JSON.parse(r.frame_graph())
      if(graph.tick!==t||report.frame!==graph.frame||digest!==g.digest())throw Error('stale or mutated')
      return {tick:t,source:JSON.parse(g.ledger()).play.state,digest,camera,frame:graph.frame,
        peak:report.memoryEstimate,profile:report.profile}
    }
    return {device:JSON.parse(r.report()).device,browser:navigator.userAgent}
  },commands)
  const rows=[]
  for(const row of record.observations){
     const frame=await page.evaluate(t=>capture(t),row.tick)
     assert.equal(frame.digest,row.digest)
     assert.deepEqual(frame.source,row.state)
     const file='t'+row.tick+'.jpg'
     const bytes=await page.screenshot({path:resolve(target,file),type:'jpeg',quality:92})
     rows.push({...frame,file,sha256:hash(bytes)})
     console.log(row.tick,frame.digest.slice(0,10),hash(bytes).slice(0,10),frame.source.view,frame.source.speed[0])
  }
  const states=Object.fromEntries(rows.map(r=>[r.tick,r]))
  assert.notEqual(states[5].sha256,states[7].sha256)
  assert.equal(states[5].sha256,states[9].sha256)
  const replay=await page.evaluate(()=>{
     const end=g.digest()
     g.seek(9)
     const checkpoint=g.save()
     g.advance(81)
     const sought=g.digest()
     g.restore(checkpoint)
     g.advance(81)
     const restored=g.digest()
     return {end,sought,restored}
  })
  assert.equal(replay.end,replay.sought)
  assert.equal(replay.end,replay.restored)
  await writeFile(resolve(target,'check.json'),JSON.stringify({machine,width,height,build:record.build,replay,rows},null,2))
},{root,client,content:client,width,height,compact})
