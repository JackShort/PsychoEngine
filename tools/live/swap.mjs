// Development-only transport for verified visual streams. The active worker
// keeps its Game and WebGPU device. No file path or extra host API is made
// available to an exported player.
import fs from 'node:fs/promises'
import path from 'node:path'
import {createHash,randomBytes} from 'node:crypto'

const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
// Virtual material pages (<slot>-v<level>-<x>-<y>) stream on demand after a swap.
const accepted=/^(world\.json|world\.sky|scenery\.json|scenery\/[A-Za-z0-9_-]+\.mesh|materials\/(coarse|\d+-(256|512|1024|2048)|\d+-v\d+-\d+-\d+)\.mat)$/
const currentRoutes=new WeakMap()

async function mountBuildRoute(page,origin,root,targetBuild,manifestSha256){
  const bytes=await fs.readFile(path.join(root,'manifest.json'))
  if(sha(bytes)!==manifestSha256)throw Error('Replacement build seal changed')
  const manifest=JSON.parse(bytes)
  if(manifest.build!==targetBuild||manifest.schema!==1)throw Error('Wrong replacement build')
  // A draft (packages/engine/src/live_draft.blood) has its world, and the rest is in the finished build that it stands on.
  const base=manifest.base
  if(base!==undefined&&!/^[0-9a-f]{20}$/.test(base))throw Error('Malformed replacement manifest')
  const place=name=>base&&name!=='world.json'?path.join(root,'..','..','builds',base,'app-'+base,name):path.join(root,manifest.files[name].path)
  const files={}
  for(const [name,item] of Object.entries(manifest.files)){
    if(!accepted.test(name))continue
    if(item.path!=='app-'+targetBuild+'/'+name||!/^[0-9a-f]{64}$/.test(item.sha256))throw Error('Malformed replacement manifest')
    files[name]={bytes:item.bytes,sha256:item.sha256}
  }
  const prefix=new URL('.live-'+randomBytes(16).toString('hex')+'/',origin).href
  const matcher=prefix+'**'
  const handler=async r=>{
    const url=r.request().url()
    const key=url.startsWith(prefix)?url.slice(prefix.length):''
    if(r.request().method()!=='GET'||!Object.hasOwn(files,key))return r.abort()
    try{
      const data=await fs.readFile(place(key))
      if(data.byteLength!==files[key].bytes||sha(data)!==files[key].sha256)throw Error('Changed replacement data')
      return await r.fulfill({body:data,contentType:'application/octet-stream',headers:{
        'cache-control':'no-store','cross-origin-resource-policy':'same-origin','cross-origin-embedder-policy':'require-corp'}})
    }catch{await r.abort().catch(()=>{})}
  }
  await page.route(matcher,handler)
  const remove=()=>page.unroute(matcher,handler).catch(()=>{})
  return {files,prefix,remove}
}

export async function swapModels(page,worker,origin,plan){
  const {root,modelBuild,fromBuild,modelRevision,manifestSha256,expectedTick}=plan
  const {files,prefix,remove}=await mountBuildRoute(page,origin,root,modelBuild,manifestSha256)
  if(!files['scenery.json']||!files['scenery/foundation.mesh']){await remove();throw Error('Missing model metadata')}
  let result
  try{
    result=await worker.evaluate(descriptor=>globalThis.__replaceModels(descriptor),{
      modelBuild,fromBuild,modelRevision,expectedTick,files,prefix,keepCollider:plan.keepCollider
    })
  }catch(e){await remove();throw e}
  const release=currentRoutes.get(page)
  currentRoutes.set(page,remove)
  await release?.()
  return result
}

export async function swapScene(page,worker,origin,plan){
  const {root,sceneBuild,fromBuild,fromRevision,sceneRevision,manifestSha256,expectedTick,poseMode}=plan
  const {files,prefix,remove}=await mountBuildRoute(page,origin,root,sceneBuild,manifestSha256)
  if(!files['world.json']||!files['scenery.json']||!files['scenery/foundation.mesh']){await remove();throw Error('Missing scene build data')}
  let result
  try{
    result=await worker.evaluate(descriptor=>globalThis.__replaceScene(descriptor),{
      sceneBuild,fromBuild,fromRevision,sceneRevision,expectedTick,poseMode:poseMode||'preserve',files,prefix
    })
  }catch(e){await remove();throw e}
  const release=currentRoutes.get(page)
  currentRoutes.set(page,remove)
  await release?.()
  await page.evaluate(meta=>globalThis.__liveEdit?.setMeta?.(meta),{build:sceneBuild,revision:sceneRevision}).catch(()=>{})
  return result
}

export async function swapMaterials(page,worker,origin,plan){
  const {root,materialBuild,fromBuild,fromRevision,materialRevision,manifestSha256,expectedTick}=plan
  const {files,prefix,remove}=await mountBuildRoute(page,origin,root,materialBuild,manifestSha256)
  if(!files['scenery.json']){await remove();throw Error('Missing material metadata')}
  let result
  try{
    result=await worker.evaluate(descriptor=>globalThis.__replaceMaterials(descriptor),{
      materialBuild,fromBuild,fromRevision,materialRevision,expectedTick,files,prefix
    })
  }catch(e){await remove();throw e}
  const release=currentRoutes.get(page)
  currentRoutes.set(page,remove)
  await release?.()
  return result
}

// Match interface::package::MAX_PACKAGE_BYTES. Transfer a verified package
// in small messages so a large HUD need not fit a single protocol string.
const webInterfaceLimit=128*1024*1024
export async function swapInterface(worker,{path:name,digest,puiBase64}){
  let bytes
  if(puiBase64&&!name){
    bytes=Buffer.from(puiBase64,'base64')
    if(bytes.length>webInterfaceLimit)throw Error('UI package exceeds 128 MiB')
    if(digest&&sha(bytes)!==digest)throw Error('Unsealed UI data')
  }else{
    if((await fs.stat(name)).size>webInterfaceLimit)throw Error('UI package exceeds 128 MiB')
    bytes=await fs.readFile(name)
    if(bytes.length>webInterfaceLimit)throw Error('UI package exceeds 128 MiB')
    if(sha(bytes)!==digest)throw Error('Unsealed UI data')
  }
  const target=await worker.evaluateHandle(size=>new Uint8Array(size),bytes.length)
  try{
    const chunk=3*1024*1024
    for(let offset=0;offset<bytes.length;offset+=chunk){
      const encoded=bytes.toString('base64',offset,offset+chunk)
      await worker.evaluate(({target,offset,encoded})=>{
        const out=target.subarray(offset)
        if(out.setFromBase64)out.setFromBase64(encoded)
        else{
          const raw=atob(encoded)
          for(let i=0;i<raw.length;i++)out[i]=raw.charCodeAt(i)
        }
      },{target,offset,encoded})
    }
    return await worker.evaluate(data=>globalThis.__interfaceSwap(data),target)
  }finally{await target.dispose().catch(()=>{})}
}

export async function swapProgram(worker,plan){
  const {fromBuild,programBuild,fromRevision,programRevision,expectedTick,world,worldSha256,code,codeSha256}=plan
  const [worldBytes,codeBytes]=await Promise.all([fs.readFile(world),fs.readFile(code)])
  if(sha(worldBytes)!==worldSha256)throw Error('Program swap world seal changed')
  if(sha(codeBytes)!==codeSha256)throw Error('Program swap bytecode seal changed')
  return worker.evaluate(p=>globalThis.__replaceProgram(p),{
    fromBuild,programBuild,fromRevision,programRevision,expectedTick,
    worldText:worldBytes.toString('utf8'),
    codeBase64:codeBytes.toString('base64')
  })
}

// The development host appends this function to the sealed worker module
// in memory. Its free variables refer to that module's local bindings.
export function installModelHooks(){
  let active=null
  const generations=new Map()
  const original=asset
  const current=()=>active?.modelBuild??active?.sceneBuild??active?.materialBuild??manifest.build
  const read=async (descriptor,name,signal)=>{
    const file=descriptor.files[name]
    const url=new URL(name,descriptor.prefix)
    if(!file||url.origin!==self.location.origin||!url.href.startsWith(descriptor.prefix))throw Error('Unknown model stream '+name)
    const timeout=AbortSignal.timeout(12000)
    const response=await fetch(url,{cache:'no-store',signal:signal?AbortSignal.any([signal,timeout]):timeout})
    if(!response.ok)throw Error('Replacement resource unavailable '+name)
    const bytes=await response.arrayBuffer()
    const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
    const hash=[...digest].map(v=>v.toString(16).padStart(2,'0')).join('')
    if(bytes.byteLength!==file.bytes||hash!==file.sha256)throw Error('Replacement checksum mismatch '+name)
    return new Uint8Array(bytes)
  }
  const same=(a,b)=>!!a&&!!b&&a.bytes===b.bytes&&a.sha256===b.sha256
  const parts=files=>Object.keys(files).filter(name=>name.startsWith('scenery/foundation-')).sort()
  // Match the order in web/levels.mjs. Remember the seal of the actual
  // allocation, which can outlive its build across material and level swaps.
  const foundations=new WeakMap()
  const initial=()=>typeof levelPrefix==='undefined'||!levelPrefix
  // The hooks are installed before the game finishes loading.
  const rememberInitial=()=>{
    if(!active&&initial()&&base instanceof Uint8Array)foundations.set(base,manifest.files)
  }
  const readBase=async candidate=>{
    const names=parts(candidate.files),head='scenery/foundation.mesh'
    if(!names.length)return read(candidate,head)
    rememberInitial()
    const old=base,files=initial()&&foundations.get(old),have=new Map()
    if(files?.[head]){
      let at=files[head].bytes
      for(const name of parts(files)){
        const file=files[name]
        if(same(file,candidate.files[name]))have.set(name,old.subarray(at,at+file.bytes))
        at+=file.bytes
      }
      if(at!==old.byteLength)have.clear()
    }
    let end=0
    names.unshift(head)
    const out=new Uint8Array(names.reduce((sum,name)=>sum+candidate.files[name].bytes,0))
    await Promise.all(names.map(async name=>{
      const place=out.subarray(end,end+=candidate.files[name].bytes)
      place.set(have.get(name)??await read(candidate,name))
    }))
    foundations.set(out,candidate.files)
    return out
  }
  asset=async function(name,module=false,signal){
    if(!active||module||!name.startsWith('materials/')&&!name.startsWith('scenery/'))return original(name,module,signal)
    for(;;){
      const from=active
      try{return await read(from,name,signal)}catch(e){
        // The place it came from is closed when a change arrives that keeps this file.
        if(from===active||signal?.aborted||active.files[name]?.sha256!==from.files[name]?.sha256)throw e
      }
    }
  }
  /** Whether the game has loaded all of this but the world. Each of its files was checked then. */
  const loaded=candidate=>{
    // In another level it has loaded the files of that one.
    if(!initial())return false
    const files=active?.files??manifest.files
    return Object.entries(candidate.files).every(([name,file])=>name==='world.json'||same(files[name],file))
  }
  // Pages cached or refused under the old build may share a name with the
  // new build's pages: a slot number can be reused for another material.
  const forgetPages=()=>{if(typeof virtualPages!=='undefined')virtualPages.reset()}
  const observe=globalThis.__observeFrame
  if(observe)globalThis.__observeFrame=async function(args){
    // An observation can await GPU readback while a new model is published.
    // Read the generation associated with the sampled frame, even for a query
    // that only wants gameplay data.
    const implicit=args.parts&&!args.parts.includes('renderer')
    const before={modelBuild:current(),modelRevision:active?.modelRevision}
    const value=await observe(implicit?{...args,parts:[...args.parts,'renderer']}:args)
    const generation=value.renderer?.geometry?.modelGeneration
    const identity=generations.get(generation)??before
    if(implicit)delete value.renderer
    return {...value,...identity}
  }
  globalThis.__replaceModels=async function(candidate){
    if(current()!==candidate.fromBuild)throw Error('Model build mismatch. Current model build is '+current())
    if(candidate.expectedTick!=null&&candidate.expectedTick!==g.tick())throw Error('Model replacement tick mismatch. Current tick is '+g.tick())
    // Load and hash while the old model is still being drawn. The boundary
    // operation below is serialized with reset, seek, quality and draw calls.
    const [meta,foundation,maps]=await Promise.all([
      read(candidate,'scenery.json'),readBase(candidate),
      candidate.files['materials/coarse.mat']?read(candidate,'materials/coarse.mat'):null
    ])
    const description=text(meta)
    const next=JSON.parse(description)
    const replace=async()=>{
      if(current()!==candidate.fromBuild)throw Error('The active model build changed during preparation')
      if(suspended||!renderer)throw Error('Renderer is not ready')
      if(typeof renderer.replaceModels!=='function')throw Error('Rebuild the game with a player that supports model replacement')
      const tick=g.tick()
      if(candidate.expectedTick!=null&&candidate.expectedTick!==tick)throw Error('Model replacement tick mismatch. Current tick is '+tick)
      const keep=JSON.parse(renderer.report()).geometry.resident.filter(id=>id<32)
      const slots=(next.materials||[]).filter(l=>quality!=='compact'||(l.flags&32)!==0||!((l.flags&24)||[12,19,20,21,22].includes(l.slot))).map(l=>l.slot)
      const answer=JSON.parse(await renderer.replaceModels(g,tick,description,foundation,maps??new Uint8Array()))
      // All old completion callbacks check loadGeneration. Keep terrain
      // already resident on the GPU and request the new higher mip levels.
      ++loadGeneration
      forgetPages()
      active=candidate
      generations.set(answer.modelGeneration,{modelBuild:candidate.modelBuild,modelRevision:candidate.modelRevision})
      if(generations.size>32)generations.delete(generations.keys().next().value)
      scenery=next
      base=foundation
      coarseMaterials=maps
      complete.length=0
      held.clear()
      for(const id of keep)held.add(id)
      failed.clear()
      if(typeof openingModels==='function')await openingModels(loadGeneration)
      if(typeof queueMaterials==='function')queueMaterials()
      else materialRequests=slots
      mustRefresh=true
      const rollback={fromBuild:candidate.modelBuild,build:candidate.fromBuild}
      if(candidate.keepCollider)rollback.keepCollider=true
      return {...answer,modelBuild:candidate.modelBuild,modelRevision:candidate.modelRevision,
        previousModelBuild:candidate.fromBuild,rollback}
    }
    const task=work.then(replace)
    work=task.catch(()=>{})
    return task
  }
  globalThis.__replaceScene=async function(candidate){
    if(candidate.expectedTick!=null&&candidate.expectedTick!==g.tick())throw Error('Scene replacement tick mismatch. Current tick is '+g.tick())
    const rest=()=>loaded(candidate)?[scenery,base,coarseMaterials,skyMap]:Promise.all([
      read(candidate,'scenery.json').then(bytes=>JSON.parse(text(bytes))),
      readBase(candidate),
      candidate.files['materials/coarse.mat']?read(candidate,'materials/coarse.mat'):null,
      candidate.files['world.sky']?read(candidate,'world.sky'):null,
    ])
    const before=active
    let [worldBytes,parts]=await Promise.all([read(candidate,'world.json'),rest()])
    const worldText=text(worldBytes)
    const replace=async()=>{
      if(suspended||!renderer)throw Error('Renderer is not ready')
      if(typeof g.swapScene!=='function'||typeof renderer.replaceScene!=='function')
        throw Error('Rebuild the game with a player that supports live scene replacement')
      const tick=g.tick()
      if(candidate.expectedTick!=null&&candidate.expectedTick!==tick)throw Error('Scene replacement tick mismatch. Current tick is '+tick)
      if(active!==before)parts=await rest()
      const [nextScenery,foundation,maps,skyBytes]=parts
      const gameAnswer=JSON.parse(g.swapScene(worldText,candidate.fromRevision||'',candidate.sceneRevision||'',candidate.poseMode||'preserve'))
      let gpuAnswer=null,kept=false
      try{
        // Objects that moved or were painted need nothing new. All that was loaded stays.
        if(gameAnswer.rearranged&&loaded(candidate))gpuAnswer=JSON.parse(renderer.rearrangeScene?.(g,tick)??'null')
        kept=!!gpuAnswer
        gpuAnswer??=JSON.parse(await renderer.replaceScene(g,tick,JSON.stringify(nextScenery),foundation,maps??new Uint8Array(),skyBytes??new Uint8Array()))
      }catch(gpuErr){
        try{g.swapScene(JSON.stringify(source),candidate.sceneRevision||'',candidate.fromRevision||'','preserve')}catch{}
        throw gpuErr
      }
      if(!kept){
        ++loadGeneration
        forgetPages()
      }
      active={...candidate,modelBuild:candidate.sceneBuild,modelRevision:candidate.sceneRevision}
      generations.set(gpuAnswer.modelGeneration,{modelBuild:candidate.sceneBuild,modelRevision:candidate.sceneRevision})
      if(generations.size>32)generations.delete(generations.keys().next().value)
      source=JSON.parse(worldText)
      if(!kept){
        scenery=nextScenery
        base=foundation
        coarseMaterials=maps
        if(skyBytes)skyMap=skyBytes
        complete.length=0
        held.clear()
        held.add(0)
        failed.clear()
        if(typeof openingModels==='function')await openingModels(loadGeneration)
        if(typeof queueMaterials==='function')queueMaterials(renderer.residentMaterials?.())
        mustRefresh=true
      }
      return {
        ...gpuAnswer,
        epoch:gameAnswer.epoch,
        poseMode:gameAnswer.poseMode,
        bakedOps:gameAnswer.bakedOps,
        sceneBuild:candidate.sceneBuild,
        sceneRevision:candidate.sceneRevision,
        previousBuild:candidate.fromBuild,
        rollback:{fromBuild:candidate.sceneBuild,build:candidate.fromBuild}
      }
    }
    const task=work.then(replace)
    work=task.catch(()=>{})
    return task
  }
  globalThis.__replaceMaterials=async function(candidate){
    if(candidate.expectedTick!=null&&candidate.expectedTick!==g.tick())throw Error('Material replacement tick mismatch. Current tick is '+g.tick())
    const [metaBytes,maps]=await Promise.all([
      read(candidate,'scenery.json'),
      candidate.files['materials/coarse.mat']?read(candidate,'materials/coarse.mat'):null,
    ])
    const description=text(metaBytes)
    const nextScenery=JSON.parse(description)
    const replace=async()=>{
      if(suspended||!renderer)throw Error('Renderer is not ready')
      if(typeof renderer.replaceMaterials!=='function')
        throw Error('Rebuild the game with a player that supports live material replacement')
      const tick=g.tick()
      if(candidate.expectedTick!=null&&candidate.expectedTick!==tick)throw Error('Material replacement tick mismatch. Current tick is '+tick)
      const answer=JSON.parse(await renderer.replaceMaterials(g,tick,description,maps??new Uint8Array()))
      ++loadGeneration
      forgetPages()
      rememberInitial()
      active={...candidate,modelBuild:candidate.materialBuild,modelRevision:candidate.materialRevision}
      generations.set(answer.modelGeneration,{modelBuild:candidate.materialBuild,modelRevision:candidate.materialRevision})
      if(generations.size>32)generations.delete(generations.keys().next().value)
      scenery={...scenery,materials:nextScenery.materials}
      coarseMaterials=maps
      complete.length=0
      if(typeof queueMaterials==='function')queueMaterials(renderer.residentMaterials?.())
      mustRefresh=true
      return {
        ...answer,
        materialBuild:candidate.materialBuild,
        materialRevision:candidate.materialRevision,
        previousBuild:candidate.fromBuild,
        rollback:{fromBuild:candidate.materialBuild,build:candidate.fromBuild}
      }
    }
    const task=work.then(replace)
    work=task.catch(()=>{})
    return task
  }
  globalThis.__replaceProgram=async function(candidate){
    const replace=async()=>{
      if(suspended||!renderer)throw Error('Renderer is not ready')
      if(typeof g.reloadProgram!=='function')
        throw Error('Rebuild the game with a player that supports live program reload')
      const tick=g.tick()
      if(candidate.expectedTick!=null&&candidate.expectedTick!==tick)throw Error('Program replacement tick mismatch. Current tick is '+tick)
      const bytes=Uint8Array.from(atob(candidate.codeBase64),c=>c.charCodeAt(0))
      const answer=JSON.parse(await g.reloadProgram(candidate.worldText,bytes,candidate.fromRevision||'',candidate.programRevision||''))
      source=JSON.parse(candidate.worldText)
      mustRefresh=true
      return {
        ...answer,
        programBuild:candidate.programBuild,
        programRevision:candidate.programRevision,
        previousBuild:candidate.fromBuild,
        rollback:{fromBuild:candidate.programBuild,build:candidate.fromBuild}
      }
    }
    const task=work.then(replace)
    work=task.catch(()=>{})
    return task
  }
}
