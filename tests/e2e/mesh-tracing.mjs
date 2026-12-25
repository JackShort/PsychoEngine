// Compare traced static meshes against the box-proxy control, which is the
// same frame drawn with shading:{meshTracing:false}. Readings come from
// resolved linear HDR. Usage: node tests/e2e/mesh-tracing.mjs <authored folder>
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder,...extra]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const round=v=>typeof v==='number'?+v.toFixed(4):Array.isArray(v)?v.map(round):
  v&&typeof v==='object'?Object.fromEntries(Object.entries(v).map(([k,x])=>[k,round(x)])):v
const aspect=960/540

// Where a world point lands in the frame, as fractions from the top left.
function project(camera,point){
  const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>a.map(v=>v/Math.hypot(...a))
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const v=sub(point,camera.eye),z=dot(v,dir),t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*aspect),.5-dot(v,up)/(2*z*t)]
}
// Draws each variant of one camera from cleared probes and returns, per
// named point, the 5 x 5 pixel mean of linear RGB, with the shading report
// and the mean of the GPU pass times over the last `timed` frames.
async function measure(page,camera,variants,points,frames=90,timed=30){
  return page.evaluate(async({camera,variants,points,frames,timed})=>{
    const before=g.digest()
    const out={points:{},report:{},gpu:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,frames-timed)
      r.timings()
      await draw(c,timed)
      const report=JSON.parse(r.report())
      // Rows of twelve: frame, frame total, then ten passes. Pass 3 is the
      // indirect update and pass 4 the forward pass.
      const t=r.timings(),rows=[]
      for(let i=0;i+12<=t.length;i+=12)rows.push(t.slice(i,i+12))
      const mean=k=>{const v=rows.map(row=>row[k]).filter(x=>Number.isFinite(x)&&x>0);return v.length?v.reduce((a,b)=>a+b,0)/v.length:null}
      out.gpu[name]={samples:rows.length,frameMs:mean(1),indirectMs:mean(5),forwardMs:mean(6)}
      const [w,h]=report.internal.slice(2)
      const px=await r.resolvedPixels(0,0,w,h)
      for(const [key,[u,v]] of Object.entries(points)){
        const rgb=[0,0,0]
        for(let dy=-2;dy<=2;dy++)for(let dx=-2;dx<=2;dx++){
          const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(h-1,Math.max(0,Math.round(v*h-.5)+dy))
          for(let k=0;k<3;k++)rgb[k]+=px[3*(y*w+x)+k]/25
        }
        (out.points[key]??={})[name]=rgb
      }
      out.report[name]=report.shading
    }
    if(g.digest()!==before)throw Error('Tracing changed the authoritative game')
    return out
  },{camera,variants,points,frames,timed})
}
const luminance=([r,g,b])=>(r+g+b)/3
const boxes={shading:{meshTracing:false}}

const results={}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const output=join(folder,'mesh-tracing-'+profile)
  await mkdir(output,{recursive:true})
  const row=results[profile]={}
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})

    // Leak: the floor deep inside a hollow pipe, seen through its open end,
    // against open ground in the sun beside it. The box proxy of the pipe
    // is solid, so its control lights the inside from probes outside.
    const sun={sun:[-.4,.8,.3],strength:4}
    const pipeView={eye:[-9.5,2,0],target:[0,.6,0],fov:45,...sun}
    // The sun reaches about 2 m in through the open end, so `entry` lies
    // just past its patch and `middle` 6 m in.
    const inside={entry:[-3.2,.17,0],middle:[0,.17,0],side:[0,2.04,1.85]}
    const outside={open:[-8,.04,5],open2:[-8,.04,-5]}
    const leak=await measure(page,pipeView,{traced:{},boxes},
      Object.fromEntries(Object.entries({...inside,...outside}).map(([k,p])=>[k,project(pipeView,p)])))
    await page.screenshot({path:join(output,'pipe.png')})
    const kept=Object.fromEntries(Object.entries(leak.points).map(([k,v])=>[k,luminance(v.traced)/luminance(v.boxes)]))
    row.leak={kept,traced:leak.points,gpuMs:leak.gpu,settings:leak.report.traced.meshTracing}
    console.log(profile,'leak kept',round(kept),'luminance',round(Object.fromEntries(Object.entries(leak.points).map(([k,v])=>[k,[luminance(v.traced),luminance(v.boxes)]]))))
    console.log(profile,'gpu',round(leak.gpu))
    const report=leak.report.traced.meshTracing,control=leak.report.boxes.meshTracing
    console.log(profile,'scene',report.scene)
    check.equal(control.enabled,false)
    if(compact){
      check.equal(report.enabled,false)
      check.equal(report.scene.available,false)
      check(typeof report.scene.unavailable==='string','Compact must say why it does not trace')
      for(const [k,v] of Object.entries(kept))check(Math.abs(v-1)<.01,'Compact must draw the box proxies either way: '+k)
    }else{
      check.equal(report.enabled,true)
      check.equal(report.scene.available,true)
      check.equal(report.scene.representation,'two-level triangle hierarchy with dynamic TLAS refit')
      // Four grounds, four pipes, two caps, a wall, the floor and the
      // panel: thirteen static parts placing two models, a box and a pipe,
      // whose tree shapes come cooked in the package.
      check.equal(report.scene.instances,13)
      check.equal(report.scene.models,2)
      check.equal(report.scene.cookedTrees,2)
      check(report.scene.triangles>=48*8&&report.scene.bytes>0,'The pipe must be traced as triangles')
      const lum=k=>luminance(leak.points[k].traced)
      // The control's light at `entry` comes from probes in front of the open
      // end, so the ground beside the pipe is the steadier measure.
      check(lum('entry')>.035*lum('open')&&lum('middle')>.015*lum('open')&&kept.entry>1.15&&kept.side>1.25,'A hollow pipe must not go dark inside its solid box proxy')
      check(lum('middle')<lum('entry'),'Light inside the pipe must fade away from its open end')
      check(lum('middle')<.1*lum('open'),'The middle of the pipe must stay far darker than open ground')
      check(kept.open>.85&&kept.open<1.15&&kept.open2>.85&&kept.open2<1.15,'Open ground must keep its light')
    }

    // Leak: the same pipe sealed at both ends, seen from inside. Light can
    // only reach it through the 12 cm walls, so it must stay dark.
    const sealedView={eye:[-4.5,2.6,60],target:[3,.6,60],fov:60,...sun}
    const sealedSpots={middle:[0,.17,60],far:[3,.17,60],side:[1,2.04,61.85]}
    const sealed=await measure(page,sealedView,{traced:{},boxes},
      Object.fromEntries(Object.entries(sealedSpots).map(([k,p])=>[k,project(sealedView,p)])))
    await page.screenshot({path:join(output,'sealed.png')})
    const shut=Object.fromEntries(Object.entries(sealed.points).map(([k,v])=>[k,{traced:luminance(v.traced),boxes:luminance(v.boxes)}]))
    row.sealed={luminance:shut,gpuMs:sealed.gpu}
    console.log(profile,'sealed luminance',round(shut))
    if(!compact){
      // The box control says nothing here: its pipe is solid, so no probe
      // inside it is valid.
      for(const [k,v] of Object.entries(shut)){
        check(v.traced<.015*luminance(leak.points.open.traced),'Light must not leak through the wall of a sealed pipe: '+k)
      }
      check(shut.middle.traced<.5*luminance(leak.points.middle.traced),'Sealing the pipe must darken its middle')
    }

    // Lamps with proxy shadows at night. A lamp on the axis outside one
    // open end of a pipe lights a wall beyond the other end through the
    // hollow, where the ring of proxy boxes blocks light that passes near
    // the pipe's wall. Inside a pipe, a lamp must not light the ground
    // beside it through the wall. Boxes draw first, so the screenshots
    // show the traced shadows.
    const intoView={eye:[-9.5,2,120],target:[0,.6,120],fov:45}
    const intoSpots={middle:[0,.17,120],entry:[-3.2,.17,120],near:[-8.4,.04,122.6]}
    const into=await measure(page,intoView,{boxes,traced:{}},
      Object.fromEntries(Object.entries(intoSpots).map(([k,p])=>[k,project(intoView,p)])))
    await page.screenshot({path:join(output,'lamp-into.png')})
    const outView={eye:[2,4,128],target:[8.4,2,120],fov:50}
    // Light to `corner` and `rim` leaves the hollow next to the wall,
    // through proxy boxes 3 and 7 of the ring; `axis` passes the channel.
    const outSpots={corner:[8.39,3.58,118.7],rim:[8.39,3.23,121.78],axis:[8.39,2.04,120]}
    const out=await measure(page,outView,{boxes,traced:{}},
      Object.fromEntries(Object.entries(outSpots).map(([k,p])=>[k,project(outView,p)])))
    await page.screenshot({path:join(output,'lamp-through.png')})
    const overView={eye:[0,9,172],target:[0,0,160],fov:60}
    const overSpots={beside:[0,.04,163.6],beyond:[8.5,.04,160]}
    const over=await measure(page,overView,{boxes,traced:{}},
      Object.fromEntries(Object.entries(overSpots).map(([k,p])=>[k,project(overView,p)])))
    await page.screenshot({path:join(output,'lamp-inside.png')})
    const lit=points=>Object.fromEntries(Object.entries(points).map(([k,v])=>[k,{traced:luminance(v.traced),boxes:luminance(v.boxes)}]))
    const lamps={into:lit(into.points),through:lit(out.points),inside:lit(over.points)}
    row.lamps={luminance:lamps,gpuMs:{into:into.gpu,through:out.gpu,inside:over.gpu}}
    console.log(profile,'lamp luminance',round(lamps))
    if(compact){
      for(const group of Object.values(lamps))for(const v of Object.values(group))check(Math.abs(v.traced/v.boxes-1)<.01,'Compact must shadow lamps with box proxies either way')
    }else{
      const {into:o,through:t,inside:i}=lamps
      // Behind the boxes, bounced light can still reach the wall at `rim`.
      check(t.corner.traced>2.5*t.corner.boxes&&t.rim.traced>1.3*t.rim.boxes,'Lamp light must pass where the proxy boxes stop it')
      check(Math.min(t.corner.traced,t.rim.traced)>.7*t.axis.traced,'Lamp light must pass through the whole hollow of a pipe')
      check(Math.abs(t.axis.traced/t.axis.boxes-1)<.25,'Lamp light along the open channel must pass either way')
      check(o.middle.traced>=.9*o.middle.boxes&&o.entry.traced>=.9*o.entry.boxes,'The inside of the pipe must keep its lamp light')
      check(Math.abs(o.near.traced/o.near.boxes-1)<.15,'Ground the pipe does not hide must keep its lamp light')
      check(i.beside.traced<1.5*i.beside.boxes+.002,'A lamp inside a pipe must not light the ground through its wall')
      check(i.beyond.traced>=.9*i.beyond.boxes,'Lamp light leaving the open end must reach the ground beyond it')
    }

    // Reflection: a red panel hangs above the frame over a mirror floor.
    // Its image in the floor must be sharp and in place: bright inside the
    // mirrored outline, dark just outside it.
    const floorView={eye:[0,3,206],target:[0,0,200],fov:40}
    const mirror=([x,y,z])=>project(floorView,[x,-y+.08,z])
    const spots={center:mirror([0,5,196]),left:mirror([-1.1,5,196]),right:mirror([1.1,5,196]),
      outLeft:mirror([-2.6,5,196]),outRight:mirror([2.6,5,196]),near:mirror([0,5,198.2]),plain:project(floorView,[3.5,.04,203])}
    check(spots.center[1]<1&&spots.center[1]>0,'The mirrored panel must be in frame')
    check(project(floorView,[0,4.95,196])[1]<0,'The panel itself must be above the frame')
    const gloss=await measure(page,floorView,{traced:{},boxes},spots)
    await page.screenshot({path:join(output,'mirror.png')})
    const redness=rgb=>rgb[0]-Math.max(rgb[1],rgb[2])
    const red=Object.fromEntries(Object.entries(gloss.points).map(([k,v])=>[k,{traced:redness(v.traced),boxes:redness(v.boxes)}]))
    const inside3=v=>(red.center[v]+red.left[v]+red.right[v])/3,outside2=v=>(red.outLeft[v]+red.outRight[v])/2
    const contrast=Object.fromEntries(['traced','boxes'].map(v=>[v,inside3(v)/Math.max(1e-4,outside2(v))]))
    row.reflection={red,contrast,gpuMs:gloss.gpu,settings:gloss.report.traced.meshTracing}
    console.log(profile,'reflection red',round(red),'contrast',round(contrast))
    console.log(profile,'gpu',round(gloss.gpu))
    if(compact){
      for(const k of Object.keys(red))check(Math.abs(red[k].traced-red[k].boxes)<.002,'Compact must reflect box probes either way: '+k)
    }else{
      check(inside3('traced')>.05,'A traced reflection must show the red panel')
      check(inside3('traced')>1.5*inside3('boxes'),'The traced reflection must be stronger than the box-probe estimate')
      check(contrast.traced>4,'The traced reflection must end at the mirrored outline')
      check(contrast.traced>2*contrast.boxes,'The traced reflection must be sharper than the box-probe estimate')
      check(Math.abs(luminance(gloss.points.plain.traced)/luminance(gloss.points.plain.boxes)-1)<.15,'Floor away from the image must keep its light')
    }
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
// Cost on other authored scenes, standard profile only: alternate the two
// variants so clock changes do not favour either, and keep the median.
for(const other of extra){
  const scene=JSON.parse(await readFile(join(other,'author.json')))
  const client='app-'+scene.build
  await fixture(async(page,errors)=>{
    const cost=await page.evaluate(async({rounds})=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      g.advance(10)
      const times={traced:[],boxes:[]},median=v=>{const s=v.filter(x=>Number.isFinite(x)&&x>0).sort((a,b)=>a-b);return s.length?s[s.length>>1]:null}
      const variants={traced:{},boxes:{shading:{meshTracing:false}}}
      let report
      for(let k=0;k<rounds;k++)for(const [name,extra] of k%2?Object.entries(variants).reverse():Object.entries(variants)){
        const c={jitter:false,seconds:g.tick()/60,...extra}
        await draw(c,40)
        r.timings()
        await draw(c,40)
        if(name==='traced')report=JSON.parse(r.report())
        const t=r.timings()
        for(let i=0;i+12<=t.length;i+=12)times[name].push(t.slice(i,i+12))
      }
      const summary=Object.fromEntries(Object.entries(times).map(([k,rows])=>[k,{samples:rows.length,
        frameMs:median(rows.map(r=>r[1])),indirectMs:median(rows.map(r=>r[5])),forwardMs:median(rows.map(r=>r[6]))}]))
      return {summary,scene:report.shading.meshTracing.scene,internal:report.internal,device:report.device}
    },{rounds:6})
    results[scene.build]={folder:other,...cost}
    console.log('cost',other,round(cost.summary),cost.scene)
    check.deepEqual(errors,[])
  },{root:scene.export,client,content:client,width:1280,height:720,compact:false})
}
// Ground truth on the same scenes: the path-traced reference of each staged
// camera, against the real-time estimates drawn traced and with box
// proxies. Each estimate is compared where it does not depend on the
// material: the light the probes stand for (`bounce`, cosine-weighted
// radiance), the reflected environment light, and lamp irradiance; and the
// whole forward radiance. Per estimate, over the pixels with a surface: bias
// is the summed luminance over the reference's, less one; error the summed
// absolute difference over the reference's (which includes the reference's
// own noise); noise the reference's summed standard error over its
// luminance; within the share of pixels within a quarter of the reference,
// allowing two standard errors. All but lamp irradiance are summed over
// the pixels the `modelled` channel marks, the surfaces the reference
// shades as they are drawn. docs/mesh-tracing.md says what the reference
// leaves out.
const referenceSamples=+(process.env.REFERENCE_SAMPLES??1024)
// The most the traced draw's summed bias may stray from the reference, with
// a margin over what it measured (docs/mesh-tracing.md has the table).
// Probe light is held tighter in the courtyard, whose large boxes the probe
// grid resolves; the showcase's small near-field emitters and steps it
// does not.
const held={reflection:.15,probe:.25,color:.15}
const heldProbe={interior:.07,courtyard:.07,contacts:.07,far_domain:.12}
for(const other of extra){
  const scene=JSON.parse(await readFile(join(other,'author.json')))
  const client='app-'+scene.build
  await fixture(async(page,errors)=>{
    const views=await page.evaluate(()=>world.scene.entities.filter(e=>e.tags?.includes('staged')&&e.components.Camera)
      .map(e=>({name:e.id,eye:e.components.Transform.translation,target:e.components.Camera.target,fov:e.components.Camera.fov})))
    check(views.length>0,'The scene must stage cameras for the reference')
    const truth={}
    for(const view of views){
      truth[view.name]=await page.evaluate(async({samples,view})=>{
        if(!window.loaded){for(const p of meta.pages.slice(1))await load(p.id);g.advance(10);window.loaded=true}
        const c={jitter:false,effects:false,seconds:g.tick()/60,eye:view.eye,target:view.target,fov:view.fov}
        const half=h=>{const e=(h>>10)&31,f=h&1023,s=h&0x8000?-1:1;return e?(e===31?NaN:s*(1+f/1024)*2**(e-15)):s*f*2**-24}
        const pairs={probe:'bounce',reflection:'reflection',lamps:'lampIrradiance',color:'color'}
        const realtime={}
        for(const [name,extra] of Object.entries({traced:{},boxes:{shading:{meshTracing:false}}})){
          await draw({...c,...extra,cut:true,clearGi:true},1)
          await draw({...c,...extra},150)
          const o=await r.diagnosticFrame(g,JSON.stringify({passes:[...Object.values(pairs),'modelled']}))
          realtime[name]=Object.fromEntries(Object.entries(pairs).map(([k,channel])=>{
            const bits=new Uint16Array(o[channel].buffer,o[channel].byteOffset,o[channel].byteLength/2)
            const rgb=new Float32Array(bits.length/4*3)
            for(let i=0;i<bits.length/4;i++)for(let j=0;j<3;j++)rgb[i*3+j]=half(bits[i*4+j])
            return [k,rgb]
          }))
          const marks=new Uint16Array(o.modelled.buffer,o.modelled.byteOffset,o.modelled.byteLength/2)
          realtime[name].modelled=Uint8Array.from({length:marks.length/4},(_,i)=>half(marks[i*4])>.5?1:0)
        }
        // The reference of the traced draw's frame, which is the last one.
        const started=performance.now()
        let ref
        for(let done=0;done<samples;done+=256)ref=await r.referenceFrame(g,JSON.stringify({samples:Math.min(256,samples-done),reset:done===0}))
        const report=JSON.parse(ref.report)
        const compare=(k,rt,modelled)=>{
          const e=ref[k],cap=k==='color'?36:Infinity
          let total=0,seen=0,off=0,se=0,inside=0,n=0
          for(let i=0;i<e.length/4;i++){
            if(e[i*4+3]<0||k!=='lamps'&&!modelled[i])continue
            // The forward diagnostic keeps colour under 36 a channel.
            const lr=.2126*Math.min(cap,e[i*4])+.7152*Math.min(cap,e[i*4+1])+.0722*Math.min(cap,e[i*4+2])
            const lt=.2126*rt[i*3]+.7152*rt[i*3+1]+.0722*rt[i*3+2]
            total+=lr;seen+=lt;off+=Math.abs(lt-lr);se+=e[i*4+3];n++
            if(Math.abs(lt-lr)<=.25*lr+2*e[i*4+3])inside++
          }
          // A view with no lamp light on screen has nothing to compare.
          if(!(total>1e-4*n))return {empty:true,meanReference:total/Math.max(1,n),meanRealtime:seen/Math.max(1,n)}
          return {bias:seen/total-1,error:off/total,noise:se/total,within:inside/n,meanReference:total/n,meanRealtime:seen/n}
        }
        const out={report,traceMs:performance.now()-started,estimates:{}}
        for(const k of Object.keys(pairs))out.estimates[k]={traced:compare(k,realtime.traced[k],realtime.traced.modelled),
          boxes:compare(k,realtime.boxes[k],realtime.boxes.modelled)}
        window.referenceImages={width:report.width,height:report.height,reference:ref.color,traced:realtime.traced.color}
        return out
      },{samples:referenceSamples,view})
      for(const image of ['reference','traced']){
        await page.evaluate(image=>{
          const {width,height}=window.referenceImages,src=window.referenceImages[image],step=image==='reference'?4:3
          const canvas=document.createElement('canvas');canvas.width=width;canvas.height=height;canvas.id='reference-view'
          canvas.style='position:fixed;left:0;top:0;width:100vw;height:100vh;z-index:2147483647'
          const ctx=canvas.getContext('2d'),img=ctx.createImageData(width,height)
          for(let i=0;i<width*height;i++){
            const surface=image!=='reference'||src[i*4+3]>=0
            for(let j=0;j<3;j++){const v=surface?src[i*step+j]:0;img.data[i*4+j]=255*Math.pow(v/(1+v),1/2.2)}
            img.data[i*4+3]=255
          }
          ctx.putImageData(img,0,0);document.body.append(canvas)
        },image)
        await page.screenshot({path:join(other,`reference-${view.name}-${image}.png`)})
        await page.evaluate(()=>document.getElementById('reference-view').remove())
      }
      const t=truth[view.name]
      console.log('reference',other,view.name,round({samples:t.report.samples,msPerSample:t.report.msPerSample,surfacePixels:t.report.surfacePixels}))
      const line=v=>v.empty?'nothing on screen':['bias','error','noise','within'].map(k=>k+' '+v[k].toFixed(3)).join('  ')
      for(const [k,v] of Object.entries(t.estimates))console.log('  ',k.padEnd(10),'traced:',line(v.traced),'| boxes:',line(v.boxes))
      check.equal(t.report.samples,referenceSamples)
      check(t.report.surfacePixels>0,'The reference must see surfaces')
      for(const [k,v] of Object.entries(t.estimates))for(const variant of Object.values(v)){
        check(Object.values(variant).every(x=>x===true||Number.isFinite(x)),'Reference comparison must be finite: '+k)
        // The noise is per pixel, so it is also the floor of `error`; the
        // summed bias is far steadier than that.
        if(!variant.empty)check(variant.noise<.15,`The reference must converge: ${view.name} ${k}`)
      }
      // Lamp light with its shadows is the estimate the real-time renderer
      // can match closely: hold it there.
      const lamps=t.estimates.lamps.traced
      if(!lamps.empty)check(Math.abs(lamps.bias)<.05,`Lamp irradiance must stay within 5% of the reference: ${view.name} ${lamps.bias}`)
      // Ambient reflections, probe light and the whole forward radiance.
      for(const [k,bound] of Object.entries({...held,probe:heldProbe[view.name]??held.probe})){
        const v=t.estimates[k].traced
        if(!v.empty)check(Math.abs(v.bias)<bound,`Traced ${k} must stay within ${bound*100}% of the reference: ${view.name} ${v.bias}`)
      }
    }
    results[scene.build]={...results[scene.build],reference:truth}
    check.deepEqual(errors,[])
  },{root:scene.export,client,content:client,width:960,height:540,compact:false})
}
await writeFile(join(folder,'mesh-tracing.json'),JSON.stringify({build:game.build,results:round(results)},null,2))
console.log('Passed traced leak and reflection against box proxies',game.build)
