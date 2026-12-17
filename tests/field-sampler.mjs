// Compare the guest's real shader outputs before tone mapping against
// the public gameplay queries from the matching native run.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const folder=process.argv[2],root=path.join(folder,'web')
const control=JSON.parse(await readFile(path.join(folder,'native.json')))
const client='app-'+control.build
const proof={build:control.build,profiles:{},numberOfReadings:0}
for(const compact of [false,true]){
  const key=compact?'compact':'standard',rows=[]
  proof.profiles[key]=rows
  await fixture(async page=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id)})
    for(const [tick,eye] of [[0,0],[2,0],[2,1],[4,5],[4,3],[6,0],[2,0]]){
      const row=await page.evaluate(async({tick,eye})=>{
        if(tick<g.tick())g.seek(tick)
        if(tick>g.tick())g.advance(tick-g.tick())
        const before=g.digest()
        await draw({eye,target:[0,2,-9],fov:54,jitter:false,scale:1,effects:false,
                    seconds:tick/60,alpha:1,cut:true},4)
        const report=JSON.parse(r.report())
        const snap=await r.diagnosticHistory(g)
        const data=new Float16Array(snap.input.buffer,snap.input.byteOffset,snap.input.byteLength/2)
        if(g.digest()!==before)throw Error('A view changed gameplay')
        const values=Array.from({length:96},(_,i)=>Array.from(data.slice(i*4,i*4+3)))
        return {tick,digest:before,values,lights:report.extensions.lighting,
          receiver:report.extensions.packages.find(x=>x.id==='observer')?.passes[0]?.executed}
      },{tick,eye:control.points[eye]})
      row.eye=eye
      rows.push(row)
    }
  },{root,content:client,client,width:512,height:288,compact})
}
await writeFile(path.join(folder,'render.json'),JSON.stringify(proof,null,2))
for(const [profile,results] of Object.entries(proof.profiles)){
  // The initial camera has no provider. Its ambient energy is the reference
  // before weather attenuation, also available when the eye is dark at T2.
  const base=results[0].values
  assert(base[4][1]>0&&base[5][0]>0)
  const peak={lane:0,direct:0,ambient:0}
  const close=(x,y,group)=>{
    assert(Number.isFinite(x)&&Number.isFinite(y))
    const delta=Math.abs(x-y)
    peak[group]=Math.max(peak[group],delta)
    // Readback is linear half-float. A product with the reference can contain
    // the rounding error of two half-float writes.
    const limit=Math.max(.00008,Math.abs(y)*(group==='lane'?.0011:.0024))
    assert(delta<=limit,profile+' '+group+' '+x+' vs '+y+' (limit '+limit+')')
    proof.numberOfReadings++
  }
  for(const row of results){
    const {tick,eye,values,lights}=row
    const active=tick===2||tick===4
    assert(row.receiver)
    assert.equal(lights.bytes,1200+8272)
    assert.equal(lights.atmosphere.bytes,8272)
    assert.equal(lights.atmosphere.mask,active?control.mask:0)
    assert.equal(lights.atmosphere.active,active)
    if(tick)assert.equal(row.digest,control.rows[tick].digest)
    const query=control.rows[tick||6].field
    for(const [i,{v,direct,ambient}] of query.entries()){
      const offset=8*i
      const actual=values.slice(offset,offset+3).flat()
      const expectation=[v.density,v.extinction,v.wind+10,v.clouds,v.rain,v.snow,v.direct,v.ambient,v.weight]
      expectation.forEach((value,k)=>close(actual[k],value,'lane'))
      // Only compare the native direct query at the same altitude. Else the
      // guest still uses lighting at the camera, not the probe's altitude.
      const predicted=control.points[eye][1]===control.points[i][1]?direct:
        base[5].map(s=>s*v.direct*(1-.21*v.rain-.14*v.snow))
      predicted.forEach((value,k)=>close(values[offset+3][k],value,'direct'))
      close(values[offset+4][0],base[4][1]*ambient,'ambient')
    }
    const ref=values[8*eye+3]
    for(const index of [5,6])values[index].forEach((x,k)=>close(x,ref[k],'direct'))
    for(const x of values[4].slice(1))close(x,values[8*eye+4][0],'ambient')
    const s=query[eye].v
    const eyeWeather=[s.wind+10,s.clouds,s.rain]
    eyeWeather.forEach((x,i)=>close(values[7][i],x,'lane'))
    if(active&&eye===0){
      assert.deepEqual(values[5],[0,0,0])
      assert.equal(values[4][1],0)
      assert(values[11][0]>0&&values[12][0]>0)
    }
  }
  assert.deepEqual(results[1].values,results.at(-1).values)
  results.forEach(({values,...v},i)=>{results[i]=v})
  proof[profile]={peak,restored:true,zeroEye:true}
  console.log(profile,peak)
}
proof.passed=true
await writeFile(path.join(folder,'checked.json'),JSON.stringify(proof,null,2))
