// Observe the emitted lamps, indirect light and independent material masks.
// The exported project deliberately contains no authored light sources.
import assert from 'node:assert/strict'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createRequire} from 'node:module'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?resolve(process.env.NODE_LIB,'pngjs'):'pngjs')
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2])
const record=JSON.parse(await readFile(resolve(folder,'route.json')))
const client='app-'+record.build,root=resolve(folder,record.build)
const digest=x=>createHash('sha256').update(x).digest('hex')
const camera={eye:[2.6,5.8,5.6],target:[1,2.03,-.5],fov:65}
const wide={eye:[-3,7.8,7.9],target:[5,3,-.2],fov:63}
const sheltered={eye:[14.7,3.6,1.25],target:[1,3.4,-.5],fov:61}
const moon=[.33,-.74,-.52]
const close=(a,b,t=.0001)=>assert(Math.abs(a-b)<=t,JSON.stringify({a,b,t}))
const sum=a=>a.reduce((x,y)=>x+y,0)
// Sample a deck interior in display space after the surface effect pass.
// HDR readback reflects the earlier scene pass on this player.
function deck(png) {
  const {width:w,height:h,data}=PNG.sync.read(png)
  const rgb=[0,0,0]
  let pixels=0,clipped=0
  for(let y=h/2;y<3*h/4;y++)for(let x=w/4;x<3*w/4;x++){
    const offset=4*(y*w+x)
    pixels++
    for(let j=0;j<3;j++)rgb[j]+=data[offset+j]
    if(Math.min(data[offset],data[offset+1],data[offset+2])>=254)clipped++
  }
  return {rgb:rgb.map(x=>x/pixels),pixels,clipped:clipped/pixels}
}
async function measure({cam,tick,alpha,film,profile,override,sky}) {
  if(film||tick<g.tick())g.seek(tick)
  else if(tick>g.tick())g.advance(tick-g.tick())
  if(g.tick()!==tick)throw Error(g.status())
  const digest=g.digest()
  const options={...cam,alpha,jitter:false,scale:1,seconds:1,sun:sky,cut:true,clearGi:true}
  if(override)options.lights=[]
  await draw(options,8)
  const report=JSON.parse(r.report())
  const [width,height]=report.internal
  let colors
  if(film){
    r.filmSample(1,true,false)
    const bytes=await r.filmPixels(Math.floor(height/2)-3,6)
    colors=new Float32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4)
  }else{
    const data=await r.linearPixels(Math.floor(width/2)-16,Math.floor(height/2)-16,32,32)
    colors=new Float32Array(data)
  }
  const stride=film?4:colors.length/1024
  if(!colors.every(Number.isFinite)||![3,4].includes(stride))throw Error('Bad color data')
  const rgb=[0,0,0],gi=[0,0,0]
  for(let i=0;i<colors.length;i+=stride)for(let j=0;j<3;j++)rgb[j]+=colors[i+j]*stride/colors.length
  const field=await r.probeField()
  if(!field.every(Number.isFinite))throw Error('Nonfinite probe')
  for(let i=0;i<field.length;i+=36)if(field[i+19])for(let j=0;j<3;j++)gi[j]+=field[i+j]
  const row={profile,tick,alpha,override,frame:report.frame,camera:cam,digest,rgb,gi,
             sources:report.localLights,lights:report.pluginLights,device:report.device}
  if(!film&&tick<=17){
    const read=(name,x,y,w,h=1)=>r.extensionData('atmosphere',name,x,y,w,h)
    row.stats=Array.from(new Uint32Array((await read('stormStats',0,0,128)).buffer))
    const b=new Float32Array((await read('stormReceivers',0,0,512)).buffer)
    row.sites=[0,1,2].map(i=>Array.from(b.slice(i*16,i*16+16)))
    const w=profile==='compact'?192:384,h=profile==='compact'?108:216
    const raw=await read('stormMask',0,Math.floor(h/2)-4,w,8)
    const mask=new Float16Array(raw.buffer,raw.byteOffset,raw.byteLength/2)
    row.max=[0,0,0,0]
    for(let i=0;i<mask.length;i++)row.max[i%4]=Math.max(row.max[i%4],mask[i])
  }
  if(g.digest()!==digest)throw Error('Render mutated the simulation')
  return row
}
async function inspect(profile) {
  const film=profile==='film',compact=profile==='compact'
  const width=compact?640:896,height=width*9/16
  const dst=resolve(folder,profile)
  await mkdir(dst,{recursive:true})
  const results={archive:record.archive,sdk:record.sdk,build:record.build,width,height,frames:{}}
  const rows=results.frames
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
    results.browser=page.context().browser().version()
    if(film)await page.evaluate(()=>{
      r.filmStart(2048)
      for(let i=0;i<=11;i++){
        if(i)g.advance(1)
        r.filmKey(g)
      }
    })
    async function sample(key,tick,extra={}){
      const x=rows[key]=await page.evaluate(measure,{cam:camera,tick,alpha:1,film,profile,override:false,sky:moon,...extra})
      const png=await page.screenshot()
      x.image=digest(png)
      if(!film)x.deck=deck(png)
      if(!film&&['dry','squall','roof','without','peak','quay','retained','pooled','snow','clear'].includes(key))
        await writeFile(resolve(dst,key+'.png'),png)
      await writeFile(resolve(dst,'discharge.json'),JSON.stringify(results,null,2)+'\n')
      assert.equal(x.digest,record.checkpoints[tick-1].digest)
      console.log(profile,key,tick,x.lights.published,x.lights.tiled,'RGB',sum(x.rgb).toFixed(5),'GI',sum(x.gi).toFixed(4))
      return x
    }
    if(!film){
      await sample('dry',2)
      await sample('squall',4)
      await sample('roof',4,{cam:sheltered})
    }
    await sample('rising',6)
    await sample('mid',7,{alpha:.5})
    await sample('without',7,{override:true})
    await sample('peak',7)
    if(!film)await sample('quay',7,{cam:wide})
    await sample('falling',9)
    await sample('clear',11)
    if(!film){
      for(const [k,t] of [['retained',12],['pooled',13],['snow',14],['dried',15],['melt',16],['bare',17]])
        await sample(k,t)
      for(const [k,t] of [['reduced',19],['disabled',20],['restarted',21],['off',22],['back',23],['reset',24],['zero',25]])
        await sample(k,t)
    }
    await sample('seek',7,{alpha:.5})
    assert.deepEqual(errors,[])
    assert.deepEqual(rows.mid.sources,rows.seek.sources)
    assert.equal(rows.mid.digest,rows.seek.digest)
    for(let i=0;i<3;i++)close(rows.mid.rgb[i],rows.seek.rgb[i],.0001)
    assert.equal(rows.without.lights.rows[0].status,'override')
    assert.equal(rows.without.sources.length,0)
    assert.equal(rows.peak.lights.tiled,1)
    for(const [tag,lumens] of [['rising',300],['mid',450],['peak',600],['falling',300]]){
      const src=rows[tag].sources[0]
      assert.equal(src.plugin,'atmosphere')
      assert.equal(src.lightId,73)
      assert.equal(src.lumens,lumens)
      assert.equal(src.radius,23)
      assert.equal(src.publishedTick,rows[tag].tick)
    }
    assert(sum(rows.peak.rgb)>sum(rows.without.rgb))
    assert(sum(rows.peak.gi)>sum(rows.without.gi))
    for(const name of film?['clear']:['clear','disabled','off','reset','zero']){
      const row=rows[name]
      assert.equal(row.lights.published,0)
      assert.equal(row.sources.length,0)
    }
    if(!film){
      for(const name of ['squall','roof','peak']){
        const row=rows[name]
        assert.equal(row.sites[2][7],1)
        assert.deepEqual(row.sites[2].slice(9,12),[0,0,0])
        assert.equal(row.stats[14],0)
      }
      for(let k=0;k<3;k++){
        assert(rows.squall.stats[3+k]>0)
        assert(rows.roof.stats[6+k]>0)
      }
      for(const key of ['retained','pooled','snow','dried','melt','bare']){
        const row=rows[key],source=record.checkpoints[row.tick].state.open
        for(const [i,k] of ['wetness','standing','snowCover'].entries()){
          close(row.sites[0][4+i],source[k])
          close(row.max[i],source[k],.001)
        }
      }
      assert.equal(rows.reduced.sources[0].lumens,150)
      const rgb=key=>rows[key].deck.rgb
      assert(rgb('retained')[0]<rgb('dry')[0]-5)
      assert(rgb('pooled')[2]>rgb('retained')[2]+2)
      assert(rgb('snow')[2]>rgb('pooled')[2]+50)
      assert(rows.peak.deck.clipped<.05)
      assert(sum(rgb('peak'))>sum(rgb('without'))+5)
      assert.equal(rows.restarted.lights.published,1)
      assert.equal(rows.back.lights.published,1)
    }
    results.errors=errors
    results.passed=true
    await writeFile(resolve(dst,'discharge.json'),JSON.stringify(results,null,2)+'\n')
  },{root,client,content:client,width,height,compact})
}
const profiles=process.argv.slice(3)
for(const p of profiles.length?profiles:['standard','compact','film']){
  assert(['standard','compact','film'].includes(p))
  await inspect(p)
}
