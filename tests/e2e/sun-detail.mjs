// The sun's detail cascade against the near cascade at close range. A
// camera 1.16 m over the floor looks down at the shadow of a thin wall
// (sun-detail.venom). Each edge is read along a line of floor points 1 mm
// apart with the detail cascade on and off: the 10 to 90 percent width of
// a hard edge, of the narrow edge at the wall's foot, and of the wide
// penumbra under its top edge, which must keep its width. The report's
// texel sizes against the size of a pixel on the floor give the texel on
// screen. Readings are linear HDR from the diagnostic view, so indirect
// light does not enter them.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const round=v=>typeof v==='number'?+v.toFixed(5):v
const tidy=o=>JSON.parse(JSON.stringify(o,(k,v)=>round(v)))
const median=v=>{const s=v.filter(x=>x!=null).sort((a,b)=>a-b);return s.length?s[s.length>>1]:null}
const aspect=960/540,fov=30,floor=.04,height=1.2
// Metres of an edge between 10% and 90% of its light along a line.
const edge=(line,step)=>{const lo=Math.min(...line),hi=Math.max(...line);return step*line.filter(v=>v>lo+.1*(hi-lo)&&v<lo+.9*(hi-lo)).length}
const step=.001
const line=(from,to,at)=>{const n=Math.round(Math.hypot(to[0]-from[0],to[1]-from[1])/step);return Array.from({length:n+1},(_,i)=>[from[0]+(to[0]-from[0])*i/n,at,from[1]+(to[1]-from[1])*i/n])}
// The top edge lands at x = -0.025 - 0.5 / tan 50°, the side edge at
// z = -0.6. The side edge is read 5.5 cm from the wall's face, where the
// wall's edge stands 6.6 cm over the floor.
const views={
  top:{centre:[-.445,0],points:line([-.52,0],[-.37,0],floor)},
  foot:{centre:[-.08,-.6],points:line([-.08,-.66],[-.08,-.54],floor)},
}

async function measure(page,centre,points,variants){
  return page.evaluate(async({centre,points,variants,aspect,fov,height,floor})=>{
    const view={eye:[centre[0],height,centre[1]+.011],target:[centre[0],floor,centre[1]],fov}
    const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
    const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
    const unit=a=>a.map(v=>v/Math.hypot(...a))
    const dir=unit(sub(view.target,view.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
    const t=Math.tan(view.fov*Math.PI/360)
    const out={light:{},reports:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...view,jitter:false,effects:false,debug:1,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,8)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const px=await r.linearPixels(0,0,w,h)
      out.light[name]=points.map(p=>{
        const v=sub(p,view.eye),z=dot(v,dir)
        const u=.5+dot(v,right)/(2*z*t*aspect),q=.5-dot(v,up)/(2*z*t)
        const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5))),y=Math.min(h-1,Math.max(0,Math.round(q*h-.5)))
        const i=3*(y*w+x);return (px[i]+px[i+1]+px[i+2])/3
      })
      out.reports[name]=report
    }
    // Metres of floor a pixel covers at the centre of the view.
    out.pixel=2*(height-floor)*t/out.reports[Object.keys(variants)[0]].internal[3]
    return out
  },{centre,points,variants,aspect,fov,height,floor})
}
async function timing(page,variants,blocks=7,frames=64){
  const runs=await page.evaluate(async({variants,blocks,frames,height,floor,fov})=>{
    const camera={eye:[-.3,height,.6],target:[-.3,floor,0],fov:fov*2}
    const out={},detail={}
    for(let block=0;block<blocks;block++)for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,40)
      r.timings()
      const ms=[]
      for(let i=0;i<frames;i++){
        await draw(c,1)
        const t=r.timings()
        for(let k=0;k+12<=t.length;k+=12)if(t[k+6]>0)ms.push(t[k+6])
      }
      ms.sort((a,b)=>a-b)
      ;(out[name]??=[]).push(ms.length?ms[ms.length>>1]:null)
      const d=JSON.parse(r.report()).shading.sunShadows.detail?.timing?.ms
      if(d!=null)(detail[name]??=[]).push(d)
    }
    return {out,detail}
  },{variants,blocks,frames,height,floor,fov})
  const [first]=Object.keys(variants)
  return Object.fromEntries(Object.entries(runs.out).map(([name,v])=>[name,{forwardMs:median(v),blocks:v,
    deltaMs:median(v.map((x,i)=>x-runs.out[first][i])),detailPassMs:median(runs.detail[name]??[])}]))
}

const results={}
const coarse={sunDetail:false}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})
    const row=results[profile]={}
    // Soft shadows where the profile has them, and a hard comparison.
    const variants={detail:{},near:{shading:coarse}}
    if(!compact)Object.assign(variants,{hardDetail:{shading:{softShadows:false}},hardNear:{shading:{softShadows:false,...coarse}}})
    for(const [name,{centre,points}] of Object.entries(views)){
      const m=await measure(page,centre,points,variants)
      const widths=Object.fromEntries(Object.entries(m.light).map(([k,v])=>[k,edge(v,step)]))
      const ends=Object.fromEntries(Object.entries(m.light).map(([k,v])=>[k,[v.slice(0,15).reduce((a,b)=>a+b)/15,v.slice(-15).reduce((a,b)=>a+b)/15]]))
      row[name]={pixelM:m.pixel,widthsM:widths,widthsPx:Object.fromEntries(Object.entries(widths).map(([k,v])=>[k,v/m.pixel])),ends}
      const shadows=m.reports.detail.shading.sunShadows
      row.cascades={nearTexelM:shadows.texelM[0],detailTexelM:shadows.detail.texelM,drawn:shadows.detail.drawn,
        cached:shadows.detail.cached,detailBytes:shadows.detail.bytes,off:m.reports.near.shading.sunShadows.detail}
      row.switch=m.reports.detail.shading.sunDetail
      if(name==='foot')row.lines=m.light
    }
    // The texel on screen: pixels across one shadow map texel on the floor.
    row.texelPx={near:row.cascades.nearTexelM/row.foot.pixelM,detail:row.cascades.detailTexelM/row.foot.pixelM}
    row.timing=await timing(page,{detail:{},near:{shading:coarse}})
    console.log(profile,'sun detail',tidy({...row,lines:undefined}))
    check.equal(row.switch.enabled,true)
    check.equal(row.cascades.drawn||row.cascades.cached,true)
    check.equal(row.cascades.cached,true)
    check.equal(row.cascades.off.enabled,false)
    check.equal(row.cascades.detailTexelM,8/(compact?1024:2048))
    check(row.texelPx.detail<.5*row.texelPx.near,'The detail texel must be under half the near one on screen')
    // Hard edges narrow with the texel. The edge at the wall's foot narrows
    // with the soft filter's smallest disk, which is a texel and a bit.
    const [soft,hard]=compact?['detail','detail']:['detail','hardDetail']
    const hardNear=compact?'near':'hardNear'
    check(row.top.widthsM[hard]<.65*row.top.widthsM[hardNear],`A hard edge must narrow: ${row.top.widthsM[hard]} against ${row.top.widthsM[hardNear]}`)
    check(row.foot.widthsM[soft]<.65*row.foot.widthsM.near,`The edge at the foot must narrow: ${row.foot.widthsM[soft]} against ${row.foot.widthsM.near}`)
    // A wide penumbra keeps its width in metres.
    if(!compact)check(Math.abs(row.top.widthsM.detail/row.top.widthsM.near-1)<.2,`The wide penumbra must keep its width: ${row.top.widthsM.detail} against ${row.top.widthsM.near}`)
    // Light and shadow away from the edges are the same either way.
    for(const name of ['top','foot']){
      const e=row[name].ends
      for(const k of Object.keys(e))for(const side of [0,1]){
        const ref=Math.max(e.near[1],e.near[0])
        check(Math.abs(e[k][side]-e.near[side])<.02*ref,`${name} ${k} ${side}: ${e[k][side]} against ${e.near[side]}`)
      }
    }
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
await writeFile(join(folder,'sun-detail.json'),JSON.stringify({build:game.build,results},null,2))
console.log('Sun detail test passed',game.build)
