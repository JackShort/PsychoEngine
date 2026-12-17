// Reproduce G10's delayed-page camera, plus rotated and wind probes. Only
// read back rasterized IDs. Compare the same subjects, pages, and clocks.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {gzipSync} from 'node:zlib'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(k=>k.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target')
const content=opts.content??'demo'
const client=opts.client??'client'
const out=path.resolve(opts.out??'target/foliage-report')
const compact=opts.compact==='1'
const sectors=Number(opts.sectors??5)
const profile=compact?'compact':'standard'
assert(Number.isInteger(sectors)&&sectors>=1&&sectors<=24)
const file=(dir,key)=>fs.readFileSync(path.resolve(root,dir,key))
const hash=(dir,key)=>createHash('sha256').update(file(dir,key)).digest('hex')
const bytes=file(content,'scenery/foundation.mesh')
const source={scene:hash(content,'world.json'),code:hash(content,'orders.psbc'),
  wasm:hash(client,'player_bg.wasm'),canopy:hash(content,'scenery/canopy.mesh'),
  imports:hash(content,'scenery/imports.mesh'),foundation:hash(content,'scenery/foundation.mesh'),
  bytes:bytes.length,gzip:gzipSync(bytes,{level:6}).length}
const trials=opts.moving==='0'?[[0,1.55]]:[[0,1.55],[2.375,1.55],[0,0]]
const results=[]
for(const first of opts.reverse==='0'?['canopy']:['imports','canopy']){
  await fixture(async page=>{
    const report=await page.evaluate(async({sectors,trials,first,material})=>{
      const summary=()=>JSON.parse(r.report())
      const roster=()=>JSON.parse(r.diagnosticRoster(g))
      const stage={eye:[11,53,58],target:[0,0,0],fov:57,
        audit:true,alpha:1,jitter:false,seconds:0,wind:1.55,fog:1.35,cut:true}

      await draw(stage)
      const digest=g.digest()
      const pageId=name=>meta.pages.find(p=>p.name===name).id
      const canopy=pageId("canopy")
      const targets=roster().regions.filter(r=>r.instanced&&r.sample&&
        (r.page===canopy||r.sample.tag===1003))
      if(!targets.some(t=>t.page===canopy)||!targets.some(t=>t.sample.tag===1003))
        throw Error("expected the G10 canopy and a shared forest ID")
      const views=[]
      for(const t of targets){
        const name=meta.prototypes.find(p=>p.id===t.tag).name
        const [x,y,z,radius]=t.sample.bounds
        for(const [seconds,wind] of trials){
          for(let k=0;k<sectors;k++){
            const u=k*2*Math.PI/sectors,a=Math.cos(u),b=Math.sin(u)
            views.push({name,slot:t.tag,tag:t.sample.tag,k,seconds,wind,
              eye:[x+radius*(.62*a+2.62*b),y+radius*.59,z+radius*(2.62*a-.62*b)],
              target:[x,y,z],fov:46})
          }
        }
      }
      const capture=async (view,classes)=>{
        const {tag,seconds,wind,eye,target,fov}=view
        await draw({...stage,seconds,wind,eye,target,fov,debug:4,mask:[tag,tag,0,0]})
        const ids=await r.objectIds()
        const mask=new Uint8Array(ids.length)
        let pixels=0,hash=2166136261
        for(let i=0;i<ids.length;i++){
          if(ids[i]===tag){mask[i]=1;pixels++}
          hash=Math.imul(hash^mask[i],16777619)
        }
        let slots
        if(material&&classes){
          const {sight}=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','materialIds'],isolate:true,low:tag,high:tag}))
          const words=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
          slots=new Uint32Array(ids.length)
          for(let i=0;i<ids.length;i++)if(mask[i]){
            if(words[4*i]!==tag)throw Error("ID probes disagree")
            slots[i]=words[4*i+1]-1
          }
        }
        const geometry=summary().geometry
        const triangles=geometry.directInstancedTriangles
        if(!Number.isInteger(triangles))throw Error("missing submitted instance triangle count")
        return {mask,pixels,hash:hash>>>0,triangles,slots}
      }

      const compare=(before,after)=>{
        const [width,height]=summary().internal
        const a=before.mask,b=after.mask
        if(width*height!==a.length||a.length!==b.length)throw Error("bad mask size")
        const field=new Uint16Array(b.length)
        const surface={}
        let uncovered=0,excess=0
        for(let i=0;i<b.length;i++){
          if(!b[i]){excess+=a[i];continue}
          uncovered+=1-a[i]
          if(i>=width&&i%width&&i%width<width-1&&i<b.length-width){
            field[i]=1+Math.min(field[i-1],field[i-width],field[i-width-1],field[i-width+1])
          }
        }
        const margins=[2,5,9].map(radius=>({radius,checked:0,missed:0}))
        for(let i=b.length-1;i>=0;i--){
          if(!field[i])continue
          field[i]=Math.min(field[i],
              1+Math.min(field[i+1],field[i+width],field[i+width-1],field[i+width+1]))
          if(field[i]>5&&after.slots){
            const group=(surface[after.slots[i]]??={checked:0,missed:0})
            group.checked++
            group.missed+=1-a[i]
          }
          for(const metric of margins)if(field[i]>metric.radius){
            metric.checked++
            metric.missed+=1-a[i]
          }
        }
        return {uncovered,excess,margins,surface}
      }
      const old=[]
      for(const v of views)old.push(await capture(v))
      const stages=[]
      for(const name of [first,"all"]){
        if(name==="all"){
          for(const p of meta.pages)if(p.id&&p.name!==first)await load(p.id)
        }else await load(pageId(first))
        const rows=[]
        for(let i=0;i<views.length;i++){
          const before=old[i],after=await capture(views[i],true)
          const describe=({hash,pixels,triangles})=>({hash,pixels,triangles})
          rows.push({...views[i],before:describe(before),after:describe(after),
            ...compare(before,after)})
        }
        if(g.tick()!==0||g.digest()!==digest)throw Error("motion changed during measurement")
        stages.push({name,rows})
      }

      return {internal:summary().internal,digest,first,stages,targets}
    },{sectors,trials,first,material:opts.material!=='0'})
    results.push(report)
  },{root,client,content,width:512,height:320,compact})
}
if(results.length===2){
  // The same complete page set must converge in either upload order.
  assert.deepEqual(results[0].stages[1],results[1].stages[1])
}
const evidence={profile,sectors,trials,source,results}
fs.mkdirSync(out,{recursive:true})
fs.writeFileSync(path.join(out,profile+".json"),JSON.stringify(evidence,null,2))
const totals=rows=>rows.reduce((a,r)=>{
  a.checked+=r.margins[1].checked
  a.missed+=r.margins[1].missed
  a.uncovered+=r.uncovered
  a.excess+=r.excess
  return a
},{checked:0,missed:0,uncovered:0,excess:0})
for(const result of results)for(const stage of result.stages){
  if(stage.name==="all"&&result!==results[0])continue
  for(const name of new Set(stage.rows.map(r=>r.name))){
    const rows=stage.rows.filter(r=>r.name===name)
    const primary=rows[0]
    let moving=0
    if(stage.name==="all"&&trials.length>1) {
      for(let k=0;k<sectors;k++){
        const times=rows.filter(v=>v.k===k)
        assert.equal(times.length,trials.length)
        if(["before","after"].every(pass=>new Set(times.map(v=>v[pass].hash)).size===times.length))moving++
      }
      assert(moving>0,"wind did not change delayed and resident masks for "+name)
    }
    console.log(profile,stage.name,name,
      "standard bearing",primary.margins[1].missed,primary.margins[1].checked,
      "all",JSON.stringify(totals(rows)),"moving bearings",moving)
  }
}
console.log("foundation",source.bytes,"gzip",source.gzip)
if(opts.reference){
  const old=JSON.parse(fs.readFileSync(path.join(opts.reference,profile+".json")))
  for(const k of ["scene","code","canopy","imports","wasm"])assert.equal(source[k],old.source[k])
  assert.deepEqual(trials,old.trials)
  assert.equal(sectors,old.sectors)
  assert.equal(results.length,old.results.length)
  let reduction=0,excess=0
  for(const [i,result] of results.entries()){
    const ref=old.results[i]
    assert.equal(result.first,ref.first)
    assert.deepEqual(result.internal,ref.internal)
    assert.equal(result.digest,ref.digest)
    for(const [j,s] of result.stages.entries()){
      const before=ref.stages[j]
      assert.equal(s.name,before.name)
      assert.equal(s.rows.length,before.rows.length)
      if(s.name!=="all"||i>0)continue

      for(const [k,v] of s.rows.entries()){
        const base=before.rows[k]
        for(const field of ['name','slot','tag','k','seconds','wind','eye','target','fov','after']){
          assert.deepEqual(v[field],base[field],field)
        }
        for(const [z,m] of v.margins.entries()){
          assert.equal(m.checked,base.margins[z].checked)
          assert.ok(m.missed<=base.margins[z].missed,"regressed interior "+v.name)
        }
        reduction+=base.margins[1].missed-v.margins[1].missed
        excess+=v.excess-base.excess
        assert.ok(v.uncovered<=base.uncovered,"regressed outline "+v.name)
        assert.ok(v.excess<=base.excess,"added exterior pixels "+v.name)
      }
    }
  }
  assert.ok(reduction>0,"expected a reduction in missing interior pixels")
  console.log({reduction,excess,gzipChange:source.gzip-old.source.gzip})
}
