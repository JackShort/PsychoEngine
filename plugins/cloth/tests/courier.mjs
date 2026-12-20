// Independent color captures of a kinematic rig, linked to the native tick digests.
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import path from "node:path"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=path.resolve(process.argv[2])
const app=JSON.parse(await readFile(path.join(folder,"rider.json")))
const compact=process.argv.includes("--compact"),profile=compact?"compact":"standard"
const width=compact?1280:1600,height=compact?720:900
const {Render,Scatter,Surface}=app.asset.records
const nodes=Scatter.map.slice(0,Scatter.count).map(idx=>{
 const [tri,b,c,d]=Render.mapA[idx]
 assert.ok(Math.abs(b-Math.round(b))+Math.abs(c-Math.round(c))+Math.abs(d)<1e-12&&b+c<=1+1e-12)
 return Surface.faces[3*tri+Math.round(b)+2*Math.round(c)]
})
assert.equal(new Set(nodes).size,Surface.vertices)
const client="app-"+app.build
const directory=compact?"compact-frames":"frames"
const frames=[]
await mkdir(path.join(folder,directory),{recursive:true})
await fixture(async page=>{
  await page.evaluate(async take=>{
    await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
    g.reset(take.seed,take.seat)
  },app.take)
  for(const tick of [22,66,90,111,149,150,151,152,179,180,181,182,205,214,215,216,232]){
    const row=await page.evaluate(async ({t,nodes})=>{
      g.advance(t-g.tick())
      const {state,camera,extensions}=JSON.parse(g.ledger()).play
      const digest=g.digest()
      const frame={eye:camera.eye,target:camera.target,fov:camera.fov,seconds:t/60,alpha:1,
                   jitter:false,cut:true,audit:true}
      const timing=await draw(frame,3)
      const visuals=JSON.parse(r.report()).geometry.visuals
      const record=visuals.audit.find(v=>v.id==="rider")
      if(!record||record.status!=="submitted")throw Error("Courier missing at tick "+t)
      const observation=await r.diagnosticFrame(g,JSON.stringify({
        low:record.tag,high:record.tag,passes:["albedo"],overlays:[]}))
      const report=JSON.parse(observation.report)
      if(g.digest()!==digest||!report.pose.available||report.pose.jointRowsOmitted)
        throw Error("Incomplete joint report")
      const data=Uint8Array.from(atob(extensions.cloth.channels.poses.data),c=>c.charCodeAt(0))
      const bindings=[]
      for(let off=0;off<data.length;off+=208){
        const node=new Uint32Array(data.buffer,off+28,1)[0]
        const current=new Float32Array(data.buffer,off+64,16)
        const joint=report.pose.joints.find(j=>j.tag===record.tag&&j.node===node)
        if(!joint)throw Error("Missing rig node "+node)
        const actual=joint.matrix??joint.world
        const expected=joint.matrix?current:current.slice(12,15)
        const error=Math.max(...actual.map((x,k)=>Math.abs(x-expected[k])))
        bindings.push({name:joint.name,node,error,components:actual.length})
      }
      const gpu=await r.extensionData("cloth","shape",0,0,64*nodes.length,1)
      const shape=new Float32Array(gpu.buffer,gpu.byteOffset,gpu.byteLength/4)
      const raw=new Float32Array(Uint8Array.from(atob(extensions.cloth.channels.deformation.data),c=>c.charCodeAt(0)).buffer)
      const cut=raw[31]<0
      let delta=0,normalError=0
      for(let i=0;i<nodes.length;i++)for(let past=0;past<2;past++){
        const old=past&&!cut
        const output=i*16+8*past,base=old?28:24,index=4*((old?104:8)+nodes[i])
        if(shape[output+3]!==1||shape[output+7]!==1)throw Error("geometry weights")
        const q=Math.hypot(...shape.slice(output+4,output+7))
        normalError=Math.max(normalError,Math.abs(1-q))
        for(let k=0;k<3;k++)
          delta=Math.max(delta,Math.abs(shape[output+k]-raw[base+k]-raw[index+k]))
      }
      if(!(delta<.00001&&normalError<.0001)||g.digest()!==digest)throw Error("geometry "+t+" "+delta+" "+normalError)
      return {tick:g.tick(),digest,camera:frame,state,timing,bindings,stream:visuals.deformation,delta,normalError,cut,n:nodes.length}
    },{t:tick,nodes})
    const prior=app.rows.find(r=>r.tick===tick)
    assert.equal(row.tick,tick)
    if(prior)assert.equal(row.digest,prior.digest)
    if(app.stream){
      assert.equal(row.stream.activeDraws,1)
      assert.equal(row.stream.placements[0].status,"active")
      assert.deepEqual(row.stream.placements[0].span,app.asset.visual.deformation.coarse)
    }
    assert.equal(row.bindings.length,tick<180?2:1)
    for(const pose of row.bindings)assert.ok(pose.error<.00002,JSON.stringify(pose))
    frames.push(row)
    await page.screenshot({path:path.join(folder,directory,"courier-"+tick+".png")})
  }
}, {root:app.dist,client,content:client,width,height,compact})
await writeFile(path.join(folder,compact?"courier-compact.json":"courier.json"),JSON.stringify({width,height,frames},null,2)+"\n")
assert.deepEqual(frames.filter(x=>x.cut).map(x=>x.tick),[151])
console.log(profile,app.build,frames.length,Math.max(...frames.map(f=>f.delta)),Math.max(...frames.map(f=>f.normalError)))
