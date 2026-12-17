// node tests/terrain_window.mjs FOLDER [standard|compact]
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'

const [, , folder, selected]=process.argv
const info=JSON.parse(await readFile(path.join(folder,'window.json')))
const root=path.resolve(folder,info.export),client='app-'+info.build
for(const profile of selected?[selected]:['standard','compact']){
  check(['standard','compact'].includes(profile))
  await fixture(async(page,errors)=>{
    const rows=await page.evaluate(async()=>{
      g.reset(441,0)
      const trace=[]
      async function sample(){
        const tick=g.tick()
        await draw({alpha:1,eye:[1,30,4],target:[0,25,0],seconds:tick/60,effects:false})
        const graph=JSON.parse(r.report()).extensions
        const {channels:[channel],terrainWindows:[grid]}=graph.packages[0]
        const buf=await r.extensionData('walker','samples',0,0,24,1)
        const observed=[...new Float32Array(buf.buffer)]
        const cpu=JSON.parse(g.ledger()).play.extensions?.walker?.channels?.sea
        const bytes=await r.extensionData('walker','grid',0,0,262144,1)
        const values=new Float32Array(bytes.buffer)
        // Independent analytical solution for the authored 2 x 2 plane.
        const expected=[[0,0],[1,0],[2,-1],[2,-1],[2,-1],[-260,120],[0,0],[-1,3]][tick]??[0,0]
        const clamp=v=>Math.max(0,Math.min(256,v))
        let maxError=0
        for(let i=0;i<values.length;i++){
          const x=clamp(i%256+expected[0]),z=clamp((i>>8)+expected[1])
          maxError=Math.max(maxError,Math.abs(values[i]-(x+2*z)/16))
        }
        const picks=[values[0],values[32896],values[65535]]
        trace.push({tick,frame:graph.frame,reset:graph.reset,digest:g.digest(),channel,grid,observed,
          expected,picks,cpuTick:cpu?.tick??null,count:values.length,maxError})
      }
      await sample()
      for(let i=1;i<=7;i++){ g.advance(1);await sample() }
      const saved=g.save()
      g.advance(12);await sample()
      g.restore(saved);await sample()
      for(const i of [2,5,6,1,0,7]){g.seek(i);await sample()}
      return trace
    })
    check.deepEqual(errors,[])
    await writeFile(path.join(folder,profile+'.json'),JSON.stringify({build:info.build,profile,rows},null,2))
    const seen=new Map()
    for(const [i,row] of rows.entries()){
      const {tick,expected:[x,z],grid,observed,picks,channel}=row
      const pub=tick===3?2:tick||null
      check.equal(row.cpuTick,pub)
      check.equal(row.count,65536)
      check(row.maxError<=0.000004,JSON.stringify(row))
      check.equal(channel.publishedTick,pub)
      check.equal(grid.syncedTick,tick)
      check.equal(grid.publishedTick,pub)
      check.equal(grid.cacheBytes,262144)
      check.equal(grid.empty,tick===0||tick===6)
      check.equal(grid.resource,'grid')
      check.deepEqual(grid.offsetCells,[x,z])
      check.deepEqual(grid.origin,[-64+x/2,-64+z/2])
      check.deepEqual(observed,[...picks,tick,x,z])
      if(i<8){
        const count=[65536,256,511,0,0,65536,65536,1021][i]
        check.equal(grid.sampledCells,count)
        check.equal(grid.uploadBytes,count?262144:0)
      }
      if(seen.has(tick)){
        const prior=seen.get(tick)
        check.equal(prior.digest,row.digest)
        check.deepEqual(prior.observed,observed)
      }else seen.set(tick,row)
    }
    console.log(profile,info.build,rows.length,'frames',rows.reduce((n,r)=>n+r.count,0),'samples')
  },{root,client,content:client,width:640,height:360,compact:profile==='compact'})
}
