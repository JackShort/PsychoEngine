// Replay the exact authored route in the exported engine. Every camera is
// supplied by gameplay. Read only published resources, actors and frame IDs.
import assert from "node:assert/strict"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {readFile,writeFile} from "node:fs/promises"
const {fixture}=await import(pathToFileURL(join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const out=resolve(process.argv[2])
const receipt=JSON.parse(await readFile(join(out,"route.json")))
const client="app-"+receipt.build
const rows=[]
const compact=process.argv[3]==="compact"
const tag=compact?"compact-":""
const close=(a,b)=>assert.ok(Math.abs(a-b)<1e-4,[a,b].join(" vs "))
await fixture(async page=>{
  await page.evaluate(async commands=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    for(const command of commands)g.command(JSON.stringify(command))
  },receipt.commands)
  for(const wanted of receipt.checkpoints){
    const item=await page.evaluate(async tick=>{
      let camera
      let elapsed=0
      while(g.tick()<tick){
        g.advance(Math.min(tick-g.tick(),3))
        camera=JSON.parse(g.hud()).play.camera
        const at=performance.now()
        if(!r.draw(g,JSON.stringify({...camera,alpha:1,seconds:g.tick()/60})))
          throw Error("Frame could not be presented")
        elapsed+=performance.now()-at
      }
      await draw({...camera,alpha:1,seconds:g.tick()/60},2)
      const gpu=JSON.parse(r.report()).extensions
      const play=JSON.parse(g.ledger()).play
      const sea=new Float32Array((await r.extensionData("ocean","sea",0,0,160,1)).buffer)
      const stats=new Uint32Array((await r.extensionData("ocean","sprayStats",0,0,256,1)).buffer)
      const spray={}
      for(const [i,k] of ["crest","rock","bow","stern"].entries()){
        const a=i*16
        spray[k]={living:stats[a+1],born:stats[a+13],expired:stats[a+14],returned:stats[a+15]}
      }
      const packet=play.physics?.bodies?.packet
      const trace={tick:g.tick(),frame:r.frame_number(),gpuTick:gpu.tick,gpuFrame:gpu.frame,
        digest:g.digest(),state:play.state,camera,spray,drawSubmitMs:elapsed,
        order:gpu.order,executed:gpu.packages.flatMap(p=>p.passes)
          .filter(p=>p.executed).sort((a,b)=>a.order-b.order).map(p=>p.name),
        sea:{height:sea[0],seconds:sea[1],wind:[sea[2]*sea[4],sea[2]*sea[5]],
             hulls:sea[20],ripples:sea[21],rocks:sea[22],rain:sea[23]}}
      if(packet)trace.ship={kind:packet.body.kind,...packet.pose}
      return trace
    },wanted.tick)
    assert.equal(item.digest,wanted.digest)
    assert.equal(item.tick,item.gpuTick)
    assert.equal(item.frame,item.gpuFrame)
    close(item.sea.seconds,wanted.tick/60)
    if(wanted.translation){
      assert.equal(item.ship.kind,"dynamic")
      item.ship.translation.forEach((v,i)=>close(v,wanted.translation[i]))
      item.ship.rotation.forEach((v,i)=>close(v,wanted.rotation[i]))
      assert.equal(item.sea.hulls,1)
    }else{
      assert.equal(item.sea.hulls,0)
      assert.equal(item.sea.rocks,4)
    }
    if(receipt.gpuOrder){
      assert.deepEqual(item.order,receipt.gpuOrder)
      if(receipt.weather){
        const ids=["atmosphere.stormResolve","ocean.surfaceDraw","ocean.sprayDraw","atmosphere.stormDraw"]
        const passes=item.executed.filter(p=>ids.includes(p.replace(/^plugin\./,"")))
        assert.deepEqual(passes,ids.map(id=>"plugin."+id))
      }
    }
    item.image=tag+"frame-"+item.tick+".png"
    rows.push(item)
    await page.screenshot({path:join(out,item.image)})
    await writeFile(join(out,tag+"frames.json"),JSON.stringify(rows,null,2)+"\n")
  }
},{root:join(out,"web"),client,content:client,compact,width:1152,height:648})
const last=rows.at(-1)
assert.equal(last.state.view,3)
if(last.ship){
  assert.ok(last.spray.bow.born>0&&last.spray.stern.born>0)
  assert.ok(last.sea.rain>.1)
}else{
  assert.ok(last.spray.rock.born>0)
  assert.ok(rows.some(s=>s.sea.ripples===2))
}
console.log("Matched",rows.length,"committed frames, final spray",last.spray)
