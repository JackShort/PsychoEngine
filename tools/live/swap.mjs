// Development-only transport for verified visual streams. The active worker
// keeps its Game and WebGPU device. No file path or extra host API is made
// available to an exported player.
import fs from 'node:fs/promises'
import path from 'node:path'
import {createHash,randomBytes} from 'node:crypto'

const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const accepted=/^(scenery\.json|scenery\/[A-Za-z0-9_-]+\.mesh|materials\/(coarse|\d+-(256|512|1024|2048))\.mat)$/
const currentRoutes=new WeakMap()

export async function swapModels(page,worker,origin,plan){
  const {root,modelBuild,fromBuild,modelRevision,manifestSha256,expectedTick}=plan
  const bytes=await fs.readFile(path.join(root,'manifest.json'))
  if(sha(bytes)!==manifestSha256)throw Error('Replacement build seal changed')
  const manifest=JSON.parse(bytes)
  if(manifest.build!==modelBuild||manifest.schema!==1)throw Error('Wrong replacement build')
  const files={}
  for(const [name,item] of Object.entries(manifest.files)){
    if(!accepted.test(name))continue
    if(item.path!=='app-'+modelBuild+'/'+name||!/^[0-9a-f]{64}$/.test(item.sha256))throw Error('Malformed replacement manifest')
    files[name]={bytes:item.bytes,sha256:item.sha256}
  }
  if(!files['scenery.json']||!files['scenery/foundation.mesh'])throw Error('Missing model metadata')
  // This private route belongs to one browser context. Every deferred page
  // is checked against the same sealed manifest as the foundation.
  const prefix=new URL('.models-'+randomBytes(16).toString('hex')+'/',origin).href
  const matcher=prefix+'**'
  const handler=async r=>{
    const url=r.request().url()
    const key=url.startsWith(prefix)?url.slice(prefix.length):''
    if(r.request().method()!=='GET'||!Object.hasOwn(files,key))return r.abort()
    try{
      const data=await fs.readFile(path.join(root,manifest.files[key].path))
      if(data.byteLength!==files[key].bytes||sha(data)!==files[key].sha256)throw Error('Changed model data')
      return await r.fulfill({body:data,contentType:'application/octet-stream',headers:{
        'cache-control':'no-store','cross-origin-resource-policy':'same-origin','cross-origin-embedder-policy':'require-corp'}})
    }catch{await r.abort().catch(()=>{})}
  }
  await page.route(matcher,handler)
  const remove=()=>page.unroute(matcher,handler).catch(()=>{})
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

// The development host appends this function to the sealed worker module
// in memory. Its free variables refer to that module's local bindings.
export function installModelHooks(){
  let active=null
  const generations=new Map()
  const original=asset
  const current=()=>active?.modelBuild??manifest.build
  const read=async (descriptor,name)=>{
    const file=descriptor.files[name]
    const url=new URL(name,descriptor.prefix)
    if(!file||url.origin!==self.location.origin||!url.href.startsWith(descriptor.prefix))throw Error('Unknown model stream '+name)
    const response=await fetch(url,{cache:'no-store',signal:AbortSignal.timeout(12000)})
    if(!response.ok)throw Error('Replacement resource unavailable '+name)
    const bytes=await response.arrayBuffer()
    const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
    const hash=[...digest].map(v=>v.toString(16).padStart(2,'0')).join('')
    if(bytes.byteLength!==file.bytes||hash!==file.sha256)throw Error('Replacement checksum mismatch '+name)
    return new Uint8Array(bytes)
  }
  asset=function(name,module=false){
    if(active&&!module&&(name.startsWith('materials/')||name.startsWith('scenery/')))return read(active,name)
    return original(name,module)
  }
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
      read(candidate,'scenery.json'),read(candidate,'scenery/foundation.mesh'),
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
}
