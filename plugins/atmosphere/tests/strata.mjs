// Matched rays through a stationary bank. Read optical depth before display mapping.
import {readFile,writeFile, mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const read=async file=>JSON.parse(await readFile(file))
const compact=Boolean(process.env.COMPACT), profile=compact?'compact':'standard'
const width=compact?640:896,height=width*9/16
const day=[-.87,.43,.05],moon=[.33,-.74,-.52]
async function setup(compact){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  g.reset(world.game.seed,0)
  const w=compact?192:384,h=compact?108:216
  const field=async name=>{
    const d=await r.extensionData('atmosphere',name,0,0,w,h)
    return new Float16Array(d.buffer,d.byteOffset,d.byteLength/2)
  }
  window.measure=async({advance})=>{
    const warm=18,count=48
    const rows=[],times={}
    const drain=()=>{
       const t=r.timings()
       if(t.length%12)throw Error('unknown GPU timing row')
       for(let i=0;i<t.length;i+=12)times[t[i]]=t[i+1]
    }
    const start=g.tick()
    const seen=new Set()
    r.timings()
    for(let i=-warm;i<count+8;i++){
       await new Promise(requestAnimationFrame)
       const phase=Math.max(0,Math.min(i,count-1))/(count-1)
       const cam={eye:[-5,48+24*phase,37-60*phase],target:[-2,51+24*phase,-13-60*phase],
          sun:[-.87,.43,.05],strength:3.76,jitter:false,fov:60,alpha:1,seconds:2/60,scale:1,clearGi:i===-warm,cut:i===-warm}
       const begin=performance.now()
       if(advance)g.advance(1)
       const mid=performance.now()
       if(!r.draw(g,JSON.stringify(cam)))throw Error('presentation')
       const end=performance.now(),frame=r.frame_number(),tick=g.tick()
       // Keep the sampled graphics totals apart from synchronous CPU timing.
       await r.resolvedSamples('[[0.5,0.5]]')
       drain()
       if(i>=0&&i<count){
          if(seen.has(frame))throw Error('frame repeated')
          seen.add(frame)
          rows.push({frame,tick,advance:mid-begin,submit:end-mid,total:end-begin})
       }
    }
    for(const row of rows)row.gpu=times[row.frame]??null
    const last=JSON.parse(r.report())
    const summary={}
    for(const key of ['gpu','advance','submit','total']){
       const v=rows.map(r=>r[key]).filter(Number.isFinite).sort((a,b)=>a-b)
       summary[key]={count:v.length,median:v[Math.floor(v.length/2)]??null,p95:v[Math.floor(.95*v.length)]??null}
    }
    return {start,warm,measured:rows.length,advance,summary,rows,browser:navigator.userAgent,
      device:last.device,extensions:last.extensions,measuredBytes:last.memoryEstimate,wasmBytes:wasm.memory.buffer.byteLength}
  }
  window.slice=async({tick,eye,target,sun,cut,read})=>{
    if(g.tick()<tick)g.advance(tick-g.tick())
    const digest=g.digest()
    const cam={eye,target,sun,fov:60,strength:3.76,jitter:false,alpha:1,seconds:2/60}
    await draw({...cam,cut,clearGi:cut})
    const frame=JSON.parse(r.frame_graph()).frame
    if(g.tick()!==tick||digest!==g.digest())throw Error('simulation changed')
    const bytes=await r.extensionData('atmosphere','stormCache',0,0,80,1)
    const cache=Array.from(new Float32Array(bytes.buffer,bytes.byteOffset,20)).slice(-2)
    if(!read)return {frame,digest,cache}
    const optical=await field('stormMetrics')
    const radiance=await field('stormRadiance')
    let mean=0,sq=0,samples=0,sky=0,occ=0
    // Use equal angular horizontal and vertical offsets on matched,
    // unobstructed ray triples. The radius is profile independent.
    const rows=[]
    for(const d of compact?[2,5,10]:[4,10,20]){
      let x2=0,y2=0,xy=0,l2=0,l4=0,n=0
      for(let y=d;y<h-d;y++)for(let x=d;x<w-d;x++){
        const a=4*(y*w+x),b=a+4*d,c=a+4*w*d
        if(Math.min(optical[a+3],optical[b+3],optical[c+3])<160)continue
        if(Math.min(optical[a],optical[b],optical[c])<.005)continue
        const dx=optical[a]-optical[b],dy=optical[a]-optical[c]
        x2+=dx*dx;y2+=dy*dy;xy+=dx*dy
        const v=radiance[a+1]
        l2+=(v-radiance[b+1])**2;l4+=(v-radiance[c+1])**2
        n++
      }
      rows.push({px:d,n,x2,y2,xy,l2,l4})
    }
    for(let i=0;i<optical.length;i+=4){
      if(optical[i+3]>160){
        mean+=optical[i];sq+=optical[i]**2;samples++
      }
      if(optical[i+3]>43&&optical[i+3]<59000){sky++;if(optical[i+1]<.45)occ++}
    }
    return {frame,cache,digest,mean:mean/Math.max(1,samples),sd:Math.sqrt(Math.max(0,sq/Math.max(1,samples)-(mean/Math.max(1,samples))**2)),samples,far:sky,veiled:occ,rows}
  }
}
for(const input of process.argv.slice(2)){
 const root=resolve(input)
 const data=await read(resolve(root,'route.json')),client='app-'+data.build
 const records=[],edits=[],timing=[]
 await fixture(async page=>{
  await page.evaluate(setup,compact)
  for(const [tick,key] of [[4,'bank'],[12,'spire'],[14,'anvil'],[16,'feather']]){
    const active=data.observations.find(v=>v.tick===tick)
    for(const yaw of [0,1.29,2.59,3.81,5.07])for(const lift of [-.14,0,.14]){
      const y=60+86*lift
      const eye=[-5,y,4.72],target=[-5+52*Math.sin(yaw),y-2,4.72-52*Math.cos(yaw)]
      const r=await page.evaluate(args=>slice(args),{tick,eye,target,sun:day,cut:true,read:true})
      assert.equal(r.digest,active.digest)
      assert(r.samples>128)
      assert.equal(r.cache[0],Number(lift===-.14&&yaw===0))
      records.push({tick,key,yaw,lift,...r})
    }
  }
  // A control from an earlier release may end at tick 20.
  if(data.observations.at(-1).tick>=34){
    const expected=[[1,1],[1,1],[0,0],[1,1],[0,1],[0,1],[1,1],[0,0],[1,1]]
    for(let i=0;i<expected.length;i++){
      const tick=18+2*i
      const eye=[-5,60,4.72],target=[-1,58,-45]
      const r=await page.evaluate(args=>slice(args),{tick,eye,target,sun:day,cut:true,read:true})
      assert.equal(r.digest,data.observations.find(v=>v.tick===tick).digest)
      assert.deepEqual(r.cache,expected[i])
      if(i===5||i===6||i===7){
        const other=edits[8-i]
        assert.equal(r.mean,other.mean)
        assert.equal(r.sd,other.sd)
        assert.deepEqual(r.rows,other.rows)
      }
      edits.push({tick,...r})
      if(i===1&&process.env.PROFILE)timing.push(await page.evaluate(()=>measure({advance:false})))
    }
    assert(edits[4].mean>edits[3].mean)
    if(process.env.PROFILE)timing.push(await page.evaluate(()=>measure({advance:true})))
  }else if(process.env.PROFILE){
    await page.evaluate(()=>g.advance(20-g.tick()))
    timing.push(await page.evaluate(()=>measure({advance:false})))
  }
 },{root:resolve(root,data.build),client,content:client,width,height,compact})
 const stats={}
 for(const key of ['bank','spire','anvil','feather']){
    const rows=records.filter(r=>r.key===key)
    stats[key]=[0,1,2].map(i=>{
      const sum=k=>rows.reduce((a,v)=>a+v.rows[i][k],0)
      const x=sum('x2'),y=sum('y2'),n=sum('n'),d=sum('l2')+sum('l4')
      assert(Number.isFinite(x+y+d)&&n>1000&&y>0)
      return {distance:rows[0].rows[i].px,n,ratio:Math.sqrt(x/y),contrast:Math.sqrt(d/n/2),optical:Math.sqrt((x+y)/n/2)}
    })
    if(edits.length&&key!=='bank')assert(stats[key].every(row=>row.ratio>.68&&row.ratio<1.38))
    console.log(data.build,profile,key,stats[key].map(r=>[r.ratio.toFixed(2),r.contrast.toFixed(4)]))
 }
 const out=resolve(process.env.SCAN_ROOT||'scans',data.build)
 await mkdir(out,{recursive:true})
 await writeFile(resolve(out,profile+'.json'),JSON.stringify({profile,records,stats,edits,timing,build:data.build},null,2))
}
