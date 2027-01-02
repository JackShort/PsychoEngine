import {bindings,StreamPolicy} from '../runtime/display-player.mjs'
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {bootDisplay,deviceProfile,Resolution,Cadence,QualityController,QUALITY_TIERS,MAX_CANVAS_DIMENSION,shadowCacheBudget,quantizeScale,sceneSize,outputPreference} from '../../web/resolution.mjs'

test('missing GPU timestamps preserve the empty sample span and all output fields',()=>{
  const read=gpu=>{
    const res=new Resolution('standard','auto')
    for(const frame of [1,2,120,240]){
      res.update({frame,renderer:'spatial',bytes:4096,memoryBudgetMiB:256,
        device:{timestampsAvailable:false},gpu,resolveWidth:1920,resolveHeight:1080})
    }
    return {scale:res.scale,memory:res.memory,changes:res.history}
  }
  const empty=read([])
  assert.equal(empty.memory.bytes,4096)
  assert.ok(Number.isFinite(empty.scale))
  assert.deepEqual(read(null),empty)
  assert.deepEqual(read(undefined),empty)
})

test('scene output preserves automatic profile sizing and native canvas dimensions',()=>{
  assert.equal(MAX_CANVAS_DIMENSION,16384)
  for(const [w,h,dpr] of [[1536,960,2],[864,481,1.25],[412,930,3],[4096,3600,2],[1440,900,1]]){
    for(const profile of ['mobile','compact','standard','high','ultra']){
      const ratio=Math.min(dpr,2,16384/w,16384/h),low=profile==='compact'||profile==='mobile'
      const autoScale=low?Math.min(ratio,1280/w,960/h):ratio
      const auto=sceneSize(w,h,dpr,profile,'auto')
      const native=sceneSize(w,h,dpr,profile,'native')
      assert.deepEqual([auto.resolveWidth,auto.resolveHeight],[Math.round(w*autoScale),Math.round(h*autoScale)])
      assert.deepEqual([auto.width,auto.height],[Math.round(w*ratio),Math.round(h*ratio)])
      assert.deepEqual([native.resolveWidth,native.resolveHeight],[auto.width,auto.height])
      for(const mode of auto.outputResolutions){
        const shape=sceneSize(w,h,dpr,profile,mode)
        assert.deepEqual([shape.width,shape.height,shape.ratio],[auto.width,auto.height,auto.ratio])
        if(mode==='auto'||mode==='native')continue
        assert(shape.resolveHeight<shape.height)
        assert.equal(shape.resolveHeight,parseInt(mode,10))
        assert.equal(shape.resolveWidth,Math.round(shape.width*shape.resolveHeight/shape.height))
      }
    }
  }
})

test('high and ultra tiers are never clamped to 1280x960 and auto preserves 4K/5K/8K',()=>{
  for(const tier of ['standard','high','ultra']){
    // 4K display (3840x2160 @ 1x)
    const uhd=sceneSize(3840,2160,1,tier,'auto')
    assert.deepEqual([uhd.resolveWidth,uhd.resolveHeight],[3840,2160],tier+' 4K')
    // 5K Retina display (2560x1440 @ 2x)
    const fiveK=sceneSize(2560,1440,2,tier,'auto')
    assert.deepEqual([fiveK.resolveWidth,fiveK.resolveHeight],[5120,2880],tier+' 5K')
    // 8K display (3840x2160 @ 2x)
    const eightK=sceneSize(3840,2160,2,tier,'auto')
    assert.deepEqual([eightK.resolveWidth,eightK.resolveHeight],[7680,4320],tier+' 8K')
    // 16K max dimension bound (8192x4320 @ 2x -> 16384x8640)
    const sixteenK=sceneSize(8192,4320,2,tier,'auto')
    assert.deepEqual([sixteenK.width,sixteenK.height],[16384,8640],tier+' 16K')
    assert.deepEqual([sixteenK.resolveWidth,sixteenK.resolveHeight],[16384,8640],tier+' 16K resolve')
    // Resolution, Cadence and QualityController treat high/ultra as full non-low tiers.
    const res=new Resolution(tier),cad=new Cadence(tier),qc=new QualityController(tier)
    assert.equal(res.low,false,tier)
    assert.equal(cad.base,60,tier)
    assert.equal(qc.low,false,tier)
    assert.equal(qc.maxTier,QUALITY_TIERS.standard.length-1,tier)
  }
  // Compact and Mobile remain gently bounded in auto mode.
  for(const tier of ['compact','mobile']){
    const bounded=sceneSize(3840,2160,1,tier,'auto')
    assert.deepEqual([bounded.resolveWidth,bounded.resolveHeight],[1280,720],tier)
  }
})

test('output choices retain a saved preset while temporarily too small and reject malformed data',()=>{
  for(const mode of [null,undefined,0,'2160','989p','WINDOWED','native ','720P','1080p-extra',{},['540p']]){
    assert.equal(outputPreference(mode),'auto')
  }
  assert.equal(outputPreference('2880p'),'2880p')
  assert.equal(outputPreference('4320p'),'4320p')
  const grid=(w,h,mode)=>sceneSize(w,h,1,'standard',mode)
  const large=grid(3840,2160,'1440p')
  assert.deepEqual(large.outputResolutions,['auto','540p','720p','900p','1080p','1440p','native'])
  assert.deepEqual([large.resolveWidth,large.resolveHeight],[2560,1440])
  const small=grid(1200,720,'1440p')
  assert.deepEqual(small.outputResolutions,['auto','540p','1440p','native'])
  assert.deepEqual([small.resolveWidth,small.resolveHeight],[1200,720])
  assert.deepEqual(grid(1200,720,'auto').outputResolutions,['auto','540p','native'])
  assert.deepEqual(grid(7680,4320,'2160p').outputResolutions,[...large.outputResolutions.slice(0,-1),'2160p','2880p','native'])
  assert.deepEqual(grid(15360,8640,'4320p').outputResolutions,[...large.outputResolutions.slice(0,-1),'2160p','2880p','4320p','native'])
  assert.deepEqual(grid(320,240,'auto').outputResolutions,['auto','native'])
})

test('shadow cache distinguishes auto, disabled and fixed caps from bad preferences',()=>{
  for(const value of [null,undefined,'',-1,2.5,'px','00','1e4','0.3',Infinity,2**32,{},false])
    assert.equal(shadowCacheBudget(value),undefined)
  assert.equal(shadowCacheBudget('auto'),'auto')
  for(const mib of [0,4,16,23,80]){
    assert.equal(shadowCacheBudget(mib),mib)
    assert.equal(shadowCacheBudget(String(mib)),mib)
  }
})

function window(r,begin,cost,{interval=16.7,refresh=8.3,renderer='spatial',bytes=100e6,targetHz,scalableTargetBytes,sunCascadeRefresh,memoryBudgetMiB,memoryPools}={}){
   const gpu=[]
   for(let frame=begin+1;frame<=begin+32;frame++){
     r.present(frame,interval,refresh)
     if(cost!==null)gpu.push(frame,cost,...Array(10).fill(0))
   }
   return r.update({frame:begin+32,bytes,gpu,renderer,scalableTargetBytes,sunCascadeRefresh,memoryBudgetMiB,memoryPools,device:{timestampsAvailable:cost!==null}},targetHz)
}
test('a renderer opens with a scene for rays only when the settings ask for them',()=>{
  const inputs={w:1920,h:1080,dpr:1,mobile:false,cores:8}
  const opens=graphics=>bootDisplay(bindings,{...inputs,preferences:{graphics}}).traces
  for(const [reflections,wanted] of [['low',false],['medium',false],['high',true],['auto',true]])
    assert.equal(opens(JSON.stringify({reflections})),wanted,reflections)
  assert.equal(opens(null),true)
  assert.equal(opens(undefined),true)
  assert.equal(bootDisplay(bindings,inputs).traces,undefined)
})
test('only explicit Auto opts into dynamic resolution at launch and under pressure',()=>{
  const inputs={w:1920,h:1080,dpr:1,mobile:false,cores:8}
  for(const resolution of [undefined,null,NaN,0,-1,3,true,'default','bogus']){
    const initial=bootDisplay(bindings,{...inputs,preferences:{resolution}})
    assert.equal(initial.scale,1)
  }
  assert.equal(bootDisplay(bindings,inputs).scale,1)
  assert.equal(bootDisplay(bindings,{...inputs,preferences:{resolution:'auto'}}).scale,.88)
  for(const tier of ['mobile','compact','standard','high','ultra']){
    const r=new Resolution(tier)
    assert.equal(r.mode,1)
    for(let i=0;i<6;i++)window(r,i*32,56,{bytes:600e6,scalableTargetBytes:550e6,memoryBudgetMiB:256})
    assert.equal(r.scale,1)
    assert.equal(r.relief.active,false)
    assert.equal(r.history.length,0)
    assert.equal(r.configure('auto',192),true)
    const before=r.scale
    window(r,192,56)
    assert(r.scale<before)
    assert.equal(r.configure(1,224),true)
    r.retarget('standard',225)
    window(r,225,56)
    assert.equal(r.scale,1)
  }
})

test('promotion reclaims automatic depth but respects fixed cache and non-cache headroom',()=>{
  const mib=1048576
  for(const [mode,used,expected] of [['auto',16,.93],['fixed',16,.88],['auto',0,.88],['off',0,.88]]){
    const r=new Resolution('standard','auto')
    const sunCascadeRefresh={staticCache:{mode,usedBytes:used*mib}}
    for(let i=0;i<6;i++)window(r,i*32,3,{bytes:383*mib,scalableTargetBytes:48*mib,sunCascadeRefresh})
    assert.equal(r.scale,expected,mode+' '+used)
  }
})

test('full pools never lower the scale, only what is outside them does',()=>{
  const mib=1048576
  const run=(used,limit)=>{
    const r=new Resolution('standard','auto')
    const memoryPools={textures:{limit:600*mib,used:600*mib},other:{limit:limit*mib,used:used*mib}}
    for(let i=0;i<6;i++)window(r,i*32,3,{bytes:(900+used)*mib,scalableTargetBytes:90*mib,memoryPools})
    return r
  }
  assert.equal(run(150,384).scale,.93)
  const full=run(400,384)
  assert.equal(full.history.at(-1).reason,'memory')
  assert(full.scale<.88)
})

test('sustained pressure backs off and delayed samples never drive a new scale',()=>{
  const r=new Resolution('standard','auto')
  assert.equal(window(r,0,16),undefined)
  const next=window(r,32,17)
  assert.equal(next.from,.88)
  assert.equal(next.reason,'gpu')
  assert.ok(next.to<.8&&next.to>=.66)
  window(r,32,32)
  assert.equal(r.windows,0)
  for(let i=0;i<5;i++)window(r,64+i*32,5)
  assert.equal(r.scale,next.to)
  window(r,224,5)
  assert.ok(r.scale>next.to)
})
test('missing timestamps use pacing with a slow-display exception',()=>{
  const r=new Resolution('compact','auto')
  for(let i=0;i<8;i++)window(r,i*32,null,{interval:52,refresh:51})
  assert.equal(r.scale,.73)
  for(let i=8;i<20;i++)window(r,i*32,null,{interval:52,refresh:16})
  assert.equal(r.scale,.58)
  assert.equal(r.history[0].reason,'missed frames')
})
test('locked scale, planar UI and paused samples never adapt',()=>{
  const r=new Resolution('standard',.84)
  for(let i=0;i<10;i++)window(r,i*32,19,{bytes:600e6})
  assert.equal(r.scale,.84)
  assert.equal(r.configure(.3),false)
  assert.equal(r.scale,.84)
  assert.equal(r.configure('auto',320),true)
  window(r,320,17,{renderer:'planar',bytes:500e6})
  assert.equal(r.scale,.88)
  r.reset(352)
  assert.equal(window(r,352,7,{bytes:500e6,scalableTargetBytes:250e6}).reason,'memory')
  assert.equal(r.history.length,1)
})
test('reserve time for the next pixel count when presenting faster than the default',()=>{
  const regular=new Resolution('standard','auto'),high=new Resolution('standard','auto')
  for(let i=0;i<6;i++){
    window(regular,i*32,7.2,{targetHz:60})
    window(high,i*32,7.2,{targetHz:120})
  }
  assert.equal(regular.scale,.93)
  assert.equal(high.scale,.88)
  assert(high.last.promotionBudget<7.2)
  // Increasing the cadence cannot by itself force a lower scale.
  for(let i=6;i<12;i++)window(high,i*32,8.7,{targetHz:120})
  assert.equal(high.scale,.88)
  for(let i=12;i<18;i++)window(high,i*32,5,{targetHz:120})
  assert.equal(high.scale,.93)
  assert.equal(high.history[0].reason,'headroom')
  for(let i=18;i<24;i++)window(high,i*32,7.2,{targetHz:NaN})
  assert.equal(high.scale,.98)
})
test('Compact can still use full resolution on a fast display',()=>{
  const r=new Resolution('compact','auto')
  for(let i=0;i<36;i++)window(r,i*32,12,{targetHz:40})
  assert.equal(r.scale,1)
  assert.equal(r.history.length,6)
})
test('Mobile paces like Compact from a lower start and leaves the others unchanged',()=>{
  const mobile=new Resolution('mobile','auto'),compact=new Resolution('compact','auto'),standard=new Resolution('standard','auto')
  assert.equal(mobile.scale,.66)
  assert.equal(compact.scale,.73)
  assert.equal(standard.scale,.88)
  for(const key of ['low','ms','gpuBudget','memoryBudget','floor'])assert.equal(mobile[key],compact[key],key)
  assert.deepEqual([new Cadence('mobile').base,new Cadence('compact').base,new Cadence().base],[30,30,60])
})
test('quality relief activates only at scale floor under severe sustained GPU pressure',()=>{
  const r=new Resolution('standard','auto')
  assert.equal(r.shading,null)
  assert.equal(r.report().relief.active,false)
  assert.equal(r.report().relief.tier,0)
  // 100 ms that follow the pixels go to the floor in one step.
  let frame=0
  const step=(cost,opts)=>{const out=window(r,frame,cost,opts);frame+=32;return out}
  const s1=step(100)
  assert.deepEqual([s1.kind,s1.reason,s1.to],['scale','gpu far over',.5])
  assert.equal(r.shading,null)
  // Mild over-budget (16 ms > 12 ms, but <= 1.8 * 12 = 21.6 ms) NEVER triggers relief.
  for(let i=0;i<6;i++)assert.equal(step(16),undefined)
  assert.equal(r.relief.tier,0)
  assert.equal(r.shading,null)
  // Severe sustained pressure (> 21.6 ms for 2 windows) steps down the relief ladder in order.
  const expected=[
    ['no-mesh-tracing',{meshTracing:false}],
    ['no-sun-detail',{meshTracing:false,sunDetail:false}],
    ['hard-shadows',{meshTracing:false,sunDetail:false,softShadows:false,localSoftShadows:false}],
    ['no-ambient-occlusion',{meshTracing:false,sunDetail:false,softShadows:false,localSoftShadows:false,ambientOcclusion:false}],
  ]
  for(let t=0;t<expected.length;t++){
    assert.equal(step(50),undefined)
    const change=step(50)
    assert.equal(change.kind,'relief')
    assert.equal(change.reason,'gpu relief')
    assert.equal(change.fromTier,t)
    assert.equal(change.toTier,t+1)
    assert.equal(change.label,expected[t][0])
    assert.deepEqual(change.shading,expected[t][1])
    assert.deepEqual(r.shading,expected[t][1])
    assert.equal(r.scale,.5)
  }
  // Already at max tier: further pressure does not emit spurious transitions.
  for(let i=0;i<4;i++)assert.equal(step(50),undefined)
  assert.equal(r.relief.tier,4)
  assert.equal(r.report().relief.history.length,4)
  // Hysteresis band (e.g. 14 ms: below 21.6 ms demote, above 7.8 ms promote) holds steady without thrashing.
  for(let i=0;i<8;i++)assert.equal(step(14),undefined)
  assert.equal(r.relief.tier,4)
  // Headroom (< 7.8 ms for 6 windows) promotes relief back to tier 0 BEFORE promoting scale above floor.
  for(let t=4;t>0;t--){
    for(let i=0;i<5;i++)assert.equal(step(5),undefined)
    const up=step(5)
    assert.equal(up.kind,'relief')
    assert.equal(up.reason,'relief headroom')
    assert.equal(up.fromTier,t)
    assert.equal(up.toTier,t-1)
    assert.equal(r.scale,.5)
  }
  assert.equal(r.relief.tier,0)
  assert.equal(r.shading,null)
  // Only after relief is fully cleared does scale promote above 0.5.
  for(let i=0;i<5;i++)assert.equal(step(5),undefined)
  const scaleUp=step(5)
  assert.equal(scaleUp.kind,'scale')
  assert.equal(scaleUp.reason,'headroom')
  assert.equal(scaleUp.to,.55)
})
test('fixed scale, light load, missing timestamps and compact ladder obey invariants',()=>{
  // Fixed scale never activates relief even under 80 ms GPU time.
  const locked=new Resolution('standard',.66)
  for(let i=0;i<10;i++)assert.equal(window(locked,i*32,80),undefined)
  assert.equal(locked.shading,null)
  assert.equal(locked.relief.tier,0)
  // Light load (~10.9 ms, like dist/web) never touches floor or relief.
  const light=new Resolution('standard','auto')
  for(let i=0;i<12;i++)window(light,i*32,10.9)
  assert.equal(light.scale,.88)
  assert.equal(light.shading,null)
  assert.equal(light.relief.active,false)
  assert.equal(light.report().relief.history.length,0)
  // Compact ladder skips standard-only meshTracing/softShadows no-ops.
  const compact=new Resolution('compact','auto')
  assert.equal(compact.relief.maxTier,QUALITY_TIERS.low.length-1)
  let frame=0
  const cstep=cost=>{const out=window(compact,frame,cost);frame+=32;return out}
  cstep(90) // .73 -> .58 floor
  assert.equal(compact.scale,.58)
  cstep(60)
  const r1=cstep(60) // > 1.8 * 24 = 43.2 ms
  assert.equal(r1.kind,'relief')
  assert.deepEqual(r1.shading,{sunDetail:false})
  cstep(60)
  const r2=cstep(60)
  assert.deepEqual(r2.shading,{sunDetail:false,ambientOcclusion:false})
  // Switching to fixed scale clears any active relief immediately.
  assert.equal(compact.configure(.8,frame),true)
  assert.equal(compact.shading,null)
  assert.equal(compact.relief.tier,0)
  // Direct QualityController rejects untimed windows and non-floor windows.
  const qc=new QualityController('standard')
  assert.equal(qc.evaluate({frame:32,p90:80,samples:32,drops:0,memory:false,timed:false,atFloor:true,gpuBudget:12,interval:16.7}),undefined)
  assert.equal(qc.evaluate({frame:64,p90:80,samples:32,drops:0,memory:false,timed:true,atFloor:false,gpuBudget:12,interval:16.7}),undefined)
  assert.equal(qc.tier,0)
})
test('memory pressure at floor scale does not starve per-frame GPU relief windows',()=>{
  const r=new Resolution('compact','auto')
  const overMem=r.memoryBudget+16*1048576
  let frame=0,demoted=null
  // Drive per-frame updates (1 GPU sample/frame) while simultaneously over memory budget.
  for(let i=0;i<90;i++){
    frame++
    const gpu=new Float64Array(12)
    gpu[0]=frame
    gpu[1]=60
    const ch=r.update({frame,bytes:overMem,gpu,renderer:'spatial',device:{timestampsAvailable:true}},60)
    if(ch?.kind==='relief')demoted=ch
  }
  assert.equal(r.scale,r.floor)
  assert.ok(demoted,'expected relief demotion despite sustained memory pressure at floor')
  assert.equal(r.relief.tier,1)
})
// Render targets follow the pixel count, everything else stays put.
const held=(r,fixed,targets)=>({bytes:(fixed+targets*r.scale**2)*1048576,scalableTargetBytes:targets*r.scale**2*1048576})
test('memory that no scale can fit leaves the scale to the GPU',()=>{
  const r=new Resolution('standard','auto')
  let frame=0
  const run=(windows,cost)=>{for(let i=0;i<windows;i++){window(r,frame,cost*r.scale**2,held(r,510,115));frame+=32}}
  run(24,3)
  assert.equal(r.scale,1)
  assert.deepEqual([r.report().memory.over,r.report().memory.scaleCanFit],[true,false])
  run(16,100)
  assert.equal(r.scale,.5)
  assert.ok(r.relief.tier>0)
  run(120,3)
  assert.equal(r.relief.tier,0)
  assert.equal(r.scale,1)
  assert.ok(r.report().history.every(c=>c.reason!=='memory'))
})
test('memory lowers the scale until it fits and stays there on a fast GPU',()=>{
  const r=new Resolution('standard','auto')
  for(let i=0;i<60;i++)window(r,i*32,3,held(r,310,115))
  assert.deepEqual(r.report().history.map(c=>[c.to,c.reason]),[[.76,'memory']])
  assert.equal(r.last.fits,false)
  assert.equal(r.report().memory.over,false)
})
test('memory near the limit does not flap between fitting and not',()=>{
  const r=new Resolution('standard','auto')
  for(let i=0;i<200;i++)window(r,i*32,3,held(r,i%2?353:357,115))
  assert.equal(r.scale,1)
  assert.equal(r.history.filter(c=>c.reason==='memory').length,0)
})
test('the budget the renderer resolved for the game replaces the default',()=>{
  const r=new Resolution('standard','auto')
  for(let i=0;i<24;i++)window(r,i*32,3,{...held(r,510,115),memoryBudgetMiB:1024})
  assert.equal(r.scale,1)
  assert.equal(r.report().memory.over,false)
  const tight=new Resolution('standard','auto')
  window(tight,0,3,{...held(tight,510,115),memoryBudgetMiB:570})
  assert.equal(tight.history[0].reason,'memory')
})
test('Compact and Mobile still give up scale for memory that cannot fit',()=>{
  for(const profile of ['compact','mobile']){
    const r=new Resolution(profile,'auto')
    for(let i=0;i<30;i++)window(r,i*32,3,{...held(r,220,50),memoryBudgetMiB:192})
    assert.equal(r.scale,.58,profile)
    assert.equal(r.report().memory.scaleCanFit,false)
  }
})
test('quantizeScale snaps cleanly to even pixel steps and avoids micro-step resize churn',()=>{
  assert.equal(quantizeScale(0.42,1920,1080,0.50,1.0),0.50)
  assert.equal(quantizeScale(1.04,1920,1080,0.50,1.0),1.0)
  for(const raw of [0.52,0.613,0.747,0.834,0.918]){
    const q=quantizeScale(raw,1920,1080,0.50,1.0)
    assert.ok(q>=0.50&&q<=1.0,`out of range: ${q}`)
    const h=Math.round(1080*q/2)*2
    assert.equal(h%2,0)
  }
  const r=new Resolution('standard','auto',{floor:0.50,resolveWidth:1920,resolveHeight:1080})
  let frame=0
  const step=cost=>{const out=window(r,frame,cost);frame+=32;return out}
  // Sustained heavy load (15 ms there: over 12 ms budget, below 21.6 ms relief threshold) goes to the TSR 0.50 floor.
  for(let i=0;i<10;i++)step(60*r.scale**2)
  assert.equal(r.scale,0.50)
  assert.equal(r.report().floor,0.50)
  // Headroom deadband (10 ms: between promotionBudget 7.8 ms and gpuBudget 12 ms) holds steady with zero churn.
  const before=r.history.length
  for(let i=0;i<12;i++)assert.equal(step(10),undefined)
  assert.equal(r.history.length,before)
  // Sustained strong headroom (4 ms) recovers conservatively in clean steps.
  for(let i=0;i<5;i++)assert.equal(step(4),undefined)
  const up=step(4)
  assert.equal(up.kind,'scale')
  assert.equal(up.reason,'headroom')
  assert.ok(up.to>=0.54&&up.to<=0.56,`unexpected TSR recovery step: ${up.to}`)
})
// The same loads, windows and steps as in `pacing.rs`. A cost is a fixed part and one for each pixel.
test('a scale goes down at once when far over, not for one long frame, and only where it helps',()=>{
  const cases=[
    // Far over: one step to the scale that the time calls for, then calm.
    ['pixels',12,()=>[0,40],[[32,'gpu far over',.88,.5]]],
    // One frame in ten takes 300 ms, as with loading or a window that is dragged.
    ['spikes',12,()=>[0,12],[],300],
    // Work that is the same at every scale, such as a simulation.
    ['no scale helps',40,()=>[40,0],[[32,'gpu far over',.88,.5],[96,'little gain',.5,.88]]],
    ['a little too much of it',40,()=>[14,0],[[64,'gpu',.88,.76],[128,'little gain',.76,.88]]],
    // The load ends, and the scale comes back as slowly as ever.
    ['calm again',20,w=>w<4?[0,45]:[0,12],[[32,'gpu far over',.88,.5],[320,'headroom',.5,.55],[512,'headroom',.55,.6]]],
    // It comes and goes with work that no scale helps. The first time is enough.
    ['bursts',60,w=>w%10<5?[40,0]:[0,12],[[32,'gpu far over',.88,.5],[96,'little gain',.5,.88]]],
  ]
  for(const [name,windows,load,expected,spike=0] of cases){
    const r=new Resolution('standard','auto',{floor:.5,resolveWidth:2560,resolveHeight:1440})
    for(let w=0;w<windows;w++){
      const [fixed,pixels]=load(w),gpu=[]
      for(let i=1;i<=32;i++)gpu.push(w*32+i,spike&&i%10===0?spike:fixed+pixels*r.scale**2,...Array(10).fill(0))
      r.update({frame:w*32+32,bytes:100e6,gpu,renderer:'spatial',device:{timestampsAvailable:true}},60)
    }
    assert.deepEqual(r.history.map(c=>[c.frame,c.reason,c.from,c.to]),expected,name)
  }
  // Another scene or size starts without the old verdict.
  const r=new Resolution('standard','auto')
  let frame=0
  for(let i=0;i<4;i++){window(r,frame,40);frame+=32}
  assert.deepEqual([r.scale,r.report().unhelpedMs],[.88,[40,40]])
  r.reset(frame)
  assert.equal(r.report().unhelpedMs,null)
  assert.equal(window(r,frame,40).reason,'gpu far over')
})
test('asymmetric hysteresis dampens sawtooth scale chatter under oscillating borderline load',()=>{
  const r=new Resolution('standard','auto',{floor:0.50,resolveWidth:1920,resolveHeight:1080})
  let frame=0
  // Borderline workload: over budget at >= 0.80 (14.5 ms), just below initial 7.8 ms promotionBudget below 0.80 (7.2 ms).
  let changes=0
  for(let w=0;w<60;w++){
    const cost=r.scale>=0.80?14.5:7.2
    const ch=window(r,frame,cost)
    frame+=32
    if(ch?.kind==='scale')changes++
  }
  assert.ok(r.oscillations>=1,'expected oscillation detector to engage after a drop-promote-drop reversal')
  assert.ok(r.promoteWindows>=10,`expected conservative promoteWindows after reversal, got ${r.promoteWindows}`)
  assert.ok(changes<=4,`expected anti-chatter hysteresis to cap scale churn (got ${changes} changes across 60 windows)`)
  assert.ok(r.scale>=0.50&&r.scale<=0.85,`expected TSR to ride cleanly in 0.50..0.85 (got ${r.scale})`)
})

test('a desktop project preference agrees across worker and page and respects saved choices',async()=>{
  const settings=await import('../../web/resolution.mjs')
  const defaults={desktopWebQuality:'high'}
  for(const [choice,expected,extra] of [
    [null,'high',{}],['auto','standard',{}],['compact','compact',{}],['ultra','ultra',{}],
    [null,'mobile',{mobile:true}],[null,'compact',{cores:4}],[null,'compact',{w:700}]
  ]){
    const preferences=Object.freeze({quality:choice,resolution:1})
    const raw={w:2048,h:1152,dpr:1.25,cores:12,mobile:false,preferences,...extra}
    const worker=bootDisplay(bindings,raw,undefined,defaults)
    const page=settings.startupPreferences(raw,defaults)
    assert.equal(worker.profile,expected)
    assert.equal(deviceProfile(page.quality,raw.mobile,raw.w,raw.cores),expected)
    assert.equal(worker.scale,1)
    if(expected==='high'){
      assert.deepEqual([worker.resolveWidth,worker.resolveHeight],[2560,1440])
      assert.equal(bootDisplay(bindings,raw).profile,'standard')
    }
  }
})

test('worker boot and live surface use the compiled grid before any resize',()=>{
  const screen={w:1920,h:1080,dpr:3,choice:'auto',mobile:false,cores:0,mode:'auto',fixed:NaN}
  for(const [extra,profile,scale,rw,rh] of [
    [{},'standard',1,3840,2160],
    [{fixed:0},'standard',0.88,3840,2160],
    [{cores:4},'compact',1,1280,720],
    [{cores:4,fixed:0},'compact',0.73,1280,720],
    [{mobile:true,cores:12},'mobile',1,1280,720],
    [{mobile:true,cores:12,fixed:0},'mobile',0.66,1280,720],
    [{choice:'ultra',mobile:true,cores:1,mode:'1080p',fixed:0.91},'ultra',0.91,1920,1080],
    [{w:720,h:400,dpr:1.5,cores:16,mode:'4320p'},'compact',1,1080,600],
  ]){
    const raw={...screen,...extra}
    const {w,h,dpr,choice,mobile,cores,mode}=raw
    const initial=bootDisplay(bindings,raw)
    const live=sceneSize(w,h,dpr,deviceProfile(choice,mobile,w,cores),mode)
    assert.deepEqual(initial,{...live,profile,scale})
    assert.deepEqual([initial.resolveWidth,initial.resolveHeight],[rw,rh])
    assert.ok(initial.outputResolutions.includes(mode))
  }
  const stereo=sceneSize(7320,3200,3,'mobile','native',16384,true)
  assert.deepEqual([stereo.width,stereo.height],[7320,3200])
  assert.ok(stereo.resolveWidth*stereo.resolveHeight<1302000)
})

test('the exported player assigns worker lanes from the reported core count',()=>{
  const policy=new StreamPolicy()
  try{
    assert.deepEqual([0,1,2,3,4,6,8,10,12,14,64].map(n=>policy.e.pe_worker_plan(n)),
      [0,0,1,1,79,151,223,295,367,439,503])
  }finally{policy.free?.()}
})


test('page queues display callbacks and raw settings until the player is ready',async()=>{
  const page=await import('../../web/resolution.mjs?before-bindings')
  const settings=page.GraphicsSettings.fromStored('{"shadows":"medium","bloom":"invalid"}')
  const cadence=new page.Cadence('mobile',40)
  const resolution=new page.Resolution('mobile',.92)
  for(let i=0;i<32;i++)cadence.callback(1000/120)
  assert.equal(cadence.due(0,true),false)
  assert.equal(cadence.report().callbackHz,null)
  assert.doesNotThrow(()=>resolution.report())
  page.connectDisplay(bindings)
  cadence.connect()
  assert.equal(cadence.base,30)
  assert.equal(cadence.selected,40)
  assert.ok(Math.abs(cadence.report().callbackHz-120)<.001)
  assert.equal(resolution.report().scale,.92)
  assert.equal(settings.model().shadows,'medium')
  assert.deepEqual(JSON.parse(settings.toStored()),{shadows:'medium'})
  settings.load({bloom:'on',shadows:'bogus'})
  assert.deepEqual(JSON.parse(settings.toStored()),{shadows:'medium',bloom:'on'})
  resolution.retarget('ultra',32)
  cadence.retarget('ultra',32)
  assert.equal(resolution.scale,.92)
  assert.equal(cadence.selected,40)
  assert.equal(cadence.base,60)
  assert.equal(resolution.configure(0),false)
  assert.equal(cadence.configure('40'),false)
  assert.equal(resolution.mode,.92)
  assert.equal(cadence.mode,40)
})

test('stored display choices are decoded independently in the compiled player',async()=>{
  const page=await import('../../web/resolution.mjs?settings')
  const preferences={quality:'ultra',outputResolution:'2160p',antiAliasing:'fxaa',
    shadowCacheMiB:'0',resolution:.91,frameLimit:144}
  const raw={w:800,h:600,dpr:3,mobile:true,cores:2,preferences}
  const opening=page.bootDisplay(bindings,raw)
  assert.deepEqual([opening.profile,opening.scale,opening.antiAliasing],['ultra',.91,'fxaa'])
  assert.deepEqual([opening.resolveWidth,opening.resolveHeight],[1600,1200])
  assert.ok(opening.outputResolutions.includes('2160p'))
  assert.deepEqual(page.displayPreferences(preferences),{...preferences,shadowCacheMiB:0})
  const invalid={...preferences,quality:'constructor',outputResolution:'native ',frameLimit:61,
    antiAliasing:'fxaa ',shadowCacheMiB:'00'}
  assert.deepEqual(page.displayPreferences(invalid),{quality:'auto',outputResolution:'auto',frameLimit:'auto',
    antiAliasing:'tsr',shadowCacheMiB:null,resolution:.91})
  assert.equal(page.shadowCacheBudget('4294967295'),4294967295)
  assert.equal(page.shadowCacheBudget('4294967296'),undefined)
  assert.ok(Object.isFrozen(page.QUALITY_TIERS.standard[1].disabled))
  assert.ok(Object.isFrozen(page.GRAPHICS_OPTIONS.shadows))
})

test('temporary headset grids and stale dimensions leave the page fallback intact',()=>{
  const r=new Resolution('high','auto',{resolveWidth:3840,resolveHeight:2160})
  const direct=new Resolution('high','auto')
  for(let tick=1;tick<=320;tick++){
    const observed=tick<64?[2064,2208]:tick<224?[NaN,0]:[Infinity,undefined]
    if(tick===224)r.setResolveSize(2560,1440)
    const [w,h]=tick<64?observed:tick<224?[3840,2160]:[2560,1440]
    const d={frame:tick,renderer:'spatial',bytes:7,memoryBudgetMiB:16,
      gpu:[tick,tick<100?18:5,...Array(10).fill(0)]}
    const actual=r.update({...d,resolveWidth:observed[0],resolveHeight:observed[1]})
    const expected=direct.update({...d,resolveWidth:w,resolveHeight:h})
    assert.deepEqual(actual,expected)
    assert.equal(r.scale,direct.scale)
  }
})
