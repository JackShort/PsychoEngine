// WebXR stereo, 6DoF controllers, hand tracking, haptics, reference-space
// comfort (`local-floor` with `local` fallback, snap-turn, recenter), and
// diegetic 3D panel anchoring for the portable player.
//
// A session exists only on the page, while the renderer and its WebGPU device
// live in the game worker, so the WebXR/WebGPU binding cannot reach them. Each
// headset frame sends the eye poses, controller/hand inputs and optional
// diegetic panel pose to the worker, which draws every eye side by side through
// the multi-view renderer and returns the picture as an ImageBitmap. The page
// copies the newest picture into the session's WebGL layer.

const clamp=(v,lo=0,hi=1)=>Math.min(hi,Math.max(lo,Number(v)||0))
const q3=v=>(Math.round(v*1000)/1000)||0
const q4=v=>(Math.round(v*10000)/10000)||0

// Frustum edges at unit distance (left, right, bottom, top) of a WebXR
// projection matrix: column-major, OpenGL clip space, possibly off axis.
export function tangents(m){
  const a=Number(m?.[0]),b=Number(m?.[5]),c=Number(m?.[8]),d=Number(m?.[9])
  if(!(a>0&&b>0&&Number.isFinite(c)&&Number.isFinite(d)))throw Error('not a perspective projection')
  return [(c-1)/a,(c+1)/a,(d-1)/b,(d+1)/b]
}
// A layer viewport (pixels, origin bottom left) as a display rect (fractions, origin top left).
export function rect({x,y,width,height},[w,h]){
  return [x/w,(h-y-height)/h,width/w,height/h]
}
export function quatFromYaw(rad=0){
  const h=rad*.5
  return [0,Math.sin(h),0,Math.cos(h)]
}
export function yawFromQuat(q=[0,0,0,1]){
  const [x=0,y=0,z=0,w=1]=q
  const fx=-2*(x*z+w*y),fz=-(1-2*(x*x+y*y))
  if(Math.abs(fx)+Math.abs(fz)<1e-6)return 0
  return Math.atan2(-fx,-fz)
}
export function mulQuat(a,b){
  const [ax,ay,az,aw]=a,[bx,by,bz,bw]=b
  return [
    aw*bx+ax*bw+ay*bz-az*by,
    aw*by-ax*bz+ay*bw+az*bx,
    aw*bz+ax*by-ay*bx+az*bw,
    aw*bw-ax*bx-ay*by-az*bz,
  ]
}
export function normalizeQuat(q){
  const len=Math.hypot(q[0],q[1],q[2],q[3])
  return len>1e-8?[q[0]/len,q[1]/len,q[2]/len,q[3]/len]:[0,0,0,1]
}
export function rotateVec(q,v){
  const [qx,qy,qz,qw]=q,[vx,vy,vz]=v
  const tx=2*(qy*vz-qz*vy),ty=2*(qz*vx-qx*vz),tz=2*(qx*vy-qy*vx)
  return [
    vx+qw*tx+(qy*tz-qz*ty),
    vy+qw*ty+(qz*tx-qx*tz),
    vz+qw*tz+(qx*ty-qy*tx),
  ]
}
export function forwardOf(q=[0,0,0,1]){
  return rotateVec(normalizeQuat(q),[0,0,-1])
}
export function applyOffset(pose,{origin=[0,0,0],yaw=0}={}){
  if(!pose)return null
  const p=[pose.position[0]-origin[0],pose.position[1]-origin[1],pose.position[2]-origin[2]]
  if(!yaw)return {position:p,orientation:normalizeQuat(pose.orientation)}
  const qy=quatFromYaw(yaw)
  return {position:rotateVec(qy,p),orientation:normalizeQuat(mulQuat(qy,pose.orientation))}
}
export function readPose(xrPose,offset){
  const t=xrPose?.transform
  const p=t?.position,q=t?.orientation
  if(!p||!q)return null
  const pos=[Number(p.x),Number(p.y),Number(p.z)]
  const ori=[Number(q.x),Number(q.y),Number(q.z),Number(q.w)]
  if(!pos.every(Number.isFinite)||!ori.every(Number.isFinite))return null
  const raw={position:pos,orientation:ori}
  return offset?applyOffset(raw,offset):raw
}
// The renderer's `stereo` draw option for one viewer pose. Positions and
// orientations stay in the session's reference space; the worker places
// them at the game camera.
export function eyes(views,viewport,size,options={}){
  const hasOffset=!!(options.yaw||options.origin?.some(v=>v))
  const floor=Number(options.floorOffset)||0
  return views.map(view=>{
    const p=view.transform.position,q=view.transform.orientation
    const raw={position:[p.x,p.y,p.z],orientation:[q.x,q.y,q.z,q.w]}
    const pose=hasOffset?applyOffset(raw,options):raw
    const out={position:pose.position,orientation:pose.orientation,tangents:tangents(view.projectionMatrix),rect:rect(viewport(view),size)}
    if(floor)out.floorOffset=floor
    return out
  })
}
// Read WebXR Hand Tracking joints (`wrist`, `thumb-tip`, `index-finger-tip`)
// and compute normalized pinch strength with hysteresis.
const PINCH_NEAR=0.012,PINCH_FAR=0.065
export function readHand(frame,space,hand,offset,prevPinching=false){
  if(!hand||typeof frame?.getJointPose!=='function')return null
  const joint=name=>{
    const js=typeof hand.get==='function'?hand.get(name):hand[name]
    if(!js)return null
    try{return readPose(frame.getJointPose(js,space),offset)}catch{return null}
  }
  const wrist=joint('wrist'),thumbTip=joint('thumb-tip'),indexTip=joint('index-finger-tip')
  if(!wrist||!thumbTip||!indexTip)return null
  const d=Math.hypot(
    thumbTip.position[0]-indexTip.position[0],
    thumbTip.position[1]-indexTip.position[1],
    thumbTip.position[2]-indexTip.position[2],
  )
  const pinch=q3(clamp(1-(d-PINCH_NEAR)/(PINCH_FAR-PINCH_NEAR),0,1))
  const pinching=prevPinching?pinch>=0.55:pinch>=0.75
  return {wrist,thumbTip,indexTip,pinch,pinching}
}
// Read all active WebXR input sources (6DoF controllers and articulated hands)
// for the current XRFrame into plain JSON-safe snapshots.
export function readInputSources(frame,space,sources,{offset,prevHands,activeSelect,activeSqueeze}={}){
  const result={left:null,right:null,count:0}
  if(!sources||!frame||!space)return result
  for(const source of sources){
    if(!source)continue
    const side=source.handedness
    if(side!=='left'&&side!=='right')continue
    result.count++
    let aim=null,grip=null
    try{if(source.targetRaySpace)aim=readPose(frame.getPose(source.targetRaySpace,space),offset)}catch{}
    try{if(source.gripSpace)grip=readPose(frame.getPose(source.gripSpace,space),offset)}catch{}
    const hand=readHand(frame,space,source.hand,offset,!!prevHands?.[side]?.hand?.pinching)
    // Hand-only runtimes may omit targetRaySpace; derive an aim pose from wrist -> index tip.
    if(!aim&&hand){
      const w=hand.wrist.position,i=hand.indexTip.position
      const dx=i[0]-w[0],dy=i[1]-w[1],dz=i[2]-w[2]
      const len=Math.hypot(dx,dy,dz)
      const yaw=len>1e-5?Math.atan2(-dx,-dz):yawFromQuat(hand.wrist.orientation)
      aim={position:hand.indexTip.position.slice(),orientation:quatFromYaw(yaw)}
    }
    const gp=source.gamepad
    let trigger=0,squeeze=0,buttons=0,thumbstick=[0,0]
    if(gp){
      const btns=gp.buttons||[]
      const bVal=i=>clamp(btns[i]?.value??(btns[i]?.pressed?1:0),0,1)
      const bDown=i=>!!(btns[i]?.pressed||bVal(i)>=0.5)
      trigger=q3(bVal(0))
      squeeze=q3(bVal(1))
      for(let i=0;i<Math.min(btns.length,24);i++)if(bDown(i))buttons|=(1<<i)
      const ax=gp.axes||[]
      if(ax.length>=4)thumbstick=[q3(clamp(ax[2],-1,1)),q3(clamp(ax[3],-1,1))]
      else if(ax.length>=2)thumbstick=[q3(clamp(ax[0],-1,1)),q3(clamp(ax[1],-1,1))]
    }
    const select=!!(activeSelect?.has?.(source)||(buttons&1)||trigger>=0.5||hand?.pinching)
    const squeezePressed=!!(activeSqueeze?.has?.(source)||(buttons&2)||squeeze>=0.5)
    if(select)buttons|=(1<<6)
    if(squeezePressed)buttons|=(1<<7)
    const entry={
      ...(aim&&{aim}),
      ...(grip&&{grip}),
      trigger,squeeze,thumbstick,buttons,select,squeezePressed,
      ...(hand&&{hand}),
      hasHaptics:!!(gp?.hapticActuators?.[0]?.pulse||gp?.vibrationActuator?.playEffect),
    }
    result[side]=entry
  }
  return result
}
// Extract a strict presentation-only XR hand late-latch payload (`xrHands`)
// from the current WebXR frame's `inputs` snapshot. Only fresh rigid poses
// (`grip`, `aim`, `wrist`) cross to the renderer, never mutating simulation state.
export function buildXrHandsPreview(inputs,actors){
  if(!inputs||typeof inputs!=='object')return undefined
  const cleanPose=p=>{
    if(!p||!Array.isArray(p.position)||p.position.length!==3||!Array.isArray(p.orientation)||p.orientation.length!==4)return null
    const pos=p.position.map(Number),ori=p.orientation.map(Number)
    if(!pos.every(Number.isFinite)||!ori.every(Number.isFinite))return null
    return {position:pos,orientation:ori}
  }
  const cleanHand=h=>{
    if(!h||typeof h!=='object')return null
    const grip=cleanPose(h.grip)
    const aim=cleanPose(h.aim)
    const wrist=cleanPose(h.hand?.wrist??h.wrist)
    if(!grip&&!aim&&!wrist)return null
    return {...(grip&&{grip}),...(aim&&{aim}),...(wrist&&{wrist})}
  }
  const left=cleanHand(inputs.left)
  const right=cleanHand(inputs.right)
  if(!left&&!right)return undefined
  const out={...(left&&{left}),...(right&&{right})}
  if(Array.isArray(actors)&&actors.length)out.actors=actors
  return out
}
// Deliver a rumble cue to matching WebXR controller haptic actuators.
export function pulseSources(sources,{hand,strong=0,weak=0,ticks=1}={}){
  const duration=Math.round(Math.min(300,Math.max(1,Number(ticks)||1))*1000/60)
  const s=clamp(strong,0,1),w=clamp(weak,0,1),intensity=Math.max(s,w)
  let reached=0,unsupported=0
  for(const source of sources||[]){
    if(!source)continue
    if(hand&&hand!=='both'&&source.handedness!==hand)continue
    const gp=source.gamepad
    if(!gp)continue
    try{
      const actuator=gp.hapticActuators?.[0]
      if(actuator?.pulse){
        actuator.pulse(intensity,duration)?.catch?.(()=>{})
        reached++
        continue
      }
      if(gp.vibrationActuator?.playEffect){
        gp.vibrationActuator.playEffect('dual-rumble',{startDelay:0,duration,strongMagnitude:s,weakMagnitude:w})?.catch?.(()=>{})
        reached++
        continue
      }
    }catch{}
    unsupported++
  }
  return {reached,unsupported}
}
// Compute a diegetic 3D curved or planar panel pose anchored in front of `headPose`
// in the active XR reference space, keeping a level horizon.
export function anchorDiegetic(headPose,config={},viewportSize=[1280,720]){
  const distance=clamp(config.distance??1.5,0.4,8.0)
  const width=clamp(config.width??1.5,0.3,6.0)
  const aspect=(Number(viewportSize?.[1])||720)/(Number(viewportSize?.[0])||1280)
  const height=clamp(config.height??width*aspect,0.2,4.0)
  const pos=headPose?.position??[0,0,0]
  const yaw=yawFromQuat(headPose?.orientation??[0,0,0,1])
  const orientation=quatFromYaw(yaw)
  const fwd=forwardOf(orientation)
  const verticalOffset=clamp(config.verticalOffset??0,-2,2)
  const center=[
    q4(pos[0]+fwd[0]*distance),
    q4(pos[1]+verticalOffset),
    q4(pos[2]+fwd[2]*distance),
  ]
  const curvatureRadius=clamp(config.curvatureRadius??2.0,0,100)
  const segments=curvatureRadius>0?Math.max(2,Math.min(16,Math.round(config.segments??8))):1
  return {
    space:'xr',
    center,
    orientation:orientation.map(q4),
    width:q4(width),
    height:q4(height),
    curvatureRadius:q4(curvatureRadius),
    segments,
    depth:config.depth==='scene'?'scene':'always',
    twoSided:config.twoSided!==false,
  }
}
export async function support(xr=globalThis.navigator?.xr){
  let immersive=false
  try{immersive=!!await xr?.isSessionSupported?.('immersive-vr')}catch{}
  return {webxr:!!xr,immersive,webgpuBinding:typeof globalThis.XRGPUBinding==='function',layer:typeof globalThis.XRWebGLLayer==='function'}
}

// One immersive session. `render(stereo,size,time,meta)` asks the worker for a
// frame and returns an ImageBitmap, a promise of one, or null when no frame
// was drawn.
export class Stereo{
  #session;#space;#gl;#layer;#texture;#read;#image=null;#uploaded=null;#pending=false;#stopped=false
  #select=new Set();#squeeze=new Set();#rawHead=null
  constructor({render,onEnd,onRecenter,onInputSources}={}){
    this.render=render
    this.onEnd=onEnd
    this.onRecenter=onRecenter
    this.onInputSources=onInputSources
    this.frames=0;this.presented=0;this.requested=0;this.skipped=0;this.errors=[]
    this.size=[0,0]
    this.spaceType='local'
    this.floorOffset=0
    this.yawOffset=0
    this.originOffset=[0,0,0]
    this.head=null
    this.inputs={left:null,right:null,count:0}
    this.haptics={played:0,unsupported:0}
  }
  async start(xr=navigator.xr,{mode='immersive-vr',space='local-floor',floorOffset,handTracking=true,canvas}={}){
    const wantFloor=space==='local-floor'
    const optional=[]
    if(wantFloor)optional.push('local-floor')
    if(handTracking)optional.push('hand-tracking')
    const init=optional.length?{requiredFeatures:['local'],optionalFeatures:optional}:{requiredFeatures:[space]}
    try{
      this.#session=await xr.requestSession(mode,init)
    }catch(e){
      if(!optional.length)throw e
      this.#session=await xr.requestSession(mode,{requiredFeatures:['local']})
    }
    try{
      canvas??=document.createElement('canvas')
      const gl=canvas.getContext('webgl2',{xrCompatible:true,alpha:false,depth:false,antialias:false})
      if(!gl)throw Error('WebGL 2 is unavailable for the headset layer')
      this.#gl=gl
      this.#layer=new XRWebGLLayer(this.#session,gl,{antialias:false,depth:false,alpha:false})
      this.#session.updateRenderState({baseLayer:this.#layer})
      if(wantFloor){
        try{
          this.#space=await this.#session.requestReferenceSpace('local-floor')
          this.spaceType='local-floor'
        }catch{
          this.#space=await this.#session.requestReferenceSpace('local')
          this.spaceType='local'
        }
      }else{
        this.#space=await this.#session.requestReferenceSpace(space)
        this.spaceType=space
      }
      this.floorOffset=Number.isFinite(floorOffset)?Number(floorOffset):(this.spaceType==='local-floor'?1.6:0)
      this.#texture=gl.createTexture()
      this.#read=gl.createFramebuffer()
      this.size=[this.#layer.framebufferWidth,this.#layer.framebufferHeight]
    }catch(e){await this.#session.end().catch(()=>{});throw e}
    this.#session.addEventListener('selectstart',e=>{if(e?.inputSource)this.#select.add(e.inputSource)})
    this.#session.addEventListener('selectend',e=>{if(e?.inputSource)this.#select.delete(e.inputSource)})
    this.#session.addEventListener('squeezestart',e=>{if(e?.inputSource)this.#squeeze.add(e.inputSource)})
    this.#session.addEventListener('squeezeend',e=>{if(e?.inputSource)this.#squeeze.delete(e.inputSource)})
    this.#session.addEventListener('inputsourceschange',e=>{
      for(const removed of e?.removed||[]){this.#select.delete(removed);this.#squeeze.delete(removed)}
      this.onInputSources?.(this.#session.inputSources||[])
    })
    this.#session.addEventListener('end',()=>{
      this.#stopped=true;this.#select.clear();this.#squeeze.clear()
      this.#image?.close();this.#image=null;this.onEnd?.()
    })
    this.#session.requestAnimationFrame(this.#frame)
    return this
  }
  get active(){return !!this.#session&&!this.#stopped}
  get inputSources(){return this.#session?.inputSources||[]}
  async stop(){if(this.active)await this.#session.end()}
  // Comfort snap-turn: +1 turns right (-angle), -1 turns left (+angle).
  snapTurn(direction,angleRad=Math.PI/6){
    const sign=Math.sign(Number(direction)||0)
    if(!sign)return this.yawOffset
    const step=clamp(Math.abs(Number(angleRad)||Math.PI/6),0.05,Math.PI)
    let next=this.yawOffset-sign*step
    while(next>Math.PI)next-=Math.PI*2
    while(next<-Math.PI)next+=Math.PI*2
    this.yawOffset=q4(next)
    return this.yawOffset
  }
  // Recenter horizontal position and facing heading to the latest viewer pose.
  // In `local-floor` space, real floor height (Y) is preserved.
  recenter(){
    if(this.#rawHead){
      const p=this.#rawHead.position
      this.originOffset=[p[0],this.spaceType==='local'?p[1]:0,p[2]]
      this.yawOffset=q4(-yawFromQuat(this.#rawHead.orientation))
      this.head=applyOffset(this.#rawHead,{origin:this.originOffset,yaw:this.yawOffset})
    }else{
      this.originOffset=[0,0,0]
      this.yawOffset=0
    }
    this.onRecenter?.(this.head)
    return {origin:this.originOffset.slice(),yawOffset:this.yawOffset}
  }
  rumble(cue={}){
    if(!this.active)return 0
    const res=pulseSources(this.#session?.inputSources||[],cue)
    this.haptics.played+=res.reached
    this.haptics.unsupported+=res.unsupported
    return res.reached
  }
  #frame=(time,frame)=>{
    if(this.#stopped)return
    this.#session.requestAnimationFrame(this.#frame)
    this.frames++
    const pose=frame.getViewerPose(this.#space)
    const layer=this.#layer
    // Show the newest finished picture. The worker draws ahead of the
    // compositor by at most one request, so a slow frame repeats the last one.
    if(this.#image){this.#present(this.#image,layer);this.presented++}
    const offset={origin:this.originOffset,yaw:this.yawOffset,floorOffset:this.floorOffset}
    if(pose){
      const raw=readPose(pose)
      if(raw){
        this.#rawHead=raw
        this.head=applyOffset(raw,offset)
      }
    }
    const prevHands=this.inputs
    this.inputs=readInputSources(frame,this.#space,this.#session?.inputSources,{
      offset,prevHands,activeSelect:this.#select,activeSqueeze:this.#squeeze,
    })
    if(!pose||this.#pending)return
    let stereo
    try{stereo=eyes(pose.views,v=>layer.getViewport(v),this.size,offset)}
    catch(e){if(this.errors.length<8)this.errors.push(e.message);return}
    this.#pending=true;this.requested++
    const meta={head:this.head,inputs:this.inputs,space:this.spaceType,floorOffset:this.floorOffset,yawOffset:this.yawOffset}
    Promise.resolve(this.render(stereo,this.size,time,meta)).then(image=>{
      this.#pending=false
      if(!image){this.skipped++;return}
      if(this.#stopped){image.close();return}
      this.#image?.close()
      this.#image=image
    },e=>{this.#pending=false;if(this.errors.length<8)this.errors.push(String(e?.message||e))})
  }
  // Copy a side-by-side picture into the layer. ImageBitmap rows start at the
  // top and GL rows at the bottom, so the blit flips it.
  #present(image,layer){
    const gl=this.#gl
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER,this.#read)
    if(this.#uploaded!==image){
      gl.bindTexture(gl.TEXTURE_2D,this.#texture)
      gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA8,gl.RGBA,gl.UNSIGNED_BYTE,image)
      gl.framebufferTexture2D(gl.READ_FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,this.#texture,0)
      this.#uploaded=image
    }
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,layer.framebuffer)
    const [w,h]=this.size
    gl.blitFramebuffer(0,0,image.width,image.height,0,h,w,0,gl.COLOR_BUFFER_BIT,gl.LINEAR)
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER,null)
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,null)
  }
  inspect(){
    return {
      active:this.active,size:this.size,space:this.spaceType,floorOffset:this.floorOffset,yawOffset:this.yawOffset,
      frames:this.frames,requested:this.requested,presented:this.presented,skipped:this.skipped,errors:this.errors.slice(),
      hands:{left:!!this.inputs?.left,right:!!this.inputs?.right},
      haptics:{...this.haptics},
    }
  }
}
