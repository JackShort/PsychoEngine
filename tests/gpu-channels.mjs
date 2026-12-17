import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const folder=process.argv[2]
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const output=path.join(folder,profile+'.json')
 await fixture(async page=>{
   const data=await page.evaluate(async()=>{
     g.reset(441,0)
     async function sample(){
       await draw({alpha:1,eye:[1,2,4],target:[0,1,0],seconds:g.tick()/60,effects:false})
       const report=JSON.parse(r.report())
       const bytes=await r.extensionData('meter','measured',0,0,32,1)
       const c=JSON.parse(g.ledger()).play.extensions?.meter?.channels?.signal
       const a=report.extensions
       return {tick:g.tick(),frame:report.frame,mips:a.materialMips,gpu:[...new Uint32Array(bytes.buffer)],
         cpu:c,channel:a.packages[0].channels[0],digest:g.digest(),resets:a.resets}
     }
     const checks=[await sample()]
     for(let i=0;i<6;i++){g.advance(1);checks.push(await sample())}
     const snapshot=g.save()
     g.advance(17)
     checks.push(await sample())
     g.restore(snapshot)
     checks.push(await sample())
     g.seek(1)
     checks.push(await sample())
     return checks
   })
   await writeFile(output,JSON.stringify({build:receipt.build,profile,data},null,2))
   for(const row of data){
     const t=row.tick
     const latest=t===0?0:t%3===0?t-1:t
     const expected=latest%2?[latest,latest+7,latest+8,latest+9]:[latest,0,0,0]
     check.deepEqual(row.gpu.slice(0,4),expected)
     check.equal(row.gpu[4],t)
     check(row.gpu[5]&&row.gpu[6])
     check.equal(row.gpu[7],compact?256:512)
     check.deepEqual(row.mips,{'@albedo:grass':0,'@response:grass':0})
     check.equal(row.channel.used,t===0?0:latest%2?16:4)
     if("publishedTick" in row.channel)check.equal(row.channel.publishedTick,t===0?null:latest)
     if(t){
       const bytes=Buffer.from(row.cpu.data,'base64')
       check.equal(row.cpu.tick,latest)
       check.equal(bytes.readUInt32LE(),latest)
       check.equal(bytes.length,row.channel.used)
     }
   }
   check.equal(data[6].channel.revision,data[5].channel.revision)
   check.equal(data[8].digest,data[6].digest)
   check.deepEqual(data[8].gpu,data[6].gpu)
   check.equal(data[9].digest,data[1].digest)
   check.deepEqual(data[9].gpu,data[1].gpu)
   console.log(profile,receipt.build,'pass',data.length,'frames',data.map(x=>x.channel.used))
 },{root,client,content:client,width:640,height:360,compact})
}
