// Browser capability checks and viewport tracking shared by every exported
// page. No globals or work on import. Each function reads the environment
// it is given, so tests can pass a stand-in for `globalThis`.

// A phone: Android reports userAgentData.mobile. iOS has no such field, so a
// small screen whose primary pointer is coarse and cannot hover counts too.
// Tablets, touch laptops and desktops keep each page's earlier choice.
export function phone(env=globalThis){
  if(env.navigator?.userAgentData?.mobile===true)return true
  if(!env.matchMedia?.('(pointer:coarse) and (hover:none)')?.matches)return false
  return Math.min(env.screen?.width??Infinity,env.screen?.height??Infinity)<600
}

const browsers='a current Chrome or Edge, or Safari 26 or later'
const advice={
  insecure:{title:'Secure address needed',
    message:'This game draws with WebGPU, which browsers only allow on secure pages. Open it from an https:// address, or from localhost while testing.'},
  webgpu:{title:'WebGPU required',
    message:`This browser does not support WebGPU, which the game needs for its 3D graphics. Open it in ${browsers}, with hardware acceleration turned on.`},
  offscreen:{title:'Browser update needed',
    message:`This browser has WebGPU but cannot draw from a background thread. Update it, or open the game in ${browsers}.`},
  adapter:{title:'Graphics unavailable',
    message:'WebGPU is available, but the browser found no graphics processor it can use. Turn on hardware acceleration in the browser settings, update the graphics driver, or try another browser.'},
  lost:{title:'Graphics stopped',
    message:'The graphics processor stopped responding and could not be restarted. Reload the page to continue.'},
}
const issue=code=>({code,...advice[code]})

// Why this page cannot start a WebGPU game on `canvas`, or null when it can
// try. The adapter itself is only known later, from the worker.
export function webgpuIssue(canvas,env=globalThis){
  if(!env.isSecureContext)return issue('insecure')
  if(!env.navigator?.gpu)return issue('webgpu')
  if(typeof canvas?.transferControlToOffscreen!=='function')return issue('offscreen')
  return null
}

// Shows the game in the place of `element` beyond the life of its canvas. An
// element gives out one canvas. That one is lost with the worker that draws on
// it, and Chrome never shows it again after its graphics process has died.
// The element itself stays, as the focus, the pointer, its label and all
// listeners belong to it. It only turns invisible.
export class ShownCanvas{
  #element;#shown;#next;#opacity;#sizes
  constructor(element){this.#element=element;this.#opacity=element.style.opacity}
  // Another canvas for the worker. The last picture stays until `show`.
  renew(){
    this.#next?.remove()
    const next=this.#next=this.#element.ownerDocument.createElement('canvas')
    next.setAttribute('aria-hidden','true')
    next.style.opacity='0'
    this.#place(next)
    this.#element.before(next)
    return next.transferControlToOffscreen()
  }
  show(){
    if(!this.#next)return
    this.#shown?.remove()
    this.#shown=this.#next
    this.#next=null
    this.#shown.style.opacity=this.#opacity
    this.#element.style.opacity='0'
    if(this.#sizes)return
    this.#sizes=new ResizeObserver(()=>this.#place(this.#shown))
    this.#sizes.observe(this.#element)
    if(this.#element.parentElement)this.#sizes.observe(this.#element.parentElement)
  }
  remove(){
    this.#sizes?.disconnect()
    this.#next?.remove()
    this.#shown?.remove()
    this.#element.style.opacity=this.#opacity
  }
  #place(canvas){
    const e=this.#element,{zIndex,objectFit,objectPosition,borderRadius}=getComputedStyle(e)
    Object.assign(canvas.style,{position:'absolute',margin:'0',pointerEvents:'none',zIndex,objectFit,objectPosition,borderRadius,
      left:e.offsetLeft+'px',top:e.offsetTop+'px',width:e.offsetWidth+'px',height:e.offsetHeight+'px'})
  }
}

// Display output for Renderer.connect: the player's stored choice (auto,
// the default, presents HDR where the display has it; sdr or hdr force a
// mode) and whether the display has a high range, which the worker drawing
// the game cannot ask. A display change reaches the game through `watch`.
const outputs=['auto','sdr','hdr']
export function outputOptions(env=globalThis){
  let output='auto'
  try{const stored=env.localStorage?.getItem('game.renderer.output');if(outputs.includes(stored))output=stored}catch{}
  return {output,displayRange:env.matchMedia?.('(dynamic-range: high)')?.matches?'high':'standard'}
}
// For tests and timings: on how many threads a player built with threads computes the simulation.
// Without it, the cores decide. The game is the same with any number.
export function simulationThreads(env=globalThis){
  let n=0
  try{n=Number(env.localStorage?.getItem('game.simulation.threads'))}catch{}
  return Number.isInteger(n)&&n>0?Math.min(n,16):undefined
}
export function storeOutput(mode,env=globalThis){
  if(!outputs.includes(mode))return false
  try{env.localStorage?.setItem('game.renderer.output',mode)}catch{}
  return true
}
// Call `changed` when the window moves to a display with another range.
export function watchRange(changed,env=globalThis){
  const query=env.matchMedia?.('(dynamic-range: high)')
  query?.addEventListener?.('change',()=>changed(outputOptions(env)))
}

// The heading and text a failure screen shows: a browser or GPU cause gets
// its advice, anything else keeps the reason itself.
export function failureText(reason,fallback='Unable to continue',limit=500){
  const known=reason&&typeof reason==='object'&&reason.code&&advice[reason.code]?issue(reason.code):explainFailure(reason)
  if(known)return {...known,gpu:true}
  const text=String(reason?.message??reason??'').trim()
  return {code:'other',title:fallback,message:(text||'The game could not be loaded.').slice(0,limit),gpu:false}
}

// Advice for a failure the game reported, when its cause is the browser or
// the GPU. Anything else returns null and keeps the page's own wording.
export function explainFailure(reason){
  const text=String(reason??'')
  // The player says so itself when the graphics had worked, whatever came next.
  if(/^device_lost: /.test(text))return issue('lost')
  if(/no suitable graphics adapter|adapter (is )?(unavailable|not found)|no webgpu adapter|failed to find an? adapter/i.test(text))return issue('adapter')
  if(/device[ _]lost|device was lost/i.test(text))return issue('lost')
  if(/webgpu (is )?(not supported|unsupported|unavailable|not available)|navigator\.gpu is (undefined|null)/i.test(text))return issue('webgpu')
  return null
}

// Call `changed` after every window resize, as pages did before, and also
// when a rotation or the visual viewport changes the size without one.
// Some phones still report the old size right after a rotation, so check
// again once it has settled. Returns a function that stops watching.
export function watchViewport(changed,env=globalThis){
  let width=env.innerWidth,height=env.innerHeight
  const timers=new Set()
  const update=()=>{width=env.innerWidth;height=env.innerHeight;changed()}
  const settle=()=>{if(env.innerWidth!==width||env.innerHeight!==height)update()}
  const later=ms=>{const id=env.setTimeout(()=>{timers.delete(id);settle()},ms);timers.add(id)}
  const rotated=()=>{settle();later(150);later(500)}
  const targets=[[env,'resize',update],[env,'orientationchange',rotated],
    [env.screen?.orientation,'change',rotated],[env.visualViewport,'resize',settle]]
  for(const [target,name,listener] of targets)target?.addEventListener?.(name,listener)
  return ()=>{
    for(const [target,name,listener] of targets)target?.removeEventListener?.(name,listener)
    for(const id of timers)env.clearTimeout(id)
    timers.clear()
  }
}
