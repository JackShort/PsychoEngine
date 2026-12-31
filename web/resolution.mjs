// The worker and the page use their own instance of the same compiled player.
// Wait for that instance before interpreting stored choices or raw display data.
let Policy,catalog
export let ANTI_ALIASING_MODES,QUALITY_MODES,GRAPHICS_OPTIONS,QUALITY_TIERS,MAX_CANVAS_DIMENSION
function freeze(obj){
  if(!obj||typeof obj!=='object')return obj
  for(const child of Object.values(obj))freeze(child)
  return Object.freeze(obj)
}
function settings(request){
  const text=JSON.stringify(request)
  const result=Policy.settings(text)
  if(result.error)throw Error(result.error)
  return result
}
export function connectDisplay(bindings,descriptor){
  Policy=bindings.DisplayPolicy
  catalog=freeze(descriptor??Policy.catalog())
  if(!catalog.profiles)throw Error('Missing compiled display catalog')
  ANTI_ALIASING_MODES=catalog.antiAliasingModes
  QUALITY_MODES=catalog.qualityModes
  GRAPHICS_OPTIONS=catalog.graphicsOptions
  QUALITY_TIERS=catalog.tiers
  MAX_CANVAS_DIMENSION=catalog.maxDimension
}
export function displayPreferences(preferences){
  return settings({preferences})
}
function profileData(profile){
  return catalog&&(Object.hasOwn(catalog.profiles,profile)?catalog.profiles[profile]:catalog.profiles.auto)
}
function remember(history,entry){
  history.push(entry)
  if(history.length>catalog.history)history.shift()
  return entry
}
export class GraphicsSettings {
  constructor(initial=null){
    this._stored=initial==null?null:JSON.stringify(initial)
    if(Policy)this.connect()
  }
  static fromStored(text){
    const g=Object.create(this.prototype)
    g._stored=text
    if(Policy)g.connect()
    return g
  }
  connect(){
    if(Policy&&!this._model)this.read()
  }
  read(action){
    const {model,stored}=settings({stored:this._stored,read:true,...action})
    this._stored=stored
    this._model=model
    Object.assign(this,model)
    this._compiled=null
  }
  reset(){
    this._stored=null
    this._model=null
    this.connect()
  }
  load(obj){
    this.read({load:JSON.stringify(obj)})
  }
  toStored(){this.connect();return this._stored}
  applyPatch(patch){
    this.read({patch:patch??null})
    return this.model()
  }
  model(){this.connect();return {...this._model}}
  // Whether the renderer needs the scene that reflections are traced in.
  traces(){this.connect();return settings({stored:this._stored}).traces}
  compile(relief=null){
    this.connect()
    const key=JSON.stringify(relief)
    if(!this._compiled||key!==this._lastKey){
      this._compiled=settings({stored:this._stored,relief})
      this._lastKey=key
    }
    const {shading,clusterErrorScale}=this._compiled
    return {shading:shading&&{...shading},clusterErrorScale}
  }
}
export const outputPreference=outputResolution=>displayPreferences({outputResolution}).outputResolution
export const shadowCacheBudget=shadowCacheMiB=>displayPreferences({shadowCacheMiB}).shadowCacheMiB??undefined

// Translate display mode names and raw platform measurements at the ABI.
// The same compiled grid is used during worker boot, resize and XR presentation.
function planGrid(w,h,dpr,limit,choice,mobile,cores,mode,xr,fixed){
  const outputs=catalog.outputs
  const [width,height,ratio,resolveWidth,resolveHeight,tier,mask,scale]=Policy.grid(
    w,h,dpr,limit,QUALITY_MODES.indexOf(choice),mobile,cores,outputs.indexOf(mode),xr,fixed)
  const outputResolutions=outputs.filter((_,i)=>mask&(1<<i))
  return {width,height,ratio,resolveWidth,resolveHeight,profile:QUALITY_MODES[tier],outputResolutions,scale}
}
export function deviceProfile(choice,mobile,w,cores){
  // Before the player arrives, retain the preference without applying it.
  if(!Policy)return choice
  return planGrid(w,48,1,MAX_CANVAS_DIMENSION,choice,mobile,cores,'auto',false,0).profile
}
// Only take a project default on the first ordinary desktop visit. A stored
// Auto is an explicit preference. Phones and compact devices keep their grid.
export function startupPreferences({preferences,w,mobile,cores},startup){
  const quality=startup?.desktopWebQuality
  if(!quality||preferences.quality!=null||deviceProfile('auto',mobile,w,cores)!=='standard')
    return displayPreferences(preferences)
  return displayPreferences({...preferences,quality})
}
export function bootDisplay(bindings,inputs,descriptor,startup){
  const {w,h,dpr,choice,mobile,cores,mode,fixed=1,preferences}=inputs
  connectDisplay(bindings,descriptor)
  if(preferences){
    const saved=startupPreferences(inputs,startup)
    const grid=planGrid(w,h,dpr,MAX_CANVAS_DIMENSION,saved.quality,mobile,cores,saved.outputResolution,false,saved.resolution==='auto'?0:saved.resolution)
    return {...grid,antiAliasing:saved.antiAliasing,traces:GraphicsSettings.fromStored(preferences.graphics??null).traces()}
  }
  return planGrid(w,h,dpr,MAX_CANVAS_DIMENSION,choice,mobile,cores,mode,false,fixed)
}
export function sceneSize(w,h,pixelRatio,profile,mode,maxDimension=MAX_CANVAS_DIMENSION,xr=false){
  const {width,height,ratio,resolveWidth,resolveHeight,outputResolutions}=
    planGrid(w,h,pixelRatio,maxDimension,profile,false,0,mode,xr,0)
  return xr?{width,height,resolveWidth,resolveHeight}:{width,height,ratio,outputResolutions,resolveWidth,resolveHeight}
}
// Quantize a spatial scale to clean even internal pixel dimensions so dynamic
// TSR scaling never thrashes Targets on sub-step scale chatter.
export function quantizeScale(scale,resolveWidth=0,resolveHeight=0,floor=.5,ceiling=1){
  return Policy.quantize(scale,resolveWidth,resolveHeight,floor,ceiling)
}
export class QualityController {
  constructor(profile='standard',options={}){
    this.profile=profile
    this.options=options
    this.history=[]
    this.clear()
  }
  get low(){return profileData(this.profile)?.low}
  get tiers(){return QUALITY_TIERS?.[profileData(this.profile).ladder]}
  get demoteRatio(){return this.options.demoteRatio??catalog?.demoteRatio}
  get demoteWindows(){return this.options.demoteWindows??catalog?.demoteWindows}
  get promoteWindows(){return this.options.promoteWindows??catalog?.promoteWindows}
  get maxTier(){return this.tiers?this.tiers.length-1:null}
  get active(){return this.tiers?.[this.tier].active??false}
  get label(){return this.tiers?.[this.tier].label}
  get disabled(){return this.tiers?.[this.tier].disabled??[]}
  get shading(){return this.active?{...this.tiers[this.tier].shading}:null}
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
    if(!row[30])return
    this.tier=toTier
    const entry=this.tiers[toTier]
    return remember(this.history,{kind:'relief',frame,p90,samples,drops,memory,demoteBudget,promoteBudget,
      fromTier,toTier,fromLabel,toLabel:entry.label,label:entry.label,
      disabled:entry.disabled.slice(),shading:{...entry.shading},reason:catalog.reliefReasons[row[30]]})
  }
  report(){
    return {active:this.active,tier:this.tier,maxTier:this.maxTier,label:this.label,
      disabled:this.disabled.slice(),shading:{...this.shading},
      demoteRatio:this.demoteRatio,last:this.last,history:this.history.slice()}
  }
}

export class Resolution {
  constructor(profile='standard',mode=1,options={}){
    this.history=[]
    this.mode=mode
    this.setResolveSize(options.resolveWidth,options.resolveHeight)
    this.retarget(profile,0,options.floor)
  }
  get low(){return profileData(this.profile)?.low}
  get shading(){return this.relief.shading}
  setResolveSize(width,height){
    this.resolveWidth=width
    this.resolveHeight=height
    this.policy?.call('size',width,height)
  }
  connect(){
    if(!this.policy&&Policy){
      this.policy=new Policy('scale')
      this.setResolveSize(this.resolveWidth,this.resolveHeight)
      this.mode=displayPreferences({resolution:this.mode}).resolution
      this.apply(this.boundary,true)
    }
  }
  apply(frame,retarget){
    this.boundary=frame
    this.memory=this.last=this.unhelped=null
    this.relief.clear()
    if(this.policy){
      this.read(this.policy.read('configure',null,this.low,profileData(this.profile).mobile,this.floor,
        this.mode==='auto'?0:this.mode,frame,retarget))
    }
  }
  retarget(profile='standard',frame=0,floor=0,mode=this.mode){
    this.profile=profile
    this.floor=floor
    this.mode=mode
    this.boundary=frame
    this.relief=new QualityController(profile)
    if(!this.policy)this.connect()
    else this.apply(frame,true)
  }
  configure(mode,frame=0){
    this.connect()
    if(!this.policy||displayPreferences({resolution:mode}).resolution!==mode)return false
    this.mode=mode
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
    if(renderer!=='spatial'||!this.policy)return
    const cache=sunCascadeRefresh?.staticCache,rest=memoryPools?.other
    const from=this.scale
    const row=this.policy.read('update',gpu??[],frame,bytes,memoryBudgetMiB,scalableTargetBytes,
      cache?.mode==='auto'?cache.usedBytes:0,!!rest,rest?.used,rest?.limit,
      device?.timestampsAvailable===false,targetHz,resolveWidth,resolveHeight)
    if(!row[31])return
    this.read(row)
    this.memory={bytes:row[11],budget:this.memoryBudget,leastBytes:row[12],over:!!row[13],scaleCanFit:!!row[14]}
    if(!row[15])return
    const window={frame,p90:row[16]<0?null:row[16],p50:row[17]<0?null:row[17],
      samples:row[18],drops:row[19]<0?null:row[19],memory:!!row[20],promotionBudget:row[21],fits:!!row[22]}
    const relief=this.relief.read(row,window)
    this.last=this.windows?window:null
    if(relief)return {...window,...relief,from,to:this.scale}
    if(row[23])return remember(this.history,{kind:'scale',...window,from,to:this.scale,
      reason:catalog.scaleReasons[row[23]],...(Number.isFinite(row[24])&&{saved:row[24]})})
  }
  report(){
    this.connect()
    return {mode:this.mode,scale:this.scale,floor:this.floor,oscillations:this.oscillations,
      promoteWindows:this.promoteWindows,last:this.last,history:this.history.slice(),
      targetMs:this.ms,memory:this.memory,unhelpedMs:this.unhelped,relief:this.relief.report()}
  }
}

export class Cadence {
  constructor(profile='standard',preference='auto'){
    this.profile=profile
    this.pending=[]
    this.history=[]
    this.mode=preference
    this.boundary=0
    this.connect()
  }
  get base(){return profileData(this.profile)?.base}
  connect(){
    if(this.policy||!Policy)return
    this.policy=new Policy('cadence')
    this.refresh=catalog.refresh
    this.mode=displayPreferences({frameLimit:this.mode}).frameLimit
    this.configure(this.mode,this.boundary)
    for(const scan of this.pending)this.callback(scan)
    this.pending=[]
  }
  retarget(profile='standard',frame=0,mode=this.mode){
    this.profile=profile
    this.mode=mode
    this.reset(frame)
  }
  configure(hz,frame=0){
    this.connect()
    if(!this.policy||displayPreferences({frameLimit:hz}).frameLimit!==hz)return false
    const selected=this.policy.call('reset',profileData(this.profile).low,Number(hz)||0,frame)
    if(!selected)return false
    this.mode=hz
    this.selected=selected
    this.p80=null
    return true
  }
  reset(frame=0){
    this.boundary=frame
    if(!this.policy)this.connect()
    else this.configure(this.mode,frame)
  }
  callback(scan){
    this.connect()
    if(this.policy)this.refresh=this.policy.call('scan',scan)
    else this.pending.push(scan)
  }
  feedback({frame,gpu}){
    this.connect()
    if(!this.policy||!gpu)return
    const from=this.selected
    const [to,p80,reason,displayHz,p95,samples]=this.policy.read('feedback',gpu,frame)
    this.selected=to
    this.p80=p80<0?null:p80
    if(reason)return remember(this.history,{frame,from,to,displayHz,p80,p95,samples,
      reason:catalog.cadenceReasons[reason]})
  }
  due(time,active,hasEvents=false){
    this.connect()
    if(!this.policy)return false
    return !!this.policy.call('due',time,active,hasEvents)
  }
  report(){
    return {mode:this.mode,targetHz:this.selected,callbackHz:this.refresh?1000/this.refresh:null,p80:this.p80,history:this.history.slice()}
  }
}
