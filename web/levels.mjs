// Optional worker-side streaming for scripted games. Network and GPU timing
// are observations only. A level can become active at one recorded tick.
const message = e => String(e?.message || e)
const text = bytes => new TextDecoder().decode(bytes)
const empty = new Uint8Array()

export class LevelStream {
  constructor(index,files,{asset,send,publish,now,timeoutMs=10000}){
    const folders=Object.values(index?.scenes||{})
    if(index?.version!==1 || !folders.length || folders.length>32 ||
       !Object.hasOwn(index.scenes,index.initial) || index.scenes[index.initial]!=='' ||
       new Set(folders).size!==folders.length ||
       folders.some(v=>v!=='' && (typeof v!=='string'||!/^levels\/[0-9a-f]{20}\/$/.test(v)))){
      throw Error('Invalid level index')
    }
    this.index=index
    this.files=files
    this.asset=asset
    this.send=send
    this.publish=publish
    this.now=now
    this.timeoutMs=timeoutMs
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
    const deadline=setTimeout(()=>controller.abort(),this.timeoutMs)
    const get=(name,optional=false)=>{
      const key=prefix+name
      return optional && !this.files[key]?null:this.asset(key,false,controller.signal)
    }
    try{
      const [meta,base,materials,sky]=await Promise.all([
        get('scenery.json'),get('scenery/foundation.mesh'),get('materials/coarse.mat',true),get('world.sky',true)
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
    if(!to||to===status.id||!Object.hasOwn(this.index.scenes,to)){
      this.evict()
      return
    }
    if(this.warm?.to===to&&this.warm.from===status.id)return
    this.evict()
    const hint=this.warm={from:status.id,to,at:null,start:this.now(),attempt:0}
    const cap=this.index.cells?.maxBytes
    const pkg=this.index.cells?.packages?.[to]
    const folder=this.index.scenes[to]
    // Price the precise set that fetch() will request. An absent or stale
    // estimate disables speculation and leaves activation checks intact.
    const required=['scenery.json','scenery/foundation.mesh','materials/coarse.mat','world.sky']
      .map(name=>folder+name).filter((name,i)=>i<2||this.files[name])
    const lengths=required.map(key=>this.files[key]?.bytes)
    const measured=lengths.every(n=>Number.isSafeInteger(n)&&n>0)
    hint.bytes=measured?lengths.reduce((sum,n)=>sum+n,0):0
    if(!Number.isInteger(cap)||cap<1024||cap>64*1024*1024||
       !Array.isArray(pkg?.foundation)||pkg.foundation.length!==required.length||
       !required.every(name=>pkg.foundation.includes(name))||
       !measured||hint.bytes!==pkg.foundationBytes||
       hint.bytes>cap){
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
    job.retryAt=this.now()+Math.min(8000,1000*job.attempt)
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
    const p=status.pending
    if(game.ended()){this.discard();return}
    if(!p){
      if(this.job)this.discard()
      this.prefetch(game,status)
      return
    }
    if(this.job && this.job.at===p.at && this.job.to===p.to)return
    const hint=this.warm
    if(hint?.controller&&!hint.failed&&hint.to===p.to&&hint.from===status.id){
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
    if(job.to!==job.from)this.begin(job)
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
  canBatch(game){
    return !this.job && !this.warm &&
      typeof game.levelFlags==='function' &&
      typeof game.advanceLevelsProfiled==='function' &&
      game.levelFlags()===0
  }
  async step(game,renderer,steps,input,pulse,applyControls){
    let remaining=steps,advanced=0,pendingPulse=pulse||null
    while(remaining>0&&!game.ended()){
      if(this.canBatch(game)){
        const batch=pendingPulse?1:remaining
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
    const due=job && job.at===game.tick()+1
    const key=this.index.cancelInput
    const cancel=input===undefined?before.cancelling:!!key&&Math.round((input[key]||0)*1000)>0
    if(job && job.retryAt!=null && job.retryAt<=this.now() && !(due&&cancel))this.begin(job)
    if(due && !cancel && job.to!==job.from){
      if(!job.ready){
        if(job.wait==null){job.wait=this.now();this.report(job,'waiting')}
        return 'held'
      }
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
      const changed=before.serial!==after.serial
      if(changed){
        if(!due || after.id!==job.to)throw Error('Level boundary mismatch')
        const commit=this.now()
        if(job.prepared){
          const resource=job.prepared
          job.prepared=null
          renderer.commitLevel(game,resource)
        }
        this.publish(job.ready,game)
        job.commitMs=this.now()-commit
        this.report(job,'loaded')
        this.discard()
      }else if(job && (due||!after.pending)){
        this.report(job,after.last?.status||'cancelled',after.last?.reason)
        if(job!==this.job){job.prepared?.free?.();job.prepared=null}
        this.discard()
      }
      this.observe(game,after)
      return changed?'loaded':'advanced'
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
      if(staged){
        const resource=staged
        staged=null
        renderer.commitLevel(next,resource)
      }
      this.discard()
      this.publish(bundle,next)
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

// Catalogue pages and cell packages of a streamed world. The worker asks the
// renderer what it would draw, fetches a few files at a time and installs
// them between frames. Arrival order only changes what is drawn.
export class CellFeed {
  constructor(files,asset,{limit=4,every=8}={}){
    this.files=files
    this.asset=asset
    this.limit=limit
    this.every=every
    this.frame=0
    this.flight=new Set()
    this.ready=[]
    this.failed=new Map()
    this.bytes=0
    this.installed=0
  }
  tick(renderer,game){
    while(this.ready.length){
      const bytes=this.ready.shift()
      try{renderer.cellData(new TextDecoder().decode(bytes));this.installed++}
      catch(e){this.failed.set('decode',String(e?.message||e))}
    }
    if((this.frame++)%this.every)return
    const want=JSON.parse(renderer.cellWants(game))
    if(!want)return
    this.stats=want
    for(const key of [...want.cells,...want.pages]){
      if(this.flight.size>=this.limit)break
      if(this.flight.has(key)||!this.files[key]||(this.failed.get(key)||0)>=3)continue
      this.flight.add(key)
      this.asset(key,false).then(bytes=>{this.bytes+=bytes.byteLength;this.ready.push(bytes)})
        .catch(()=>this.failed.set(key,(this.failed.get(key)||0)+1))
        .finally(()=>this.flight.delete(key))
    }
  }
  report(){
    return {inFlight:this.flight.size,installed:this.installed,bytes:this.bytes,failed:this.failed.size,...(this.stats||{})}
  }
}
