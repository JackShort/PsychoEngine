// A WebXR session on a sealed export, with a simulated headset: the page's
// navigator.xr and XRWebGLLayer are replaced before the player loads. This
// checks the page and worker path of web/xr.mjs, not a real device.
// REPORT names the folder scripts/author.py wrote (tests/fixtures/split.psy).
import {exercise} from './device.mjs'

function simulate(){
  const [W,H]=[1600,800]
  // Column-major OpenGL projection for frustum edges at unit distance.
  const project=([l,r,b,t],n=.1,f=1000)=>{
    const m=new Float32Array(16)
    m[0]=2/(r-l);m[5]=2/(t-b);m[8]=(r+l)/(r-l);m[9]=(t+b)/(t-b);m[10]=-(f+n)/(f-n);m[11]=-1;m[14]=-2*f*n/(f-n)
    return m
  }
  const views=[
    {eye:'left',transform:{position:{x:-.032,y:0,z:0},orientation:{x:0,y:0,z:0,w:1}},projectionMatrix:project([-1.05,.9,-1,.95])},
    {eye:'right',transform:{position:{x:.032,y:0,z:0},orientation:{x:0,y:0,z:0,w:1}},projectionMatrix:project([-.9,1.05,-1,.95])}]
  class Session extends EventTarget{
    constructor(){super();this.ended=false;this.callbacks=new Map();this.id=0;this.frames=0}
    requestAnimationFrame(cb){this.callbacks.set(++this.id,cb);return this.id}
    cancelAnimationFrame(id){this.callbacks.delete(id)}
    updateRenderState(state){this.renderState=state}
    async requestReferenceSpace(type){return {type}}
    async end(){if(!this.ended){this.ended=true;this.dispatchEvent(new Event('end'))}}
    run(time){
      if(this.ended)return
      const due=[...this.callbacks.values()];this.callbacks.clear();this.frames++
      for(const cb of due)cb(time,{getViewerPose:()=>({views})})
      requestAnimationFrame(t=>this.run(t))
    }
  }
  window.headset={requests:[],session:null}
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
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER,null)
    let flipped=0,upright=0
    for(let y=0;y<H;y++)for(let x=0;x<W;x+=7){
      const a=4*((H-1-y)*W+x),b=4*(y*W+x),c=4*(y*W+x)
      for(let k=0;k<3;k++){upright+=Math.abs(pixels[a+k]-u.pixels[b+k]);flipped+=Math.abs(pixels[c+k]-u.pixels[b+k])}
    }
    const n=H*Math.ceil(W/7)*3
    // Dark pixels where a drawn pause button would sit, top right of the right eye.
    let dark=0
    for(let y=0;y<100;y++)for(let x=W-140;x<W;x++){const p=4*(y*W+x);if(Math.max(u.pixels[p],u.pixels[p+1],u.pixels[p+2])<60)dark++}
    const half=(x0)=>{let s=0;for(let y=0;y<H;y+=4)for(let x=x0;x<x0+W/2;x+=4){const p=4*(y*W+x);s+=u.pixels[p]+u.pixels[p+1]+u.pixels[p+2]}return s}
    return {size:[u.width,u.height],upright:upright/n,flipped:flipped/n,dark,halves:[half(0),half(W/2)],uploads:headset.uploads}
  }
}

await exercise(async({page,click,wait,phase,check,inspect,capture,down,up,reload})=>{
  await page.addInitScript(simulate)
  await reload()
  const platform=(fn,...a)=>page.evaluate(async([fn,a])=>(await import(document.querySelector('script[type=module]').src))[fn](...a),[fn,a])
  const supported=await wait(s=>s.xr?.supported===true,'simulated headset reported')
  check.equal(supported.xr.active,false)
  // Sessions open only during play, where the 2D interface is not needed.
  await check.rejects(platform('enterXR'),/during play/)
  await click('begin')
  await phase('playing')
  const before=await wait(s=>s.metrics.presented?.views?.length===2,'split views on the page')
  check.equal(before.metrics.presented.views[0][2],640)
  await platform('enterXR')
  check.deepEqual(await page.evaluate(()=>headset.requests),[['immersive-vr',{requiredFeatures:['local']}]])
  // The worker draws both eyes at the layer's size; the page copies them in.
  const open=await wait(s=>s.xr.active&&s.xr.session?.presented>=30&&s.metrics.presented?.views?.[1]?.[0]===800,'headset frames',30)
  check.deepEqual(open.metrics.presented.views,[[0,0,800,800],[800,0,800,800]])
  check.deepEqual(open.xr.session.size,[1600,800])
  check.deepEqual(open.xr.session.errors,[])
  const layer=await page.evaluate(()=>headset.compare())
  console.log('layer',JSON.stringify(layer))
  check.deepEqual(layer.size,[1600,800])
  check(layer.upright<1,'the layer holds the picture upright: '+JSON.stringify(layer))
  check(layer.flipped>layer.upright+8,'a flipped copy would differ: '+JSON.stringify(layer))
  check.equal(layer.dark,0,'the 2D interface is not drawn into the headset')
  check(Math.abs(layer.halves[0]-layer.halves[1])<.2*layer.halves[0],'both eyes hold the scene: '+JSON.stringify(layer.halves))
  // Play continues: the keyboard still thumps player one.
  const thumps=s=>(s.hud.play.stats||[]).map(v=>v.value)
  await down('Space')
  await wait(s=>thumps(s)[0]===1,'player one thump in the headset')
  await up('Space')
  // Pausing leaves the headset and the page draws again.
  await page.keyboard.press('Escape')
  const paused=await wait(s=>s.phase==='paused'&&!s.xr.active,'pause ends the session')
  check(paused.xr.last.presented>=30)
  check.equal(await page.evaluate(()=>headset.session.ended),true)
  const frames=paused.metrics.frames
  await wait(s=>s.metrics.frames>frames+10&&s.metrics.presented?.views?.[0]?.[2]===640,'page frames resume')
  await capture('after-headset')
  return {layer,session:paused.xr.last}
})
