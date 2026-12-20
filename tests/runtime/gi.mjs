export async function lightingGate({page,report,snap,fieldStats}){
  const compact=report.profile==='compact'
  const checks=[]
  const receiver=await setup(page)
  const refs=await reference(page)
  const referenceDelta=refs.on.luma-refs.off.luma
  const sealedSignal=refs.sealed.luma-refs.sealedOff.luma
  const leak=Math.abs(sealedSignal/referenceDelta)
  const second=refs.doubleOn.rgb.map((v,i)=>v-refs.doubleOff.rgb[i])
  const single=refs.singleOn.rgb.map((v,i)=>v-refs.singleOff.rgb[i])
  const stability=Math.abs(refs.doubleOn.rgb[0]-refs.doubleOn.early[0])/refs.doubleOn.rgb[0]
  const hue=refs.red.rgb[0]-refs.blue.rgb[0]+refs.blue.rgb[2]-refs.red.rgb[2]
  test(checks,'battle.roster',[receiver.people,receiver.mounts,receiver.siege],receiver.people===200&&receiver.mounts===40&&receiver.siege===8)
  test(checks,'source.outsideDirectRange',receiver.minDistance,receiver.minDistance>light.pos_radius[3])
  test(checks,'reference.signal',referenceDelta,referenceDelta>.015)
  test(checks,'seal.leak',leak,leak<=.05)
  test(checks,'indirect.hue',hue,refs.red.rgb[0]>refs.blue.rgb[0]&&refs.blue.rgb[2]>refs.red.rgb[2]&&hue>.04)
  test(checks,'second.bounce',{single,second,stability},second[0]>.001&&second[0]>Math.abs(single[0])*3&&second[0]>Math.abs(second[2])*2&&stability<.2)
  const snapshot=async(label,config,n=6,clear=false)=>{
    const v=await page.evaluate(async({config,n,clear})=>stepLight(config,n,clear),{config,n,clear})
    if(label)await snap(label,config.debug)
    return v
  }
  const directOff=await snapshot(null,{...off,debug:1},1,true)
  const directOn=await snapshot('direct',{...on,debug:1},1)
  test(checks,'direct.fixed',{directOff,directOn},Math.abs(y(directOff)-y(directOn))<.0001)
  await snapshot('specular',{...on,debug:3},6)
  await snapshot('color',{...on,debug:0},12)
  await snapshot('red',red,16,true)
  await snapshot('blue',blue,16)
  await snapshot('single',{...cases.singleOn,rays:96},20,true)
  await snapshot('multiple',{...doubleOn,rays:96},20,true)
  const dark=await snapshot('off',off,35,true)
  const rising=await response(page,on,compact)
  await snap('indirect',2)
  const probe=await fieldStats(page)
  const frame=await page.evaluate(()=>JSON.parse(r.report()))
  const falling=await response(page,off,compact)
  const state=await page.evaluate(()=>g.digest())
  for(const [key,curve,start,direction]of [['on',rising,y(dark),1],['off',falling,rising.at(-1).luma,-1]]){
     const goal=compact?500:250
     const at=curve.find(v=>v.frame===15)
     const first=curve.find(v=>direction*(v.luma-start)/referenceDelta>=.8)
     const responseAt=direction*(at.luma-start)/referenceDelta
     const settled=Math.abs(curve.at(-1).luma-refs[key].luma)/referenceDelta
     const observed={frame:first?.frame??null,nominalMs:first?.nominalMs??null,readbackMs:first?.readbackMs??null,goalMs:goal,responseAt,settled}
     test(checks,'change.'+key,observed,first&&first.nominalMs<=goal&&first.readbackMs<=goal&&responseAt>=.8&&settled<=.1)
  }
  const frozenOff=await snapshot(null,off,32,true)
  const frozenOn=await snapshot(null,{...on,gi:2},16)
  const frozenResponse=Math.abs(y(frozenOn)-y(frozenOff))/referenceDelta
  test(checks,'frozen.control',frozenResponse,frozenResponse<.01)
  const open=await snapshot(null,on,40,true)
  const closed=await snapshot('sealed',sealed,compact?60:120)
  const closedOff=await snapshot(null,sealedOff,compact?60:120)
  const reopened=await snapshot('reopened',on,compact?60:120)
  const liveLeak=Math.abs((y(closed)-y(closedOff))/referenceDelta)
  test(checks,'seal.live',{liveLeak,open,closed,closedOff,reopened},liveLeak<=.05&&Math.abs(y(reopened)-refs.on.luma)<referenceDelta*.1)
  test(checks,'light.independentOfGame',state,state===receiver.digest)
  const redRiders=await rider(page,[.92,.022,.018])
  const blueRiders=await rider(page,[.015,.021,.95])
  const pairs=redRiders.map((s,i)=>{
      const b=blueRiders[i]
      return {tick:s.tick,pixels:s.pixels,red:s.rgb[0]-b.rgb[0],blue:b.rgb[2]-s.rgb[2],
        same:s.digest===b.digest&&s.mount===b.mount&&s.mount>0}
  })
  test(checks,'rider.colorTransfer',pairs,pairs.length>=3&&pairs.every(p=>p.same&&p.pixels>=64)&&pairs.filter(p=>p.red>.001&&p.blue>.001).length>=3)
  const summary={leak,liveLeak,referenceDelta,second,signalRed:hue,peakRays:Math.max(...rising.map(v=>v.rays)),
    gpuMemoryEstimate:frame.memoryEstimate,probeBytes:receiver.storageBytes,freezeRejected:frozenResponse<.8}
  Object.assign(report,{verdict:checks.every(c=>c.pass)?'pass':'fail',geometry:frame.geometry,frame,summary,checks,probe,receiver,
      highSamples:96,camera:view,tick:0,fixtures:cases,reference:refs,rising,falling,redRiders,blueRiders,
      timing:'Direct GPU readback elapsed time and nominal profile cadence are reported independently. The steady frame budget is measured on the static player.'})
}
// Fixed receiving patch on the scanned arch. Only lighting inputs change.
const view={eye:[-16.92,2.02,-19.05],target:[-17.81,1.75,-21.64],fov:46,seconds:1.5,jitter:false,debug:2,exposure:1}
const box=(lo,hi,color)=>({min:[...lo,50001],max:[...hi,0],albedo:[...color,0]})
const wall=(color=[.85,.85,.85])=>box([-22,-.6,-15.96],[-13,6.5,-15.66],color)
const blocker=box([-29,-3,-18.85],[-9,10,-18.34],[.1,.1,.1])
const light={pos_radius:[-17.65,2.24,-16.94,3.4],color_watts:[1,1,1,360]}
const off={...view,boxes:[wall()],lights:[]}
const on={...off,lights:[light]}
const sealed={...on,boxes:[wall(),blocker]}
const sealedOff={...sealed,lights:[]}
const red={...on,boxes:[wall([.91,.024,.017])]}
const blue={...on,boxes:[wall([.014,.03,.93])]}
const returnWall=box([-24,-.6,-15.96],[-10,8.3,-15.66],[.858,.85,.854])
const baffle=box([-14.5,-3,-28],[-14,10,-17.82],[.14,.14,.12])
const panel=box([-11.35,-1,-20.1],[-11.,7,-16.1],[.97,.025,.018])
const bulb={pos_radius:[-12.31,2.27,-18.2,1.675],color_watts:[1,1,1,980]}
const doubleOff={...off,boxes:[returnWall,baffle,panel]}
const doubleOn={...doubleOff,lights:[bulb]}
const cases={off,on,sealedOff,sealed,red,blue,doubleOff,doubleOn,singleOff:{...doubleOff,gi:1},singleOn:{...doubleOn,gi:1}}
const y=([r,g,b])=>.2126*r+.7152*g+.0722*b
const avg=rows=>[0,1,2].map(i=>rows.reduce((a,b)=>a+b[i],0)/rows.length)
function test(checks,name,observed,pass){checks.push({assert:name,observed,pass:!!pass})}
async function setup(page){
  return page.evaluate(async view=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    await draw({...view,cut:true,debug:4},3)
    const f=JSON.parse(r.report())
    const [w,h]=f.internal
    const ids=await r.objectIds()
    const tag=Number(Object.entries(meta.labels).find(([,v])=>v==='arch')?.[0])
    if(!tag)throw Error('This lighting fixture requires the valley arch')
    const W=Math.floor(w*.30),H=Math.floor(h*.4074)
    const region=[Math.floor(w*.3714),Math.floor(h*.321),W,H]
    const [x,y]=region
    const valid=[]
    for(let j=0;j<H;j++)for(let i=0;i<W;i++)if(ids[(y+j)*w+x+i]===tag)valid.push((j*W+i)*3)
    if(valid.length<W*H*.5)throw Error('Missing receiver mask')
    window.maskMean=async (region,valid)=>{
       const px=await r.linearPixels(...region)
       let a=0,b=0,c=0
       for(const i of valid){a+=px[i];b+=px[i+1];c+=px[i+2]}
       return [a,b,c].map(t=>t/valid.length)
    }
    window.stepLight=async (config,n=1,reset=false)=>{
       const opts=JSON.stringify(config)
       for(let i=0;i<n;i++){
          const ok=r.draw(g,(i!==0||!reset)?opts:JSON.stringify({...config,clearGi:true,cut:true}))
          if(!ok)throw Error('Missed presentation during lighting test')
          if(i%5===4)await new Promise(requestAnimationFrame)
       }
       return maskMean(region,valid)
    }
    await draw({...view,cut:true,debug:9},1)
    const pos=await r.linearPixels(...region)
    const minDistance=valid.reduce((d,i)=>Math.min(d,Math.hypot(pos[i]-96+17.65,pos[i+1]-96-2.24,pos[i+2]-96+16.94)),Infinity)
    return {tag,region,pixels:valid.length,minDistance,people:f.cast.soldiers,mounts:f.cast.mounts,siege:f.cast.vehicles,
      digest:g.digest(),storageBytes:f.lighting.bytes,pass:'linear indirect diffuse',exposure:view.exposure}
  },view)
}
async function reference(page){
  const records={}
  for(const [name,settings] of Object.entries(cases)){
    const trial=await page.evaluate(async config=>{
      const early=await stepLight(config,20,true)
      const samples=[]
      for(let i=0;i<5;i++)samples.push(await stepLight(config,2))
      return {early,samples}
    },{...settings,rays:96})
    records[name]={...trial,rgb:avg(trial.samples),luma:y(avg(trial.samples))}
  }
  return records
}
async function response(page,config,compact){
  const sequence=compact?[1,3,6,10,15,26,38,48,54,60]:[1,3,6,10,15,30,54,90,108,120]
  const result=await page.evaluate(async({config,sequence})=>{
    const res=[]
    let n=0
    const t0=performance.now()
    for(const k of sequence){
       const rgb=await stepLight(config,k-n)
       const report=JSON.parse(r.report())
       res.push({frame:k,readbackMs:performance.now()-t0,rgb,invalidated:report.lighting.invalidated,rays:report.lighting.raysScheduled})
       n=k
    }
    return res
  },{config,sequence})
  return result.map(a=>({...a,nominalMs:a.frame*1000/(compact?30:60),luma:y(a.rgb)}))
}
async function rider(page,tone){
  return page.evaluate(async tone=>{
    const tag=37
    const lights=[25.7,27.63,29.56].map(z=>({pos_radius:[-18.63,2.36,z,2.38],color_watts:[1,1,1,470]}))
    const screen={min:[-19.98,-1,21,50002],max:[-19.64,8,34,0],albedo:[...tone,0]}
    const camera={eye:[-18.15,2.8,26.6],target:[-15,2.1,27.6],fov:52,
      jitter:false,boxes:[screen],lights,rays:64,exposure:1,audit:true}
    const samples=[]
    if(g.tick()>0)g.seek(0)
    g.advance(49)
    for(let i=0;i<36;i++){
      g.advance(1)
      const cam={...camera,seconds:g.tick()/60}
      r.draw(g,JSON.stringify({...cam,debug:2,clearGi:i===0,cut:i===0}))
      if(i%4===3)await new Promise(requestAnimationFrame)
      if((i+1)%9!==0)continue
      const report=JSON.parse(r.report())
      const [w,h]=report.internal
      r.draw(g,JSON.stringify({...cam,debug:4}))
      const tags=await r.objectIds()
      let x=w,y=h,right=0,bottom=0
      for(let k=0;k<tags.length;k++)if(tags[k]===tag){
         x=Math.min(x,k%w);y=Math.min(y,Math.floor(k/w));right=Math.max(right,k%w);bottom=Math.max(bottom,Math.floor(k/w))
      }
      if(x>right)continue
      const W=right-x+1,H=bottom-y+1,idx=[]
      for(let j=0;j<H;j++)for(let i=0;i<W;i++)if(tags[(y+j)*w+x+i]===tag)idx.push((j*W+i)*3)
      r.draw(g,JSON.stringify({...cam,debug:2}))
      const rgb=await maskMean([x,y,W,H],idx)
      const actor=report.cast.actors.find(a=>a.tag===tag)
      samples.push({tick:g.tick(),rgb,pixels:idx.length,position:actor.world,mount:actor.mount,digest:g.digest()})
    }
    return samples
  },tone)
}
