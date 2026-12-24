// WebXR stereo, 6DoF controllers, hand tracking, haptics, diegetic 3D panel
// anchoring, reference-space fallback (`local-floor` -> `local`), comfort
// helpers (snap-turn, recenter), and laser-pointer UI routing without a browser.
import test from 'node:test'
import assert from 'node:assert/strict'
import {
  tangents,rect,eyes,support,quatFromYaw,yawFromQuat,forwardOf,applyOffset,
  readInputSources,pulseSources,anchorDiegetic,buildXrHandsPreview,Stereo,
} from '../../web/xr.mjs'
import {connect,Haptics,XrInput,quantizeXrFrame} from '../../web/input.mjs'

// The input rules are Rust and have their own tests. Here every cue is
// accepted and sticks have no dead zone.
connect({radial:(x,y)=>[x,y],InputRules:class{
  acceptHaptics(events){return JSON.stringify(JSON.parse(events).map(e=>JSON.parse(e.detail)))}
  hapticsReached(count){this.reached=count}
}})

// An OpenGL off-axis frustum, column-major, as WebXR reports it.
function frustum(l,r,b,t,n=0.1,f=100){
  const m=new Float32Array(16)
  m[0]=2*n/(r-l);m[5]=2*n/(t-b);m[8]=(r+l)/(r-l);m[9]=(t+b)/(t-b)
  m[10]=-(f+n)/(f-n);m[11]=-1;m[14]=-2*f*n/(f-n)
  return m
}
const near=(a,b,e=1e-6)=>a.length===b.length&&a.every((v,i)=>Math.abs(v-b[i])<e)
const xrPose=(pos,ori=[0,0,0,1])=>({
  transform:{
    position:{x:pos[0],y:pos[1],z:pos[2],w:1},
    orientation:{x:ori[0],y:ori[1],z:ori[2],w:ori[3]},
  },
})

function mockController(handedness,{
  aimPos=[0.2,1.2,-0.35],aimOri=[0,0,0,1],
  gripPos=[0.2,1.18,-0.30],gripOri=[0,0,0,1],
  trigger=0,squeeze=0,axes=[0,0,0,0],primary=false,secondary=false,
  haptics=true,hand=null,
}={}){
  const pulses=[]
  const targetRaySpace={kind:'aim',handedness}
  const gripSpace=gripPos?{kind:'grip',handedness}:null
  const buttons=[
    {pressed:trigger>=0.5,value:trigger},
    {pressed:squeeze>=0.5,value:squeeze},
    {pressed:false,value:0},
    {pressed:false,value:0},
    {pressed:primary,value:primary?1:0},
    {pressed:secondary,value:secondary?1:0},
  ]
  const gamepad={
    axes,buttons,
    hapticActuators:haptics?[{pulse:(value,duration)=>{pulses.push({value,duration});return Promise.resolve(true)}}]:[],
  }
  const poses=new Map([[targetRaySpace,xrPose(aimPos,aimOri)]])
  if(gripSpace)poses.set(gripSpace,xrPose(gripPos,gripOri))
  let handMap=null
  if(hand){
    handMap=new Map([
      ['wrist',{joint:'wrist',pose:xrPose(hand.wrist,hand.ori||[0,0,0,1])}],
      ['thumb-tip',{joint:'thumb-tip',pose:xrPose(hand.thumbTip,hand.ori||[0,0,0,1])}],
      ['index-finger-tip',{joint:'index-finger-tip',pose:xrPose(hand.indexTip,hand.ori||[0,0,0,1])}],
    ])
  }
  return {
    handedness,targetRaySpace,gripSpace,gamepad,hand:handMap,pulses,poses,
  }
}

function mockFrame(controllers,views=[]){
  return {
    getViewerPose:()=>({transform:xrPose([0,1.65,0]).transform,views}),
    getPose(space){
      for(const c of controllers)if(c.poses.has(space))return c.poses.get(space)
      return null
    },
    getJointPose(joint){return joint?.pose||null},
  }
}

test('tangents recover the frustum edges of an off-axis projection',()=>{
  // A headset left eye: the edge toward the nose is narrower.
  const edges=[-1.05,0.84,-1.12,0.96]
  for(const n of [0.05,0.1,1]){
    const out=tangents(frustum(...edges.map(v=>v*n),n))
    assert(near(out,edges,1e-5),JSON.stringify(out))
  }
  assert(near(tangents(frustum(-1,1,-1,1,1)),[-1,1,-1,1]))
  for(const bad of [new Float32Array(16),[NaN,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0],null])assert.throws(()=>tangents(bad))
})

test('layer viewports become top-left display rects',()=>{
  const size=[3664,1920]
  assert.deepEqual(rect({x:0,y:0,width:1832,height:1920},size),[0,0,.5,1])
  assert.deepEqual(rect({x:1832,y:0,width:1832,height:1920},size),[.5,0,.5,1])
  // GL origin is the bottom left: the lower half is the bottom of the picture.
  assert.deepEqual(rect({x:0,y:0,width:100,height:50},[100,100]),[0,.5,1,.5])
})

test('a viewer pose becomes the renderer stereo option',()=>{
  const views=[-1,1].map(side=>({eye:side<0?'left':'right',
    transform:{position:{x:side*.032,y:1.6,z:0,w:1},orientation:{x:0,y:.2588190451,z:0,w:.9659258263}},
    projectionMatrix:frustum(-1+side*.1,1+side*.1,-1,1,1)}))
  const size=[2000,1000]
  const viewport=v=>v.eye==='left'?{x:0,y:0,width:1000,height:1000}:{x:1000,y:0,width:1000,height:1000}
  const out=eyes(views,viewport,size)
  assert.equal(out.length,2)
  assert.deepEqual(out.map(e=>e.rect),[[0,0,.5,1],[.5,0,.5,1]])
  assert.deepEqual(out[0].position,[-.032,1.6,0])
  assert.deepEqual(out[1].orientation,[0,.2588190451,0,.9659258263])
  assert(near(out[0].tangents,[-1.1,.9,-1,1],1e-5))
  // The option is plain JSON for the worker message.
  assert.deepEqual(JSON.parse(JSON.stringify(out)),out)
  // local-floor carries floorOffset cleanly.
  const floor=eyes(views,viewport,size,{floorOffset:1.6})
  assert.equal(floor[0].floorOffset,1.6)
})

test('support reports what the browser offers without starting anything',async()=>{
  assert.deepEqual(await support(undefined),{webxr:false,immersive:false,webgpuBinding:false,layer:false})
  let asked
  const xr={isSessionSupported:async mode=>{asked=mode;return true}}
  assert.equal((await support(xr)).immersive,true)
  assert.equal(asked,'immersive-vr')
  assert.equal((await support({isSessionSupported:async()=>{throw Error('blocked')}})).immersive,false)
})

test('readInputSources extracts 6DoF grip & aim poses, gamepad axes, select/squeeze, and hand pinch hysteresis',()=>{
  const q90=quatFromYaw(Math.PI/2)
  const left=mockController('left',{
    aimPos:[-0.22,1.15,-0.32],gripPos:null,
    axes:[0,0,-0.6,0.8],
    hand:{wrist:[-0.22,1.10,-0.25],thumbTip:[-0.20,1.15,-0.35],indexTip:[-0.20,1.15,-0.365]}, // 15 mm -> pinch ~0.94
  })
  const right=mockController('right',{
    aimPos:[0.25,1.22,-0.40],aimOri:q90,
    gripPos:[0.24,1.18,-0.34],gripOri:q90,
    trigger:0.82,squeeze:0.4,axes:[0,0,0.9,-0.1],primary:true,
  })
  const activeSelect=new Set([right])
  const frame=mockFrame([left,right])
  const space={type:'local-floor'}
  const sampled=readInputSources(frame,space,[left,right],{activeSelect})
  assert.equal(sampled.count,2)
  assert(near(sampled.right.aim.position,[0.25,1.22,-0.40],1e-5))
  assert(near(sampled.right.grip.position,[0.24,1.18,-0.34],1e-5))
  assert.equal(sampled.right.trigger,0.82)
  assert.equal(sampled.right.squeeze,0.4)
  assert.deepEqual(sampled.right.thumbstick,[0.9,-0.1])
  assert.equal(sampled.right.select,true)
  assert.equal((sampled.right.buttons&(1<<4))!==0,true)
  // Left hand-tracking pinch engages above 0.75.
  assert(sampled.left.hand.pinch>0.9)
  assert.equal(sampled.left.hand.pinching,true)
  assert.equal(sampled.left.select,true)

  // Move thumb & index to 35 mm (~0.566 pinch): hysteresis keeps pinching true while already pinching.
  const mid=mockController('left',{
    hand:{wrist:[-0.22,1.10,-0.25],thumbTip:[-0.20,1.15,-0.35],indexTip:[-0.20,1.15,-0.385]},
  })
  const held=readInputSources(mockFrame([mid]),space,[mid],{prevHands:sampled})
  assert(held.left.hand.pinch>=0.55&&held.left.hand.pinch<0.75)
  assert.equal(held.left.hand.pinching,true)
  // From non-pinching state, the same 35 mm distance does not trigger a pinch.
  const fresh=readInputSources(mockFrame([mid]),space,[mid],{prevHands:{left:{hand:{pinching:false}}}})
  assert.equal(fresh.left.hand.pinching,false)
})

test('pulseSources and Haptics route per-hand controller rumble to hapticActuators[0].pulse',()=>{
  const left=mockController('left')
  const right=mockController('right')
  const silent=mockController('right',{haptics:false})
  const resRight=pulseSources([left,right],{hand:'right',strong:0.8,weak:0.3,ticks:12})
  assert.deepEqual(resRight,{reached:1,unsupported:0})
  assert.equal(left.pulses.length,0)
  assert.deepEqual(right.pulses,[{value:0.8,duration:200}])

  const resBoth=pulseSources([left,right,silent],{hand:'both',strong:0.25,weak:0.6,ticks:6})
  assert.deepEqual(resBoth,{reached:2,unsupported:1})
  assert.deepEqual(left.pulses,[{value:0.6,duration:100}])
  assert.equal(right.pulses.length,2)

  // Wired through Haptics: a cue for one hand leaves the gamepads alone.
  const pads=[]
  const hub={rumble:cue=>pads.push(cue)}
  const xrSink={rumble:cue=>pulseSources([left,right],cue).reached}
  const haptics=new Haptics(hub,xrSink)
  const cue=(tick,detail)=>({tick,kind:'haptic',detail:JSON.stringify(detail)})
  haptics.events([cue(10,{hand:'left',strong:0.5,ticks:18})],10,{live:true})
  assert.equal(left.pulses.length,2)
  assert.deepEqual(left.pulses[1],{value:0.5,duration:300})
  assert.equal(haptics.rules.reached,1)
  assert.equal(pads.length,0)
  haptics.events([cue(11,{hand:'both',strong:1,ticks:6})],11,{live:true})
  assert.equal(haptics.rules.reached,3)
  assert.equal(pads.length,1)
})

test('XrInput maps 6DoF controllers, comfort snap-turn, deterministic quantization, and laser-pointer UI pause/resume',()=>{
  const fire={id:'fire',sign:1,ref:'fire+',button:0,action:true}
  const map={bindings:[fire],move:true,look:true,moveDeadzone:0.15,lookDeadzone:0.15,trigger:0.45}
  const held={}
  const queue={set:(source,{id},down)=>{held[source]=down&&id}}
  const xrIn=new XrInput()
  const routed=[]
  const snaps=[]
  const head={position:[0,1.65,0],orientation:[0,0,0,1]}

  // 1. Gameplay: left stick moves, right trigger fires, right stick snap-turns with neutral return.
  const leftCtrl=mockController('left',{axes:[0,0,0.8,-0.5]})
  const rightCtrl=mockController('right',{trigger:0.9,axes:[0,0,0.85,0]})
  const inputs1=readInputSources(mockFrame([leftCtrl,rightCtrl]),{type:'local-floor'},[leftCtrl,rightCtrl])
  const s1=xrIn.poll(
    {head,inputs:inputs1,space:'local-floor',yawOffset:0},
    map,
    {menu:false,uiActive:false,time:100,comfort:{snapTurn:true,snapAngleDeg:30,snapCooldownMs:200},onSnapTurn:(d,a)=>snaps.push([d,a])},
    queue,
    e=>routed.push(e),
  )
  assert.deepEqual(held,{'xr.right.0':'fire'})
  assert.deepEqual(s1.analog,{moveX:0.8,moveY:0.5})
  assert.deepEqual(s1.pulse,{xrSnapTurn:1})
  assert.equal(snaps.length,1)
  assert(Math.abs(snaps[0][1]-Math.PI/6)<1e-6)
  // Quantized XR payload has clean deterministic schema with no extra fields.
  assert.equal(s1.xr.space,'local-floor')
  assert.equal(s1.xr.right.hasHaptics,undefined)
  assert.deepEqual(s1.xr,quantizeXrFrame({head,inputs:inputs1,space:'local-floor',yawOffset:0}))

  // Holding right stick past deadzone does not double-snap until neutral return.
  const s2=xrIn.poll(
    {head,inputs:inputs1,space:'local-floor',yawOffset:-Math.PI/6},
    map,
    {menu:false,uiActive:false,time:500,comfort:{snapTurn:true,snapAngleDeg:30,snapCooldownMs:200},onSnapTurn:(d,a)=>snaps.push([d,a])},
    queue,
    e=>routed.push(e),
  )
  assert.equal(s2.pulse,null)
  assert.equal(snaps.length,1)

  // 2. Press secondary button (B, bit 5) to pause in VR -> routes Back gamepad event.
  const rightPause=mockController('right',{secondary:true,axes:[0,0,0,0]})
  const inputsPause=readInputSources(mockFrame([leftCtrl,rightPause]),{type:'local-floor'},[leftCtrl,rightPause])
  xrIn.poll({head,inputs:inputsPause,space:'local-floor',yawOffset:0},map,{menu:false,uiActive:false,time:600},queue,e=>routed.push(e))
  assert.deepEqual(routed.at(-1),{type:'gamepad',key:'Back'})

  // 3. In paused menu (diegetic panel open), laser pointer aims, clicks Resume, and scrolls with thumbstick!
  routed.length=0
  const aimRest=mockController('right',{aimPos:[0.2,1.25,-0.3],trigger:0,axes:[0,0,0,0.6]})
  const inputsRest=readInputSources(mockFrame([aimRest]),{type:'local-floor'},[aimRest])
  // Enter menu mode: neutral gate resets; resting trigger aims + scrolls.
  xrIn.poll({head,inputs:inputsRest,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:700},queue,e=>routed.push(e))
  assert.equal(routed[0].type,'pointermove')
  assert.equal(routed[0].xrRay.space,'xr')
  assert.equal(routed[1].type,'wheel')
  assert(routed[1].delta>0)

  routed.length=0
  const aimPress=mockController('right',{aimPos:[0.2,1.25,-0.3],trigger:0.95})
  const inputsPress=readInputSources(mockFrame([aimPress]),{type:'local-floor'},[aimPress])
  xrIn.poll({head,inputs:inputsPress,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:720},queue,e=>routed.push(e))
  assert.equal(routed.some(e=>e.type==='pointerdown'&&e.hand==='right'&&e.xrRay.space==='xr'),true)

  routed.length=0
  xrIn.poll({head,inputs:inputsRest,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:740},queue,e=>routed.push(e))
  assert.equal(routed.some(e=>e.type==='pointerup'&&e.hand==='right'&&e.xrRay.space==='xr'),true)

  // 4. Hand-pinch fallback & gaze fallback when no controllers are attached.
  routed.length=0
  xrIn.poll({head,inputs:{left:null,right:null,count:0},space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:760},queue,e=>routed.push(e))
  assert.equal(routed[0].device,'xr-gaze')
  assert.equal(routed[0].hand,'head')
  assert.deepEqual(routed[0].xrRay.direction,[0,0,-1])
})

test('anchorDiegetic places curved and planar panels 1.5 m in front of the viewer with level horizon',()=>{
  const head={position:[1.0,1.65,2.0],orientation:quatFromYaw(Math.PI/2)} // facing -X
  const curved=anchorDiegetic(head,{distance:1.5,width:1.6,curvatureRadius:2.0,segments:8},[1280,720])
  assert.equal(curved.space,'xr')
  assert(near(curved.center,[-0.5,1.65,2.0],1e-3),JSON.stringify(curved.center))
  assert.equal(curved.segments,8)
  assert.equal(curved.curvatureRadius,2)
  assert.equal(curved.depth,'always')
  assert(Math.abs(curved.height-0.9)<1e-3)

  const planar=anchorDiegetic(head,{distance:2.0,curvatureRadius:0},[1280,720])
  assert.equal(planar.segments,1)
  assert.equal(planar.curvatureRadius,0)
})

test('Stereo prefers local-floor with automatic fallback to local, supports recenter/snapTurn, and stays active across pause/resume',async()=>{
  // Build a minimal headless XR + WebGL 2 mock so Stereo runs end-to-end in Node!
  const noop=()=>{}
  const fakeGl={
    READ_FRAMEBUFFER:1,DRAW_FRAMEBUFFER:2,TEXTURE_2D:3,RGBA8:4,RGBA:5,UNSIGNED_BYTE:6,COLOR_ATTACHMENT0:7,COLOR_BUFFER_BIT:8,LINEAR:9,
    createTexture:()=>({}),createFramebuffer:()=>({}),bindFramebuffer:noop,bindTexture:noop,texImage2D:noop,framebufferTexture2D:noop,blitFramebuffer:noop,
  }
  const fakeCanvas={getContext:()=>fakeGl}
  const origLayer=globalThis.XRWebGLLayer
  globalThis.XRWebGLLayer=class{
    constructor(session,gl){this.framebufferWidth=1600;this.framebufferHeight=800;this.framebuffer={}}
    getViewport(v){return {x:v.eye==='left'?0:800,y:0,width:800,height:800}}
  }
  try{
    const createMockXr=({allowLocalFloor=true,allowOptional=true}={})=>{
      const calls=[]
      let session
      const xr={
        calls,
        async requestSession(mode,init){
          calls.push(['requestSession',mode,init])
          if(!allowOptional&&init.optionalFeatures)throw Error('unsupported optionalFeatures')
          const listeners=new Map()
          const cbs=[]
          session={
            inputSources:[],
            ended:false,
            addEventListener(type,fn){(listeners.get(type)||listeners.set(type,[]).get(type)).push(fn)},
            dispatch(type,ev){for(const fn of listeners.get(type)||[])fn(ev)},
            updateRenderState(s){this.renderState=s},
            async requestReferenceSpace(type){
              calls.push(['requestReferenceSpace',type])
              if(type==='local-floor'&&!allowLocalFloor)throw Error('local-floor unavailable')
              return {type}
            },
            requestAnimationFrame(cb){cbs.push(cb);return cbs.length},
            tick(time,frame){const due=cbs.splice(0);for(const cb of due)cb(time,frame)},
            async end(){if(!this.ended){this.ended=true;this.dispatch('end',{})}},
          }
          return session
        },
        get session(){return session},
      }
      return xr
    }

    // Case 1: local-floor supported -> uses local-floor with 1.6 m floorOffset, recenter & snapTurn update poses,
    // and pausing/resuming never closes the session.
    const xr1=createMockXr({allowLocalFloor:true})
    const seenMeta=[]
    let phase='playing'
    let recentered=0
    const stereo1=new Stereo({
      render:(eyeList,size,time,meta)=>{
        seenMeta.push({phase,eyeList,meta})
        return {width:1600,height:800,close:noop}
      },
      onRecenter:()=>{recentered++},
    })
    await stereo1.start(xr1,{canvas:fakeCanvas})
    assert.equal(stereo1.active,true)
    assert.equal(stereo1.spaceType,'local-floor')
    assert.equal(stereo1.floorOffset,1.6)
    const rightHand=mockController('right',{aimPos:[0.2,1.2,-0.3],trigger:0.9})
    xr1.session.inputSources=[rightHand]
    const views=[
      {eye:'left',transform:xrPose([-0.032,1.65,0.2],quatFromYaw(0.4)).transform,projectionMatrix:frustum(-1,0.9,-1,1,1)},
      {eye:'right',transform:xrPose([0.032,1.65,0.2],quatFromYaw(0.4)).transform,projectionMatrix:frustum(-0.9,1,-1,1,1)},
    ]
    const frameObj={
      getViewerPose:()=>({transform:xrPose([0.5,1.65,0.2],quatFromYaw(0.4)).transform,views}),
      getPose:s=>rightHand.poses.get(s)||null,
      getJointPose:()=>null,
    }
    xr1.session.tick(16,frameObj)
    await Promise.resolve()
    assert.equal(seenMeta.length,1)
    assert.equal(seenMeta[0].meta.space,'local-floor')
    assert.equal(seenMeta[0].eyeList[0].floorOffset,1.6)
    assert.equal(seenMeta[0].meta.inputs.right.trigger,0.9)

    // Recenter keeps floor height Y=1.65 while zeroing XZ and heading yaw.
    const rec=stereo1.recenter()
    assert.equal(recentered,1)
    assert.equal(rec.origin[1],0)
    assert(Math.abs(stereo1.head.position[0])<1e-4)
    assert(Math.abs(stereo1.head.position[1]-1.65)<1e-4)
    assert(Math.abs(yawFromQuat(stereo1.head.orientation))<1e-4)

    // Snap-turn rotates yawOffset by -30 degrees for right turn.
    stereo1.snapTurn(1,Math.PI/6)
    assert(Math.abs(stereo1.yawOffset+0.4+Math.PI/6)<1e-3)

    // Haptic rumble reaches right hand actuator.
    assert.equal(stereo1.rumble({hand:'right',strong:0.75,ticks:6}),1)
    assert.deepEqual(rightHand.pulses,[{value:0.75,duration:100}])

    // Pause -> render diegetic frame -> resume: session remains active throughout!
    phase='paused'
    xr1.session.tick(32,frameObj)
    await Promise.resolve()
    assert.equal(stereo1.active,true)
    phase='playing'
    xr1.session.tick(48,frameObj)
    await Promise.resolve()
    assert.equal(stereo1.active,true)
    assert.equal(seenMeta.length,3)
    await stereo1.stop()
    assert.equal(stereo1.active,false)

    // Case 2: local-floor unavailable -> automatic fallback to `local` with floorOffset 0.
    const xr2=createMockXr({allowLocalFloor:false,allowOptional:false})
    const stereo2=new Stereo({render:()=>null})
    await stereo2.start(xr2,{canvas:fakeCanvas})
    assert.equal(stereo2.active,true)
    assert.equal(stereo2.spaceType,'local')
    assert.equal(stereo2.floorOffset,0)
    assert.deepEqual(
      xr2.calls.filter(c=>c[0]==='requestReferenceSpace').map(c=>c[1]),
      ['local-floor','local'],
    )
    await stereo2.stop()
  }finally{
    if(origLayer===undefined)delete globalThis.XRWebGLLayer
    else globalThis.XRWebGLLayer=origLayer
  }
})

test('hand-pinch ray switches dominant hand and quantizeXrFrame is idempotent for deterministic replay',()=>{
  const head={position:[0,1.65,0],orientation:[0,0,0,1]}
  const makeHand=(side,pinchGap)=>mockController(side,{
    aimPos:[side==='left'?-0.2:0.2,1.3,-0.3],gripPos:null,
    hand:{
      wrist:[side==='left'?-0.2:0.2,1.25,-0.25],
      thumbTip:[side==='left'?-0.2:0.2,1.3,-0.35],
      indexTip:[side==='left'?-0.2:0.2,1.3,-0.35-pinchGap],
    },
  })
  const rightOpen=makeHand('right',0.06)
  const leftOpen=makeHand('left',0.06)
  const leftPinched=makeHand('left',0.015)
  const map={bindings:[],move:true,look:false}

  const runTrace=()=>{
    const xrIn=new XrInput()
    const events=[]
    const frames=[]
    const s1=readInputSources(mockFrame([leftOpen,rightOpen]),{type:'local-floor'},[leftOpen,rightOpen])
    frames.push(xrIn.poll({head,inputs:s1,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:10},null,e=>events.push(e)).xr)
    const s2=readInputSources(mockFrame([leftPinched,rightOpen]),{type:'local-floor'},[leftPinched,rightOpen],{prevHands:s1})
    frames.push(xrIn.poll({head,inputs:s2,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:26},null,e=>events.push(e)).xr)
    const s3=readInputSources(mockFrame([leftOpen,rightOpen]),{type:'local-floor'},[leftOpen,rightOpen],{prevHands:s2})
    frames.push(xrIn.poll({head,inputs:s3,space:'local-floor',yawOffset:0},map,{menu:true,uiActive:true,time:42},null,e=>events.push(e)).xr)
    return {events,frames}
  }

  const a=runTrace(),b=runTrace()
  assert.equal(JSON.stringify(a),JSON.stringify(b),'independent XR hand traces must match bit-for-bit')
  // Initial dominant hand is right (`xr-hand`), then left pinch switches dominant to left and fires pointerdown/pointerup.
  assert.equal(a.events[0].hand,'right')
  assert.equal(a.events[0].device,'xr-hand')
  const down=a.events.find(e=>e.type==='pointerdown')
  const up=a.events.find(e=>e.type==='pointerup')
  assert(down&&up,'left hand pinch must drive pointerdown and pointerup')
  assert.equal(down.hand,'left')
  assert.equal(down.device,'xr-hand')
  assert.equal(up.hand,'left')
  assert.equal(a.frames[1].left.hand.pinching,true)
  assert.equal(a.frames[2].left.hand.pinching,false)
  // Idempotent quantization (no -0 or rounding drift).
  const req=quantizeXrFrame({head:a.frames[1].head,inputs:{left:a.frames[1].left,right:a.frames[1].right},space:'local-floor',yawOffset:a.frames[1].yawOffset})
  assert.equal(JSON.stringify(req),JSON.stringify(a.frames[1]))
})

test('buildXrHandsPreview sanitizes fresh hand poses for presentation-only late-latching',()=>{
  assert.equal(buildXrHandsPreview(null),undefined)
  assert.equal(buildXrHandsPreview({left:null,right:null}),undefined)
  const payload=buildXrHandsPreview(
    {
      left:{
        grip:{position:[-0.25,1.2,-0.3],orientation:[0,0,0,1],extraField:99},
        trigger:0.8,
        hand:{wrist:{position:[-0.24,1.18,-0.28],orientation:[0,0,0,1]},pinch:0.9,pinching:true},
      },
      right:{
        aim:{position:[0.2,1.25,-0.35],orientation:[0,0,0,1]},
        buttons:1,
      },
    },
    [{id:'sword',hand:'right',space:'grip',mode:'delta'}],
  )
  assert.deepEqual(Object.keys(payload).sort(),['actors','left','right'])
  assert.deepEqual(Object.keys(payload.left).sort(),['grip','wrist'])
  assert.deepEqual(Object.keys(payload.left.grip).sort(),['orientation','position'])
  assert.deepEqual(Object.keys(payload.right).sort(),['aim'])
  assert.deepEqual(payload.actors,[{id:'sword',hand:'right',space:'grip',mode:'delta'}])
})
