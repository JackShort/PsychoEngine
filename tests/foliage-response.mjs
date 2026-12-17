// Pair two foliage-light reports. Keep ID and topology equality independent
// of the display-referred luma comparison. No tolerance hides a mask change.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')

const [before,after,material]=process.argv.slice(2)
assert(before&&after,'Use node tests/foliage-response.mjs <before> <after> [materialId]')
const dirs=[before,after]
const reports=dirs.map(dir=>JSON.parse(fs.readFileSync(path.join(dir,'report.json'))))
const [a,b]=reports
const sha=data=>createHash('sha256').update(data).digest('hex')
const equal=(x,y,label)=>{assert.notEqual(x,undefined,label);assert.deepEqual(x,y,label)}
for(const k of ['width','height','compact'])equal(a[k],b[k],k)
const {width:w,height:h,compact}=a
const steps=[1,2,4,8]
assert(w>8&&h>8)
const byId=reports.map(r=>new Map(r.results.map(row=>[row.id,row])))
assert(a.results.length>0)
for(const m of byId)assert.equal(m.size,a.results.length)
assert.equal(b.results.length,a.results.length)
const hashes=[]
for(const row of a.results){
  const match=byId[1].get(row.id)
  assert(match&&/^(low|fine)-[a-zA-Z0-9_-]+$/.test(row.id)&&row.id.startsWith(row.state+'-'))
  for(const key of ['state','tag','slot','lens','digest','internal','idMaskSha']){
    equal(row[key],match[key],row.id+' '+key)
  }
  for(const k of ['directInstancedTriangles','visibleInstances','fineInstances','residentVertices','residentIndices','bytes','resident']){
    equal(row.geometry[k],match.geometry[k],row.id+' '+k)
  }
  hashes.push([row.id,row.digest,row.idMaskSha,row.lens,row.internal,row.sha256,match.sha256])
}
const lows=a.results.filter(r=>r.state==='low')
assert.equal(lows.length*2,a.results.length)
const round=x=>Math.round(x*1e4)/1e4
const avg=arr=>round(arr.reduce((a,x)=>a+x,0)/arr.length)
const compare=(rows,i)=>{
  const error=[],states={low:[],fine:[]},moments={low:[0,0,0],fine:[0,0,0]}
  for(const low of lows){
    const pair=['low','fine'].map(state=>{
      const r=rows.get(low.id.replace(/^low-/,state+'-'))
      assert(r,'Missing pair for '+low.id)
      for(const key of ['lens','tag','slot','digest','internal'])equal(low[key],r[key],r.id+' '+key)
      const source=fs.readFileSync(path.join(dirs[i],r.id+'.png'))
      assert.equal(sha(source),r.sha256)
      const {width,height,data}=PNG.sync.read(source)
      assert.equal(width,w);assert.equal(height,h)
      const luma=Float32Array.from({length:w*h},(_,k)=>data[4*k]*.2126+data[4*k+1]*.7152+data[4*k+2]*.0722)
      states[state].push(steps.map(d=>{
        let sum=0
        for(let y=0;y<h-d;y++)for(let x=0;x<w-d;x++){
          const j=y*w+x
          sum+=Math.abs(luma[j]-luma[j+d])+Math.abs(luma[j]-luma[j+d*w])
        }
        return sum/(2*(w-d)*(h-d))
      }))
      if(material&&r.chunks[material]){
        const {n,l,lsq}=r.chunks[material],m=moments[state]
        m[0]+=n;m[1]+=l;m[2]+=lsq
      }
      return luma
    })
    const [left,right]=pair
    error.push(left.reduce((s,x,j)=>s+Math.abs(x-right[j]),0)/left.length)
  }
  const result={lumaMAE:avg(error),perViewMAE:error.map(round)}
  for(const state of ['low','fine']){
    result[state]={gradients:steps.map((_,k)=>avg(states[state].map(v=>v[k])))}
    if(material){
      const [n,l,lsq]=moments[state]
      assert(n>0,'No material '+material+' in '+state)
      result[state].sample={material,count:n,mean:round(l/n),standardDeviation:round(Math.sqrt(Math.max(0,lsq/n-(l/n)**2)))}
    }
  }
  return result
}
const data={
  compact,width:w,height:h,steps,views:lows.map(x=>x.id.slice(4)),
  pairedSha256:sha(JSON.stringify(hashes)),clients:reports.map(r=>r.wasm),
  before:compare(byId[0],0),after:compare(byId[1],1)
}
console.log(JSON.stringify(data,null,2))
