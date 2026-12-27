// Browser pacing policy. Decisions affect only spatial render targets and
// optional shading relief in auto mode. Never change the projection, sampling
// budget, population, clock or UI scale.
const clamp=(v,min,max)=>Math.max(min,Math.min(max,v))
export const ANTI_ALIASING_MODES=Object.freeze(['tsr','fxaa','off'])
export const QUALITY_MODES=Object.freeze(['auto','mobile','compact','standard','high','ultra'])
export const GRAPHICS_OPTIONS=Object.freeze({
  shadows:Object.freeze(['auto','low','medium','high']),
  ambientOcclusion:Object.freeze(['auto','off','low','high']),
  reflections:Object.freeze(['auto','low','medium','high']),
  geometry:Object.freeze(['auto','low','medium','high']),
  surfaceDetail:Object.freeze(['auto','low','medium','high']),
  postProcess:Object.freeze(['auto','low','medium','high']),
  bloom:Object.freeze(['auto','off','on']),
  motionBlur:Object.freeze(['auto','off','on']),
  depthOfField:Object.freeze(['auto','off','on']),
  outerSunCascade:Object.freeze(['auto','off','on']),
  distantCasterLod:Object.freeze(['auto','off','on']),
  extendedLightGrid:Object.freeze(['auto','off','on']),
  tsrSharpening:Object.freeze(['auto','off','on']),
})
const GRAPHICS_KEYS=Object.freeze(Object.keys(GRAPHICS_OPTIONS))
const TOGGLE_KEYS=new Set(['bloom','motionBlur','depthOfField','outerSunCascade','distantCasterLod','extendedLightGrid','tsrSharpening'])
export class GraphicsSettings {
  constructor(initial=null){
    this.reset()
    if(initial&&typeof initial==='object')this.load(initial)
  }
  reset(){
    for(const key of GRAPHICS_KEYS)this[key]='auto'
  }
  get customized(){
    return GRAPHICS_KEYS.some(key=>this[key]!=='auto')
  }
  load(obj){
    for(const key of GRAPHICS_KEYS){
      const v=obj?.[key]
      if(typeof v==='string'&&GRAPHICS_OPTIONS[key].includes(v))this[key]=v
    }
  }
  static fromStored(text){
    const g=new GraphicsSettings()
    if(typeof text!=='string'||!text)return g
    try{
      const parsed=JSON.parse(text)
      if(parsed&&typeof parsed==='object'&&!Array.isArray(parsed))g.load(parsed)
    }catch{}
    return g
  }
  toStored(){
    if(!this.customized)return null
    const out={}
    for(const key of GRAPHICS_KEYS)if(this[key]!=='auto')out[key]=this[key]
    return JSON.stringify(out)
  }
  applyPatch(patch){
    if(!patch||typeof patch!=='object'||Array.isArray(patch))throw Error('Expected a graphics settings object')
    const next={}
    for(const key of GRAPHICS_KEYS)next[key]=this[key]
    if(patch.reset!==undefined){
      if(typeof patch.reset!=='boolean')throw Error('Expected boolean for graphics.reset')
      if(patch.reset)for(const key of GRAPHICS_KEYS)next[key]='auto'
    }
    for(const [key,raw] of Object.entries(patch)){
      if(key==='reset')continue
      const choices=GRAPHICS_OPTIONS[key]
      if(!choices)throw Error('Unknown graphics setting '+key)
      let value=raw
      if(TOGGLE_KEYS.has(key)&&typeof raw==='boolean')value=raw?'on':'off'
      if(typeof value!=='string'||!choices.includes(value)){
        throw Error('Expected '+key+' to be '+choices.join(', '))
      }
      next[key]=value
    }
    for(const key of GRAPHICS_KEYS)this[key]=next[key]
    return this.model()
  }
  model(){
    const out={}
    for(const key of GRAPHICS_KEYS)out[key]=this[key]
    out.customized=this.customized
    return out
  }
  compile(relief=null){
    const shading={}
    if(relief&&typeof relief==='object'){
      for(const [key,value] of Object.entries(relief)){
        let allow=true
        if(key==='meshTracing'||key==='glossyPass'||key==='refraction')allow=this.reflections==='auto'
        else if(key==='sunDetail'||key==='softShadows'||key==='localSoftShadows'||key==='shadowCascades'||key==='localShadowMaps')allow=this.shadows==='auto'
        else if(key==='ambientOcclusion'||key==='ambientOcclusionQuality')allow=this.ambientOcclusion==='auto'
        if(allow)shading[key]=value
      }
    }
    if(this.shadows==='low'){
      shading.shadowCascades=false;shading.sunDetail=false;shading.softShadows=false;shading.localSoftShadows=false;shading.localShadowMaps=false
    }else if(this.shadows==='medium'){
      shading.shadowCascades=true;shading.sunDetail=false;shading.softShadows=false;shading.localSoftShadows=false;shading.localShadowMaps=true
    }else if(this.shadows==='high'){
      shading.shadowCascades=true;shading.sunDetail=true;shading.softShadows=true;shading.localSoftShadows=true;shading.localShadowMaps=true
    }
    if(this.ambientOcclusion==='off'){
      shading.ambientOcclusion=false
    }else if(this.ambientOcclusion==='low'){
      shading.ambientOcclusion=true;shading.ambientOcclusionQuality='low'
    }else if(this.ambientOcclusion==='high'){
      shading.ambientOcclusion=true;shading.ambientOcclusionQuality='high'
    }
    if(this.reflections==='low'){
      shading.meshTracing=false;shading.refraction=false
    }else if(this.reflections==='medium'){
      shading.meshTracing=false;shading.refraction=true
    }else if(this.reflections==='high'){
      shading.meshTracing=true;shading.glossyPass=true;shading.refraction=true
    }
    if(this.surfaceDetail==='low'){
      for(const k of ['parallax','decals','decalMaps','subsurface','strands','layerBlend','wrinkles','anisotropy'])shading[k]=false
    }else if(this.surfaceDetail==='medium'){
      for(const k of ['parallax','strands','wrinkles'])shading[k]=false
      for(const k of ['decals','decalMaps','subsurface','layerBlend','anisotropy'])shading[k]=true
    }else if(this.surfaceDetail==='high'){
      for(const k of ['parallax','decals','decalMaps','subsurface','strands','layerBlend','wrinkles','anisotropy'])shading[k]=true
    }
    if(this.postProcess==='low'){
      shading.bloom=false;shading.motionBlur=false;shading.depthOfField=false;shading.tsrSharpening=false
    }else if(this.postProcess==='medium'){
      shading.bloom=true;shading.motionBlur=false;shading.depthOfField=false;shading.tsrSharpening=true
    }else if(this.postProcess==='high'){
      shading.bloom=true;shading.motionBlur=true;shading.depthOfField=true;shading.tsrSharpening=true
    }
    for(const key of TOGGLE_KEYS){
      if(this[key]==='off')shading[key]=false
      else if(this[key]==='on')shading[key]=true
    }
    const clusterErrorScale=this.geometry==='low'?3.0:this.geometry==='medium'?1.75:this.geometry==='high'?1.0:null
    return {shading:Object.keys(shading).length?shading:null,clusterErrorScale}
  }
}
const heights=[540,720,900,1080,1440,2160,2880,4320]
const outputs=['auto',...heights.map(h=>h+'p'),'native']
export const outputPreference=value=>outputs.includes(value)?value:'auto'

export const MAX_CANVAS_DIMENSION=16384
// The page and UI keep the full canvas. The scene resolves to a separate
// pixel grid, with the existing profile budget in Auto. Render scale applies
// *inside* this grid. Keep the saved choice through temporary resizes.
export function sceneSize(w,h,pixelRatio,profile,mode,maxDimension=MAX_CANVAS_DIMENSION){
  const limit=Number.isFinite(maxDimension)&&maxDimension>=64?Math.floor(maxDimension):MAX_CANVAS_DIMENSION
  const ratio=Math.min(pixelRatio||1,2,limit/w,limit/h)
  const width=Math.round(w*ratio),height=Math.round(h*ratio)
  const low=profile==='compact'||profile==='mobile'
  const auto=low?Math.min(ratio,1280/w,960/h):ratio
  const selected=outputPreference(mode)
  const outputResolutions=outputs.filter(key=>key==='auto'||key==='native'||key===selected||parseInt(key,10)<height)
  let resolveWidth=Math.round(w*auto),resolveHeight=Math.round(h*auto)
  if(selected!=='auto'){
    resolveHeight=selected==='native'?height:Math.min(height,parseInt(selected,10))
    resolveWidth=Math.round(width*resolveHeight/height)
  }
  return {width,height,ratio,outputResolutions,resolveWidth:clamp(resolveWidth,64,width),resolveHeight:clamp(resolveHeight,48,height)}
}
// Quantize a spatial scale to clean even internal pixel dimensions so dynamic
// TSR scaling never thrashes Targets on sub-step scale chatter.
export function quantizeScale(scale,resolveWidth=0,resolveHeight=0,floor=.5,ceiling=1){
  const clamped=clamp(scale,floor,ceiling)
  if(clamped<=floor+1e-6)return floor
  if(clamped>=ceiling-1e-6)return ceiling
  if(resolveWidth>=16&&resolveHeight>=16){
    const h=Math.max(8,Math.round(resolveHeight*clamped/2)*2)
    return clamp(Math.round((h/resolveHeight)*100)/100,floor,ceiling)
  }
  return Math.round(clamped*100)/100
}
function sameEvenGrid(a,b,resolveWidth,resolveHeight){
  if(!(resolveWidth>=16&&resolveHeight>=16))return false
  const even=(dim,s)=>Math.max(8,Math.round(dim*s/2)*2)
  return even(resolveWidth,a)===even(resolveWidth,b)&&even(resolveHeight,a)===even(resolveHeight,b)
}
// Preserve a deliberate zero. Invalid or missing preferences must never turn
// the pool off through Number(null) or enable an accidental oversized cache.
export function shadowCacheBudget(value){
  if(value==='auto')return value
  if(typeof value==='string'&&/^(0|[1-9]\d*)$/.test(value))value=Number(value)
  return Number.isInteger(value)&&value>=0&&value<=0xffffffff?value:undefined
}
// Ordered optional shading relief steps, least noticeable first. Activated only
// in auto mode once adaptive scale is already at its floor and GPU p90 stays
// persistently far over budget. Compact/Mobile already omit meshTracing and
// soft shadows, so their ladder skips those no-op steps.
export const QUALITY_TIERS={
  standard:[
    {label:'full',disabled:[],shading:{}},
    {label:'no-mesh-tracing',disabled:['meshTracing'],shading:{meshTracing:false}},
    {label:'no-sun-detail',disabled:['meshTracing','sunDetail'],shading:{meshTracing:false,sunDetail:false}},
    {label:'hard-shadows',disabled:['meshTracing','sunDetail','softShadows','localSoftShadows'],shading:{meshTracing:false,sunDetail:false,softShadows:false,localSoftShadows:false}},
    {label:'no-ambient-occlusion',disabled:['meshTracing','sunDetail','softShadows','localSoftShadows','ambientOcclusion'],shading:{meshTracing:false,sunDetail:false,softShadows:false,localSoftShadows:false,ambientOcclusion:false}},
  ],
  low:[
    {label:'full',disabled:[],shading:{}},
    {label:'no-sun-detail',disabled:['sunDetail'],shading:{sunDetail:false}},
    {label:'no-ambient-occlusion',disabled:['sunDetail','ambientOcclusion'],shading:{sunDetail:false,ambientOcclusion:false}},
  ],
}
export class QualityController {
  constructor(profile='standard',{demoteRatio=1.8,demoteWindows=2,promoteWindows=6}={}){
    this.low=profile==='compact'||profile==='mobile'
    this.tiers=this.low?QUALITY_TIERS.low:QUALITY_TIERS.standard
    this.demoteRatio=demoteRatio
    this.demoteWindows=demoteWindows
    this.promoteWindows=promoteWindows
    this.tier=0
    this.history=[]
    this.clear()
  }
  get maxTier(){return this.tiers.length-1}
  get active(){return this.tier>0}
  get label(){return this.tiers[this.tier].label}
  get disabled(){return this.tiers[this.tier].disabled}
  get shading(){return this.tier>0?{...this.tiers[this.tier].shading}:null}
  resetWindow(){
    this.slow=0
    this.fast=0
  }
  clear(){
    this.tier=0
    this.last=null
    this.resetWindow()
  }
  evaluate({frame,p90,samples,drops,memory,timed,atFloor,gpuBudget,interval}){
    if(!timed||!atFloor){
      this.resetWindow()
      return
    }
    const demoteBudget=gpuBudget*this.demoteRatio
    const promoteBudget=Math.min(gpuBudget*.65,interval*.88)
    this.last={frame,p90,samples,drops,memory,demoteBudget,promoteBudget,tier:this.tier,label:this.label}
    if(p90>demoteBudget){
      this.slow++;this.fast=0
    }else if(this.tier>0&&!memory&&p90<promoteBudget&&(drops===null||drops<.04)){
      this.fast++;this.slow=0
    }else{
      this.resetWindow()
    }
    let next=this.tier,reason=null
    if(this.slow>=this.demoteWindows&&this.tier<this.maxTier){
      next=this.tier+1;reason='gpu relief'
    }else if(this.fast>=this.promoteWindows&&this.tier>0){
      next=this.tier-1;reason='relief headroom'
    }
    if(next===this.tier)return
    const fromTier=this.tier,fromLabel=this.tiers[fromTier].label
    this.tier=next
    this.resetWindow()
    const entry=this.tiers[this.tier]
    const change={kind:'relief',frame,p90,samples,drops,memory,demoteBudget,promoteBudget,
      fromTier,toTier:this.tier,fromLabel,toLabel:entry.label,label:entry.label,
      disabled:entry.disabled.slice(),shading:{...entry.shading},reason}
    this.history.push(change)
    if(this.history.length>32)this.history.shift()
    return change
  }
  report(){
    return {active:this.active,tier:this.tier,maxTier:this.maxTier,label:this.label,
      disabled:this.disabled.slice(),shading:{...this.tiers[this.tier].shading},
      demoteRatio:this.demoteRatio,last:this.last,history:this.history.slice()}
  }
}
// The lowest automatic scale, as in crates/desktop/src/pacing.rs. Half the size
// with every feature looks more like the full picture than two thirds without
// traced light, which is the first thing to go at the floor.
const FLOOR=low=>low?.58:.5
// A reading over this many times the budget lowers the scale after one window.
const FAR=1.5
// Lowering has to save at least this part of what fewer pixels could save.
const WORTH=.25
// Loads this many times apart count as alike.
const ALIKE=1.25
// Windows within the budget after which a load that no scale helps is forgotten.
const FORGET_WINDOWS=24
export class Resolution {
  constructor(profile='standard',mode='auto',options={}){
    // Mobile paces like Compact and starts lower. The renderer also caps its
    // internal size at 960 x 540 pixels in that tier.
    this.low=profile==='compact'||profile==='mobile'
    this.ms=1000/(this.low?30:60)
    this.gpuBudget=this.low?24:12
    // Until the renderer reports the budget it resolved for this game.
    this.memoryBudget=(this.low?192:384)*1048576
    this.floor=typeof options.floor==='number'&&options.floor>=.46&&options.floor<=.95?options.floor:FLOOR(this.low)
    this.start=profile==='mobile'?.66:this.low?.73:.88
    this.scale=this.start
    this.resolveWidth=options.resolveWidth||0
    this.resolveHeight=options.resolveHeight||0
    this.history=[]
    this.mode='auto'
    this.relief=new QualityController(profile)
    this.memory=null
    this.memoryStuck=false
    this.lastDirection=0
    this.oscillations=0
    this.pressureCeiling=null
    this.stableWindows=0
    this.lastChangeFrame=-1000
    this.reset()
    this.configure(mode)
  }
  get shading(){
    return this.mode==='auto'?this.relief.shading:null
  }
  get promoteWindows(){
    return 6+Math.min(this.oscillations,3)*4
  }
  setResolveSize(width,height){
    this.resolveWidth=Number.isFinite(width)&&width>=16?Math.round(width):0
    this.resolveHeight=Number.isFinite(height)&&height>=16?Math.round(height):0
  }
  reboundMargin(){
    return this.oscillations>0?Math.max(.72,1-this.oscillations*.10):1
  }
  // Start over after a pause, another size or another scene.
  reset(frame=0){
    // Where the scale stood before it was lowered, to tell what that saved.
    this.trial=null
    // The least and the greatest load that a lower scale did not help.
    this.unhelped=null
    this.calm=0
    this.restart(frame)
  }
  // Wait for frames that were drawn after this one.
  restart(frame){
    this.boundary=frame
    this.seen=frame
    this.windows=this.fast=this.slow=0
    this.gpu=[]
    this.intervals=[]
    this.last=null
    this.relief?.resetWindow()
  }
  retarget(profile='standard',frame=0){
    this.low=profile==='compact'||profile==='mobile'
    this.ms=1000/(this.low?30:60)
    this.gpuBudget=this.low?24:12
    this.memoryBudget=(this.low?192:384)*1048576
    this.floor=FLOOR(this.low)
    this.start=profile==='mobile'?.66:this.low?.73:.88
    if(this.mode==='auto')this.scale=this.start
    this.relief=new QualityController(profile)
    this.memory=null
    this.memoryStuck=false
    this.lastDirection=0
    this.oscillations=0
    this.pressureCeiling=null
    this.stableWindows=0
    this.lastChangeFrame=frame-1000
    this.reset(frame)
  }
  configure(mode,frame=0){
    if(mode==='auto'){
      this.mode='auto'
      this.scale=this.start
    }else if(typeof mode==='number'&&Number.isFinite(mode)&&mode>=.46&&mode<=2){
      this.mode=this.scale=mode
    }else return false
    this.memory=null
    this.memoryStuck=false
    this.lastDirection=0
    this.oscillations=0
    this.pressureCeiling=null
    this.stableWindows=0
    this.lastChangeFrame=frame-1000
    this.relief?.clear()
    this.reset(frame)
    return true
  }
  present(id,interval,refresh){
    if(this.mode!=='auto'||id<=this.boundary+2||!Number.isFinite(interval)||interval<=0)return
    // Avoid treating an inherently slower display as excessive GPU work.
    if(refresh<=this.ms*1.2&&interval<250)this.intervals.push(interval)
    if(this.intervals.length>96)this.intervals.shift()
  }
  // Whether memory may set the scale. Only the scene's own targets shrink with
  // it, so when even the floor would not fit, a lower scale costs sharpness
  // and leaves the game over budget. Compact and Mobile still take what little
  // it frees, because their devices are the likeliest to run out.
  weigh(bytes,scalable,reclaim,budgetMiB){
    if(Number.isFinite(budgetMiB)&&budgetMiB>0)this.memoryBudget=budgetMiB*1048576
    const least=bytes-reclaim-scalable*(1-(this.floor/this.scale)**2)
    // Streaming moves the estimate a little all the time. Ask for 5% of room
    // before memory takes over again.
    this.memoryStuck=!this.low&&least>this.memoryBudget*(this.memoryStuck?.95:1)
    const over=bytes>this.memoryBudget
    this.memory={bytes,budget:this.memoryBudget,leastBytes:least,over,scaleCanFit:least<=this.memoryBudget}
    return over&&!this.memoryStuck
  }
  update({frame,bytes,gpu,renderer,device,memoryBudgetMiB,memoryPools,scalableTargetBytes=0,sunCascadeRefresh,resolveWidth,resolveHeight},targetHz=0){
    if(this.mode!=='auto'||renderer!=='spatial')return
    const rw=Number.isFinite(resolveWidth)&&resolveWidth>=16?resolveWidth:this.resolveWidth
    const rh=Number.isFinite(resolveHeight)&&resolveHeight>=16?resolveHeight:this.resolveHeight
    // GPU timestamp results arrive one or more batches late. Associate only
    // submitted frame IDs from this scale, after the first upload and reset.
    for(let i=0;i+11<gpu.length;i+=12){
      const id=gpu[i],ms=gpu[i+1]
      if(Number.isSafeInteger(id)&&id>this.seen&&id>this.boundary+3&&id<=frame&&Number.isFinite(ms)&&ms>0){
        this.gpu.push(ms)
        this.seen=id
      }
    }
    const timed=this.gpu.length>=24
    const fallback=!timed&&this.intervals.length>=48&&
      (device?.timestampsAvailable===false||frame-this.seen>110)
    const atFloor=this.scale<=this.floor+1e-6
    // A promotion can reclaim optional Auto layers. A fixed cache is an
    // explicit reservation.
    const cache=sunCascadeRefresh?.staticCache
    let reclaim=cache?.mode==='auto'?cache.usedBytes:0
    // Textures, models and shadows have pools of their own. Only what is
    // outside them can call for a smaller frame.
    const rest=memoryPools?.other
    if(rest){bytes=rest.used;memoryBudgetMiB=rest.limit/1048576;reclaim=0}
    const memory=this.weigh(bytes,scalableTargetBytes,reclaim,memoryBudgetMiB)
    // Only trigger immediate memory-only backoff while scale can still drop.
    // Once at floor, wait for a full timing window so memory pressure never
    // wipes GPU samples before the relief ladder can evaluate them.
    if(!(memory&&!atFloor)&&!timed&&!fallback)return
    const xs=this.gpu.sort((a,b)=>a-b)
    const rank=part=>timed?xs[Math.ceil(part*xs.length)-1]:null
    // The middle one ignores single long frames and what other programs did to a few.
    const p90=rank(.90),p50=rank(.50)
    const drops=this.intervals.length?this.intervals.filter(t=>t>1.42*this.ms).length/this.intervals.length:null
    // A faster cadence shortens the window available to shade each frame.
    // Test the *next* pixel count before spending that margin. Pressure
    // still uses the baseline budget so a transient boost cannot force
    // a reduction in quality. Fixed internal sizes bypass this controller.
    const goal=quantizeScale(Math.min(1,Math.round((this.scale+.05)*100)/100),rw,rh,this.floor,1)
    const interval=Number.isFinite(targetHz)&&targetHz>0?1000/targetHz:this.ms
    const basePromotionBudget=Math.min(this.gpuBudget*.65,interval*.88*(this.scale/goal)**2)
    const promotionBudget=basePromotionBudget*this.reboundMargin()
    // Avoid promoting just to drop on memory pressure a window later,
    // especially when a game is GPU-fast but memory-bound.
    const growth=scalableTargetBytes*((goal/this.scale)**2-1)
    const fits=!growth||this.memoryStuck||bytes-reclaim+growth<=this.memoryBudget
    this.last={frame,p90,p50,samples:xs.length,drops,memory,promotionBudget,fits}
    this.gpu=[]
    this.intervals=[]
    this.windows++
    let over=timed?p90>this.gpuBudget:drops>.16
    if(!over){
      this.trial=null
      if(++this.calm>=FORGET_WINDOWS)this.unhelped=null
    }else this.calm=0
    if(timed&&over&&!this.relief.active){
      const verdict=this.judge(frame,p50,bytes-reclaim,scalableTargetBytes)
      if(verdict)return verdict.change
    }
    if(this.relief.active){
      const reliefChange=this.relief.evaluate({frame,p90,samples:xs.length,drops,memory,timed,atFloor:true,gpuBudget:this.gpuBudget,interval})
      this.fast=this.slow=0
      if(!reliefChange)return
      const change={...this.last,...reliefChange,from:this.scale,to:this.scale}
      this.restart(frame)
      return change
    }
    if(atFloor){
      const reliefChange=this.relief.evaluate({frame,p90,samples:xs.length,drops,memory,timed,atFloor:true,gpuBudget:this.gpuBudget,interval})
      if(reliefChange){
        const change={...this.last,...reliefChange,from:this.scale,to:this.scale}
        this.trial=null
        this.restart(frame)
        return change
      }
    }else{
      this.relief.resetWindow()
    }
    // A load like one that a lower scale did not help leaves the scale alone.
    if(timed&&this.unhelped&&p50>this.unhelped[0]/ALIKE&&p50<this.unhelped[1]*ALIKE)over=false
    const far=timed&&over&&p50>this.gpuBudget*FAR
    if(memory||over){
      this.slow++;this.fast=0;this.stableWindows=0
    }else if(fits&&timed&&p90<promotionBudget&&(drops===null||drops<.04)){
      this.fast++;this.slow=0
    }else{
      this.fast=this.slow=0
      // Only decay oscillation damping when comfortably outside the suppressed
      // rebound band so borderline workloads never re-enter a sawtooth loop.
      if(!timed||p90>=basePromotionBudget){
        this.stableWindows++
        if(this.stableWindows>=24&&this.oscillations>0){
          this.oscillations--
          this.stableWindows=0
        }
      }
    }
    const pressure=memory||far||this.slow>=2
    const promoteNeed=this.promoteWindows
    if(!pressure&&this.fast<promoteNeed)return
    if(!memory&&frame-this.lastChangeFrame<24)return
    // The scale at which the time would fit if all of it went into pixels.
    const fitting=ms=>timed?Math.sqrt(this.gpuBudget*.88/ms):.90
    const factor=memory?.86:far?fitting(p50):clamp(fitting(p90),.82,.935)
    const rawNext=pressure?Math.max(this.floor,Math.round(this.scale*factor*100)/100):goal
    // Just above the floor, go there at once and not in a step of its own.
    const next=quantizeScale(far&&!memory&&rawNext<this.floor+.02?this.floor:rawNext,rw,rh,this.floor,1)
    if(next===this.scale)return
    if(!memory&&Math.abs(next-this.scale)<.02-1e-6&&next>this.floor+1e-6&&next<1-1e-6)return
    if(!memory&&sameEvenGrid(this.scale,next,rw,rh))return
    const dir=next<this.scale?-1:1
    if(dir===-1&&!memory){
      if(this.lastDirection===1)this.oscillations=Math.min(3,this.oscillations+1)
      // One long step passes the scales at which short ones would have met the load.
      const met=far?Math.min(this.scale,next/.82):this.scale
      this.pressureCeiling=this.pressureCeiling===null?met:Math.min(this.pressureCeiling,met)
      this.stableWindows=0
      if(timed&&!this.trial)this.trial={scale:this.scale,ms:p50,poor:null}
    }else if(dir===1){
      if(this.pressureCeiling!==null&&next>this.pressureCeiling+.02){
        this.pressureCeiling=null
        this.oscillations=Math.max(0,this.oscillations-1)
      }
      this.stableWindows=0
    }
    if(!memory)this.lastDirection=dir
    this.lastChangeFrame=frame
    const change={kind:'scale',...this.last,from:this.scale,to:next,
      reason:memory?'memory':!pressure?'headroom':far?'gpu far over':timed?'gpu':'missed frames'}
    this.scale=next
    this.history.push(change)
    if(this.history.length>32)this.history.shift()
    this.restart(frame)
    return change
  }
  // What the last steps down saved, once they took a quarter of the pixels.
  // If that is too little, the pixels are not what costs the time, so the
  // scale goes back and stays for loads like this one. It takes two windows
  // to say so. Without a verdict this window decides as usual.
  judge(frame,ms,bytes,scalable){
    const trial=this.trial,share=trial?(this.scale/trial.scale)**2:1
    if(share>.75)return
    // The saved part of what it would be if all the time went into pixels.
    const saved=ms=>(1-ms/trial.ms)/(1-share)
    if(saved(ms)>=WORTH){
      this.trial=null
      return
    }
    if(trial.poor===null){
      trial.poor=ms
      return {}
    }
    ms=Math.min(ms,trial.poor)
    this.trial=null
    if(saved(ms)>=WORTH)return
    const [least,most]=this.unhelped||[trial.ms,trial.ms]
    this.unhelped=[Math.min(least,trial.ms),Math.max(most,trial.ms)]
    this.slow=0
    const growth=scalable*((trial.scale/this.scale)**2-1)
    if(!this.memoryStuck&&bytes+growth>this.memoryBudget)return {}
    const change={kind:'scale',...this.last,from:this.scale,to:trial.scale,reason:'little gain',saved:Math.round(saved(ms)*100)/100}
    this.scale=trial.scale
    this.lastChangeFrame=frame
    this.history.push(change)
    if(this.history.length>32)this.history.shift()
    this.restart(frame)
    return {change}
  }
  report(){
    return {mode:this.mode,scale:this.scale,floor:this.floor,oscillations:this.oscillations,
      promoteWindows:this.promoteWindows,last:this.last,history:this.history.slice(),
      targetMs:this.ms,memory:this.memory,unhelpedMs:this.unhelped,relief:this.relief.report()}
  }
}
// A display opportunity is a browser animation callback. The fixed tick clock
// and interpolation always use actual elapsed time, never this recommendation.
export class Cadence {
  constructor(profile='standard', preference='auto'){
    this.base=profile==='compact'||profile==='mobile'?30:60
    this.mode='auto'
    this.refresh=1000/60
    this.display=[]
    this.history=[]
    this.reset()
    this.configure(preference)
  }
  retarget(profile='standard',frame=0){
    this.base=profile==='compact'||profile==='mobile'?30:60
    this.reset(frame)
  }
  configure(hz,frame=0){
    if(hz!=='auto'&&![30,40,60,90,120,144,165,240,360].includes(hz))return false
    this.mode=hz
    this.reset(frame)
    return true
  }
  reset(frame=0){
    this.seen=frame
    this.selected=this.mode==='auto'?this.base:this.mode
    this.p80=null
    this.headroom=this.slow=0
    this.initial=true
    this.times=[]
    this.next=null
  }
  callback(scan){
    // Median scan duration rejects a single missed callback, a display
    // transition, or a delayed timestamp. Never infer Hz from gameplay FPS.
    if(!Number.isFinite(scan)||scan<1.5||scan>45)return
    this.display.push(scan)
    if(this.display.length>=32){
      this.display.sort((a,b)=>a-b)
      const hz=1000/((this.display[15]+this.display[16])*.5)
      const common=[24,30,48,50,60,72,75,80,90,96,100,120,144,165,240,360,480]
      const rate=common.find(x=>Math.abs(hz-x)<x*.016)??Math.round(hz)
      this.refresh=1000/rate
      this.display=[]
    }
  }
  feedback({frame,gpu}){
    if(this.mode!=='auto'||!gpu)return
    for(let i=0;i+11<gpu.length;i+=12){
      const id=gpu[i],cost=gpu[i+1]
      if(!Number.isSafeInteger(id)||id<=this.seen||id>frame)continue
      this.seen=id
      if(Number.isFinite(cost)&&cost>0)this.times.push(cost)
    }
    if(this.times.length<20)return
    const samples=this.times.length
    this.times.sort((a,b)=>a-b)
    this.p80=this.times[Math.ceil(.80*samples)-1]
    const p95=this.times[Math.ceil(.95*samples)-1]
    this.times=[]
    const displayHz=Math.round(1000/this.refresh)
    // Choose a whole number of refreshes per update whenever possible.
    // Respect Compact's power target, even on high-refresh displays.
    const fastHz=this.base===60?displayHz:
      displayHz/Math.ceil(displayHz/45)
    const eligible=displayHz>=80&&fastHz>=this.base+5
    const ceiling=Math.min(1000/fastHz*1.16,1000/this.base*.64)
    // The first full batch can already show a large, sustained margin.
    // Require 24 distinct GPU frames and enough time for CPU and queueing.
    // An adapter near its limit must earn two windows as before.
    const strong=this.initial&&samples>=24&&p95<=1000/fastHz*.56
    this.initial=false
    this.headroom=eligible&&this.p80<=ceiling?this.headroom+(strong?2:1):0
    this.slow=!eligible||this.p80>ceiling*1.22?this.slow+1:0
    const next=!eligible||this.slow>=2?this.base:this.headroom>=2?fastHz:this.selected
    if(next===this.selected)return
    const change={frame,from:this.selected,to:next,displayHz,p80:this.p80,p95,samples,
      reason:next===this.base?'pressure':strong?'initial headroom':'sustained headroom'}
    this.selected=next
    this.next=null
    this.history.push(change)
    if(this.history.length>32)this.history.shift()
    return change
  }
  // A single outstanding worker message is enforced by the caller. Drop
  // missed slots instead of piling up catch-up frames after an interruption.
  due(time,active,hasEvents=false){
    const duration=1000/(active?this.selected:30)
    if(this.next===null||time-this.next>duration){
      this.next=time+duration
      return true
    }
    const early=time<this.next-.48*Math.min(this.refresh,duration)
    if(early&&(active||!hasEvents))return false
    this.next=early?time+duration:this.next+duration
    return true
  }
  report(){
    return {mode:this.mode,targetHz:this.selected,callbackHz:1000/this.refresh,p80:this.p80,history:this.history.slice()}
  }
}
