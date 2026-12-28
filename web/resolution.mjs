// The initial canvas is sized before the worker sends its compiled player.
// The first world message connects this page's instance before any frame.
let Policy
export function connectDisplay(bindings){Policy=bindings.DisplayPolicy}
const lowProfile=profile=>profile==='mobile'||profile==='compact'
function remember(history,entry){
  history.push(entry)
  if(history.length>32)history.shift()
  return entry
}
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
    const model=Policy.settings(JSON.stringify({stored:this.toStored(),patch:patch??null}))
    if(model.error)throw Error(model.error)
    this.load(model)
    return this.model()
  }
  model(){
    const out={}
    for(const key of GRAPHICS_KEYS)out[key]=this[key]
    out.customized=this.customized
    return out
  }
  compile(relief=null){
    const key=JSON.stringify({stored:this.toStored(),relief})
    if(key!==this._lastKey){
      this._compiled=Policy.settings(key)
      this._lastKey=key
    }
    const {shading,clusterErrorScale}=this._compiled
    return {shading:shading&&{...shading},clusterErrorScale}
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
  return Policy.quantize(scale,resolveWidth,resolveHeight,floor,ceiling)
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
    this.low=lowProfile(profile)
    this.tiers=this.low?QUALITY_TIERS.low:QUALITY_TIERS.standard
    this.demoteRatio=demoteRatio
    this.demoteWindows=demoteWindows
    this.promoteWindows=promoteWindows
    this.history=[]
    this.clear()
  }
  get maxTier(){return this.tiers.length-1}
  get active(){return this.tier>0}
  get label(){return this.tiers[this.tier].label}
  get disabled(){return this.tiers[this.tier].disabled}
  get shading(){return this.tier>0?{...this.tiers[this.tier].shading}:null}
  resetWindow(){if(this.policy)this.policy.read('relief',null,this.low,false,true,false,false,0,0,false,0,0,0,0,0)}
  clear(){
    this.tier=0
    this.last=null
    if(this.policy)this.policy.read('relief',null,this.low,true,true,false,false,0,0,false,0,0,0,0,0)
  }
  evaluate({frame,p90,samples,drops,memory,timed,atFloor,gpuBudget,interval}){
    this.policy??=new Policy('scale')
    const row=this.policy.read('relief',null,this.low,false,false,timed,atFloor,p90,drops??-1,memory,
      gpuBudget,interval,this.demoteRatio,this.demoteWindows,this.promoteWindows)
    return this.read(row,{frame,p90,samples,drops,memory})
  }
  read(row,{frame,p90,samples,drops,memory}){
    if(!row[25])return
    const demoteBudget=row[26],promoteBudget=row[27],fromTier=row[28],toTier=row[10]
    const fromLabel=this.tiers[fromTier].label
    this.last={frame,p90,samples,drops,memory,demoteBudget,promoteBudget,tier:fromTier,label:fromLabel}
    if(fromTier===toTier)return
    this.tier=toTier
    const entry=this.tiers[toTier]
    return remember(this.history,{kind:'relief',frame,p90,samples,drops,memory,demoteBudget,promoteBudget,
      fromTier,toTier,fromLabel,toLabel:entry.label,label:entry.label,
      disabled:entry.disabled.slice(),shading:{...entry.shading},reason:toTier>fromTier?'gpu relief':'relief headroom'})
  }
  report(){
    return {active:this.active,tier:this.tier,maxTier:this.maxTier,label:this.label,
      disabled:this.disabled.slice(),shading:{...this.tiers[this.tier].shading},
      demoteRatio:this.demoteRatio,last:this.last,history:this.history.slice()}
  }
}

const scaleReasons=['','memory','headroom','gpu far over','gpu','missed frames','little gain']
const scaleMode=mode=>typeof mode==='number'&&Number.isFinite(mode)&&mode>=.46&&mode<=2
export class Resolution {
  constructor(profile='standard',mode='auto',options={}){
    this.history=[]
    this.mode=scaleMode(mode)?mode:'auto'
    this.setResolveSize(options.resolveWidth,options.resolveHeight)
    this.retarget(profile,0,options.floor)
  }
  get shading(){return this.mode==='auto'?this.relief.shading:null}
  setResolveSize(width,height){
    this.resolveWidth=Number.isFinite(width)&&width>=16?Math.round(width):0
    this.resolveHeight=Number.isFinite(height)&&height>=16?Math.round(height):0
  }
  connect(){
    if(!this.policy&&Policy){
      this.policy=new Policy('scale')
      this.apply(this.boundary,true)
    }
  }
  apply(frame,retarget){
    this.boundary=frame
    this.memory=this.last=this.unhelped=null
    this.relief.clear()
    if(this.policy){
      this.read(this.policy.read('configure',null,this.low,this.profile==='mobile',this.floor,
        this.mode==='auto'?0:this.mode,frame,retarget))
    }else{
      // Only the first canvas allocation precedes the worker's world message.
      this.scale=this.mode==='auto'?(this.profile==='mobile'?.66:this.low?.73:.88):this.mode
    }
  }
  retarget(profile='standard',frame=0,floor=0){
    this.profile=profile
    this.low=lowProfile(profile)
    this.floor=floor
    this.relief=new QualityController(profile)
    if(Policy)this.policy??=new Policy('scale')
    this.apply(frame,true)
  }
  configure(mode,frame=0){
    if(mode!=='auto'&&!scaleMode(mode))return false
    this.mode=mode
    this.connect()
    this.apply(frame,false)
    return true
  }
  reset(frame=0){
    this.boundary=frame
    this.connect()
    this.policy?.call('reset',frame)
    this.unhelped=this.last=null
    this.windows=0
  }
  present(id,interval,refresh){
    this.connect()
    this.policy.call('present',id,interval,refresh)
  }
  read(row){
    this.scale=row[0];this.floor=row[1];this.ms=row[2];this.memoryBudget=row[3]
    this.oscillations=row[4];this.promoteWindows=row[5];this.windows=row[6]
    this.memoryStuck=!!row[7];this.unhelped=row[8]===-1?null:[row[8],row[9]]
  }
  update({frame,bytes,gpu,renderer,device,memoryBudgetMiB,memoryPools,scalableTargetBytes=0,
          sunCascadeRefresh,resolveWidth,resolveHeight},targetHz=0){
    this.connect()
    if(this.mode!=='auto'||renderer!=='spatial')return
    const rw=Number.isFinite(resolveWidth)&&resolveWidth>=16?resolveWidth:this.resolveWidth
    const rh=Number.isFinite(resolveHeight)&&resolveHeight>=16?resolveHeight:this.resolveHeight
    const cache=sunCascadeRefresh?.staticCache,rest=memoryPools?.other
    const from=this.scale
    const row=this.policy.read('update',gpu,frame,bytes,memoryBudgetMiB,scalableTargetBytes,
      cache?.mode==='auto'?cache.usedBytes:0,!!rest,rest?.used,rest?.limit,
      device?.timestampsAvailable===false,targetHz,rw,rh)
    this.read(row)
    this.memory={bytes:row[11],budget:this.memoryBudget,leastBytes:row[12],over:!!row[13],scaleCanFit:!!row[14]}
    if(!row[15])return
    const window={frame,p90:row[16]<0?null:row[16],p50:row[17]<0?null:row[17],
      samples:row[18],drops:row[19]<0?null:row[19],memory:!!row[20],promotionBudget:row[21],fits:!!row[22]}
    const relief=this.relief.read(row,window)
    this.last=this.windows?window:null
    if(relief)return {...window,...relief,from,to:this.scale}
    if(row[23])return remember(this.history,{kind:'scale',...window,from,to:this.scale,
      reason:scaleReasons[row[23]],...(row[23]===6&&{saved:row[24]})})
  }
  report(){
    this.connect()
    return {mode:this.mode,scale:this.scale,floor:this.floor,oscillations:this.oscillations,
      promoteWindows:this.promoteWindows,last:this.last,history:this.history.slice(),
      targetMs:this.ms,memory:this.memory,unhelpedMs:this.unhelped,relief:this.relief.report()}
  }
}

export class Cadence {
  constructor(profile='standard', preference='auto'){
    this.base=lowProfile(profile)?30:60
    this.refresh=1000/60
    this.pending=[]
    this.history=[]
    this.mode='auto'
    this.initial=preference
    this.selected=this.base
    this.p80=null
    this.boundary=0
    this.connect()
  }
  connect(){
    if(this.policy||!Policy)return
    this.policy=new Policy('cadence')
    if(!this.configure(this.initial,this.boundary))this.reset(this.boundary)
    for(const scan of this.pending)this.callback(scan)
    this.pending=[]
  }
  retarget(profile='standard',frame=0){
    this.base=lowProfile(profile)?30:60
    this.reset(frame)
  }
  configure(hz,frame=0){
    this.connect()
    if(!this.policy)return false
    if(hz!=='auto'&&(typeof hz!=='number'||!hz))return false
    const selected=this.policy.call('reset',this.base===30,hz==='auto'?0:hz,frame)
    if(!selected)return false
    this.mode=hz
    this.selected=selected
    this.p80=null
    return true
  }
  reset(frame=0){
    this.boundary=frame
    this.connect()
    if(this.policy)this.configure(this.mode,frame)
  }
  callback(scan){
    this.connect()
    if(this.policy)this.refresh=this.policy.call('scan',scan)
    else this.pending.push(scan)
  }
  feedback({frame,gpu}){
    this.connect()
    if(!gpu)return
    const from=this.selected
    const [to,p80,reason,displayHz,p95,samples]=this.policy.read('feedback',gpu,frame)
    this.selected=to
    this.p80=p80<0?null:p80
    if(reason)return remember(this.history,{frame,from,to,displayHz,p80,p95,samples,
      reason:['','pressure','initial headroom','sustained headroom'][reason]})
  }
  due(time,active,hasEvents=false){
    this.connect()
    return !!this.policy.call('due',time,active,hasEvents)
  }
  report(){
    return {mode:this.mode,targetHz:this.selected,callbackHz:1000/this.refresh,p80:this.p80,history:this.history.slice()}
  }
}
