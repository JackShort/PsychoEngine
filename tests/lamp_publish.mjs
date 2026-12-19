// Play the documented producers on a real WebGPU device. Check HDR and
// indirect energy from the scene itself, then seek the offline timeline.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import path from 'node:path'
import {fixture} from './harness.mjs'

const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export,client='app-'+receipt.build
const source=await readFile(path.join(root,client,'player_bg.wasm'))
const proof={build:receipt.build,player:createHash('sha256').update(source).digest('hex'),profiles:{}}
for(const name of ['standard','compact','film']){
 const compact=name==='compact'
 const width=compact?384:576,height=compact?216:324
 const rows=proof.profiles[name]={}
 const out=path.join(folder,name)
 await mkdir(out,{recursive:true})
 await fixture(async(page,errors)=>{
  await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    window.inspectPublished=async(tick,alpha,extra,film)=>{
      if(film||tick<g.tick())g.seek(tick)
      else if(tick>g.tick())g.advance(tick-g.tick())
      const digest=g.digest()
      const opts={eye:[0,1.5,4],target:[0,1.5,-1],fov:48,jitter:false,alpha,scale:1,
                  clearGi:true,effects:false,cut:true,seconds:1,...extra}
      await draw(opts,8)
      const report=JSON.parse(r.report())
      const [width,height]=report.internal
      let values,stride
      if(film){
        r.filmSample(1,true,false)
        const bytes=await r.filmPixels(Math.floor(height/2)-3,6)
        values=new Float32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4)
        stride=4
      } else {
        values=await r.linearPixels(Math.floor(width/2)-12,Math.floor(height/2)-12,24,24)
        stride=values.length/(24*24)
      }
      const rgb=[0,0,0],gi=[0,0,0]
      if(![3,4].includes(stride)||!values.every(Number.isFinite))throw Error('Invalid HDR data')
      for(let i=0;i<values.length;i+=stride)
        for(let j=0;j<3;j++)rgb[j]+=values[i+j]*stride/values.length
      const field=await r.probeField()
      if(!field.every(Number.isFinite))throw Error('Non-finite probe field')
      for(let i=0;i<field.length;i+=36)if(field[i+19])
        for(let j=0;j<3;j++)gi[j]+=field[i+j]
      if(g.digest()!==digest||g.tick()!==tick)throw Error('Drawing mutated gameplay')
      return {tick,alpha,digest,rgb,gi,lights:report.localLights,published:report.pluginLights}
    }
  })
  const read=async(tag,tick,alpha=1,extra={},film=false)=>{
    const sample=rows[tag]=await page.evaluate(a=>inspectPublished(...a),[tick,alpha,extra,film])
    const q=sample.published
    console.log(name,tag,q.published,q.admitted,q.tiled,'linear',sample.rgb,'probe sums',sample.gi)
    await writeFile(path.join(folder,'published.json'),JSON.stringify(proof,null,2)+'\n')
    if(['warm','cleared','blue'].includes(tag))await page.screenshot({path:path.join(out,tag+'.png')})
    if(!extra.lights)check.equal(sample.lights[0].id,'constant')
    return sample
  }
  if(name!=='film'){
  const empty=await read('initial',0)
  const start=await read('start',1,0)
  const mid=await read('mid',1,.5)
  const warm=await read('warm',1)
  const held=await read('held',2,.1)
  const override=await read('override',2,1,{lights:[]})
  const clear=await read('cleared',3)
  const full=await read('full',4)
  const blue=await read('blue',5)
  const seek=await read('seek',1,.5)
  check.equal(empty.published.published,0)
  for(const [s,x,power] of [[start,-.75,600],[mid,0,1200],[warm,.75,1800],[held,.75,1800]]){
    check.equal(s.published.tiled,1)
    const light=s.lights[1]
    check.equal(light.plugin,'amber')
    check.equal(light.publishedTick,1)
    check.equal(light.lightId,104)
    check.equal(light.lumens,power)
    check.equal(light.position[0],x)
  }
  check.equal(override.lights.length,0)
  check.equal(override.published.rows[0].status,'override')
  check.equal(clear.published.published,0)
  check.equal(clear.lights.length,1)
  check.equal(full.published.published,18)
  check.equal(full.published.admitted,16)
  check.equal(full.lights.length,17)
  check.equal(full.lights[1].plugin,'violet')
  check.equal(full.lights[1].lightId,9)
  check.deepEqual(full.lights.slice(2).map(x=>x.lightId),Array.from({length:15},(_,i)=>i+1))
  // One light cluster cell holds every admitted row in both profiles,
  // where the earlier eight-light tile refused half of them.
  check.equal(full.published.tiled,16)
  check.equal(full.published.rows.filter(r=>r.status==='capacity').length,2)
  check(!full.published.rows.some(r=>r.status==='tileLimit'))
  check.deepEqual(seek.lights,mid.lights)
  check.equal(seek.digest,mid.digest)
  check(warm.rgb[0]>warm.rgb[2]*2&&warm.rgb[0]>clear.rgb[0]+.1)
  check(blue.rgb[2]>blue.rgb[0]*2&&blue.rgb[2]>clear.rgb[2]+.1)
  check(warm.gi[0]>clear.gi[0]&&blue.gi[2]>clear.gi[2])
  check.deepEqual(errors,[])
  return
  }
  await page.evaluate(()=>{
    r.filmStart(2048)
    for(let i=0;i<=6;i++){if(i)g.advance(1);r.filmKey(g)}
  })
  const offline={filmLights:[{mode:'add',id:'rim',position:[-3,1,-4],linearRgb:[1,1,1],lumens:16,radius:1,scattering:0}]}
  const red=await read('filmWarm',1,.5,offline,true)
  const cool=await read('filmCool',5,1,offline,true)
  const again=await read('filmReturn',1,.5,offline,true)
  check.equal(red.lights[1].filmLight,'rim')
  check.equal(red.lights[2].plugin,'amber')
  check.equal(red.lights[2].lumens,1200)
  check.equal(red.digest,again.digest)
  check.equal(red.digest,proof.profiles.standard.mid.digest)
  check.equal(cool.digest,proof.profiles.standard.blue.digest)
  check.deepEqual(red.lights,again.lights)
  check(red.rgb.every((v,i)=>Math.abs(v-again.rgb[i])<.00001))
  check(red.gi[0]>cool.gi[0] && cool.gi[2]>red.gi[2])
  check(red.rgb[0]>red.rgb[2]*2&&cool.rgb[2]>cool.rgb[0]*2)
  check.deepEqual(errors,[])
 },{root,client,content:client,width,height,compact})
}
check.deepEqual(Object.values(proof.profiles.standard).map(r=>r.digest),Object.values(proof.profiles.compact).map(r=>r.digest))
console.log('PASS',receipt.build,proof.player)
