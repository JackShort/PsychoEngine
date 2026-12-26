// A WebXR session on a sealed export, with a simulated headset & 6DoF controllers:
// the page's navigator.xr and XRWebGLLayer are replaced before the player loads.
// Checks `local-floor`, stereo rendering, 6DoF controller/hand input, haptics,
// keeping VR alive across pause via the curved diegetic 3D panel, and laser-
// pointer clicking Resume inside VR without keyboard or mouse.
// REPORT names the folder scripts/author.py wrote (tests/fixtures/split.venom).
import {exercise} from '../plugins/device.mjs'

function simulate(){
  const [W,H]=[1600,800]
  // Column-major OpenGL projection for frustum edges at unit distance.
  const project=([l,r,b,t],n=.1,f=1000)=>{
    const m=new Float32Array(16)
    m[0]=2/(r-l);m[5]=2/(t-b);m[8]=(r+l)/(r-l);m[9]=(t+b)/(t-b);m[10]=-(f+n)/(f-n);m[11]=-1;m[14]=-2*f*n/(f-n)
    return m
  }
  const toTransform=(p,q)=>({
    position:{x:p[0],y:p[1],z:p[2],w:1},
    orientation:{x:q[0],y:q[1],z:q[2],w:q[3]},
  })
  const views=[
    {eye:'left',transform:toTransform([-.032,1.65,0],[0,0,0,1]),projectionMatrix:project([-1.05,.9,-1,.95])},
    {eye:'right',transform:toTransform([.032,1.65,0],[0,0,0,1]),projectionMatrix:project([-.9,1.05,-1,.95])}]
  const headTransform=toTransform([0,1.65,0],[0,0,0,1])
  const rightRaySpace={id:'right-ray'},rightGripSpace={id:'right-grip'}
  const leftWrist={id:'left-wrist'},leftThumb={id:'left-thumb'},leftIndex={id:'left-index'}
  const rightState={
    aimPos:[0.18,1.35,-0.25],aimQuat:[0,0,0,1],
    gripPos:[0.18,1.3,-0.2],gripQuat:[0,0,0,1],
    trigger:0,squeeze:0,secondary:false,axes:[0,0,0,0],
  }
  const leftHandState={pinchGap:0.06}
  const pulses=[]
  const rightSource={
    handedness:'right',
    targetRaySpace:rightRaySpace,
    gripSpace:rightGripSpace,
    gamepad:{
      get axes(){return rightState.axes},
      get buttons(){
        return [
          {pressed:rightState.trigger>=.5,value:rightState.trigger},
          {pressed:rightState.squeeze>=.5,value:rightState.squeeze},
          {pressed:false,value:0},{pressed:false,value:0},
          {pressed:false,value:0},
          {pressed:rightState.secondary,value:rightState.secondary?1:0},
        ]
      },
      hapticActuators:[{pulse(value,duration){pulses.push({value,duration});return Promise.resolve(true)}}],
    },
  }
  const leftHandSource={
    handedness:'left',
    targetRaySpace:{id:'left-ray'},
    hand:new Map([['wrist',leftWrist],['thumb-tip',leftThumb],['index-finger-tip',leftIndex]]),
  }
  class Session extends EventTarget{
    constructor(){
      super();this.ended=false;this.callbacks=new Map();this.id=0;this.frames=0
      this.inputSources=[rightSource,leftHandSource]
    }
    requestAnimationFrame(cb){this.callbacks.set(++this.id,cb);return this.id}
    cancelAnimationFrame(id){this.callbacks.delete(id)}
    updateRenderState(state){this.renderState=state}
    async requestReferenceSpace(type){headset.spaces.push(type);return {type}}
    async end(){if(!this.ended){this.ended=true;this.dispatchEvent(new Event('end'))}}
    run(time){
      if(this.ended)return
      const due=[...this.callbacks.values()];this.callbacks.clear();this.frames++
      const frame={
        getViewerPose:()=>({transform:headTransform,views}),
        getPose:s=>{
          if(s===rightRaySpace)return {transform:toTransform(rightState.aimPos,rightState.aimQuat)}
          if(s===rightGripSpace)return {transform:toTransform(rightState.gripPos,rightState.gripQuat)}
          if(s===leftHandSource.targetRaySpace)return {transform:toTransform([-0.2,1.35,-0.25],[0,0,0,1])}
          return null
        },
        getJointPose:j=>{
          if(j===leftWrist)return {transform:toTransform([-0.2,1.3,-0.2],[0,0,0,1])}
          if(j===leftThumb)return {transform:toTransform([-0.18,1.35,-0.3],[0,0,0,1])}
          if(j===leftIndex)return {transform:toTransform([-0.18+leftHandState.pinchGap,1.35,-0.3],[0,0,0,1])}
          return null
        },
      }
      for(const cb of due)cb(time,frame)
      requestAnimationFrame(t=>this.run(t))
    }
  }
  window.headset={requests:[],spaces:[],session:null,right:rightState,leftHand:leftHandState,pulses}
  Object.defineProperty(navigator,'xr',{configurable:true,value:{
    async isSessionSupported(mode){return mode==='immersive-vr'},
    async requestSession(mode,init){
      headset.requests.push([mode,init])
      const s=headset.session=new Session()
      requestAnimationFrame(t=>s.run(t))
      return s
    }}})
  window.XRWebGLLayer=class{
    constructor(session,gl,options){
      this.gl=gl;this.options=options;this.framebufferWidth=W;this.framebufferHeight=H
      this.framebuffer=gl.createFramebuffer()
      const color=gl.createRenderbuffer()
      gl.bindRenderbuffer(gl.RENDERBUFFER,color);gl.renderbufferStorage(gl.RENDERBUFFER,gl.RGBA8,W,H)
      gl.bindFramebuffer(gl.FRAMEBUFFER,this.framebuffer);gl.framebufferRenderbuffer(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.RENDERBUFFER,color)
      gl.bindFramebuffer(gl.FRAMEBUFFER,null)
      headset.layer=this
    }
    getViewport(view){return {x:view.eye==='left'?0:W/2,y:0,width:W/2,height:H}}
  }
  // Keep a copy of each picture the page uploads, rows from the top.
  const upload=WebGL2RenderingContext.prototype.texImage2D
  WebGL2RenderingContext.prototype.texImage2D=function(...a){
    const image=a.at(-1)
    if(image instanceof ImageBitmap){
      const c=new OffscreenCanvas(image.width,image.height),x=c.getContext('2d')
      x.drawImage(image,0,0)
      headset.uploaded={width:image.width,height:image.height,pixels:x.getImageData(0,0,image.width,image.height).data}
      headset.uploads=(headset.uploads||0)+1
    }
    return upload.apply(this,a)
  }
  // The layer as rows from the top, compared with the last uploaded picture.
  headset.compare=()=>{
    const {gl}=headset.layer,u=headset.uploaded
    const pixels=new Uint8Array(W*H*4)
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER,headset.layer.framebuffer)
    gl.readPixels(0,0,W,H,gl.RGBA,gl.UNSIGNED_BYTE,pixels)
    gl.bindFramebuffer(gl.FRAMEBUFFER,null)
    let flipped=0,upright=0
    for(let y=0;y<H;y++)for(let x=0;x<W;x+=7){
      const a=4*((H-1-y)*W+x),b=4*(y*W+x),c=4*(y*W+x)
      for(let k=0;k<3;k++){upright+=Math.abs(pixels[a+k]-u.pixels[b+k]);flipped+=Math.abs(pixels[c+k]-u.pixels[b+k])}
    }
    const n=H*Math.ceil(W/7)*3
    // Dark pixels where a flat 2D pause button would sit, top right of the right eye.
    let dark=0
    for(let y=0;y<100;y++)for(let x=W-140;x<W;x++){const p=4*(y*W+x);if(Math.max(u.pixels[p],u.pixels[p+1],u.pixels[p+2])<60)dark++}
    const half=(x0)=>{let s=0;for(let y=0;y<H;y+=4)for(let x=x0;x<x0+W/2;x+=4){const p=4*(y*W+x);s+=u.pixels[p]+u.pixels[p+1]+u.pixels[p+2]}return s}
    return {size:[u.width,u.height],upright:upright/n,flipped:flipped/n,dark,halves:[half(0),half(W/2)],uploads:headset.uploads}
  }
}

function aimAtPanelPoint(diegetic,px,py,vw,vh,origin){
  const rot=(q,v)=>{
    const [qx,qy,qz,qw]=q,[vx,vy,vz]=v
    const tx=2*(qy*vz-qz*vy),ty=2*(qz*vx-qx*vz),tz=2*(qx*vy-qy*vx)
    return [vx+qw*tx+(qy*tz-qz*ty),vy+qw*ty+(qz*tx-qx*tz),vz+qw*tz+(qx*ty-qy*tx)]
  }
  const u=px/vw,v=py/vh
  const right=rot(diegetic.orientation,[1,0,0])
  const up=rot(diegetic.orientation,[0,1,0])
  const back=rot(diegetic.orientation,[0,0,1])
  let target
  if(diegetic.curvatureRadius>0){
    const r=Math.max(diegetic.curvatureRadius,diegetic.width/2.4)
    const theta=(u-0.5)*(diegetic.width/r)
    const c=[diegetic.center[0]+back[0]*r,diegetic.center[1]+back[1]*r,diegetic.center[2]+back[2]*r]
    target=[0,1,2].map(i=>c[i]+right[i]*(r*Math.sin(theta))-back[i]*(r*Math.cos(theta))+up[i]*((0.5-v)*diegetic.height))
  }else{
    target=[0,1,2].map(i=>diegetic.center[i]+right[i]*((u-0.5)*diegetic.width)+up[i]*((0.5-v)*diegetic.height))
  }
  const d=[0,1,2].map(i=>target[i]-origin[i])
  const len=Math.hypot(...d)
  const dir=d.map(c=>c/len)
  if(-dir[2]<-0.9999)return [0,1,0,0]
  const q=[dir[1],-dir[0],0,1-dir[2]]
  const ql=Math.hypot(...q)
  return q.map(c=>c/ql)
}

await exercise(async({page,click,wait,phase,check,inspect,capture,reload})=>{
  await page.addInitScript(simulate)
  await reload()
  const platform=(fn,...a)=>page.evaluate(async([fn,a])=>(await import(document.querySelector('script[type=module]').src))[fn](...a),[fn,a])
  const supported=await wait(s=>s.xr?.supported===true,'simulated headset reported')
  check.equal(supported.xr.active,false)
  await click('begin')
  await phase('playing')
  const before=await wait(s=>s.metrics.presented?.views?.length===2,'split views on the page')
  check.equal(before.metrics.presented.views[0][2],640)
  await platform('enterXR')
  check.deepEqual(await page.evaluate(()=>headset.requests),[
    ['immersive-vr',{requiredFeatures:['local'],optionalFeatures:['local-floor','hand-tracking']}],
  ])
  check.deepEqual(await page.evaluate(()=>headset.spaces),['local-floor'])
  // The worker draws both eyes at the layer's size; the page copies them in.
  const open=await wait(s=>s.xr.active&&s.xr.session?.presented>=30&&s.metrics.presented?.views?.[1]?.[0]===800,'headset frames',30)
  check.equal(open.xr.space,'local-floor')
  check.deepEqual(open.metrics.presented.views,[[0,0,800,800],[800,0,800,800]])
  check.deepEqual(open.xr.session.size,[1600,800])
  check.deepEqual(open.xr.session.errors,[])
  check.deepEqual(open.xr.session.hands,{left:true,right:true})
  const layer=await page.evaluate(()=>headset.compare())
  console.log('layer',JSON.stringify(layer))
  check.deepEqual(layer.size,[1600,800])
  check(layer.upright<1,'the layer holds the picture upright: '+JSON.stringify(layer))
  check(layer.flipped>layer.upright+8,'a flipped copy would differ: '+JSON.stringify(layer))
  check.equal(layer.dark,0,'flat 2D HUD is not drawn into the headset during play')
  check(Math.abs(layer.halves[0]-layer.halves[1])<.2*layer.halves[0],'both eyes hold the scene: '+JSON.stringify(layer.halves))
  // Play continues with 6DoF WebXR controllers: right trigger thumps player one.
  const thumps=s=>(s.hud.play.stats||[]).map(v=>v.value)
  await page.evaluate(()=>{headset.right.trigger=1})
  await wait(s=>thumps(s)[0]>=1,'right controller trigger thumps player one in VR')
  await page.evaluate(()=>{headset.right.trigger=0})
  // Pressing secondary controller button (B) opens the diegetic pause panel
  // WITHOUT closing the WebXR session.
  await page.evaluate(()=>{headset.right.secondary=true})
  const paused=await wait(s=>s.phase==='paused'&&s.xr.active&&s.xr.diegetic,'diegetic pause panel opens in active VR')
  await page.evaluate(()=>{headset.right.secondary=false})
  check.equal(await page.evaluate(()=>headset.session.ended),false)
  check.equal(paused.xr.diegetic.space,'xr')
  check(paused.xr.diegetic.segments>=2,'curved diegetic panel active')
  // Aim the right controller laser pointer at the Resume button on the curved
  // diegetic panel and pull the trigger to resume gameplay with zero keyboard/mouse.
  const resumeBtn=paused.ui.semantics.find(n=>n.interactive&&!n.disabled&&/resume/i.test(n.name||n.id))
  check(resumeBtn,'diegetic pause menu exposes a Resume button')
  const vp=await page.evaluate(()=>[innerWidth,innerHeight])
  const aimQuat=aimAtPanelPoint(
    paused.xr.diegetic,
    resumeBtn.bounds.x+resumeBtn.bounds.width/2,
    resumeBtn.bounds.y+resumeBtn.bounds.height/2,
    vp[0],vp[1],
    [0.18,1.35,-0.25],
  )
  await page.evaluate(q=>{headset.right.aimQuat=q},aimQuat)
  await wait(s=>s.xr.pointer?.active===true,'laser pointer active on diegetic panel')
  await page.evaluate(()=>{headset.right.trigger=1})
  await page.waitForTimeout(80)
  await page.evaluate(()=>{headset.right.trigger=0})
  const resumed=await wait(s=>s.phase==='playing'&&s.xr.active&&!s.xr.diegetic,'laser pointer click resumed gameplay in VR')
  check.equal(await page.evaluate(()=>headset.session.ended),false)
  // Explicit exitXR closes the session and returns to page frames.
  await platform('exitXR')
  const closed=await wait(s=>!s.xr.active,'exitXR closes session')
  check(closed.xr.last.presented>=30)
  check.equal(await page.evaluate(()=>headset.session.ended),true)
  const frames=closed.metrics.frames
  await wait(s=>s.metrics.frames>frames+10&&s.metrics.presented?.views?.[0]?.[2]===640,'page frames resume')
  await capture('after-headset')
  return {layer,session:closed.xr.last,resumedPhase:resumed.phase}
})
