// Spot light profiles against their source data. Three spots point down
// 4.46 m above a white floor (light-profile.venom). Each floor point is read
// with profiles on and off: the ratio cancels distance, cosine, the cone
// and the floor, and leaves the profile's value towards that point. Divided
// by the ratio straight below, it must follow the IES file's intensity,
// read here independently of the engine, or the gobo image's texels.
// Readings are linear HDR from the diagnostic view, so indirect light does
// not enter them.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const assets=new URL('../fixtures/light-profile.assets/',import.meta.url)
const round=v=>typeof v==='number'?+v.toFixed(4):v
const tidy=o=>JSON.parse(JSON.stringify(o,(k,v)=>round(v)))
const median=v=>{const s=v.filter(x=>x!=null).sort((a,b)=>a-b);return s.length?s[s.length>>1]:null}

// IESNA LM-63, type C: angles, then a row of candela per horizontal angle.
function ies(text){
  const lines=text.split(/\r?\n/),at=lines.findIndex(l=>l.startsWith('TILT='))
  const n=lines.slice(at+1).join(' ').split(/[\s,]+/).filter(Boolean).map(Number)
  const [,,multiplier,nv,nh]=n
  const v=n.slice(13,13+nv),h=n.slice(13+nv,13+nv+nh)
  const cd=n.slice(13+nv+nh).map(c=>c*multiplier)
  const bracket=(a,x)=>{
    if(a.length===1||x<=a[0])return [0,0,0]
    if(x>=a.at(-1))return [a.length-1,a.length-1,0]
    let i=0;while(a[i+1]<=x)i++
    return [i,i+1,(x-a[i])/(a[i+1]-a[i])]
  }
  // Bilateral about C0-C180, as the fixture's file is.
  check.deepEqual([h[0],h.at(-1)],[0,180])
  const intensity=(theta,phi)=>{
    if(theta>v.at(-1))return 0
    let p=((phi%360)+360)%360;if(p>180)p=360-p
    const [v0,v1,tv]=bracket(v,theta),[h0,h1,th]=bracket(h,p)
    const row=k=>cd[k*nv+v0]+(cd[k*nv+v1]-cd[k*nv+v0])*tv
    return row(h0)+(row(h1)-row(h0))*th
  }
  const peak=Math.max(...cd)
  let flux=0
  for(let j=0;j<360;j++){const t=(j+.5)/2,ring=Math.sin(t*Math.PI/180)*(Math.PI/360)*(2*Math.PI/720)
    for(let i=0;i<720;i++)flux+=intensity(t,(i+.5)/2)*ring}
  return {intensity,peak,flux}
}
const photometry=ies(await readFile(new URL('batwing.ies',assets),'utf8'))
// A plain spot is normalized by its cone (art::scene::Radiance::local).
// With a photometric profile sources.wgsl trades that for 4π over the
// profile's solid angle at peak one, so the light sends its lumens.
const cone=(inner,outer)=>Math.min(32,2/(1-(Math.cos(outer*Math.PI/180)+Math.cos(inner*Math.PI/180))/2))
const photometricGain=Math.min(256,4*Math.PI*photometry.peak/photometry.flux)/cone(66,75)

const h=4.46,aspect=960/540
const tan=d=>Math.tan(d*Math.PI/180)
// A spot's frame: C0 along +X turned `roll` towards C90, which is -Z for a
// downlight seen from above.
const towards=(x0,theta,phi,roll)=>{const r=h*tan(theta),a=(phi+roll)*Math.PI/180;return [x0+r*Math.cos(a),.04,-r*Math.sin(a)]}
const photometric=[[0,0]]
for(const theta of [10,20,30,40,50,60])for(let phi=0;phi<360;phi+=30)photometric.push([theta,phi])
// The gobo's image fills the square around its 40 degree cone, its top
// towards -Z. Pixel (x, y) of the 64-pixel image lands at:
const gobo=[[28,16,'white'],[48,20,'white'],[20,50,'white'],[11.5,20,'black'],[24,35.5,'black'],[47.5,47.5,'grey']]
const pixel=(x0,[x,y])=>{const u=2*(x+.5)/64-1,v=2*(y+.5)/64-1;return [x0+h*u*tan(40),.04,h*v*tan(40)]}
// sRGB 128 in linear light.
const grey=((128/255+.055)/1.055)**2.4

async function measure(page,x0,points,variants){
  return page.evaluate(async({x0,points,variants,aspect})=>{
    const view={eye:[x0,14,.01],target:[x0,0,0],fov:70}
    const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
    const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
    const unit=a=>a.map(v=>v/Math.hypot(...a))
    const dir=unit(sub(view.target,view.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
    const t=Math.tan(view.fov*Math.PI/360)
    const out={}
    for(const [name,extra] of Object.entries(variants)){
      const c={...view,jitter:false,effects:false,debug:1,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,8)
      const [w,hh]=JSON.parse(r.report()).internal.slice(2)
      const px=await r.linearPixels(0,0,w,hh)
      out[name]=points.map(p=>{
        const v=sub(p,view.eye),z=dot(v,dir)
        const u=.5+dot(v,right)/(2*z*t*aspect),q=.5-dot(v,up)/(2*z*t)
        let sum=0
        for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
          const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(hh-1,Math.max(0,Math.round(q*hh-.5)+dy))
          const i=3*(y*w+x);sum+=(px[i]+px[i+1]+px[i+2])/27
        }
        return sum
      })
      ;(out.reports??={})[name]=JSON.parse(r.report())
    }
    return out
  },{x0,points,variants,aspect})
}
async function timing(page,variants,blocks=7,frames=64){
  const runs=await page.evaluate(async({variants,blocks,frames})=>{
    const camera={eye:[0,30,18],target:[0,0,0],fov:70}
    const out={}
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
    }
    return out
  },{variants,blocks,frames})
  const [first]=Object.keys(variants)
  return Object.fromEntries(Object.entries(runs).map(([name,v])=>[name,{forwardMs:median(v),blocks:v,
    deltaMs:median(v.map((x,i)=>x-runs[first][i]))}]))
}

const results={}
const off={shading:{lightProfiles:false}}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})
    const row=results[profile]={}
    // The batwing through a shadow map, through proxies, and unshadowed
    // and turned 30 degrees about its beam.
    for(const [name,x0,roll,variants] of [['mapped',-20,0,{on:{},off,proxy:{shading:{localShadowMaps:false}}}],['open',0,30,{on:{},off}]]){
      const points=photometric.map(([theta,phi])=>towards(x0,theta,phi,roll))
      const m=await measure(page,x0,points,variants)
      const ratio=m.on.map((v,i)=>v/m.off[i])
      const centre=ratio[0]
      const samples=photometric.map(([theta,phi],i)=>{
        const expected=photometry.intensity(theta,phi)/photometry.intensity(0,0)
        return {theta,phi,measured:ratio[i]/centre,expected,error:ratio[i]/centre/expected-1}
      })
      const bright=samples.filter(s=>s.expected>=.25)
      row[name]={centreGain:centre,expectedCentreGain:photometricGain*photometry.intensity(0,0)/photometry.peak,
        worst:Math.max(...bright.map(s=>Math.abs(s.error))),mean:bright.reduce((a,s)=>a+Math.abs(s.error),0)/bright.length,samples}
      if(variants.proxy)row[name].proxyOverMaps=Math.max(...m.proxy.map((v,i)=>Math.abs(v/m.on[i]-1)))
      row.profiles=m.reports.on.localShadows.profiles
      row.switch=m.reports.on.shading.lightProfiles
      row.switchOff=m.reports.off.shading.lightProfiles
    }
    // The gobo: white, black and grey pixels of the image, against a white
    // one, and the white one against the plain spot.
    {
      const m=await measure(page,20,gobo.map(p=>pixel(20,p)),{on:{},off})
      const ratio=m.on.map((v,i)=>v/m.off[i])
      row.gobo=gobo.map(([x,y,kind],i)=>({x,y,kind,measured:ratio[i]/ratio[0],raw:ratio[i]}))
    }
    row.timing=await timing(page,{on:{},off})
    console.log(profile,'light profiles',tidy({...row,mapped:{...row.mapped,samples:undefined},open:{...row.open,samples:undefined}}))
    // Two layers, one each, and the switch reported.
    check.deepEqual(row.profiles.layers.map(l=>[l.asset,l.mapping]),[['batwing','photometric'],['gobo','projected']])
    check.equal(row.profiles.texels,compact?64:128)
    check.equal(row.switch.enabled,true)
    check.equal(row.switchOff.enabled,false)
    check(Math.abs(row.profiles.layers[0].gain/(4*Math.PI*photometry.peak/photometry.flux)-1)<.02,'Gain against the file: '+row.profiles.layers[0].gain)
    // The distribution follows the file within 5 percent wherever it is at
    // least a quarter of the axis, through every shadow path and turned.
    const limit=compact?.08:.05
    for(const name of ['mapped','open']){
      const r=row[name]
      check(r.worst<limit,`${name}: worst ${r.worst} of ${JSON.stringify(tidy(r.samples.filter(s=>s.expected>=.25).sort((a,b)=>Math.abs(b.error)-Math.abs(a.error)).slice(0,3)))}`)
      check(Math.abs(r.centreGain/r.expectedCentreGain-1)<.03,`${name}: centre gain ${r.centreGain} against ${r.expectedCentreGain}`)
    }
    check(row.mapped.proxyOverMaps<.01,'Proxy visibility must keep the profile: '+row.mapped.proxyOverMaps)
    // The gobo lands where its image says, not mirrored or turned.
    for(const s of row.gobo){
      const want=s.kind==='white'?1:s.kind==='black'?0:grey
      check(Math.abs(s.measured-want)<(s.kind==='grey'?.1*grey:.03),`gobo ${s.kind} at ${s.x},${s.y}: ${s.measured}`)
    }
    check(Math.abs(row.gobo[0].raw-1)<.03,'A white gobo pixel passes the plain spot: '+row.gobo[0].raw)
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
await writeFile(join(folder,'light-profile.json'),JSON.stringify({build:game.build,results},null,2))
console.log('Light profile test passed',game.build)
