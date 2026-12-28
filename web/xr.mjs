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

import {trackedDevice,rumbleEffect} from './input.mjs'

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
export const quatFromYaw=angle=>trackedDevice('heading',{angle})
export const yawFromQuat=q=>trackedDevice('yaw',{q})
export const mulQuat=(q,r)=>trackedDevice('multiply',{q,r})
export const normalizeQuat=q=>trackedDevice('normalize',{q})
export const rotateVec=(q,v)=>trackedDevice('rotate',{q,v})
export const forwardOf=q=>trackedDevice('forward',{q})
export const applyOffset=(pose,offset={})=>trackedDevice('pose',{pose,offset})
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
// The browser owns XRSpace and XRJointPose objects. Read all available
// sensors once and let the engine calibrate and interpret the batch.
function readJoints(frame,space,hand){
  if(!hand||typeof frame?.getJointPose!=='function')return null
  const joint=name=>{
    const js=typeof hand.get==='function'?hand.get(name):hand[name]
    if(!js)return null
    try{return readPose(frame.getJointPose(js,space))}catch{return null}
  }
  return {wrist:joint('wrist'),thumbTip:joint('thumb-tip'),indexTip:joint('index-finger-tip')}
}
export function readHand(frame,space,hand,offset,pinching=false){
  return trackedDevice('hand',{hand:readJoints(frame,space,hand),offset,pinching})
}
export function readInputSources(frame,space,sources,{offset,prevHands,activeSelect,activeSqueeze}={}){
  const records=[]
  const measured=ref=>{
    try{return ref?readPose(frame.getPose(ref,space)):null}catch{return null}
  }
  if(frame&&space)for(const source of sources||[]){
    if(!source)continue
    const side=source.handedness,gp=source.gamepad
    records.push({
      side,aim:measured(source.targetRaySpace),grip:measured(source.gripSpace),
      hand:readJoints(frame,space,source.hand),pinching:prevHands?.[side]?.hand?.pinching,
      buttons:Array.from(gp?.buttons||[],b=>({value:b?.value,pressed:b?.pressed})),
      axes:Array.from(gp?.axes||[]),select:activeSelect?.has?.(source),squeezePressed:activeSqueeze?.has?.(source),
      hasHaptics:!!(gp?.hapticActuators?.[0]?.pulse||gp?.vibrationActuator?.playEffect),
    })
  }
  return trackedDevice('sources',{sources:records,offset})
}
export function buildXrHandsPreview(inputs,actors){
  if(!inputs)return undefined
  return trackedDevice('preview',{inputs,actors})??undefined
}
// Deliver a rumble cue to matching WebXR controller haptic actuators.
export function pulseSources(sources,{hand,strong=0,weak=0,ticks=1}={}){
  const [s,w,duration]=rumbleEffect({strong,weak,ticks})
  const intensity=Math.max(s,w)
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
export function anchorDiegetic(head,config,size){
  return trackedDevice('anchor',{head,config,size})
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
      this.floorOffset=trackedDevice('floor',{space:this.spaceType,height:floorOffset})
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
  snapTurn(direction,angle){
    this.yawOffset=trackedDevice('turn',{direction,angle,yaw:this.yawOffset})
    return this.yawOffset
  }
  recenter(){
    const pose=trackedDevice('recenter',{head:this.#rawHead,space:this.spaceType})
    this.originOffset=pose.origin
    this.yawOffset=pose.yawOffset
    if(this.#rawHead)this.head=applyOffset(this.#rawHead,{origin:pose.origin,yaw:pose.yawOffset})
    this.onRecenter?.(this.head)
    return {origin:pose.origin.slice(),yawOffset:pose.yawOffset}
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
