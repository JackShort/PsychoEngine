// Optional worker-side streaming for scripted games. Network and GPU timing
// are observations only. A level can become active at one recorded tick.
const message = e => String(e?.message || e)
const text = bytes => new TextDecoder().decode(bytes)
const empty = new Uint8Array()

// The files of a foundation. Each large model has one of its own, so a change to it leaves the others.
export const foundationFiles=(files,prefix='')=>[prefix+'scenery/foundation.mesh',
  ...Object.keys(files).filter(key=>key.startsWith(prefix+'scenery/foundation-')).sort()]
// One after the other, as the renderer takes them. They are asked for side by side, and each is read
// straight to its place, so that the page doesn't hold them twice.
export async function readFoundation(files,prefix,read){
  const keys=foundationFiles(files,prefix)
  if(keys.length===1)return read(keys[0])
  const out=new Uint8Array(keys.reduce((sum,key)=>sum+files[key].bytes,0))
  let end=0
  await Promise.all(keys.map(async key=>{
    const place=out.subarray(end,end+=files[key].bytes),bytes=await read(key,place)
    if(bytes!==place)place.set(bytes)
  }))
  return out
}

// What the level on screen and the next one have in common, by its contents: the files of the models that
// both show, and a sky or maps that are the same. Nobody loads, unpacks or checks these again. They were
// checked when they came and nobody writes to them.
export function heldBytes(files,current){
  const held=new Map()
  if(!current?.base?.byteLength)return held
  const {prefix,base,materials,sky}=current,keys=foundationFiles(files,prefix)
  if(keys.every(key=>files[key])&&base.byteLength===keys.reduce((sum,key)=>sum+files[key].bytes,0)){
    let end=0
    for(const key of keys){
      const part=base.subarray(end,end+=files[key].bytes)
      if(files[key].sha256)held.set(files[key].sha256,part)
    }
  }
  for(const [name,bytes] of [['materials/coarse.mat',materials],['world.sky',sky]]){
    const file=files[prefix+name]
    if(file?.sha256&&bytes?.byteLength===file.bytes)held.set(file.sha256,bytes)
  }
  return held
}

// Keep only the bytes already paid for by a completed visit. The active
// foundation belongs to the worker. Charge its extra metadata and at most
// two outgoing packages. A small view must never pin a larger backing store.
const maxLevelBytes=168*1024*1024
const whole=b=>b instanceof Uint8Array && b.byteLength>0 && b.buffer instanceof ArrayBuffer &&
  !b.buffer.resizable && b.byteLength===b.buffer.byteLength
class LevelBytes {
  constructor({meta,checked,limit=maxLevelBytes}){
    this.limit=Math.min(limit,maxLevelBytes)
    this.checked=checked
    this.previous=new Map()
    this.prefix=''
    this.meta=whole(meta)&&meta.byteLength<=this.limit?meta:null
  }
  clear(){this.meta=null;this.previous.clear()}
  // Called after publication. Rejection leaves the displayed and parked
  // packages untouched. Keep no parsed models, game state or renderer.
  published(before,next){
    const {prefix,base,materials,sky}=before
    this.previous.delete(next.prefix)
    this.previous.delete(prefix)
    if(prefix===this.prefix && prefix!==next.prefix && whole(this.meta) && whole(base) &&
       (materials==null||whole(materials)) && (sky==null||whole(sky))){
      const bytes=this.meta.byteLength+base.byteLength+(materials?.byteLength||0)+(sky?.byteLength||0)
      if(bytes<=this.limit)this.previous.set(prefix,{meta:this.meta,base,materials,sky,bytes})
    }
    this.prefix=next.prefix
    this.meta=whole(next.meta)&&next.meta.byteLength<=this.limit?next.meta:null
    let used=this.meta?.byteLength||0
    for(const old of this.previous.values())used+=old.bytes
    for(const [id,old] of this.previous){
      if(this.previous.size<=2 && used<=this.limit)break
      this.previous.delete(id)
      used-=old.bytes
    }
  }
  async verified(files,prefix,signal){
    const held=this.previous.get(prefix)
    if(!held)return null
    const {meta,base,materials,sky}=held
    try{
      // Recheck each part, in the same order used by readFoundation. A
      // changed part, detached view or new manifest falls back to asset().
      const check=async(name,bytes)=>{
        if(signal.aborted)throw Error('Level request cancelled')
        if(bytes==null && !files[name])return
        await this.checked(name,bytes,files[name])
      }
      await check(prefix+'scenery.json',meta)
      let end=0
      for(const name of foundationFiles(files,prefix)){
        const part=base.subarray(end,end+=files[name].bytes)
        await check(name,part)
      }
      if(end!==base.byteLength)throw Error('Foundation layout changed')
      await check(prefix+'materials/coarse.mat',materials)
      await check(prefix+'world.sky',sky)
      return [meta,base,materials,sky]
    }catch(error){
      if(signal.aborted)throw error
      this.previous.delete(prefix)
      return null
    }
  }
}

export class LevelStream {
  constructor(index,files,{asset,send,publish,now,resident,policy,timeoutMs,sealed}){
    const folders=Object.values(index?.scenes||{})
    if(index?.version!==1 || !folders.length || folders.length>4096 ||
       !Object.hasOwn(index.scenes,index.initial) || index.scenes[index.initial]!=='' ||
       new Set(folders).size!==folders.length ||
       folders.some(v=>v!=='' && (typeof v!=='string'||!/^levels\/[0-9a-f]{20}\/$/.test(v)))){
      throw Error('Invalid level index')
    }
    this.index=index
    this.files=files
    this.asset=asset
    this.resident=resident
    if(sealed && folders.length>1 && !index.stream && !index.cells && resident){
      this.bundles=new LevelBytes(sealed)
    }
    this.send=send
    this.publish=publish
    this.now=now
    this.policy=policy
    this.timeoutMs=timeoutMs??policy.pe_level_defaults(0)
    this.warm=null
    this.job=null
  }
  async fetch(id,controller,job,opening=false){
    const started=this.now()
    // A streamed world has one shell for every cell. Cells arrive separately.
    const shell=!!this.index.stream && !Object.hasOwn(this.index.scenes,id) && /^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/.test(id)
    const prefix=shell?'':this.index.scenes[id]
    if(!shell && (!Object.hasOwn(this.index.scenes,id) || id!==this.index.initial && !/^levels\/[0-9a-f]{20}\/$/.test(prefix))){
      throw Error('Unknown level '+id)
    }
    // A named region of a streamed world and its opening level use the
    // same verified shell. Keep the new id, cursor and GPU preparation, but
    // don't download a second copy of data the worker still owns.
    const current=this.index.stream && prefix==='' ? this.resident?.() : null
    if(current?.prefix===prefix && current.base?.byteLength){
      if(controller.signal.aborted)throw Error('Level request timed out or cancelled')
      const {scenery,base,materials,sky}=current
      const raw=JSON.stringify(scenery)
      if(job){
        job.reused=true
        job.fetchMs=0
        job.decodeMs=this.now()-started
        const metaBytes=this.files['scenery.json']?.bytes??new TextEncoder().encode(raw).byteLength
        job.bytes=metaBytes+base.byteLength+(materials?.byteLength||0)+(sky?.byteLength||0)
      }
      return {id,prefix,raw,scenery,base,materials,sky}
    }
    const deadline=setTimeout(()=>controller.abort(),this.timeoutMs)
    // Players without fingerprints load every file, as do those that say nothing of what they hold.
    const held=this.index.stream?new Map():heldBytes(this.files,this.resident?.())
    let keptBytes=0
    const read=(key,into)=>{
      const bytes=held.get(this.files[key]?.sha256)
      if(!bytes)return this.asset(key,false,controller.signal,...(into?[null,undefined,into]:[]))
      keptBytes+=bytes.byteLength
      // A view would keep all of the old foundation with it.
      return into||whole(bytes)?bytes:bytes.slice()
    }
    const get=(name,optional=false)=>{
      const key=prefix+name
      return optional && !this.files[key]?null:read(key)
    }
    try{
      const saved=opening&&this.bundles?await this.bundles.verified(this.files,prefix,controller.signal):null
      if(controller.signal.aborted)throw Error('Level request cancelled')
      const [meta,base,materials,sky]=saved??await Promise.all([
        get('scenery.json'),readFoundation(this.files,prefix,read),get('materials/coarse.mat',true),get('world.sky',true)
      ])
      if(controller.signal.aborted)throw Error('Level request timed out')
      const received=this.now()
      const raw=text(meta)
      const scenery=JSON.parse(raw)
      if(job){
        if(saved)job.reused=true
        job.fetchMs=received-started
        job.decodeMs=this.now()-received
        job.bytes=meta.byteLength+base.byteLength+(materials?.byteLength||0)+(sky?.byteLength||0)
        if(keptBytes)job.keptBytes=keptBytes
      }
      return {id,prefix,raw,scenery,base,materials,sky,...(opening&&this.bundles?{meta}:{})}
    }catch(error){
      if(controller.signal.aborted)throw Error('Level request timed out or cancelled')
      controller.abort()
      throw error
    }finally{clearTimeout(deadline)}
  }
  report(job,phase,reason=null){
    const end=this.now()
    this.send('level',{phase,reason,from:job.from,to:job.to,at:job.at,attempt:job.attempt,
      elapsedMs:end-job.start,waitMs:job.wait==null?0:end-job.wait,prepareMs:job.prepareMs||0,
      fetchMs:job.fetchMs||0,decodeMs:job.decodeMs||0,cpuMs:job.cpuMs||0,
      activateMs:job.activateMs||0,commitMs:job.commitMs||0,
      ...(job.bytes!=null?{bytes:job.bytes,reused:!!job.reused,keptBytes:job.keptBytes||0}:{})})
  }
  evict(){
    const hint=this.warm
    this.warm=null
    if(hint){
      hint.controller?.abort()
      hint.ready=null
      if(hint.controller)this.report(hint,'evicted')
    }
  }
  prefetch(game,status){
    const to=status.cell?.warm
    const known=!!to&&Object.hasOwn(this.index.scenes,to)
    const same=this.warm?.to===to&&this.warm?.from===status.id
    // Avoid rebuilding the package fingerprint for a retained or absent hint.
    const action=this.policy.pe_level_prefetch(known,to!==status.id,same,0,false,0,0)
    if(action===1)return
    this.evict()
    if(action===0)return
    const hint=this.warm={from:status.id,to,at:null,start:this.now(),attempt:0}
    const cap=this.index.cells?.maxBytes
    const pkg=this.index.cells?.packages?.[to]
    const folder=this.index.scenes[to]
    // Pass only the names and lengths the fetch would actually request.
    const required=[folder+'scenery.json',...foundationFiles(this.files,folder),
      ...['materials/coarse.mat','world.sky'].map(name=>folder+name).filter(name=>this.files[name])]
    const quote=this.policy.pe_level_quote(JSON.stringify([
      required.map(name=>[name,this.files[name]?.bytes]),pkg?.foundation,cap,pkg?.foundationBytes,
    ]))
    hint.bytes=Math.abs(quote)
    if(!(quote>0)){
      this.report(hint,'prefetchSkipped','unverified or over budget')
      return
    }
    this.begin(hint,true)
    this.prepareSimulation(game,hint)
  }
  discard(){
    this.evict()
    this.job?.controller?.abort()
    this.job?.prepared?.free()
    this.job?.drop?.()
    this.job=null
  }
  retry(job,error){
    if(job!==this.job)return
    job.ready=null
    job.retryAt=this.now()+this.policy.pe_level_retry(job.attempt)
    this.report(job,'retrying',message(error))
    if(job.attempt===1)this.send('notice',{text:'Waiting for the next level. Retrying…',reason:message(error)})
  }
  begin(job,speculative=false){
    job.retryAt=null
    job.controller=new AbortController()
    job.attempt++
    this.report(job,speculative?'prefetching':'loading')
    this.fetch(job.to,job.controller,job).then(bundle=>{
      if(job===this.warm){job.ready=bundle;this.report(job,'prefetched')}
      else if(job===this.job){job.ready=bundle;this.report(job,'resident')}
    }).catch(e=>{
      if(job===this.warm){job.failed=true;this.report(job,'prefetchFailed',message(e))}
      else this.retry(job,e)
    })
  }
  observe(game,status){
    const p=status.pending,hint=this.warm
    const action=this.policy.pe_level_observe(game.ended(),!!p,
      !!this.job&&this.job.at===p?.at&&this.job.to===p?.to,
      !!hint&&hint.to===p?.to&&hint.from===status.id,!!hint?.controller,!!hint?.failed,p?.to===status.id)
    if(action===0)return
    if(action===1){this.discard();return}
    if(action===2){
      if(this.job)this.discard()
      this.prefetch(game,status)
      return
    }
    if(action===3){
      // Promote an in-flight request without starting a second fetch. A late
      // response can satisfy this job only while it is still the same object.
      this.warm=null
      this.discard()
      this.job=hint
      hint.at=p.at
      hint.reused=true
      this.report(hint,hint.ready?'resident':'loading')
      return
    }
    this.discard()
    const job=this.job={from:status.id,to:p.to,at:p.at,start:this.now(),attempt:0}
    if(action===5)this.begin(job)
    // Native runs start a background loader. The browser already has a
    // dedicated game worker and can prepare while the fetch is in flight.
    this.prepareSimulation(game,job)
  }
  prepareSimulation(game,job){
    const start=this.now()
    game.prepareLevel()
    job.cpuMs=this.now()-start
  }
  prepare(renderer,game,bundle,opening=false){
    return renderer.prepareLevel(game,bundle.id,bundle.raw,bundle.base,bundle.materials||empty,bundle.sky||empty,opening)
  }
  // Only overlap an idle, discrete level. Streaming and activation must
  // go through step() on the owner, including held and warming frames.
  canOverlap(game){
    return !this.index.stream&&!this.warm&&!this.job&&game.levelFlags?.()===0
  }
  async step(game,renderer,steps,input,pulse,applyControls){
    let remaining=steps,advanced=0,pendingPulse=pulse||null
    while(remaining>0&&!game.ended()){
      const flags=typeof game.advanceLevelsProfiled==='function'?game.levelFlags?.():undefined
      const batch=this.policy.pe_level_batch(!!this.job,!!this.warm,flags??-1,remaining,!!pendingPulse)
      if(batch){
        const stepPulse=pendingPulse
        pendingPulse=null
        applyControls(stepPulse)
        const n=game.advanceLevelsProfiled(batch)
        advanced+=n
        remaining-=n
        if(n<batch||game.levelFlags()!==0){
          this.observe(game,JSON.parse(game.levelStatus()))
        }
        if(n===0)break
        continue
      }
      const stepPulse=pendingPulse
      pendingPulse=null
      const stepInput=stepPulse?{...input,...stepPulse}:input
      const result=await this.tick(game,renderer,stepInput,()=>{
        applyControls(stepPulse)
        game.advance_profiled(1)
      })
      if(result!=='advanced'){
        return {advanced,held:result==='held',resetCarry:true}
      }
      advanced+=1
      remaining-=1
    }
    return {advanced,held:false,resetCarry:false}
  }
  async tick(game,renderer,input,advance){
    const before=JSON.parse(game.levelStatus())
    this.observe(game,before)
    const job=this.job
    const key=this.index.cancelInput
    const cancel=input===undefined?Number(!!before.cancelling):Number((key&&input[key])||0)
    if(job?.ready && job.to!==job.from && job.pipelines==null){
      job.pipelines=renderer.levelPipelines?.(game,job.ready.id,job.ready.raw,job.ready.base,job.ready.materials,job.ready.sky)??0
      job.drop=()=>renderer.dropLevel?.(job.pipelines)
    }
    const clock=this.now(),tick=game.tick()
    const plan=compiling=>this.policy.pe_level_tick(job.at,tick,cancel,job.retryAt!=null,clock-job.retryAt,
      job.to!==job.from,!!job.ready,compiling,clock-(job.wait??clock))
    let action=job?plan(false):0
    if((action&8)&&job.pipelines)action=plan(renderer.compiling(job.pipelines))
    const due=!!(action&1)
    if(action&2)this.begin(job)
    if(action&4){
      if(job.wait==null){job.wait=this.now();this.report(job,'waiting')}
      return 'held'
    }
    if(action&8){
      const start=this.now()
      let prepared
      try{prepared=await this.prepare(renderer,game,job.ready)}
      catch(error){
        const reason=message(error)
        if(reason.includes('device_lost')||reason.includes('Device was lost'))throw error
        if(this.job!==job)return 'held'
        job.wait??=start
        this.retry(job,error)
        return 'held'
      }
      if(this.job!==job){
        prepared?.free?.()
        return 'held'
      }
      job.prepared?.free?.()
      job.prepared=prepared
      job.prepareMs=this.now()-start
    }
    try{
      const activation=due?this.now():0
      advance()
      if(due)job.activateMs=this.now()-activation
      const after=JSON.parse(game.levelStatus())
      const result=this.policy.pe_level_result(before.serial!==after.serial,!!job,due,after.id===job?.to,!!after.pending)
      if(result===3)throw Error('Level boundary mismatch')
      if(result===2){
        const commit=this.now()
        let kept=false
        if(job.prepared){
          const resource=job.prepared
          job.prepared=null
          kept=!!renderer.commitLevel(game,resource)
        }
        this.publish(job.ready,game,kept)
        if(!kept)this.bundles?.clear()
        job.commitMs=this.now()-commit
        this.report(job,'loaded')
        this.discard()
      }else if(result===1){
        this.report(job,after.last?.status||'cancelled',after.last?.reason)
        if(job!==this.job){job.prepared?.free?.();job.prepared=null}
        this.discard()
      }
      this.observe(game,after)
      return result===2?'loaded':'advanced'
    }catch(error){
      if(job&&job!==this.job){job.prepared?.free?.();job.prepared=null}
      this.discard()
      throw error
    }
  }

  // No resource transaction is necessary on an explicit retry of the
  // current discrete level. Keep pending transitions on the staged path.
  resetResident(game,{seed,seat,level}){
    if(this.index.stream||this.job||this.warm||typeof level!=='string'||
       !Object.hasOwn(this.index.scenes,level)||!game.resetResident?.(seed,seat,level))return false
    this.publish(undefined,game,false)
    this.observe(game,JSON.parse(game.levelStatus()))
    return true
  }
  // Other resets, restore and seek are two-phase. Decode and replay on a private
  // cursor, then replace the old recorder only after required data is valid.
  async navigate(game,renderer,mutate,beforeCommit,opening=null,prepared){
    const next=prepared??game.navigationCopy(this.index.stream?null:opening)
    const from=JSON.parse(game.levelStatus()).id
    let staged=null,job
    try{
      mutate(next)
      const status=JSON.parse(next.levelStatus())
      let bundle
      if(status.id!==from){
        const start=this.now()
        job={from,to:status.id,at:next.tick(),start,attempt:1,wait:start}
        this.report(job,'restoring')
        const direct=!this.index.stream&&next!==game&&opening===status.id&&!status.pending&&job.at===0
        bundle=await this.fetch(status.id,new AbortController(),job,direct)
        const prepare=this.now()
        staged=await this.prepare(renderer,next,bundle,direct)
        job.prepareMs=this.now()-prepare
      }
      beforeCommit?.()
      const commit=this.now()
      let kept=false
      if(staged){
        const resource=staged
        staged=null
        const admitted=renderer.commitLevel(next,resource)
        kept=!!(admitted?.then?await admitted:admitted)
      }
      this.discard()
      const before=bundle?.meta&&!kept&&this.bundles?this.resident():null
      this.publish(bundle,next,kept)
      if(before)this.bundles.published(before,bundle)
      else if(bundle&&!kept)this.bundles?.clear()
      if(job){job.commitMs=this.now()-commit;this.report(job,'restored')}
      this.observe(next,status)
      game.free()
      return next
    }catch(error){
      staged?.free()
      next.free()
      if(job)this.report(job,'rollback',message(error))
      throw error
    }
  }
}

// Catalogue pages, paged manifests, per-page cell bundles and inline cell
// packages of a streamed world. The worker asks the renderer what it would
// draw, fetches a few digest-checked files at a time and installs them
// between frames. Arrival order only changes what is drawn.
export class CellFeed {
  constructor(files,asset,{limit,every,index,bundleCacheLimit,policy}={}){
    this.files=files
    this.asset=asset
    this.policy=policy
    this.limit=limit??policy.pe_level_defaults(1)
    this.every=every??policy.pe_level_defaults(2)
    this.mode=index?.stream?.manifest?.mode||null
    this.bundleCacheLimit=Math.max(1,bundleCacheLimit??policy.pe_level_defaults(3))
    this.invalidate()
  }
  free(){
    this.book?.free();this.book=null
    this.archive?.free();this.archive=null
    this.ready=[]
  }
  // A replacement can reuse coordinates and file names. Each outstanding
  // operation refers to one generation and may only publish back to it.
  invalidate(){
    this.free()
    this.book=new this.policy.StreamBook(BigInt(this.bundleCacheLimit))
    this.archive=new this.policy.StreamArchive()
    this.names=new Map();this.pages=[];this.addresses=[]
    this.stats=null;this.frame=0
    this.bytes=this.installed=this.manifestsLoaded=this.bundlesLoaded=0
  }
  ticket(path){
    let id=this.names.get(path)
    if(!id){id=this.book.register();this.names.set(path,id)}
    return id
  }
  attempts(path){return this.book.attempts(this.names.get(path)||0)}
  address(id,path){
    if(this.addresses[id])return this.addresses[id]
    const page=this.archive.region(path),key=path.slice(13,-5)
    const mKey='stream/manifests/'+page+'.json',bKey='stream/bundles/'+page+'.json'
    const manifest=this.files[mKey]?this.ticket(mKey):0,bundle=this.files[bKey]?this.ticket(bKey):0
    if(bundle)this.pages[bundle]=page
    return this.addresses[id]={page,key,mKey,bKey,manifest,bundle}
  }
  async read(id,path,kind){
    const book=this.book
    try{
      const bytes=await this.asset(path,false)
      if(book!==this.book)return
      this.bytes+=bytes.byteLength
      if(kind===4){
        const page=this.pages[id]
        if(!this.archive.bundle(page,bytes)||!book.store(id,1)){
          book.reject(id)
          return
        }
        book.finish(id)
        for(let old;(old=book.evicted());)this.archive.discard(this.pages[old])
        this.bundlesLoaded++
      }else if(book.queue(id)){
        this.ready.push({id,path,kind,bytes})
      }
    }catch{if(book===this.book)book.reject(id)}
  }
  tick(renderer,game){
    if(this.generation!==undefined&&this.generation!==renderer.cellGeneration)this.invalidate()
    this.generation=renderer.cellGeneration
    const book=this.book
    for(const {id,path,kind,bytes} of this.ready){
      try{
        if(!renderer.cellReceive(this.archive,path,bytes)){book.reject(id);continue}
        if(kind===3){book.publish(id);this.manifestsLoaded++}
        else{book.finish(id);this.installed++}
      }catch{book.reject(id)}
    }
    this.ready.length=0
    if((this.frame++)%this.every)return
    const want=JSON.parse(renderer.cellWants(game))
    if(!want)return
    this.stats=want
    const restored=[]
    for(const path of want.cells||[]){
      const id=this.ticket(path),a=this.address(id,path)
      const action=book.cell(id,this.limit,!!this.files[path],!!a.page,this.mode==='paged'||want.mode==='paged',a.manifest,a.bundle)
      if(action===1)break
      if(action===2)this.read(id,path,action)
      if(action===3)this.read(a.manifest,a.mKey,action)
      if(action===4)this.read(a.bundle,a.bKey,action)
      if(action===5){
        try{
          if(!renderer.cellRestore(this.archive,a.page,a.key)){book.reject(id);continue}
          this.installed++
          restored.push(id)
        }catch{book.reject(id)}
      }
    }
    for(const id of restored)book.finish(id)
    for(const path of want.pages||[]){
      const id=this.ticket(path)
      const action=book.page(id,this.limit,!!this.files[path])
      if(action===1)break
      if(action===2)this.read(id,path,action)
    }
  }
  report(){
    return {
      inFlight:this.book.loading()+this.book.decoding(),
      installed:this.installed,
      bytes:this.bytes,
      failed:this.book.failed(),
      manifestsLoaded:this.manifestsLoaded,
      bundlesLoaded:this.bundlesLoaded,
      ...(this.stats||{}),
    }
  }
}

// Offline capture has no later frame in which to finish a request. The
// worker supplies a manifest-checked reader. Keep at most one page bundle
// in memory at a time and install only the cells the renderer asked for.
export async function finishCellFrame(renderer,game,eye,read){
  if(!Array.isArray(eye)||eye.length!==3||!eye.every(Number.isFinite))
    throw Error('missing streamed film camera')
  const query=()=>{
    const w=JSON.parse(renderer.cellWantsAt(game,...eye))
    if(!w||!['inline','paged'].includes(w.mode)||!Array.isArray(w.cells)||!Array.isArray(w.pages))
      throw Error('missing streamed film region')
    return w
  }
  const want=query()
  if(!want.cells.length&&!want.pages.length)return
  const archive=renderer.cellArchive()
  const receive=async path=>{
    if(!renderer.cellReceive(archive,path,await read(path)))throw Error('missing film cell data '+path)
  }
  try{
    const manifests=new Set(want.manifests||[]),groups=new Map()
    if(want.mode==='paged')for(const path of want.cells){
      const name=archive.region(path)
      if(!name)throw Error('invalid film cell '+path)
      manifests.add('stream/manifests/'+name+'.json')
      if(!groups.has(name))groups.set(name,[])
      groups.get(name).push(path.slice(13,-5))
    }
    for(const path of manifests)await receive(path)
    for(const path of want.pages)await receive(path)
    if(want.mode==='inline')for(const path of want.cells)await receive(path)
    for(const [name,items] of groups){
      const bytes=await read('stream/bundles/'+name+'.json')
      if(!archive.bundle(name,bytes))throw Error('missing film cell bundle '+name)
      for(const key of items){
        if(!renderer.cellRestore(archive,name,key))throw Error('missing film cell '+key)
      }
      archive.discard(name)
    }
  }finally{archive.free()}
  const after=query()
  if(after.cells.length||after.pages.length)throw Error('incomplete streamed film frame')
}
