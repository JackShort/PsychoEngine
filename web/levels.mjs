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

export class LevelStream {
  constructor(index,files,{asset,send,publish,now,resident,policy,timeoutMs}){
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
    this.send=send
    this.publish=publish
    this.now=now
    this.policy=policy
    this.timeoutMs=timeoutMs??policy.pe_level_defaults(0)
    this.warm=null
    this.job=null
  }
  async fetch(id,controller,job){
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
    const get=(name,optional=false)=>{
      const key=prefix+name
      return optional && !this.files[key]?null:this.asset(key,false,controller.signal)
    }
    try{
      const [meta,base,materials,sky]=await Promise.all([
        get('scenery.json'),readFoundation(this.files,prefix,(key,into)=>this.asset(key,false,controller.signal,null,undefined,into)),get('materials/coarse.mat',true),get('world.sky',true)
      ])
      if(controller.signal.aborted)throw Error('Level request timed out')
      const received=this.now()
      const raw=text(meta)
      const scenery=JSON.parse(raw)
      if(job){
        job.fetchMs=received-started
        job.decodeMs=this.now()-received
        job.bytes=meta.byteLength+base.byteLength+(materials?.byteLength||0)+(sky?.byteLength||0)
      }
      return {id,prefix,raw,scenery,base,materials,sky}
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
      ...(job.bytes!=null?{bytes:job.bytes,reused:!!job.reused}:{})})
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
    // Price the precise set that fetch() will request. An absent or stale
    // estimate disables speculation and leaves activation checks intact.
    const required=[folder+'scenery.json',...foundationFiles(this.files,folder),
      ...['materials/coarse.mat','world.sky'].map(name=>folder+name).filter(name=>this.files[name])]
    const lengths=required.map(key=>this.files[key]?.bytes)
    const measured=lengths.every(n=>Number.isSafeInteger(n)&&n>0)
    hint.bytes=measured?lengths.reduce((sum,n)=>sum+n,0):0
    const complete=measured&&Array.isArray(pkg?.foundation)&&pkg.foundation.length===required.length&&
      required.every(name=>pkg.foundation.includes(name))&&typeof cap==='number'&&typeof pkg.foundationBytes==='number'
    if(this.policy.pe_level_prefetch(known,to!==status.id,false,cap,complete,hint.bytes,pkg?.foundationBytes)!==3){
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
  prepare(renderer,game,bundle){
    return renderer.prepareLevel(game,bundle.id,bundle.raw,bundle.base,bundle.materials||empty,bundle.sky||empty)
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
    if(job?.ready && job.to!==job.from)job.pipelines??=renderer.levelPipelines?.(game,job.ready.id,job.ready.raw,job.ready.base,job.ready.materials,job.ready.sky)??0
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

  // Reset, restore and seek are two-phase. Decode and replay on a private
  // cursor, then replace the old recorder only after required data is valid.
  async navigate(game,renderer,mutate,beforeCommit){
    const next=game.navigationCopy()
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
        bundle=await this.fetch(status.id,new AbortController(),job)
        const prepare=this.now()
        staged=await this.prepare(renderer,next,bundle)
        job.prepareMs=this.now()-prepare
      }
      beforeCommit?.()
      const commit=this.now()
      let kept=false
      if(staged){
        const resource=staged
        staged=null
        kept=!!renderer.commitLevel(next,resource)
      }
      this.discard()
      this.publish(bundle,next,kept)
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

async function sha256Hex(bytes){
  const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
  return [...digest].map(b=>b.toString(16).padStart(2,'0')).join('')
}

function cellKeyToPage(key){
  const m=/^stream\/cells\/(c(-?\d+)_(-?\d+)_(-?\d+))\.json$/.exec(key)
  if(!m)return null
  const x=Number(m[2]),y=Number(m[3]),z=Number(m[4])
  const px=Math.floor(x/16),pz=Math.floor(z/16)
  return {cellId:m[1],page:[px,pz],y,pageName:`p${px}_${y}_${pz}`}
}

function pageKeyToName(key){
  const m=/^stream\/pages\/(p-?\d+_-?\d+_-?\d+)\.json$/.exec(key)
  return m?m[1]:null
}

// Extract exact UTF-8 byte slices of each direct member inside a top-level
// JSON object's `"cells"` map so per-cell SHA-256 verification matches the
// exporter's exact canonical bytes without JSON float reformatting drift.
export function extractBundleCellSlices(bytes){
  const len=bytes.byteLength
  const skipWs=i=>{while(i<len&&(bytes[i]===32||bytes[i]===9||bytes[i]===10||bytes[i]===13))i++;return i}
  const readStr=start=>{
    if(bytes[start]!==34)return null
    let i=start+1
    while(i<len){
      if(bytes[i]===92){i+=2;continue}
      if(bytes[i]===34)return [JSON.parse(text(bytes.subarray(start,i+1))),i+1]
      i++
    }
    return null
  }
  const skipVal=start=>{
    let i=skipWs(start)
    if(i>=len)return null
    const b=bytes[i]
    if(b===123||b===91){
      let depth=0,inStr=false
      while(i<len){
        const ch=bytes[i]
        if(inStr){
          if(ch===92){i+=2;continue}
          if(ch===34)inStr=false
        }else if(ch===34){inStr=true}
        else if(ch===123||ch===91){depth++}
        else if(ch===125||ch===93){depth--;if(depth===0)return i+1}
        i++
      }
      return null
    }
    if(b===34){const r=readStr(i);return r?r[1]:null}
    while(i<len&&bytes[i]!==44&&bytes[i]!==125&&bytes[i]!==93&&bytes[i]!==32&&bytes[i]!==9&&bytes[i]!==10&&bytes[i]!==13)i++
    return i
  }
  let i=skipWs(0)
  if(bytes[i]!==123)return null
  i=skipWs(i+1)
  while(i<len&&bytes[i]!==125){
    const kr=readStr(i)
    if(!kr)return null
    const key=kr[0]
    i=skipWs(kr[1])
    if(bytes[i]!==58)return null
    i=skipWs(i+1)
    if(key==='cells'){
      if(bytes[i]!==123)return null
      i=skipWs(i+1)
      const slices=new Map()
      while(i<len&&bytes[i]!==125){
        const cr=readStr(i)
        if(!cr)return null
        const ckey=cr[0]
        i=skipWs(cr[1])
        if(bytes[i]!==58)return null
        const vs=skipWs(i+1)
        const ve=skipVal(vs)
        if(ve==null)return null
        slices.set(ckey,bytes.subarray(vs,ve))
        i=skipWs(ve)
        if(bytes[i]===44)i=skipWs(i+1)
        else break
      }
      return slices
    }
    const end=skipVal(i)
    if(end==null)return null
    i=skipWs(end)
    if(bytes[i]===44)i=skipWs(i+1)
    else break
  }
  return null
}

// Catalogue pages, paged manifests, per-page cell bundles and inline cell
// packages of a streamed world. The worker asks the renderer what it would
// draw, fetches a few digest-checked files at a time and installs them
// between frames. Arrival order only changes what is drawn.
export class CellFeed {
  constructor(files,asset,{policy,limit,every,index=null,bundleCacheLimit}={}){
    this.files=files
    this.asset=asset
    this.policy=policy
    this.limit=limit??policy.pe_level_defaults(1)
    this.every=every??policy.pe_level_defaults(2)
    this.index=index
    this.mode=index?.stream?.manifest?.mode||null
    this.bundleCacheLimit=Math.max(1,bundleCacheLimit??policy.pe_level_defaults(3))
    this.generation=undefined
    this.invalidate()
  }
  // A replacement can reuse a cell coordinate and the file name behind it.
  // Pending reads use the old flight set and cannot publish to its successor.
  invalidate(){
    this.stats=null
    this.frame=0
    this.flight=new Set()
    this.unpacking=new Set()
    this.queued=new Set()
    this.ready=[]
    this.failed=new Map()
    this.manifests=new Map()
    this.bundles=new Map()
    this.bytes=0
    this.installed=0
    this.manifestsLoaded=0
    this.bundlesLoaded=0
  }
  recordFailure(key){
    this.failed.set(key,(this.failed.get(key)||0)+1)
  }
  enqueue(key,payload,count=true){
    if(this.queued.has(key))return
    this.queued.add(key)
    this.ready.push({key,payload,count})
  }
  cacheBundle(pageName,entry){
    if(this.bundles.has(pageName))this.bundles.delete(pageName)
    while(this.bundles.size>=this.bundleCacheLimit){
      const oldest=this.bundles.keys().next().value
      if(oldest===undefined)break
      this.bundles.delete(oldest)
    }
    this.bundles.set(pageName,entry)
  }
  readAsset(key,accept){
    const flight=this.flight
    const current=()=>flight===this.flight
    flight.add(key)
    this.asset(key,false).then(bytes=>{
      if(current())return accept(bytes,current)
    }).catch(()=>{if(current())this.recordFailure(key)})
      .finally(()=>flight.delete(key))
  }
  fetchManifest(pageName,mKey,bKey){
    this.readAsset(mKey,bytes=>{
      this.bytes+=bytes.byteLength
      const raw=text(bytes)
      const parsed=JSON.parse(raw)
      if(!parsed||parsed.version!==1||parsed.name!==pageName||
         !parsed.cells||typeof parsed.cells!=='object'||
         !parsed.pageFile||typeof parsed.pageFile.sha256!=='string'){
        throw Error('Invalid page manifest '+mKey)
      }
      if(parsed.mode==='paged'&&(!parsed.bundle||parsed.bundle.path!==bKey||
         !Number.isSafeInteger(parsed.bundle.bytes)||typeof parsed.bundle.sha256!=='string')){
        throw Error('Invalid paged bundle metadata in '+mKey)
      }
      this.manifests.set(pageName,parsed)
      this.manifestsLoaded++
      this.enqueue(mKey,raw,false)
    })
  }
  fetchBundle(pageName,bKey){
    const manifest=this.manifests.get(pageName)
    if(!manifest?.bundle)return
    this.readAsset(bKey,async(bytes,current)=>{
      this.bytes+=bytes.byteLength
      if(bytes.byteLength!==manifest.bundle.bytes){
        throw Error('Bundle size mismatch '+bKey)
      }
      const digest=await sha256Hex(bytes)
      if(!current())return
      if(digest!==manifest.bundle.sha256){
        throw Error('Bundle digest mismatch '+bKey)
      }
      const slices=extractBundleCellSlices(bytes)
      if(!slices||slices.size===0){
        throw Error('Empty or invalid bundle '+bKey)
      }
      const parsed=JSON.parse(text(bytes))
      if(parsed?.version!==1||parsed?.name!==pageName||!Array.isArray(parsed.page)){
        throw Error('Invalid bundle header '+bKey)
      }
      this.cacheBundle(pageName,{page:parsed.page,y:parsed.y??0,name:pageName,slices})
      this.bundlesLoaded++
    })
  }
  unpackCellFromBundle(key,info){
    const {cellId,pageName}=info
    const manifest=this.manifests.get(pageName)
    const bundle=this.bundles.get(pageName)
    if(!manifest||!bundle)return
    // Refresh LRU order.
    this.bundles.delete(pageName)
    this.bundles.set(pageName,bundle)
    const meta=manifest.cells?.[cellId]
    const slice=bundle.slices.get(cellId)
    if(!meta||!slice||slice.byteLength!==meta.bytes){
      this.recordFailure(key)
      return
    }
    const pending=this.unpacking
    pending.add(key)
    sha256Hex(slice).then(digest=>{
      if(pending!==this.unpacking)return
      if(digest!==meta.sha256){
        this.recordFailure(key)
        return
      }
      const envelope=`{"version":1,"partial":true,"page":${JSON.stringify(bundle.page)},"y":${bundle.y},"name":${JSON.stringify(pageName)},"cells":{${JSON.stringify(cellId)}:${text(slice)}}}`
      this.enqueue(key,envelope,true)
    }).catch(()=>{if(pending===this.unpacking)this.recordFailure(key)})
      .finally(()=>pending.delete(key))
  }
  tick(renderer,game){
    if(this.generation!==undefined&&this.generation!==renderer.cellGeneration)this.invalidate()
    this.generation=renderer.cellGeneration
    while(this.ready.length){
      const item=this.ready.shift()
      this.queued.delete(item.key)
      const payload=typeof item.payload==='string'?item.payload:text(item.payload)
      try{
        renderer.cellData(payload)
        if(item.count)this.installed++
      }catch{
        this.recordFailure(item.key||'decode')
      }
    }
    if((this.frame++)%this.every)return
    const want=JSON.parse(renderer.cellWants(game))
    if(!want)return
    this.stats=want
    for(const key of want.cells||[]){
      const info=cellKeyToPage(key),pageName=info?.pageName
      const mKey=`stream/manifests/${pageName}.json`,bKey=`stream/bundles/${pageName}.json`
      const action=this.policy.pe_level_cell(
        this.queued.has(key)||this.unpacking.has(key),this.failed.get(key)||0,this.flight.size>=this.limit,
        !!this.files[key],this.flight.has(key),!!info,this.mode==='paged'||want.mode==='paged',
        !!this.files[mKey],this.manifests.has(pageName),this.flight.has(mKey),this.failed.get(mKey)||0,
        !!this.files[bKey],this.bundles.has(pageName),this.flight.has(bKey),this.failed.get(bKey)||0)
      if(action===1)break
      if(action===3)this.fetchManifest(pageName,mKey,bKey)
      if(action===4)this.fetchBundle(pageName,bKey)
      if(action===5)this.unpackCellFromBundle(key,info)
      if(action===2){
        this.readAsset(key,bytes=>{this.bytes+=bytes.byteLength;this.enqueue(key,bytes,true)})
      }
    }
    for(const key of want.pages||[]){
      const action=this.policy.pe_level_page(this.queued.has(key),this.failed.get(key)||0,
        this.flight.size>=this.limit,!!this.files[key],this.flight.has(key))
      if(action===1)break
      if(action!==2)continue
      this.readAsset(key,async(bytes,current)=>{
        this.bytes+=bytes.byteLength
        const pName=pageKeyToName(key)
        const pf=pName?this.manifests.get(pName)?.pageFile:null
        if(pf&&(bytes.byteLength!==pf.bytes||(await sha256Hex(bytes))!==pf.sha256)){
          throw Error('Page digest mismatch '+key)
        }
        if(current())this.enqueue(key,bytes,true)
      })
    }
  }
  report(){
    return {
      inFlight:this.flight.size+this.unpacking.size,
      installed:this.installed,
      bytes:this.bytes,
      failed:this.failed.size,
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
  for(const path of want.manifests||[])renderer.cellData(text(await read(path)))
  for(const path of want.pages)renderer.cellData(text(await read(path)))
  if(want.mode==='inline'){
    for(const path of want.cells)renderer.cellData(text(await read(path)))
  }else{
    const groups=new Map()
    for(const path of want.cells){
      const info=cellKeyToPage(path)
      if(!info)throw Error('invalid film cell '+path)
      if(!groups.has(info.pageName))groups.set(info.pageName,[])
      groups.get(info.pageName).push(info)
    }
    for(const [name,items] of groups){
      const bytes=await read('stream/bundles/'+name+'.json')
      const slices=extractBundleCellSlices(bytes)
      for(const {cellId,page,y} of items){
        const part=slices?.get(cellId)
        if(!part)throw Error('missing film cell '+cellId)
        // Keep exact member bytes for the renderer's per-cell digest check.
        const prefix=JSON.stringify({version:1,partial:true,page,y,name}).slice(0,-1)
        renderer.cellData(prefix+',"cells":{'+JSON.stringify(cellId)+':'+text(part)+'}}')
      }
    }
  }
  const after=query()
  if(after.cells.length||after.pages.length)throw Error('incomplete streamed film frame')
}
