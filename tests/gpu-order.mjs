// Commands, copy placement, pass cadence and noncommutative scene output.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {frames} from './gpu-frames.mjs'

const folder=process.argv[2]
const {builds}=JSON.parse(await readFile(path.join(folder,'order.json')))
const expected={single:[.2,1.1,.25],ordered:[.8,.55,.25],legacy:[.1,.8,.25]}
check.deepEqual(Object.keys(builds).sort(),Object.keys(expected).sort())

const runs=await frames(folder,builds,async(page,{name,receipt,film})=>{
  const rows=await page.evaluate(async film=>{
    const rows=[]
    async function record(event,options={}){
      submit(options)
      const rgb=(await hdr([[.5,.5]]))[0]
      const graph=JSON.parse(r.frame_graph())
      const report=JSON.parse(r.report())
      if(report.allocations.some(a=>['plugin.normals','plugin.ids'].includes(a.id)))throw Error('unrequested attachment')
      const {order,packages,reset,deltaTicks,frame}=report.extensions
      const passes=packages.flatMap(p=>p.passes).sort((a,b)=>a.order-b.order)
      const active=passes.filter(p=>p.executed)
      const stages=graph.stages.filter(s=>s.name.startsWith('plugin.')).map(s=>s.name)
      rows.push({event,rgb,order,stages,tick:g.tick(),digest:g.digest(),reset,deltaTicks,frame,
        declared:passes.map(p=>[p.name,p.order]),active:active.map(p=>p.name),
        scene:active.filter(p=>p.copiedScene).map(p=>p.name),
        depth:active.filter(p=>p.copiedDepth).map(p=>p.name)})
    }
    await record('initial')
    await record('repeated')
    g.advance(5)
    const checkpoint=g.save()
    await record('advanced')

    if(!film)await record('resized',{scale:.75})
    g.restore(checkpoint)
    await record('restored')
    g.seek(0)
    await record('sought')
    return rows
  },film)
  const passes=receipt.order.passes.map(s=>'plugin.'+s)
  const posts=passes.filter(s=>s.endsWith('.show')||s.endsWith('.coat'))
  for(const row of rows){
    check.deepEqual(row.order,receipt.order)
    check.deepEqual(row.declared,passes.map((v,i)=>[v,i]))
    const reset=['initial','restored','sought'].includes(row.event)
    const ticked=row.event==='advanced'
    check.equal(row.reset,reset)
    check.equal(row.deltaTicks,ticked?5:0)
    const active=passes.filter(s=>reset||(!s.endsWith('.seed')&&(ticked||!s.endsWith('.move'))))
    check.deepEqual(row.active,active)
    check.deepEqual(row.scene,posts)
    check.deepEqual(row.depth,posts.slice(0,1))
    check.deepEqual(row.stages,active.flatMap(s=>posts.includes(s)?
        [s+'.copy.scene',...(s===posts[0]?[s+'.copy.depth']:[]),s]:[s]))
    check(row.rgb.every((v,i)=>Math.abs(v-expected[name][i])<.012),
        JSON.stringify([name,row.event,row.rgb,expected[name]]))
  }
  check.equal(rows[0].digest,rows.at(-1).digest)
  check.equal(rows[2].digest,rows.at(-2).digest)
  return {expected:expected[name],steps:rows.map(({event,rgb,tick,digest,stages})=>({event,rgb,tick,digest,stages}))}
})
await writeFile(path.join(folder,'order-browser.json'),JSON.stringify({runs},null,2)+'\n')
