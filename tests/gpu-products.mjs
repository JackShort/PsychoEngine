import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {frames} from './gpu-frames.mjs'

const folder=process.argv[2]
const {builds}=JSON.parse(await readFile(path.join(folder,'products.json')))
check.deepEqual(Object.keys(builds).sort(),['aloneFixed','aloneLive','sharedFixed','sharedLive'])
const runs=await frames(folder,builds,async(page,{name,receipt,profile,film})=>{
  const rows=await page.evaluate(async film=>{
    const out=[]
    const show=async(event,scale)=>{
      const measureDraw=!film&&event!=='restore'?{plugin:'first',pass:'plane'}:undefined
      submit({scale,measureDraw})
      const state=JSON.parse(r.report())
      const graph=JSON.parse(r.frame_graph())
      const packages=state.extensions.packages.map(({id,productVariant,passes,bytes})=>({
        id,productVariant,bytes,pass:passes[0].name,executed:passes[0].executed,
        bindings:passes[0].bindings.map(b=>b.resource)
      }))
      let count
      if(measureDraw){
        const {coverage}=state.extensions
        if(coverage?.pass!==measureDraw.pass||coverage.frame!==r.frame_number())throw Error('Missing current-frame coverage')
        const [w,h]=coverage.size
        const pixels=await r.extensionData('first','@coverage',0,0,w,h)
        const words=new Uint16Array(pixels.buffer,pixels.byteOffset,pixels.byteLength/2)
        // The plane covers every pixel exactly once. R and G are binary16.
        if(words.length!==2*w*h || !words.every(x=>x===0x3c00))throw Error('Unexpected measured draw')
        count=words.length/2
      }else if(state.extensions.coverage)throw Error('Stale coverage attachment')
      const rgb=(await hdr([[.5,.5]]))[0]
      out.push({event,rgb,packages,count,tick:g.tick(),digest:g.digest(),width:state.internal[0],height:state.internal[1],
        allocation:state.allocations.find(a=>a.id==='plugin.materialIds')||null,
        writing:graph.stages.some(s=>s.writes.includes('plugin.materialIds'))})
    }
    await show('start',1)
    g.advance(2)
    await show('advance',film?1:.67)
    g.seek(0)
    await show('restore',1)
    return out
  },film)
  for(const row of rows){
    const where=[name,profile,row.event].join(' ')
    const first=row.packages.find(v=>v.id==='first')
    check.deepEqual(first.productVariant,{version:1,resource:'palette',product:'selectors',mode:receipt.fixedProducts?'absent':'conservative'},where)
    check.equal(first.bytes,64,where) // package storage, shared frame uniform is separate
    check.ok(first.executed,where)
    check.deepEqual(first.bindings,receipt.fixedProducts?[]:['palette','@materialIds'],where)
    check.equal(row.packages.length,1+Number(receipt.shared),where)
    if(receipt.shared){
      const second=row.packages.find(v=>v.id==='second')
      check.equal(second.productVariant,undefined,where)
      check.ok(second.executed,where)
      check.deepEqual(second.bindings,['@materialIds'],where)
    }
    const needs=receipt.shared||!receipt.fixedProducts
    if(!film&&row.event!=='restore')check.equal(row.count,row.width*row.height,where)
    check.equal(row.writing,needs,where)
    check.equal(row.allocation?.bytes??0,needs?4*row.width*row.height:0,where)
    for(const [i,x] of [.125,.25,.5].entries())check.ok(Math.abs(row.rgb[i]-x)<.001,where+' '+row.rgb.join(','))
  }
  return {rows}
})
for(const fixed of runs.filter(r=>r.name.endsWith('Fixed'))){
  const live=runs.find(r=>r.profile===fixed.profile&&r.name===fixed.name.replace('Fixed','Live'))
  check.equal(fixed.build,live.build)
  const values=r=>r.rows.map(({tick,digest,rgb})=>({tick,digest,rgb}))
  check.deepEqual(values(fixed),values(live))
}
await writeFile(path.join(folder,'observations.json'),JSON.stringify({runs},null,2)+'\n')
console.log(runs.length,'verified runs,',runs.flatMap(r=>r.rows).length,'samples')
