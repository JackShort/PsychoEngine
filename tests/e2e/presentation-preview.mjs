// The courtyard fixture has a driven box named runner. Move it into the
// near field of both tracked eyes, without ticking or moving the simulation.
// node tests/e2e/presentation-preview.mjs
import assert from 'node:assert/strict'
import {authored,fixture} from '../runtime/harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const width=960,height=480
await fixture(async page=>{
  const result=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    if(!world.scene.entities.find(e=>e.id==='runner'&&e.components.Driver))throw Error('needs bench-courtyard')
    g.reset(41,0)
    g.advance(2)
    const before=g.status()
    const eye=[0,1.7,4.6], target=[0,1.5,-4], orientation=[0,0,0,1]
    const stereo=[-.032,.032].map((x,i)=>({
      position:[x,0,0],orientation,tangents:[-1,1,-1,1],rect:[i*.5,0,.5,1]
    }))
    const frame=async(extra={})=>{
      const options={eye,target,alpha:1,seconds:g.tick()/60,scale:1,debug:0,jitter:false,cut:true,clearGi:true,...extra}
      // The light in the first picture after a cut is rough, so compare what it settles to.
      for(let turn=0;turn<12;turn++){
        await new Promise(requestAnimationFrame)
        if(turn)options.cut=options.clearGi=false
        if(!r.draw(g,JSON.stringify(options)))throw Error('not presented')
      }
      const pics=[]
      for(let i=0;i<(options.stereo?.length||1);i++)pics.push(await r.viewPixels(i,false))
      return pics
    }
    const difference=(a,b)=>a.map((values,i)=>{
      if(!values.length||values.length!==b[i].length)throw Error('empty or mismatched display buffers')
      let changed=0
      for(let j=0;j<values.length;j++){
        const x=values[j],y=b[i][j]
        if(!Number.isFinite(x+y))throw Error('nonfinite camera response')
        if(Math.abs(x/(1+x)-y/(1+y))>.025)changed++
      }
      return changed/values.length
    })
    await frame()
    const base=await frame()
    const look=await frame({lookPreview:{yaw:.4,pitch:.08}})
    const still=await frame()
    await frame({stereo})
    const pair=await frame({stereo})
    const lookInStereo=await frame({stereo,lookPreview:{yaw:.4}})
    const xrHands={right:{grip:{position:[0,-.1,-1.5],orientation}},
      autoTags:false,actors:[{hand:'right',id:'runner',mode:'direct'}]}
    const held=await frame({stereo,xrHands})
    const released=await frame({stereo})
    const noTick=await frame({stereo,xrHands:{...xrHands,actors:[{hand:'right',id:'runner',mode:'delta'}]}})
    const invalid=[]
    for(const options of [{lookPreview:{yaw:20}},{stereo,xrHands:{left:{aim:{position:[0,0,0],orientation:[0,0,0,2]}}}}]){
      try{await frame(options);invalid.push(null)}catch(e){invalid.push(String(e))}
    }
    const recovered=await frame({stereo})
    return {look:difference(base,look),still:difference(base,still),
      ignored:difference(pair,lookInStereo),held:difference(pair,held),
      released:difference(pair,released),noTick:difference(pair,noTick),
      recovered:difference(pair,recovered),invalid,same:before===g.status()}
  })
  console.log(JSON.stringify(result))
  assert.ok(result.same,'preview changed game status')
  assert.ok(result.look[0]>.03,'look preview did not turn the camera')
  assert.ok(result.held.every(v=>v>.01),'tracked box did not move into both eyes')
  for(const name of ['still','ignored','released','noTick','recovered']){
    assert.ok(result[name].every(v=>v<.002),name+' retained a display override')
  }
  assert.match(result.invalid[0]??'',/lookPreview/)
  assert.match(result.invalid[1]??'',/xrHands/)
},{width,height,...authored('bench-courtyard'),...opts})
