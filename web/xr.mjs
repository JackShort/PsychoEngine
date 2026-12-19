// WebXR stereo for the portable player. A session exists only on the page,
// while the renderer and its WebGPU device live in the game worker, so the
// WebXR/WebGPU binding cannot reach them. Each headset frame therefore sends
// the eye poses to the worker, which draws every eye side by side through the
// multi-view renderer and returns the picture as an ImageBitmap. The page
// copies the newest picture into the session's WebGL layer.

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
// The renderer's `stereo` draw option for one viewer pose. Positions and
// orientations stay in the session's reference space; the worker places
// them at the game camera.
export function eyes(views,viewport,size){
  return views.map(view=>{
    const p=view.transform.position,q=view.transform.orientation
    return {position:[p.x,p.y,p.z],orientation:[q.x,q.y,q.z,q.w],tangents:tangents(view.projectionMatrix),rect:rect(viewport(view),size)}
  })
}
export async function support(xr=globalThis.navigator?.xr){
  let immersive=false
  try{immersive=!!await xr?.isSessionSupported?.('immersive-vr')}catch{}
  return {webxr:!!xr,immersive,webgpuBinding:typeof globalThis.XRGPUBinding==='function',layer:typeof globalThis.XRWebGLLayer==='function'}
}

// One immersive session. `render(stereo,size,time)` asks the worker for a
// frame and returns an ImageBitmap, a promise of one, or null when no frame
// was drawn.
export class Stereo{
  #session;#space;#gl;#layer;#texture;#read;#image=null;#uploaded=null;#pending=false;#stopped=false
  constructor({render,onEnd}={}){
    this.render=render
    this.onEnd=onEnd
    this.frames=0;this.presented=0;this.requested=0;this.skipped=0;this.errors=[]
    this.size=[0,0]
  }
  async start(xr=navigator.xr,{mode='immersive-vr',space='local',canvas}={}){
    this.#session=await xr.requestSession(mode,{requiredFeatures:[space]})
    try{
      canvas??=document.createElement('canvas')
      const gl=canvas.getContext('webgl2',{xrCompatible:true,alpha:false,depth:false,antialias:false})
      if(!gl)throw Error('WebGL 2 is unavailable for the headset layer')
      this.#gl=gl
      this.#layer=new XRWebGLLayer(this.#session,gl,{antialias:false,depth:false,alpha:false})
      this.#session.updateRenderState({baseLayer:this.#layer})
      this.#space=await this.#session.requestReferenceSpace(space)
      this.#texture=gl.createTexture()
      this.#read=gl.createFramebuffer()
      this.size=[this.#layer.framebufferWidth,this.#layer.framebufferHeight]
    }catch(e){await this.#session.end().catch(()=>{});throw e}
    this.#session.addEventListener('end',()=>{this.#stopped=true;this.#image?.close();this.#image=null;this.onEnd?.()})
    this.#session.requestAnimationFrame(this.#frame)
    return this
  }
  get active(){return !!this.#session&&!this.#stopped}
  async stop(){if(this.active)await this.#session.end()}
  #frame=(time,frame)=>{
    if(this.#stopped)return
    this.#session.requestAnimationFrame(this.#frame)
    this.frames++
    const pose=frame.getViewerPose(this.#space)
    const layer=this.#layer
    // Show the newest finished picture. The worker draws ahead of the
    // compositor by at most one request, so a slow frame repeats the last one.
    if(this.#image){this.#present(this.#image,layer);this.presented++}
    if(!pose||this.#pending)return
    let stereo
    try{stereo=eyes(pose.views,v=>layer.getViewport(v),this.size)}
    catch(e){if(this.errors.length<8)this.errors.push(e.message);return}
    this.#pending=true;this.requested++
    Promise.resolve(this.render(stereo,this.size,time)).then(image=>{
      if(!image){this.skipped++;return}
      if(this.#stopped){image.close();return}
      this.#image?.close()
      this.#image=image
    },e=>{if(this.errors.length<8)this.errors.push(String(e?.message||e))}).finally(()=>{this.#pending=false})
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
    return {active:this.active,size:this.size,frames:this.frames,requested:this.requested,presented:this.presented,skipped:this.skipped,errors:this.errors.slice()}
  }
}
