// The browser receives the ordinary sealed player, unchanged across all builds.
import {strict as assert} from 'node:assert'
import {createHash} from 'node:crypto'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const [root,out]=process.argv.slice(2)
const {initFixture,openGPU,serve}=await import(pathToFileURL(join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const {scenarios,points}=JSON.parse(await readFile(join(out,'native.json')))
const sdk=process.env.ENGINE_HOME
const hash=x=>createHash('sha256').update(x).digest("hex")
const dump=(name,data)=>writeFile(join(out,name),JSON.stringify(data,null,2)+"\n")

// Resolve the raw, unfiltered wave values independently of the physics guest.
// @repeat is linear, so each component interpolates across four texel centers.
// The comparison excludes the view-distance normal filtering and BRDF.
async function probe({points,active,tick}){
  const read=(id,x,y,w,h)=>r.extensionData('ocean',id,x,y,w,h)
  async function readTile(id,size,origin=0){
    // Keep reads bounded and within the SDK's explicit readback limits.
    const tile=new Float32Array(size*size*4)
    for(let i=0;i<size;i+=16){
      const bytes=await read(id,origin,origin+i,size,16)
      tile.set(new Float16Array(bytes.buffer),4*size*i)
    }
    return (x,z,c)=>{
      const i=Math.floor(x),j=Math.floor(z),a=x-i,b=z-j
      const wrap=v=>((v%size)+size)%size
      const node=(s,t)=>tile[4*(size*wrap(j+t)+wrap(i+s))+c]
      return (1-b)*((1-a)*node(0,0)+a*node(1,0))+b*((1-a)*node(0,1)+a*node(1,1))
    }
  }
  function sampleCamera(x,z){
    return {eye:[x,8,z],target:[x,0,z+.004],fov:44,alpha:1,jitter:false,cut:true,
            selected:[],effects:false,clearGi:true,seconds:g.tick()/60}
  }
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  g.reset(world.game.seed,0)
  g.advance(tick/2)
  const saved=g.save(),checkpoint=g.digest()
  g.advance(tick/2)
  const digest=g.digest(),ledger=g.ledger()
  g.seek(tick/2)
  g.advance(tick/2)
  if(g.ledger()!==ledger||g.digest()!==digest)throw Error('seek diverged')
  g.restore(saved)
  g.advance(tick/2)
  if(g.ledger()!==ledger||g.digest()!==digest)throw Error('restore diverged')
  const display={eye:[.5,2.8,8],target:[.5,-.75,0],fov:50,alpha:1,jitter:false,cut:true,
                 clearGi:true,effects:false,seconds:g.tick()/60}
  await draw(display,4)
  const report=JSON.parse(r.report())
  const graph=JSON.parse(r.frame_graph())
  const frame=r.frame_number()
  const row={tick:g.tick(),frame,graphFrame:graph.frame,state:JSON.parse(ledger).play.state,
             checkpoint,digest,seek:true,restore:true,providers:report.providers,
             gpu:report.extensions??null,estimated:report.memoryEstimate,
             passes:graph.stages.filter(p=>p.name.startsWith('plugin.')).map(p=>p.name)}
  if(active){
    const tiles=[]
    for(const [id,m] of [['fftLong',192],['fftMid',48],['fftShort',8]]){
      tiles.push({f:await readTile(id,128),r:128/m})
    }
    const coast=await readTile("coast",128,64)
    const wake=await readTile("wake",128,64)
    const sea=new Float32Array((await read("sea",0,0,128,1)).buffer)
    if(Math.abs(sea[1]-tick/60)>.0001)throw Error('channel mismatch')
    row.resolved=points.map(([x,_,z])=>{
      const wave=c=>tiles.reduce((v,{f,r})=>v+f(x*r,z*r,c),0)
      const ch=(dx,dz)=>coast(64+2*(x+dx),64+2*(z+dz),0)
      const h=sea[0]+wave(0)+ch(0,0)
      const v=wave(1)+wake(64+2*x,64+2*z,1)
      const a=wave(2)+(ch(.28,0)-ch(-.28,0))/.56
      const b=wave(3)+(ch(0,.28)-ch(0,-.28))/.56
      const d=Math.hypot(a,1,b)
      return {height:h,velocityY:v,normal:[-a/d,1/d,-b/d]}
    })
  }else{
    try{await read('sea',0,0,16,1)}catch(e){row.inaccessible=String(e)}
    if(!row.inaccessible)throw Error("Ocean data was accessible in a no-plugin build")
  }
  if(r.frame_number()!==frame||g.tick()!==tick)throw Error("state moved during readback")
  row.depth=[]
  for(const ix of [0,18,32,65,86,103,119,136,150,190,227,255]){
    const [x,_,z]=points[ix]
    await draw(sampleCamera(x,z),2)
    const observed=JSON.parse(await r.resolvedSamples('[[0.5,0.5]]'))
    if(observed.gpuFrame!==r.frame_number())throw Error('readback stamp mismatch')
    row.depth.push({ix,frame:observed.gpuFrame,height:8-observed.samples[0].depthMeters})
  }
  await draw(display,4)
  // A snapshot never includes a device texture. Rewind through an actual
  // draw, collecting public graph stamps to check invalidation.
  g.seek(tick/2)
  await draw({...display,seconds:g.tick()/60},2)
  row.onRewind=JSON.parse(r.report()).extensions?.tick??null
  g.advance(tick/2)
  await draw(display,4)
  row.onReplay=JSON.parse(r.report()).extensions?.tick??null
  if(g.digest()!==digest)throw Error('re-presentation altered simulation')
  return row
}

function stats(rows){
  const abs=rows.map(x=>Math.abs(x)).sort((a,b)=>a-b)
  return {n:rows.length,mean:rows.reduce((a,b)=>a+b,0)/rows.length,
          rms:Math.sqrt(rows.reduce((a,b)=>a+b*b,0)/rows.length),
          p95:abs[Math.floor(abs.length*.95)],max:abs.at(-1)}
}
function check(label,row){
  const active=label==="ocean",ref=scenarios[label]
  for(const key of ['tick','digest','checkpoint','state','providers']) assert.deepEqual(row[key],ref[key],key)
  assert.equal(row.graphFrame,row.frame)
  const cpu=ref.grid.samples
  const metric={rasterVsSensorM:stats(row.depth.map(s=>s.height-cpu[s.ix].height))}
  if(!active){
    assert.equal(row.gpu,null)
    assert.deepEqual(row.passes,[])
    assert.equal(row.onRewind,null)
    assert.equal(row.onReplay,null)
    assert.ok(row.inaccessible)
    assert.ok(metric.rasterVsSensorM.max<.05,JSON.stringify(metric))
    return metric
  }
  assert.equal(row.gpu.frame,row.frame)
  assert.equal(row.gpu.tick,row.tick)
  assert.equal(row.gpu.packages.length,1)
  assert.equal(row.gpu.packages[0].id,"ocean")
  assert.equal(row.onRewind,row.tick/2)
  assert.equal(row.onReplay,row.tick)
  assert.ok(row.passes.includes("plugin.ocean.surfaceDraw"))
  const d=row.resolved
  metric.rasterVsDisplacementM=stats(row.depth.map(s=>s.height-d[s.ix].height))
  metric.heightM=stats(d.map((p,i)=>p.height-cpu[i].height))
  metric.verticalMps=stats(d.map((p,i)=>p.velocityY-cpu[i].velocity[1]))
  metric.normalDegrees=stats(d.map((p,i)=>{
    const a=p.normal,b=cpu[i].normal
    const dot=a.reduce((v,x,j)=>v+x*b[j],0)/(Math.hypot(...a)*Math.hypot(...b))
    return Math.acos(Math.max(-1,Math.min(1,dot)))*180/Math.PI
  }))
  assert.ok(metric.rasterVsDisplacementM.rms<.025,JSON.stringify(metric))
  assert.ok(metric.heightM.rms<.065&&metric.verticalMps.rms<.25&&metric.normalDegrees.rms<10,JSON.stringify(metric))
  return metric
}
const browser=await openGPU()
const server=await serve(root,{fixture:true})
const report={browser:browser.version(),profiles:{}}
try {
  for(const compact of [false,true]){
    const profile=compact?"compact":"standard"
    const rows=report.profiles[profile]={}
    const width=compact?640:960,height=compact?360:540
    for(const [label,test] of Object.entries(scenarios)){
      const page=await browser.newPage({viewport:{width,height}})
      const errors=[]
      page.on("pageerror",e=>errors.push(String(e)))
      page.on("console",m=>{if(m.type()==="error")errors.push(m.text())})
      const client=label+"/app-"+test.export.build
      try{
        await page.goto(server.url)
        const fixture=await initFixture(page,{client,content:client,width,height,compact})
        const row=await page.evaluate(probe,{points,active:label==="ocean",tick:test.tick})
        row.adapter=fixture.adapter
        row.image=profile+"-"+label+".png"
        row.sha256=hash(await page.screenshot({path:join(out,row.image)}))
        rows[label]=row
        await dump("graphics.json",report)
        assert.deepEqual(errors,[])
        row.metrics=check(label,row)
        console.log(profile,label,row.estimated,row.metrics)
      }finally{await page.close()}
    }
    assert.equal(rows.baseline.estimated,rows.removed.estimated)
    assert.equal(rows.baseline.sha256,rows.removed.sha256)
    assert.notEqual(rows.ocean.sha256,rows.removed.sha256)
    assert.deepEqual(rows.baseline.depth,rows.removed.depth)
    await dump("graphics.json",report)
  }
}finally{
  await browser.close()
  await server.close()
}
