// Read the rendered linear colour, resolved HDR, shadow atlas and GI probes,
// then capture the actual presentation on two device profiles.
import {strict as check} from "node:assert"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import path from "node:path"
import {fixture} from "./harness.mjs"

const [base,output,mode]=process.argv.slice(2)
const root=path.dirname(base),client=path.basename(base)
const frames=[["day",2],["released",6],["sunset",12],["twilight",22],
              ["moon",32],["fog",42],["clear",52]]
for(const compact of [false,true]){
  const profile=compact?"compact":"standard",folder=path.join(output,mode,profile)
  await mkdir(folder,{recursive:true})
  const width=compact?640:960,height=compact?360:540
  await fixture(async page=>{
    await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(99,0)
      window.poses={eye:[0,2.7,8],target:[0,2.4,-5],fov:54,jitter:false,alpha:1,effects:false}
      window.luma=(p,i=0)=>p[i]*.2126+p[i+1]*.7152+p[i+2]*.0722
      window.stats=(pixels,step=3,start=0)=>{
        const rgb=[0,0,0]
        let count=0,lit=0,dark=0,sq=0,peak=0
        for(let i=start;i<pixels.length-2;i+=step){
          let q=luma(pixels,i)
          if(!Number.isFinite(q))throw Error("non-finite pixel")
          peak=Math.max(peak,q)
          for(let c=0;c<3;c++)rgb[c]+=pixels[i+c]
          if(q>.75)lit++
          if(q<.1)dark++
          sq+=q*q
          count++
        }
        const mean=rgb.map(v=>v/count),y=luma(mean)
        return {rgb:mean,y,rms:Math.sqrt(Math.max(0,sq/count-y*y)),count,peak,lit,dark}
      }
      window.measure=async(tick,extra={})=>{
        if(tick>g.tick())g.advance(tick-g.tick())
        if(tick===2)window.dayState=g.save()
        const cam={...poses,seconds:g.tick()/60,...extra}
        await draw(cam)
        const first=JSON.parse(r.report())
        await draw({...cam,cut:false,clearGi:false},4)
        const report=JSON.parse(r.report())
        const [w,h]=report.internal
        const section=async(x,y,u,v,raw=false)=>{
          const args=[x*w|0,y*h|0,Math.max(1,u*w|0),Math.max(1,v*h|0)]
          return stats(await(raw?r.linearPixels(...args):r.resolvedPixels(...args)))
        }
        return {tick:g.tick(),digest:g.digest(),reset:first.reset,first:first.atmosphere.optics,
          sky:report.sky,optics:report.atmosphere.optics,lighting:report.atmosphere.lighting,
          probes:stats(await r.probeField(),36,0),matrix:report.matrix,
          high:await section(.42,.04,.31,.12),horizon:await section(.54,.35,.29,.12),
          clearSky:await section(.44,.06,.11,.13,true),water:await section(.46,.552,.09,.13),
          mirror:await section(.64,.69,.065,.09),floor:await section(.43,.89,.14,.10)}
      }
    })
    const samples={}
    for(const [name,tick] of frames){
      const row=samples[name]=await page.evaluate(t=>measure(t),tick)
      await page.screenshot({path:path.join(folder,name+".png")})
      console.log(profile,mode,name,[row.high.y,row.water.y,row.floor.y,row.probes.y].map(v=>v.toPrecision(3)))
    }
    samples.rewind=await page.evaluate(async()=>{g.restore(dayState);return measure(2)})
    const diagnostics=await page.evaluate(async()=>{
      const result={}
      const [w,h]=JSON.parse(r.report()).internal
      const frame=async debug=>{
        await draw({...poses,seconds:g.tick()/60,debug})
        return r.linearPixels(0,0,w,h)
      }
      for(const name of ["day","moon"]){
        if(name==="moon")g.advance(30)
        await draw({...poses,seconds:g.tick()/60,clearGi:true},4)
        const shade=await frame(6),position=await frame(11)
        const onGeometry=[]
        let mask=0,edge=0
        for(let i=0;i<shade.length;i+=3)if(position[i]>0){
          onGeometry.push(shade[i],shade[i+1],shade[i+2])
          if(shade[i]>.5)mask++
          if(shade[i]>.02&&shade[i]<.98)edge++
        }
        if(name==="day")window.dayShading=shade
        let changed=0
        for(let i=0;i<shade.length;i+=3)if(Math.abs(dayShading[i]-shade[i])>.45)changed++
        result[name]={shadow:stats(onGeometry),mask,edge,changed,
          gi:stats(await frame(2)),specular:stats(await frame(3)),local:stats(await frame(17))}
      }
      return result
    })
    const shafts=await page.evaluate(async()=>{
      // Compare additive HDR before/after composition for a clear path and a
      // foreground occluder on opposite sides of the same light direction.
      const [w,h]=JSON.parse(r.report()).internal
      const measure=async fog=>{
        await draw({...poses,seconds:g.tick()/60,sun:[-.5,.15,-1],cut:true,clearGi:true,fog})
        const gain=async x=>{
          const region=[w*x|0,h*.28|0,w*.025|0,h*.018|0]
          const before=stats(await r.linearPixels(...region))
          const after=stats(await r.resolvedPixels(...region))
          return after.y-before.y
        }
        return {occluded:await gain(.04),clear:await gain(.44)}
      }
      const dry=await measure(0),hazy=await measure(1.3)
      return {dry,hazy,blocked:hazy.occluded-dry.occluded,visible:hazy.clear-dry.clear}
    })
    const crossing=[]
    for(let i=0;i<=20;i++){
      const step=await page.evaluate(async i=>{
        if(!i)g.advance(10)
        const z=-4-i*1.05
        const camera={...poses,seconds:g.tick()/60+i/60,eye:[0,.92,z],
                      target:[0,.72,z-14],cut:i===0}
        await draw(camera)
        const report=JSON.parse(r.report())
        const graph=JSON.parse(r.frame_graph())
        const [w,h]=report.internal
        const region=[w*.42|0,h*.44|0,w*.15|0,h*.12|0]
        const sky=stats(await r.linearPixels(...region))
        const resolved=stats(await r.resolvedPixels(...region))
        return {z,frame:report.frame,reset:report.reset,sky:sky.y,hdr:resolved.y,
                contrast:resolved.rms,transmission:report.atmosphere.optics.focusTransmittance,
                cost:graph.atmosphere.timing,grid:graph.atmosphere.medium,
                historyBytes:graph.atmosphere.history.sharedBytes}
      },i)
      crossing.push(step)
      if([0,10,20].includes(i)){
        await page.screenshot({path:path.join(folder,"crossing-"+i+".png")})
      }
    }
    check(crossing.every(c=>c.grid.active&&c.historyBytes>0&&c.transmission>0))
    check(crossing.slice(1).every(c=>c.reset===0))
    check(Math.abs(crossing[10].hdr-crossing[20].hdr)>.01)
    const horizons=[]
    for(const altitude of [4,13]){
      const result=await page.evaluate(async h=>{
        // Open sea beyond the authored objects. Read rows at the geometric
        // horizon and the independent opaque geometry clip plane.
        const camera={...poses,seconds:g.tick()/60,eye:[54,h,50],target:[54,h,64],
                      cut:true,clearGi:true,fog:1.25}
        await draw(camera,4)
        const report=JSON.parse(r.report())
        const [w,height]=report.internal
        const focal=report.jitter[0]
        const axis=height/2
        const clip=axis+focal*h/490
        const radius=6371000
        const tangent=axis+focal*Math.sqrt(h*(2*radius+h))/radius
        const top=(axis|0)-4,count=(clip|0)+14-top
        const width=w>>1
        const hdr=await r.resolvedPixels(w>>2,top,width,count)
        const raw=await r.linearPixels(w>>2,top,width,count)
        const strip=[]
        for(let i=0;i<count;i++){
          const start=width*3*i,end=start+width*3
          const a=stats(raw.subarray(start,end)),b=stats(hdr.subarray(start,end))
          strip.push({row:top+i,sky:a.y,value:b.y,delta:b.y-a.y,rgb:b.rgb,sigma:b.rms})
        }
        const region=strip.filter(v=>Math.abs(v.row-clip)<3)
        const gradient=Math.max(...region.slice(1).map((v,i)=>Math.abs(v.delta-region[i].delta)))
        // A shift shorter than one output pixel must advect a resolved
        // signal rather than replace it with unrelated glints. Hold time,
        // cut both views and compare with linear resampling of the first.
        const offset=.375
        const shift={...camera,target:[54,h+14*offset/focal,64]}
        await draw(shift,4)
        const moved=await r.resolvedPixels(w>>2,top,width,count)
        let diff=0,n=0
        for(let y=Math.ceil(clip)+3-top;y<count;y++){
          for(let x=0;x<width;x++){
            const p=3*(width*y+x)
            const expected=(1-offset)*luma(hdr,p)+offset*luma(hdr,p-3*width)
            diff+=(luma(moved,p)-expected)**2
            n++
          }
        }
        // A nearby strip checks that resolved waves keep visible contrast.
        const foreground=await r.resolvedPixels(w>>2,height*.77|0,width,6)
        let signal=0
        for(let y=0;y<6;y++){
          signal+=stats(foreground.subarray(3*width*y,3*width*(y+1))).rms
        }
        return {h,clip,tangent,gradient,strip,shift:{offset,n,rms:Math.sqrt(diff/n)},foreground:signal/6}
      },altitude)
      horizons.push(result)
      await page.screenshot({path:path.join(folder,"sea-"+altitude+".png")})
    }
    const data={mode,profile,width,height,samples,diagnostics,shafts,crossing,horizons}
    console.log("Shaft control",shafts)
    await writeFile(path.join(folder,"report.json"),JSON.stringify(data,null,2))
    const {day,released,sunset,twilight,moon,fog,clear,rewind}=samples
    for(const row of horizons){
      check(row.shift.n>1000&&row.shift.rms<.002,JSON.stringify(row.shift))
      check(row.foreground>.01,"resolved waves lost contrast")
      check(row.gradient<.009,"sharp line at the opaque depth limit")
    }
    check(shafts.visible>.004&&Math.abs(shafts.blocked)<.05*shafts.visible)
    check.equal(day.lighting.active,true)
    check.equal(day.first.probeRefresh,true)
    check.equal(rewind.first.probeRefresh,true)
    check.equal(day.optics.exposure,clear.optics.exposure)
    check(moon.optics.exposure>day.optics.exposure)
    check(moon.optics.exposure===twilight.optics.exposure||moon.optics.exposure>twilight.optics.exposure)
    if(mode==="provider"){
      check.equal(day.optics.provider.tick,1)
      check.equal(day.optics.provider.version,1)
      check.equal(day.optics.provider.owner,"constant")
      check(day.optics.volumeDensities[1]>2.4*released.optics.volumeDensities[1])
      check(day.floor.y<.7*released.floor.y)
      check(day.probes.y<.8*released.probes.y)
    }
    for(const row of Object.values(samples)){
      check.equal(row.optics.source,"integrated")
      check.equal(row.optics.lookup.lastUploadBytes,0)
      check.equal(row.optics.lookup.bytes,compact?12288:27648)
      check.equal(row.optics.lookup.orders,compact?3:4)
      check(row.optics.lookup.multiple.every(v=>v>=0))
      check(row.optics.lookup.zenith[3]>row.optics.lookup.horizon[3])
      check(row.optics.solarTransmission.every(v=>v>=0&&v<=1))
    }
    check.deepEqual(day.optics.shadowDirection,day.optics.solar.slice(0,3))
    check.deepEqual(moon.optics.shadowDirection,moon.optics.lunar.slice(0,3))
    check.equal(twilight.optics.solar[3],0)
    check.equal(moon.optics.primary,"moon")
    check(sunset.optics.direct[0]>2*sunset.optics.direct[2])
    // The low moon is reddened by the same air. A high-moon spectral
    // test lives in world::climate. Here compare to the lower visible sun.
    check(moon.optics.direct[0]>0&&moon.optics.direct[0]<sunset.optics.direct[0])
    check(moon.optics.direct[2]/moon.optics.direct[0]>2*sunset.optics.direct[2]/sunset.optics.direct[0])
    for(const row of Object.values(diagnostics)){
      check(row.shadow.lit>1000&&row.shadow.dark>1000)
      check(row.edge>10)
      check(row.gi.y>0&&row.local.y>0&&row.specular.y>0)
    }
    check(diagnostics.moon.changed>1000)
    for(const key of ["water","mirror","probes","clearSky","floor"]){
      check(released[key].y>moon[key].y*2,key+" daylight and moonlight")
      check(Math.abs(day[key].y-rewind[key].y)<.005,key+" seek trails")
    }
    check(sunset.horizon.y>released.horizon.y)
    if(mode==="removed"){
      const previous=JSON.parse(await readFile(path.join(output,"baseline",profile,"report.json")))
      for(const [name,row] of Object.entries(samples)){
        const base=previous.samples[name]
        check.equal(row.digest,base.digest)
        for(const key of ["water","mirror","probes","clearSky","floor"]){
          check(Math.abs(row[key].y-base[key].y)<.001,key+" after provider removal")
        }
      }
    }
    check(fog.optics.focusTransmittance<clear.optics.focusTransmittance)
    check.equal(day.digest,rewind.digest)
    check.equal(rewind.reset,1)
    check.equal(day.optics.provider?.active??false,mode==="provider")
    check.equal(released.optics.provider?.active??false,false)
    if(mode==="provider")check(day.optics.direct[0]<.5*released.optics.direct[0])
  },{root,client,content:client,width,height,compact})
}
