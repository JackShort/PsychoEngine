import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'

const folder=process.argv[2]
const {build,spec,bytes}=JSON.parse(await readFile(path.join(folder,'lod.json')))
const root=path.join(folder,'game/.engine/builds',build.build)
const results=[]
for(const compact of [false,true]){
  const width=672,height=416
  await fixture(async page=>{
    const rows=await page.evaluate(async()=>{
      const result=[]
      const tag=Number(Object.keys(meta.labels).find(k=>meta.labels[k]==='flower'))
      const camera={eye:[0,1.25,3.6],target:[0,1.25,0],fov:41,jitter:false,effects:false,scale:1,alpha:1}
      async function inspect(){
        await draw({...camera,debug:4})
        const report=JSON.parse(r.report())
        const [width]=report.internal
        const ids=await r.objectIds()
        const model=report.geometry.visuals
        const graph=JSON.parse(r.frame_graph())
        let min=width,max=-1,coverage=0,sum=0
        for(let i=0;i<ids.length;i++){
          if(ids[i]!==tag)continue
          const x=i%width
          min=Math.min(x,min);max=Math.max(x,max);sum+=x;coverage++
        }
        result.push({tick:g.tick(),tag,min,max,coverage,centroid:coverage?sum/coverage:null,
          stages:graph.stages.map(s=>s.name),deform:model.deformation,skin:model.skinnedParts,morph:model.morphParts})
      }
      g.reset(32,0)
      g.advance(8)
      await inspect()
      for(const p of meta.pages.slice(1))await load(p.id)
      await inspect()
      g.advance(18)
      await inspect()
      g.seek(8)
      await inspect()
      return result
    })
    console.log({compact},rows.map(({tick,min,max,coverage,centroid,deform,skin,morph})=>
       ({tick,min,max,coverage,centroid,lod:deform.placements[0].lod,skin,morph})))
    results.push({compact,rows})
    for(const [i,row] of rows.entries()){
      const lod=i?'fine':'coarse'
      const [part]=row.deform.placements
      check.equal(part.lod,lod)
      check.equal(part.stride,32)
      check.equal(part.status,'active')
      check.deepEqual(part.span,spec[lod])
      check.equal(row.deform.historyBytes,2*bytes)
      check(row.coverage>1800&&row.skin===1&&row.morph===1)
      check(i?row.min>width/2:row.max<width/2)
      check(row.stages.includes('offset.deform.verts'))
    }
    check.deepEqual(rows[1],rows[3])
    check.equal(rows[1].coverage,rows[2].coverage)
  },{width,height,compact,root,content:build.client,client:build.client})
}
await writeFile(path.join(folder,'lod-browser.json'),JSON.stringify({build:build.build,results},null,2)+'\n')
