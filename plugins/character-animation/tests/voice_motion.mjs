// Real submitted facial controls against native observations in a blank export.
import assert from 'node:assert/strict'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=path.resolve(process.argv[2])
const input=JSON.parse(await readFile(path.join(root,'voice-motion.json')))
const client='app-'+input.build
const directory=path.join(root,'webgpu')
await mkdir(directory,{recursive:true})
const marks=input.comparison.trial.metrics.landmarks
const tracked=new Set(Object.keys(input.checks).map(Number))
const captures=new Map()
const seen=new Set()
for(const [i,mark] of marks.entries()){
  for(let i=-1;i<=1;i++)tracked.add(mark.frame+2+i)
  if(mark.kind!=='closure')continue
  const tag=mark.label+'-'+(mark.strong?'sealed':'partial')
  if(seen.has(tag))continue
  seen.add(tag)
  for(const j of [i-1,i,i+1])captures.set(marks[j].frame+2,tag+'-'+(1+j-i))
  for(let j=-4;j<=4;j++)tracked.add(mark.frame+2+j)
}
// This measurement is specific to the two synthetic comparison heads and
// fixed camera. Inspect a centre strip of the rendered cyan lip outline.
// Median interior gap across 9 neighbouring columns rejects isolated pixels.
async function aperture(page,png){
  return page.evaluate(async base64=>{
    const bytes=Uint8Array.from(atob(base64),c=>c.charCodeAt(0))
    const image=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
    const width=image.width,height=image.height
    if (width!==960||height!==540) throw Error('Capture size changed')
    const canvas=new OffscreenCanvas(width,height)
    const ctx=canvas.getContext('2d',{willReadFrequently:true})
    ctx.drawImage(image,0,0)
    image.close()
    const measure=x=>{
      const area=ctx.getImageData(x-4,268,9,62)
      const columns=[]
      for(let col=0;col<9;col++){
        const bright=[]
        for(let y=0;y<62;y++){
          const i=4*(y*9+col)
          const p=area.data
          if(p[i]>80&&p[i+1]>160&&p[i+2]>170)bright.push(y)
        }
        if(bright.length<3)throw Error('Outline unavailable in comparison crop')
        columns.push(1+bright[bright.length-1]-bright[0]-bright.length)
      }
      return columns.sort((a,b)=>a-b)[4]
    }
    return [measure(229),measure(730)]
  },png.toString('base64'))
}

function render(){
  return async tick=>{
    if(g.tick()<tick)g.advance(tick-g.tick())
    if(g.tick()!==tick)throw Error('Uncommitted tick')
    const digest=g.digest()
    const frame={eye:[0,1.80,2.44],target:[0,1.72,.19],fov:29,
       sun:[.53,.77,.47],strength:2.7,fog:.01,exposure:1,audit:true,
       cut:true,clearGi:true,seconds:tick/60,alpha:1,jitter:false}
    await draw(frame,2)
    const report=JSON.parse(r.report())
    if(report.tick!==tick||report.frame!==r.frame_number()||g.digest()!==digest)
      throw Error('Inconsistent presentation')
    const slots={}
    for(const id of ['earlier','trial']){
      const actor=report.geometry.visuals.audit.find(a=>a.id===id)
      if(!actor||actor.status!=='submitted')throw Error('Missing facial actor '+id)
      const weights=Object.fromEntries(actor.morphs.map(c=>[c.target,c.weight]))
      slots[id]=['open','round','spread','seal'].map(k=>weights[k])
      if(!slots[id].every(Number.isFinite))throw Error('Missing submitted facial weights')
    }
    return {frame:report.frame,tick,digest,...slots}
  }
}
await fixture(async page=>{
  await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
  const cases=[]
  for(const tick of [...tracked].sort((a,b)=>a-b)){
    const sample=input.rows[tick-2]
    assert.equal(sample[0],tick)
    const frame=await page.evaluate(render(),tick)
    if(tick in input.checks)assert.equal(input.checks[tick],frame.digest)
    const actual=[...frame.earlier,...frame.trial]
    const error=Math.max(...actual.map((v,k)=>Math.abs(v-sample[2+k])))
    assert(error<.00001,'Facial control mismatch at tick '+tick+', '+error)
    const name=captures.get(tick)
    const mark=marks.find(row=>Math.abs(row.frame+2-tick)<=1)
    let pixels
    if(name||mark) {
      const snapshot=await page.screenshot(name?{path:path.join(directory,name+'.png')}:{})
      if(mark){
        const [earlier,trial]=await aperture(page,snapshot)
        pixels={kind:mark.kind,label:mark.label,centre:mark.frame+2,offset:tick-mark.frame-2,earlier,trial}
      }
    }
    cases.push({...frame,error,capture:name,pixels})
  }
  const measured=cases.filter(v=>v.pixels).map(v=>v.pixels)
  assert.equal(measured.length,3*marks.length)
  const triplets=marks.map(mark=>{
    const rows=measured.filter(v=>v.centre===mark.frame+2)
    assert.deepEqual(rows.map(v=>v.offset),[-1,0,1])
    return {centre:mark.frame+2,kind:mark.kind,label:mark.label,
      earlier:rows.map(v=>v.earlier),trial:rows.map(v=>v.trial)}
  })
  const aperturePx={closedAtMost:1,samples:measured.length,triplets}
  for(const lane of ['earlier','trial']){
    const centres=triplets.filter(t=>t.kind==='closure')
    const vowels=triplets.filter(t=>t.kind==='vowel')
    const open=t=>t.kind==='vowel'&&Math.min(...t[lane])>1
    const closed=t=>t.kind==='closure'&&Math.max(...t[lane])<=1
    const sustained=centres.filter(closed)
    const isolated=triplets.filter((t,i)=>closed(t)&&open(triplets[i-1])&&open(triplets[i+1]))
    const delta=centres.reduce((n,t)=>n+t[lane].reduce((a,b)=>a+b),0)
    aperturePx[lane]={closures:centres.length,centreOnly:centres.filter(t=>t[lane][1]<=1).length,
        sustained:sustained.length,isolated:isolated.length,vowels:vowels.length,
        vowelClosed:vowels.filter(t=>!open(t)).length,meanGap:delta/(centres.length*3)}
    console.log('Visible gap',lane,JSON.stringify(aperturePx[lane]))
  }
  const summary={aperturePx,frames:cases.length,controls:8*cases.length,checkpoints:Object.keys(input.checks).length,
    peak:Math.max(...cases.map(v=>v.error)),shots:captures.size,build:input.build,cases}
  await writeFile(path.join(directory,'observed.json'),JSON.stringify(summary,null,2))
  console.log('Checked',summary.frames,'frames and',summary.controls,'mouth controls. Peak',summary.peak)
},{root:input.export,client,content:client,width:960,height:540,compact:true})
