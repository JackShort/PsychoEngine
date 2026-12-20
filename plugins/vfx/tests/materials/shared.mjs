// Include a real sampled compute consumer. Only one copy of the image should
// be allocated, even if the selected VFX shader also needs it.
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"
import {pathToFileURL} from "node:url"
const {fixture}=await import(pathToFileURL(join(process.env.VFX_SDK,"tests/runtime/harness.mjs")))
const [root,profile]=process.argv.slice(2)
const {games,release}=JSON.parse(await readFile(join(root,"transitions.json")))
const result={profile,release,views:{}}
const save=()=>writeFile(join(root,profile+".json"),JSON.stringify(result,null,2)+"\n")
for(const [role,game] of Object.entries(games)){
  const fixed=role==="filtered"
  await fixture(async page=>{
    const rows=result.views[role]=await page.evaluate(async({seed,states})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,0)
      const snapshot=g.save()
      const lens={eye:[0,4,2.8],target:[0,.01,0],fov:50,alpha:1,jitter:false,seconds:1,
        exposure:1,effects:false,cut:true,clearGi:true}
      const rows=[]
      for(const [restore,scale] of [[false,1],[true,.75],[true,1]]){
        if(restore)g.restore(snapshot)
        for(const {tick,digest} of states){
          while(g.tick()<tick){
            const start=g.tick()
            g.advance(Math.min(6,tick-start))
            if(g.tick()<=start)throw Error("stalled")
          }
          if(g.digest()!==digest)throw Error("native mismatch")
          if(!r.draw(g,JSON.stringify({...lens,scale})))throw Error("render stalled")
          const state=JSON.parse(r.report()),stages=JSON.parse(r.frame_graph()).stages
          const pkg=state.extensions.packages.find(x=>x.id==="vfx")
          const sprite=pkg.passes.find(x=>x.name.endsWith(".sprite"))
          const projection=Object.fromEntries(["sprite","spriteHits","spriteRaw"].map(id=>{
            const p=pkg.passes.find(x=>x.name.endsWith("."+id))
            return [id,p.bindings.map(b=>b.resource)]
          }))
          const witness=await r.extensionData("inspector","samples",0,0,32,1)
          const signal="plugin.materialIds"
          rows.push({tick,scale,restore,digest,variant:pkg.productVariant,internal:state.internal.slice(0,2),
            live:sprite.executed,projection,
            image:state.allocations.filter(x=>x.id===signal),reads:stages.filter(p=>p.reads.includes(signal)).map(p=>p.name),
            writes:stages.filter(p=>p.writes.includes(signal)).map(p=>p.name),
            probe:[...new Float32Array(witness.buffer,witness.byteOffset,8)]})
        }
      }
      return rows
    },{seed:game.seed,states:game.states})
    await save()
    for(const row of rows){
      const [w,h]=row.internal
      assert.equal(row.variant.mode,fixed?"bound":"absent")
      assert.equal(row.image.length,1)
      assert.equal(row.image[0].bytes,w*h*4)
      assert.equal(row.writes.length,1)
      assert.equal(row.live,row.tick===15)
      for(const bindings of Object.values(row.projection)){
        assert.equal(bindings.includes("@materialIds"),fixed)
        assert.equal(bindings.includes("surfaces"),fixed)
      }
      assert.deepEqual(row.reads.sort(),["plugin.inspector.sense",...(fixed&&row.live?["plugin.vfx.sprite"]:[])])
      const [left,x,y,a,right,u,v,b]=row.probe
      assert(left>0&&left!==2)
      assert.deepEqual([x,y,a,right,u,v,b],[w,h,1,2,w,h,1])
    }
    assert.notDeepEqual(rows[0].internal,rows[2].internal)
    assert.deepEqual(rows[0].probe,rows[4].probe)
    console.log(role,rows[1].reads,rows[1].probe)
  },{root:game.export,client:game.client,content:game.client,width:640,height:360,compact:profile==="compact",fixedProducts:true})
}
assert.deepEqual(result.views.plain.map(x=>x.probe),result.views.filtered.map(x=>x.probe))
result.verified=true
await save()
