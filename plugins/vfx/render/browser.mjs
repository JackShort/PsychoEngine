// Public pinned SDK fixture. No engine source imports or private GPU handles.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const [sdk,folder,mode='both'] = process.argv.slice(2)
const {fixture}=await import(pathToFileURL(path.resolve(sdk,'tests/runtime/harness.mjs')))
const read=async name=>JSON.parse(await readFile(path.join(folder,name+'.json')))
const receipt=await read('author')
const inputs=await read('inputs')
const root=receipt.export
const client='app-'+receipt.build
for(const compact of mode==='both'?[false,true]:[mode==='compact']){
  const profile=compact?'compact':'standard'
  const output=path.join(folder,profile)
  await mkdir(output,{recursive:true})
  const width=compact?640:960,height=compact?360:540
  await fixture(async page=>{
    if(inputs.rooms){
      const {checkChambers}=await import('./chambers.mjs')
      return checkChambers(page,inputs,output,receipt,profile)
    }
    await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(32,0)
      g.advance(45)
      globalThis.snapshot=g.save()
      globalThis.sample=async(d=3,back=false)=>{
        const eye=[0,1.62,d],target=[0,1.48,back?d+2:0]
        const camera={eye,target,fov:56,alpha:1,jitter:false,seconds:g.tick()/60,
                      effects:false,cut:true,clearGi:true}
        await draw(camera)
        const read=async(name,count)=> {
          const b=await r.extensionData('vfx',name,0,0,count*4,1)
          return [...new Uint32Array(b.buffer,b.byteOffset,count)]
        }
        const counters=await read('counters',80)
        const order=await read('ordered',2048)
        const report=JSON.parse(r.report())
        return {camera,counters,order,head:await read('particles',16),size:report.internal,
                frame:r.frame_number(),tick:g.tick(),digest:g.digest(),ext:report.extensions}
      }
    })
    const result={profile,build:receipt.build,inputs}
    for(const [name,d] of [['near',3],['middle',12],['far',40],['reverse',3],['repeat',3],['restore',3]]){
      const row=await page.evaluate(({name,d})=>{
        if(name==='restore')g.restore(snapshot)
        return sample(d,name==='reverse')
      },{name,d})
      if(['near','middle','far'].includes(name))await page.screenshot({path:path.join(output,name+'.png')})
      const [tick,frame,live,candidates,centers,pass]=row.counters
      console.log(profile,name,{tick,frame,live,candidates,centers,pass})
      check.equal(tick,row.tick)
      check.equal(frame,row.frame)
      check.equal(live,inputs.count)
      check.equal(row.counters[15],0)
      check.equal(row.counters[16]+row.counters[20],live)
      check.equal(row.counters[17]+row.counters[21],candidates)
      check.equal(row.counters[18]+row.counters[22],pass)
      check.ok(candidates>=centers && centers>=pass)
      check.equal(row.counters[6],candidates)
      check.equal(new Set(row.order.slice(0,candidates)).size,candidates)
      check.ok(row.order.slice(0,candidates).every(i=>i<live))
      check.ok(row.order.slice(candidates).every(i=>i===2048))
      row.order.length=candidates
      if(name==='reverse')check.equal(candidates,0)
      else if(live)check.ok(pass>0)
      if(name==='repeat'||name==='restore'){
        check.deepEqual(row.order,result.near.order)
        check.deepEqual(row.head,result.near.head)
        check.deepEqual(row.counters.slice(2),result.near.counters.slice(2))
        check.equal(row.digest,result.near.digest)
      }
      result[name]=row
    }
    await writeFile(path.join(output,'proof.json'),JSON.stringify(result,null,2))
  },{root,client,content:client,width,height,compact})
}
