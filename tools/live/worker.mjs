// This observer is appended in memory by the development host. Nothing here
// is linked or copied into the exported game. The original renderer draws once.
// The player may import these classes in start(). Bind to that exact module
// instance via the worker's module map, independent of runtime-local names.
import * as observedPlayerTypes from './player.js'
{
  // The connected agent may publish new product buffers at any tick.
  if(typeof fixedProducts!=='undefined')fixedProducts=false
  const {Game,Renderer,PlanarRenderer}=observedPlayerTypes
  const renderTypes=typeof PlanarRenderer==='function'?[Renderer,PlanarRenderer]:[Renderer]
  const nativeUI=()=>typeof interfacePack!=='undefined'&&!!interfacePack&&typeof renderer?.interface_tree==='function'
  const panel={events:[],viewport:{},previousPack:null}
  globalThis.__interfaceItem=query=>{
    if(!nativeUI()||typeof renderer.interface_item!=='function')throw Error('A current portable UI build is required for virtual items')
    return JSON.parse(renderer.interface_item(JSON.stringify(query)))
  }
  globalThis.__interfaceTree=({start=0,limit=64,hidden=false,item}={})=>{
    if(!nativeUI())return null
    const report=JSON.parse(renderer.interface_tree(start,limit,hidden))
    if(item)report.item=globalThis.__interfaceItem(item)
    if(meta)report.stamp={frame:meta.frame,run:meta.run,tick:meta.tick,sequence:meta.sequence,gpuFrame:meta.gpuFrame}
    return report
  }
  globalThis.__interfacePreview=c=>{
    if(!nativeUI())return false
    if(c.type==='preview'){
       const {locale,theme,scale,variables,textScale,reducedMotion,contrast,safeArea}=c
       const changes={}
       for(const [k,v]of Object.entries({locale,theme,scale,variables,textScale,reducedMotion,contrast,safeArea})){
         if(v===undefined)continue
         if(k==='theme'&&typeof v==='string'&&v.startsWith('#')){changes.variables={'--accent':v};continue}
         if((k==='scale'||k==='textScale')&&!(Number.isFinite(v)&&v>=.4&&v<=3))throw Error('invalid UI preview scale')
         if(k==='safeArea'&&(!Array.isArray(v)||v.length!==4||v.some(n=>!Number.isFinite(n)||n<0||n>1024)))throw Error('Expected 4 safe area insets')
         if((k==='theme'||k==='locale')&&(typeof v!=='string'||v.length>128))throw Error('Expected a theme or locale name')
         if((k==='reducedMotion'||k==='contrast')&&typeof v!=='boolean')throw Error('Expected a boolean preview flag')
         if(k==='variables'&&(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length>128||Object.entries(v).some(([n,s])=>!n.startsWith('--')||typeof s!=='string')))throw Error('Expected CSS custom properties')
         changes[k]=v
       }
       panel.viewport=c.reset?{}:{...panel.viewport,...changes}
    }else{
      if(c.type==='push'&&!c.screen)c.screen={tag:'dialog',props:{id:'experiment',style:{position:'absolute',inset:'20%',flexDirection:'column',padding:'32px',background:'#191f26'}},
         children:[{tag:'heading',props:{id:'experiment-name'},text:c.title||'Inspection'},{tag:'text',props:{id:'experiment-description'},text:c.description||''}]}
      panel.events.push({...c,source:'direct experiment'})
    }
    return true
  }
  globalThis.__interfaceSwap=bytes=>{
     if(!nativeUI())throw Error('This game has no portable interface')
     const result=JSON.parse(renderer.interface_load(bytes))
     panel.previousPack=interfacePack
     interfacePack=bytes
     return {...result,tick:g.tick(),afterFrame:ordinal}
  }
  globalThis.__describeParams=()=>JSON.parse(typeof g?.describe_params==='function'?g.describe_params():'{}')
  globalThis.__settledPoseOps=()=>JSON.parse(typeof g?.settledPoseOps==='function'?g.settledPoseOps():'[]')
  globalThis.__applyParams=plan=>{
     const {values={},preview=false,clearPreview=[]}=plan||{}
     if(typeof g.set_param!=='function'||typeof g.describe_params!=='function')
       throw Error('Rebuild the game with a player supporting typed runtime parameters')
     const before=JSON.parse(g.describe_params()).params||{}
     const applied=[]
     const rollback={}
     const toClear=[]
     const cleared=new Set(clearPreview)
     try{
       for(const name of cleared){
         // Report a dropped preview's value, so undoing this call restores it.
         if(before[name]?.source==='preview')rollback[name]=before[name].value
         if(typeof g.clear_param_preview==='function')g.clear_param_preview(name)
       }
       for(const [name,val] of Object.entries(values)){
         if(cleared.has(name))continue
         const prev=Object.hasOwn(before,name)?before[name]:null
         if(prev){
           // A write made while the game is paused still waits for its tick.
           rollback[name]=prev.source==='preview'?prev.value:prev.pending??prev.value
           if(preview&&prev.source!=='preview')toClear.push(name)
         }
         const encoded=JSON.stringify(val)
         if(preview)g.set_param_preview(name,encoded)
         else g.set_param(name,encoded)
         applied.push(name)
       }
     }catch(err){
       for(const name of [...applied].reverse()){
         try{
           if(toClear.includes(name)&&typeof g.clear_param_preview==='function')g.clear_param_preview(name)
           else if(Object.hasOwn(rollback,name)){
             const encoded=JSON.stringify(rollback[name])
             if(preview)g.set_param_preview(name,encoded)
             else g.set_param(name,encoded)
           }
         }catch{}
       }
       for(const name of cleared)if(Object.hasOwn(rollback,name))
         try{g.set_param_preview(name,JSON.stringify(rollback[name]))}catch{}
       throw err
     }
     mustRefresh=true
     return {applied,preview:!!preview,tick:g.tick(),afterFrame:ordinal,rollback,clearPreview:toClear}
  }
  // A build can be restored by seeking over an epoch or by publishing an
  // explicit reverse transition. Query the edition at draw time in both cases.
  const inputEditions=new Map()
  const observedEdition=()=>{
    if(!inputEditions.size)return null
    const revision=g.edition()
    if(!revision)return {inputBuild:manifest.build}
    return {inputBuild:inputEditions.get(revision),inputRevision:revision}
  }
  globalThis.__replacePluginInput=plan=>{
    const {id,fromBuild,inputBuild,fromRevision,inputRevision,expectedTick,review,input}=plan
    const replace=async()=>{
      if(suspended||!renderer)throw Error('Renderer is not ready')
      if(typeof renderer.replacePluginInput!=='function'||typeof g.edition!=='function')
        throw Error('Rebuild the game with a player supporting compiled input replacement')
      const active=observedEdition()??{inputBuild:manifest.build}
      if(active.inputBuild!==fromBuild||active.inputRevision&&active.inputRevision!==fromRevision)
        throw Error('The active input build changed')
      const tick=g.tick()
      if(expectedTick!=null&&expectedTick!==tick)throw Error('Plugin replacement tick mismatch. Current tick is '+tick)
      // The public host reserves receipt for request deduplication metadata.
      const {receipt:epoch,...answer}=JSON.parse(await renderer.replacePluginInput(g,tick,
        JSON.stringify({fromRevision,inputRevision,review,input})))
      inputEditions.set(fromRevision,fromBuild)
      inputEditions.set(inputRevision,inputBuild)
      mustRefresh=true
      return {...answer,epoch,inputBuild,inputRevision,previousInputBuild:fromBuild,afterFrame:ordinal,
        rollback:{id,fromBuild:inputBuild,build:fromBuild}}
    }
    const task=work.then(replace)
    work=task.catch(()=>{})
    return task
  }
  const renderFrame=render
  let liveFrozen=null
  const submit=globalThis.postMessage.bind(globalThis)
  const pending=new Set(),watch=new Set()
  const names=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','atmosphere','temporal','bloom','transfer']
  let request,requestTick,meta,ordinal=0,runNumber=0,previous=-1,runtimeErrors=0
  let newestTiming=null,previousInput='',historyIndex=0
  let time=()=>performance.timeOrigin+performance.now()

  let detailed=false,frameStart=0
  let selected=[],traceKeys='[]',probes=[],recorded=[],completed=[],inFlight=0,overflow=0
  const tags=new Map()
  const observeCost=()=>performance.now()
  const profile=Game.prototype.advance_profiled
  const poseSample=(game,alpha)=>JSON.parse(game.motion_sample(traceKeys,alpha))
  // Only split the host batch. Same game, authority and input queue.
  Game.prototype.advance_profiled=function(n){
    if(!selected.length||typeof this.motion_sample!=='function')return profile.call(this,n)
    for(let i=0;i<Math.min(30,n)&&!this.ended();i++){
      if(!recorded.length)recorded.push({...poseSample(this,1),at:time(),initial:true})
      const before=time()
      profile.call(this,1)
      const end=time()
      const state=poseSample(this,1)
      recorded.push({...state,at:end,before,readMs:time()-end})
    }
    return this.tick()
  }
  let coverageScene
  const measureVisibility=(r,entry,motion)=>{
    const entities=source.scene.entities
    if(coverageScene!==entities){coverageScene=entities;tags.clear()}
    if(!probes.length)return
    if(typeof r.survey!=='function'&&typeof PlanarRenderer==='function'&&r instanceof PlanarRenderer){entry.survey={unavailable:'Planar scene uses sprite bounds'};return}
    if(!r.survey||inFlight>=5){
      entry.surveyUnavailable=r.survey?'GPU observation queue full':'No coverage sampler in this build'
      overflow++
      return
    }
    const list=[]
    for(const id of probes){
      if(!tags.has(id)){
          const index=entities.findIndex(e=>e.id===id)
          if(index<0)continue
          tags.set(id,2000+index)
      }
      const position=motion.actors[id]?.translation
      if(position)list.push([tags.get(id),position,id])
    }
    if(!list.length)return
    const started=observeCost(),frame=entry.frame
    let query
    try{query=r.survey(JSON.stringify(list.map(([k,p])=>[k,p])))}
    catch(error){entry.surveyUnavailable=String(error);return}
    entry.surveyIssueMs=observeCost()-started
    inFlight++
    Promise.resolve(query).then(value=>{
      const s=JSON.parse(value)
      if(!Array.isArray(s.rows)||s.rows.length!==list.length)throw Error('Incomplete subject coverage')
      const subjects={}
      for(let i=0;i<list.length;i++){
        const id=list[i][2],sample=s.rows[i]
        if(sample?.tag!==list[i][0])throw Error('Subject coverage tag mismatch')
        const blocker=sample.centerTag
        sample.centerObject=blocker>=2000&&blocker<2000+entities.length?entities[blocker-2000].id:null
        subjects[id]=sample
      }
      completed.push({frame,gpuFrame:s.frame,width:s.width,height:s.height,subjects,completedMs:observeCost()-started})
    }).catch(err=>completed.push({frame,unavailable:String(err)})).finally(()=>{inFlight--})
  }
  function track(seconds){
    const axes=request?.input??{}
    const key=JSON.stringify(axes)
    const changed=key!==previousInput
    previousInput=key
    const tick=g.tick()
    if(previous>tick){runNumber++;historyIndex=0}
    const newEvents=JSON.parse(g.events(historyIndex))
    historyIndex+=newEvents.length
    const entry={...observedEdition(),frame:++ordinal,sequence:request?.sequence,run:runNumber,tick,prior:previous,
      changed,input:axes,workerMs:time(),seconds,events:newEvents.slice(-24),lostEvents:Math.max(0,newEvents.length-24),inputCursor:request?.observedInput}
    // A pulse belongs to the first committed step of this request. Held
    // controls remain separately inspectable on multi-step worker frames.
    if(request?.pulse&&request.input!==undefined&&tick>requestTick){
      entry.pulse={tick:requestTick+1,values:request.pulse}
      entry.changed=true
    }
    previous=tick
    return entry
  }
  function pick(id,ledger){
    const actor=ledger.play?.poses?.[id]
    if(actor){
      const b=ledger.play.physics?.bodies?.[id]
      return {...actor,...b?.pose,components:ledger.play.sdk?.members?.[id]?.components}
    }
    const group=ledger.groups?.find(v=>v.id===id)
    return group||null
  }
  async function sampleHDR(q,entry){
    if(!q.hdrPoints)return {}
    try{
      if(typeof renderer?.resolvedSamples!=='function')
        return {hdr:{unavailable:'Resolved scene light is unavailable for this renderer'}}
      const hdr=JSON.parse(await renderer.resolvedSamples(JSON.stringify(q.hdrPoints)))
      if(hdr.gpuFrame!==entry.gpuFrame)return {hdr:{unavailable:'Sample belongs to a different frame'}}
      return {hdr}
    }catch(e){return {hdr:{unavailable:String(e)}}}
  }
  function capture(){
    // convertToBlob snapshots the worker's actual output surface at this draw.
    // The cost of asynchronous PNG conversion does not hold the next simulation tick.
    let {width,height}=output
    // The thread that draws may own that surface. It copies what it drew last, which is this draw.
    const copied=renderer?.usesSubmitThread?renderer.copyPresentedBitmap?.():null
    const encoded=copied?Promise.resolve(copied).then(picture=>{
      // That thread has told by now whether this draw still waited for the shaders of its view.
      if(request?.liveEdit?.liveView?.active&&renderer.liveCompiling?.()){picture.close();return null}
      ;({width,height}=picture)
      const canvas=new OffscreenCanvas(width,height)
      canvas.getContext('2d',{alpha:false}).drawImage(picture,0,0)
      picture.close()
      return canvas.convertToBlob({type:'image/png'})
    }):output.convertToBlob({type:'image/png'})
    return encoded.then(async blob=>{
      if(!blob)return null
      if(blob.size>20*1024*1024)throw Error('frame exceeds capture limit')
      const bytes=new Uint8Array(await blob.arrayBuffer())
      let binary=''
      for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192))
      return {png:btoa(binary),bytes:bytes.length,width,height}
    })
  }
  function inspectNow(q,entry,ledger,report){
    const want=new Set(q.parts||['gameplay','renderer','camera','input','ui','audio','physics','entities','lights','memory','passes'])
    const result={stamp:entry}
    // The run so far, for a picture that another worker makes of this tick.
    if(q.recording)result.recording=g.save()
    if(want.has('ui')&&nativeUI())result.ui=globalThis.__interfaceTree({limit:q.limit||64})
    if(want.has('camera'))result.camera={...entry.camera,viewProjection:report.matrix,eye:report.eye,target:report.target}
    if(want.has('input'))result.input={held:entry.input,pulse:entry.pulse,latched:ledger.play?.controls,orders:ledger.orders}
    if(want.has('gameplay'))result.gameplay={...JSON.parse(g.status()),hud:JSON.parse(g.hud()),state:ledger.play?.state,
      outcomes:ledger.result,events:entry.events}
    if(want.has('renderer'))result.renderer=report
    const planar=report.mode==='planar'
    if(planar&&result.camera)result.camera={projection:'orthographic',...report.plane,viewProjection:report.matrix}
    if(want.has('lights'))result.lights=planar?{unavailable:'Unlit orthographic scene'}:{
      sun:report.sun,environment:{...source.game.environment,...ledger.play?.weather},indirect:report.lighting,
      source:"WebGPU light buffer at presentation time, before per-tile selection",
      pluginLights:report.pluginLights,
      ...(Number.isInteger(report.localLights)?{localCount:report.localLights,unavailable:'No individual light records in this player'}:{}),
      local:(Array.isArray(report.localLights)?report.localLights:[]).map(sample=>{
        const e=source.scene.entities.find(entity=>entity.id===sample.id)
        return {...(ledger.play?.poses?.[e?.id]?.light??e?.components.Light),...sample,parent:e?.parent,
          transform:ledger.play?.poses?.[sample.root]??e?.components.Transform}
      })
    }
    if(want.has('shadows'))result.shadows=planar?{unavailable:'Unlit orthographic scene'}:{
      ...(report.sunShadowAttribution??{unavailable:'No sun shadow attribution captured on this frame'}),
      sunShadows:report.shading?.sunShadows,
      sunCascadeRefresh:report.sunCascadeRefresh,
    }
    if(want.has('memory'))result.memory={source:'WebGPU allocation estimates and Wasm linear memory lengths',
      gpuEstimate:report.memoryEstimate,allocations:report.allocations,wasm:wasm.memory.buffer.byteLength,decoderBytes:decoders.reduce((sum,d)=>sum+d.bytes,0),
      materialBytes:report.materialBytes,geometry:report.geometry,materials:report.materials,
      sky:report.sky,streaming:{active:activeLoads,loaded:[...held],errors:[...failed]}}
    if(want.has('passes')){
      const extra=[]
      function timing(name,t){
        const gpuMs=t?.gpuMs??t?.gpu
        extra.push(Number.isFinite(gpuMs)?{name,frame:t.frame,gpuMs}:{name,unavailable:t?.reason||'Pending or unavailable'})
      }
      if(report.interface)timing(planar?'spritesAndInterface':'interface',report.interface.timing)
      if(report.atmosphere?.lighting?.active)timing('volumeLighting',report.atmosphere.lighting.timing)
      if(report.effects?.simulation?.enabled)timing('particles',report.effects.simulation.timing)
      for(const stage of report.graphics?.stages||[])if(stage.stage!=='material')timing('custom.'+stage.id,stage.timing)
      let sample=newestTiming
      if(planar&&extra[0]?.frame&&(!sample||extra[0].frame>sample.frame)){
        const {frame,gpuMs}=extra[0]
        sample={frame,totalMs:gpuMs,passesMs:{spritesAndInterface:gpuMs},unavailable:[]}
      }
      const graph=renderer.frame_graph?JSON.parse(renderer.frame_graph()):null
      result.passes={graph,names:planar?['spritesAndInterface']:[...names,...extra.map(x=>x.name)],sample,extra,
        unavailable:sample?undefined:'No completed GPU timestamp queries on this adapter or frame yet',
        timingSource:'timestamp-query, delayed readback from this instance',cpuGroupsMs:[...renderer.cpu()]}
    }
    const start=q.start||0,limit=Math.min(128,q.limit||32)
    const entities=source.scene.entities.filter(e=>(!q.entity||e.id===q.entity)&&
      (!q.component||Object.hasOwn(e.components,q.component)||ledger.play?.sdk?.members?.[e.id]?.components?.[q.component]))
    if(want.has('entities'))result.entities={total:entities.length,start,rows:entities.slice(start,start+limit).map(e=>({
      ...e,current:pick(e.id,ledger),previous:ledger.play?.previous?.[e.id],bindings:ledger.play?.sdk?.members?.[e.id]?.bindings
    })),next:entities.length>start+limit?start+limit:null}
    if(want.has('groups'))result.groups={groups:ledger.groups,units:ledger.units?.slice(start,start+limit),total:ledger.units?.length}
    if(want.has('physics')){
      const p=ledger.play?.physics
      result.physics=p?{...p,bodies:Object.fromEntries(Object.entries(p.bodies||{}).filter(([k])=>!q.entity||k===q.entity).slice(start,start+limit)),
        total:Object.keys(p.bodies||{}).length}:{unavailable:'No rigid-body scene',formations:ledger.groups?.length,characters:ledger.units?.length}
    }
    if(want.has('events'))result.events=JSON.parse(g.events(q.eventOffset||0)).slice(0,limit)
    return result
  }
render=async function(data){
  if(data.interface&&nativeUI()){
      Object.assign(data.interface.viewport,panel.viewport)
      if(panel.events.length)data.interface.events.push(...panel.events.splice(0,16))
  }
  const le=data?.liveEdit
  let next=data
  if(le?.paused){
      if(!liveFrozen){
        const tick=g.tick()
        liveFrozen={tick,seconds:tick/60,alpha:1}
      }
      next={...data,speed:0,input:undefined,pulse:undefined,stopAtTick:g.tick(),
        camera:le.camera??data.camera,menu:false}
  }else if(liveFrozen){
      liveFrozen=null
      mustRefresh=true
  }
  frameStart=time()
  requestTick=g.tick()
  request=next;try{return await renderFrame(next)}finally{request=null}
}
  if(typeof self!=='undefined'&&typeof self.onmessage==='function'){
    const origMessage=self.onmessage
    self.onmessage=e=>{
      if(e.data?.op==='liveScene'){
        const {id,ids,entities}=e.data
        work=work.then(()=>{
          let result=null
          try{result=sceneShape(ids,entities)}catch(error){console.warn('The scene could not be read for editing',String(error))}
          submit({type:'liveSceneResult',id,result})
        })
        return
      }
      if(e.data?.op==='livePick'){
        const {id,u,v,kind,shift}=e.data
        const task=work.then(async()=>{
          if(!renderer||suspended||typeof renderer.livePick!=='function'){
            submit({type:'livePickResult',id,kind,shift,result:{hit:false,reason:'livePick unavailable'}})
            return
          }
          const raw=JSON.parse(await renderer.livePick(g,u,v))
          // A click waits for the picker's shaders. The next hover asks again.
          if(raw.compiling&&kind!=='hover'){
            setTimeout(()=>self.onmessage(e),50)
            return
          }
          if(raw.entity&&source?.scene?.entities){
            const ent=source.scene.entities.find(x=>x.id===raw.entity)
            if(ent)raw.components=ent.components
          }
          submit({type:'livePickResult',id,kind,shift,result:raw})
        })
        work=task.catch(()=>{})
        return
      }
      return origMessage(e)
    }
  }
  globalThis.__resolveEntities=ids=>{
    const task=work.then(()=>resolveEntities(ids))
    work=task.catch(()=>{})
    return task
  }
  const resolveEntities=(ids,most=64)=>{
      const list=Array.isArray(ids)?ids.slice(0,most):[]
      const entities=source?.scene?.entities||[]
      const labelByEntity=new Map()
      if(scenery?.labels&&typeof scenery.labels==='object'){
        for(const [k,v] of Object.entries(scenery.labels)){
          const tagNum=Number(k)
          if(Number.isInteger(tagNum)&&typeof v==='string'&&!labelByEntity.has(v))labelByEntity.set(v,tagNum)
        }
      }
      const surfaces={terrain:1000,water:1001,cover:1002,foliage:1003}
      let ledger=null
      try{ledger=g?JSON.parse(g.ledger()):null}catch{}
      const items=[],missing=[]
      for(const rawId of list){
        const eid=String(rawId||'')
        const idx=entities.findIndex(e=>e.id===eid)
        const ent=idx>=0?entities[idx]:null
        const tag=labelByEntity.get(eid)??(idx>=0?2000+idx:surfaces[eid]??null)
        if(!ent&&tag==null){missing.push(eid);continue}
        const livePose=ledger?.play?.physics?.bodies?.[eid]?.pose?.translation??ledger?.play?.poses?.[eid]?.translation
        const worldPos=Array.isArray(livePose)&&livePose.length===3?[...livePose]
          :Array.isArray(ent?.components?.Transform?.translation)?[...ent.components.Transform.translation]:null
        let materialSlot=null,material=null
        const matRef=ent?.components?.Material?.asset??ent?.components?.Visual?.material??null
        if(matRef&&Array.isArray(scenery?.materials)){
          const m=scenery.materials.find(x=>x.id===matRef)
          if(m){materialSlot=m.slot;material=m.id}
        }
        items.push({
          hit:true,
          entity:ent?.id??eid,
          tag,
          kind:ent?'entity':'surface',
          materialSlot,
          material,
          materialClass:materialSlot!=null?64+materialSlot:null,
          worldPos,
          axialDepth:null,
          deviceDepth:null,
          pixel:null,
          components:ent?.components,
        })
      }
      return {items,missing}
  }
  // Where everything stands, for editing by hand. The page asks once for each
  // revision, so a pull at a handle needs neither the game nor the renderer.
  const sceneShape=(ids,entities)=>{
    const {items}=resolveEntities(ids,256)
    const selection=items.map(({hit,...item})=>item)
    if(!entities)return {selection}
    const heights=g.terrain?.()
    const uneven=heights&&heights.some(y=>Math.abs(y-heights[0])>1e-5)
    const ground=uneven?{heights,size:257,step:.5}:{flat:heights?.[0]??0}
    let poses={}
    try{poses=JSON.parse(g.ledger()).play?.poses??{}}catch{}
    return {entities:globalThis.__handMath().rowsOf({entities:source?.scene?.entities??[],scenery,poses,ground}),ground,selection}
  }
  globalThis.__livePick=(u,v)=>{
    const task=work.then(async()=>{
      if(!renderer||suspended||typeof renderer.livePick!=='function')return {hit:false,reason:'livePick unavailable'}
      const raw=JSON.parse(await renderer.livePick(g,u,v))
      if(raw.entity&&source?.scene?.entities){
        const ent=source.scene.entities.find(x=>x.id===raw.entity)
        if(ent)raw.components=ent.components
      }
      return raw
    })
    work=task.catch(()=>{})
    return task
  }
  let viewCompiling=false,lastDraw=0,projectOnly=0,askedAt=-1e9
  // A picture that somebody asks for shows the project, without what the hand holds. The object
  // leaves the frames before it as well, from which the picture takes a part of its light.
  // A film asks for one picture after the other, so the hand comes back a moment after the last.
  const PROJECT_FRAMES=8,PROJECT_MS=250
  const ofProject=job=>job.args?.capture||job.args?.hdrPoints
  const waitsForView=job=>viewCompiling&&job.args.capture
  for(const type of renderTypes){
  const original=type.prototype.draw
  type.prototype.draw=function(game,text){
    const wantShadowQuery=request&&pending.size&&[...pending].some(job=>Array.isArray(job.args?.parts)&&job.args.parts.includes('shadows'))
    const wantShadowAttr=Boolean(wantShadowQuery||request?.liveEdit?.shadowAttribution)
    const wantLiveView=Boolean(request?.liveEdit?.liveView?.active)
    const hasFreezeFlag=request?.liveEdit?.freezeShadowAttribution!==undefined
    const holds=request?.liveEdit?.held?.length>0
    if(holds&&[...pending].some(ofProject))askedAt=Date.now()
    const inHand=holds&&Date.now()-askedAt>PROJECT_MS
    projectOnly=inHand?0:holds?projectOnly+1:PROJECT_FRAMES
    if(wantLiveView||wantShadowAttr||hasFreezeFlag||inHand){
      const cam=JSON.parse(text)
      if(inHand)cam.held=request.liveEdit.held
      if(wantLiveView)cam.liveView=request.liveEdit.liveView
      if(wantShadowAttr)cam.shadowAttribution=true
      if(hasFreezeFlag)cam.freezeShadowAttribution=Boolean(request.liveEdit.freezeShadowAttribution)
      if(liveFrozen){
        cam.seconds=liveFrozen.seconds
        cam.alpha=liveFrozen.alpha
      }
      text=JSON.stringify(cam)
    }
    if([...pending].some(job=>job.args?.capture))this.armPresentedBitmap?.()
    const ok=original.call(this,game,text)
    if(!ok||!request)return ok
    // A new debug view shows the game until its shaders have compiled. Leave
    // a capture pending until the picture is the one it asked for.
    viewCompiling=!!request.liveEdit?.liveView?.active&&!!this.liveCompiling?.()
    lastDraw=Date.now()
    const due=[...pending].filter(job=>!waitsForView(job)&&!(projectOnly<PROJECT_FRAMES&&ofProject(job)))
    try{
      const {alpha,seconds,held:_,...camera}=JSON.parse(text)
      const sampling=observeCost()
      const entry=track(seconds)
      entry.frameStart=frameStart
      entry.gpuFrame=this.frame_number?.()
      if(detailed&&game.metric_samples){
        // Older players return a bare marker array. Keep frame capture
        // working and report the unavailable counters explicitly.
        const packet=JSON.parse(game.metric_samples())
        const stats=Array.isArray(packet)?{rows:packet,unavailable:'No metric counters in this player'}:packet
        const raw=game.tick_spans()
        const ticks=[]
        for(let i=0;i<raw.length;i+=8)ticks.push([raw[i],...raw.slice(i+1,i+8).map(t=>t+performance.timeOrigin)])
        const markers=stats.rows.map(row=>({...row,at:performance.timeOrigin+row.at}))
        delete stats.rows
        entry.instrumentation={...stats,ticks,markers}
      }
      const full=due.length>0
      const ledger=full||(watch.size&&!selected.length)?JSON.parse(g.ledger()):null
      const report=full?JSON.parse(this.report()):null
      entry.alpha=alpha
      entry.sampleTicks=[Math.max(0,entry.tick-1),entry.tick]
      entry.camera=camera
      entry.width=width;entry.height=height;entry.scale=scale
      if(selected.length&&typeof game.motion_sample==='function'){
        const started=observeCost()
        const motion=poseSample(game,alpha)
        entry.ticks=recorded.splice(0)
        entry.motion=motion.actors
        entry.watch=entry.ticks.at(-1)?.actors??poseSample(game,1).actors
        entry.motionReadMs=observeCost()-started
        measureVisibility(this,entry,motion)
        entry.droppedSurveys=overflow
      }else if(watch.size){
        entry.watch={}
        for(const id of watch)entry.watch[id]=pick(id,ledger||JSON.parse(g.ledger()))
        if(selected.length)entry.motionUnavailable='This build has no per-tick observation adapter'
      }
      if(full){entry.gpuFrame=report.frame;entry.detailed=true}
      entry.observerMs=observeCost()-sampling
      entry.viewCompiling=viewCompiling
      meta=entry
      let picture
      for(const job of due){
        pending.delete(job)
        job.taken=Date.now()
        try{
          const value=inspectNow(job.args,entry,ledger,report)
          if(job.args.capture||job.args.hdrPoints){
            // Submit all copies before yielding. Readback cannot borrow the
            // renderer across frames or require a second camera pass.
            Promise.all([job.args.capture?picture??=capture():{},sampleHDR(job.args,entry)])
              .then(([img,hdr])=>{
                if(img)return job.ok({...value,...img,...hdr})
                delete job.taken
                pending.add(job)
              },e=>job.fail(String(e)))
          }else job.ok(value)
        }catch(e){job.fail(String(e))}
      }
    }catch(e){
      if(!runtimeErrors++)console.warn('Development observer could not sample this frame',String(e))
      for(const job of due){pending.delete(job);job.fail(String(e))}
    }
    return ok
  }
  }
  globalThis.postMessage=function(packet,...rest){
    if(packet?.type==='frame'&&packet.interface?.rollback&&panel.previousPack){
      interfacePack=panel.previousPack
      panel.previousPack=null
    }
    if(packet?.type==='frame'){packet.observed=meta;if(completed.length)packet.surveys=completed.splice(0)}
    if(packet?.type==='statistics'&&detailed&&renderer?.pass_spans){packet.spanLayout=renderer.pass_spans();packet.spanWidth=renderer.span_width?.()??24}
    if(packet?.type==='statistics'&&packet.gpu?.length>=12){
      const values=packet.gpu.slice(-12)
      newestTiming=packet.renderer==='planar'?{frame:values[0],totalMs:values[1],passesMs:{spritesAndInterface:values[1]},unavailable:[]}:{frame:values[0],totalMs:values[1],passesMs:Object.fromEntries(names.map((k,i)=>[k,Number.isFinite(values[i+2])?values[i+2]:null])),unavailable:names.filter((k,i)=>!Number.isFinite(values[i+2]))}
    }
    return submit(packet,...rest)
  }
  globalThis.__observeFrame=args=>new Promise((resolve,reject)=>{
    if(pending.size>=8)return reject(Error('development observation capacity reached'))
    const job={args,ok:x=>{clearTimeout(timer);resolve(x)},fail:x=>{clearTimeout(timer);reject(Error(x))}}
    const started=Date.now()
    const expire=()=>{
      const drawing=waitsForView(job)&&Date.now()-lastDraw<6000
      // A frame taken late still has time to be read back and encoded.
      const reading=job.taken>started+5000&&Date.now()-job.taken<6000
      if(reading||(drawing&&Date.now()-started<80000)){timer=setTimeout(expire,1000);return}
      pending.delete(job)
      reject(Error(drawing?'The debug view is still compiling its shaders. Try again.':'No WebGPU frame was submitted before the observation deadline'))
    }
    let timer=setTimeout(expire,6000)
    pending.add(job)
  })
  globalThis.__watchEntities=({ids,motion,coverage,profile})=>{
      if(detailed!==profile){
        detailed=profile
        g?.instrument?.(detailed)
        renderer?.instrument?.(detailed)
      }
      watch.clear()
      for(const key of ids.slice(0,16))watch.add(key)
      selected=motion.length||coverage.length?[...watch]:[]
      traceKeys=JSON.stringify(selected)
      probes=coverage
      if(!probes.length)renderer?.release_survey?.()
      recorded=[]
    }
}
