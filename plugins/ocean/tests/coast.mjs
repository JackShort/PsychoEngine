// Use the sealed player and public SDK harness. Read back the actual production
// textures, with four identically forced source ablations at the same GPU tick.
import {strict as assert} from 'node:assert'
import {readFile, writeFile} from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const {fixture} = await import(pathToFileURL(path.join(process.env.ENGINE_HOME, 'tests/runtime/harness.mjs')))
const out = path.resolve(process.argv[2])
const receipt = JSON.parse(await readFile(path.join(out,'fixture.json')))
const root = path.join(out,'project/dist/test')
const client = 'app-'+receipt.build

await fixture(async page => {
  const result = await page.evaluate(async () => {
    const cam = {eye:[0,2.7,5], target:[0,.25,0], fov:47, jitter:false, alpha:1, effects:false}
    const shoreline = [], turn = [], rings = [], white = [], bar = []
    const rect = async (id, x, z, w, h) => {
      const bytes = await r.extensionData('coasttest',id,128+2*x,128+2*z,w,h)
      const values = new Float16Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/2)
      if (values.length!==4*w*h || !values.every(Number.isFinite)) throw Error('Invalid GPU readback '+id)
      return (a,b,k) => values[(2*(b-z)*w+2*(a-x))*4+k]
    }
    const sum = (sample,x,z,w,h) => {
      let energy=0, bubbles=0, mx=0, mz=0, peak=0
      for (let j=1;j<h-1;j++) for (let i=1;i<w-1;i++) {
        const u=x+i*.5, v=z+j*.5
        const zeta=sample(u,v,0), speed=sample(u,v,1)
        const dx=sample(u+.5,v,0)-sample(u-.5,v,0)
        const dz=sample(u,v+.5,0)-sample(u,v-.5,0)
        // Integrated linear wave energy proxy, with c² = g * .72 in deep water.
        energy += .125*(speed*speed+9.81*.72*(dx*dx+dz*dz)+.12*zeta*zeta)
        peak = Math.max(peak,Math.abs(zeta))
        const m=.25*sample(u,v,2)
        bubbles+=m; mx+=m*u; mz+=m*v
      }
      return {energy,peak,bubbles,x:mx/Math.max(1e-9,bubbles),z:mz/Math.max(1e-9,bubbles)}
    }
    const heights = async z => {
      // Measure rendered height, i.e. the unmodified offshore spectrum plus
      // the sampler's signed correction, not the requested driving signal.
      const offshore=await rect('coastPressure',-.5,z-.5,3,3)
      const correction=await rect('coast',-.5,z-.5,3,3)
      const h=(x,y)=>offshore(x,y,3)+correction(x,y,0)
      return {h:h(0,z),dx:h(.5,z)-h(-.5,z),dz:h(0,z+.5)-h(0,z-.5)}
    }
    g.reset(17,0)
    await draw({...cam,cut:true,seconds:0})
    let sameTick=false, passes=[]
    for (let i=1;i<=400;i++) {
      g.advance(6)
      const t=g.tick()/60
      if (g.tick()!==6*i) throw Error('Clock mismatch')
      await draw({...cam,seconds:t})
      if (i===10 || i===60 || i===110) {
        const read = async (id,k)=>(await rect(id,36,48,1,1))(36,48,k)
        bar.push({t,depth:await read('coastBase',0),gain:await read('coastPressure',2),
          phaseOffsetM:await read('coastMemory',3),correctionM:await read('coast',0)})
      }
      if (i<=160 || i===250 || i===400) {
        const surf=await rect('coast',-30,8,75,1)
        const noSurf=await rect('noSurfcoast',-30,8,75,1)
        const water=await rect('wake',-30,8,75,1)
        const control=await rect('coast',-30,-32,75,1)
        const bank=await heights(8)
        const deep=await heights(-32)
        let line=4, front=0, foam=0, off=0, sampleX=0, correction=0
        for(let u=-30;u<=5;u+=.5) {
          if (water(u,8,3)>.025) line=Math.min(line,u)
          if (u>=-24 && u<=-13) {
            const b=surf(u,8,1)
            if (b>front) {front=b;sampleX=u}
            foam+=.5*surf(u,8,2); off+=.5*noSurf(u,8,2)
          }
          correction=Math.max(correction,Math.abs(control(u,-32,0)))
        }
        const sand=[]
        for (let x=-25.5;x<=-22;x+=.5) sand.push({x,wet:surf(x,8,3),film:water(x,8,3)})
        shoreline.push({t,line,front,sampleX,foam,off,correction,sand,bank,deep})
      }
      if (i>=160 && i<=250) {
        const area=[-20,-50,59,55]
        const active=await rect('wake',...area)
        const quiet=await rect('noHullwake',...area)
        const foam=await rect('coast',...area)
        turn.push({t,...sum(active,...area),off:sum(quiet,...area),foam:sum(foam,...area).bubbles,
          firstLeg:active(-9,-42,2),secondLeg:active(-2,-36,2)})
        if (i===192) {
          await draw({...cam,cut:true,seconds:t})
          const again=await rect('wake',...area)
          sameTick=JSON.stringify(sum(again,...area))===JSON.stringify(sum(active,...area))
        }
        if (i===188) passes=JSON.parse(r.report()).extensions.packages[0].passes.slice(1,8)
      }
      if (i>=259 && i<=320) {
        const area=[17,-43,69,33]
        const active=await rect('wake',...area)
        const quiet=await rect('noImpulsewake',...area)
        const delayed=await rect('wake',44,-51,1,1)
        rings.push({t,...sum(active,...area),off:sum(quiet,...area),midFrame:delayed(44,-51,0),
          center:active(44,-35,0),near:active(42.5,-35,0),far:active(41,-35,0),overlap:active(27,-35,0)})
      }
      if (i>=320) {
        const area=[8,-46,65,57]
        const active=await rect('coast',...area)
        const quiet=await rect('noWhitecoast',...area)
        const {bubbles,x,z}=sum(active,...area)
        white.push({t,bubbles,x,z,off:sum(quiet,...area).bubbles})
      }
    }
    return {shoreline,turn,rings,white,bar,sameTick,passes,device:JSON.parse(r.report()).device}
  })
  await writeFile(path.join(out,'samples.json'),JSON.stringify(result,null,2)+'\n')
  const {shoreline,turn,rings,white}=result
  const incident=shoreline.filter(row=>row.t>=2 && row.t<12)
  const at=(rows,t)=>rows.find(r=>r.t===t)
  const total=(rows,f)=>rows.reduce((s,x)=>s+f(x),0)
  const max=(rows,f)=>Math.max(...rows.map(f))
  const rms=(key,k)=>Math.sqrt(total(incident,r=>r[key][k]**2)/incident.length)
  const angle=key=>180/Math.PI*Math.atan2(rms(key,'dz'),rms(key,'dx'))
  const highest=incident.reduce((a,b)=>a.line<b.line?a:b)
  const sandX=Math.max(-25.5,Math.min(-22.5,highest.line+.5))
  const sand=r=>r.sand.find(v=>v.x===sandX)
  const land=at(shoreline,25)
  const initial=at(turn,19.2), later=at(turn,21.2), spent=at(turn,25)
  const wind=at(white,35), drift=at(white,38), tail=at(white,40)
  const peak=(samples,k)=>samples.reduce((a,b)=>Math.abs(a[k])>Math.abs(b[k])?a:b)
  const front=rings.filter(r=>r.t>=26 && r.t<=28)
  const cross=peak(front,'overlap')
  const score={
    bar:result.bar,
    shore:{shoaling:rms('bank','h')/rms('deep','h'),deepAngleDeg:angle('deep'),shoalAngleDeg:angle('bank'),
      deepCorrectionM:max(incident,r=>r.correction),runUpM:-22-highest.line,
      retreatM:max(incident,a=>max(incident.filter(b=>b.t>a.t),b=>b.line-a.line)),
      waterlineRangeM:max(incident,r=>r.line)-highest.line,peakBreaking:max(incident,r=>r.front),
      foamMetres:max(incident,r=>r.foam),withoutSurfMetres:max(incident,r=>r.off),sandX,
      wettest:max(incident,r=>sand(r).wet),filmAt25M:sand(land).film,wetAt25:sand(land).wet,
      wetAt40:sand(at(shoreline,40)).wet},
    wake:{atStop:initial,plus2s:later,plus5_8s:spent,peakOffEnergy:max(turn,r=>r.off.energy),
      peakOffBubbles:max(turn,r=>r.off.bubbles),sameTick:result.sameTick},
    impulses:{initialM:at(rings,26).center,retainedM:at(rings,26.1).center,
      beforeBirthM:at(rings,26).midFrame,betweenTicksM:at(rings,26.1).midFrame,
      nearPeakS:peak(front,'near').t-26,farPeakS:peak(front,'far').t-26,
      overlapM:cross.overlap,singleM:cross.far,superpositionErrorM:Math.abs(cross.overlap-2*cross.far),
      at1s:at(rings,27).energy,at5s:at(rings,31).energy,peakOffEnergy:max(rings,r=>r.off.energy)},
    whitecaps:{atStop:wind.bubbles,plus3s:drift.bubbles,plus5s:tail.bubbles,
      driftX:drift.x-wind.x,driftZ:drift.z-wind.z,decaySeconds:3/Math.log(wind.bubbles/drift.bubbles),
      withoutWhitecaps:max(white,r=>r.off)}
  }
  console.log(JSON.stringify(score,null,2))
  await writeFile(path.join(out,'measurements.json'),JSON.stringify({...receipt,score},null,2)+'\n')
  const {shore,wake,impulses,whitecaps}=score
  const [before,raised,after]=score.bar
  assert(before.depth-raised.depth>4.7 && before.depth===after.depth && before.gain===after.gain)
  assert(before.phaseOffsetM===0 && raised.phaseOffsetM>1 && after.phaseOffsetM===0)
  assert(Math.abs(raised.correctionM)>.02 && !before.correctionM && !after.correctionM)
  assert(shore.shoaling>1.06 && shore.shoaling<1.5 && shore.deepCorrectionM<.002)
  assert(Math.abs(shore.deepAngleDeg-30)<2 && shore.shoalAngleDeg<shore.deepAngleDeg-3)
  assert(shore.runUpM>=.5 && shore.retreatM>=1 && shore.peakBreaking>.55)
  assert(shore.foamMetres>1 && shore.withoutSurfMetres<.3*shore.foamMetres)
  assert(shore.wettest>.9 && shore.filmAt25M<.004 && shore.wetAt25<.6 && shore.wetAt40<.5*shore.wetAt25)
  assert(wake.sameTick && wake.atStop.bubbles>1 && wake.peakOffEnergy<.0001 && wake.peakOffBubbles<.0001)
  assert(wake.atStop.firstLeg>.04 && wake.atStop.secondLeg>.04)
  assert(wake.plus2s.energy>.001 && wake.plus5_8s.energy<.35*wake.plus2s.energy)
  assert(wake.plus2s.bubbles>.2*wake.atStop.bubbles && wake.plus5_8s.bubbles<.45*wake.atStop.bubbles)
  assert(Math.abs(impulses.initialM-.24)<.001 && impulses.peakOffEnergy<.001)
  assert(Math.abs(impulses.beforeBirthM)<.001)
  assert(impulses.retainedM<impulses.betweenTicksM && impulses.betweenTicksM<impulses.initialM)
  assert(impulses.farPeakS>impulses.nearPeakS && Math.abs(impulses.overlapM)>.015)
  assert(impulses.superpositionErrorM<.004 && impulses.at5s<.35*impulses.at1s)
  assert(whitecaps.withoutWhitecaps<.01 && whitecaps.atStop>1 && whitecaps.driftX>1.7)
  assert(whitecaps.decaySeconds>2.1 && whitecaps.decaySeconds<3.2 && whitecaps.plus5s<whitecaps.plus3s)
},{root,client,content:client,width:480,height:270,compact:true})
