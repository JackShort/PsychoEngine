// Local development transport. Start once per running game, independent of
// attachment lifetime. Only the engine-side broker constructs messages.
import {serve,openGPU,listenLocal} from '../../tests/runtime/harness.mjs'
import {feel} from './feel.mjs'
import {profileWindow} from './window.mjs'
import {instrument} from './page.mjs'
import {installLiveEdit} from './edit.mjs'
import {installStudio} from './studio.mjs'
import {handMath} from './hand.mjs'
import {installHandles} from './handles.mjs'
import {installPlacing} from './place.mjs'
import {installModelHooks,swapModels,swapScene,swapMaterials,swapProgram,swapInterface} from './swap.mjs'
import {installUI} from './ui.mjs'
import {audioHost,audioHook} from './audio.mjs'
import {createEngine} from './engine.mjs'
import {watchRecipe} from './recipe.mjs'
import fsSync from 'node:fs'
import fs from 'node:fs/promises'
import path from 'node:path'
import net from 'node:net'
import {fileURLToPath} from 'node:url'
import {setTimeout as delay} from 'node:timers/promises'
import {createHash} from 'node:crypto'

function decodePtrSegment(seg){
  return String(seg||'').replace(/~1/g,'/').replace(/~0/g,'~')
}

function splitPointer(ptr){
  if(typeof ptr!=='string'||!ptr)return []
  return ptr.replace(/^\//,'').split('/').map(decodePtrSegment)
}

function emptyDiffGroups(){
  return {entities:[],scripts:[],ui:[],environment:[],game:[],assets:[],other:[]}
}

/** What the engine keeps of its own about a scene. The changes that stand there are in the scene too. */
const OWN_FILES=/^recipes\/.*\.(edits|built)\.json$/

export function groupDiffRows(rows=[]){
  const groups=emptyDiffGroups()
  const entityMap=new Map()
  for(const row of Array.isArray(rows)?rows:[]){
    const ptr=String(row?.path||'')
    const kind=row?.kind||'replace'
    const before=row?.before
    const after=row?.after
    const segs=splitPointer(ptr)
    if(segs[0]==='scene'&&segs[1]==='entities'&&segs[2]){
      const entity=segs[2]
      let entry=entityMap.get(entity)
      if(!entry){
        entry={entity,changes:[]}
        entityMap.set(entity,entry)
        groups.entities.push(entry)
      }
      let component=null,field=''
      if(segs[3]==='components'&&segs[4]){
        component=segs[4]
        field=segs.slice(5).join('.')
      }else{
        field=segs.slice(3).join('.')||'(entity)'
      }
      entry.changes.push({
        path:ptr,kind,component,field,
        label:component?(field?`${component}.${field}`:component):field,
        before,after,
      })
    }else if(segs[0]==='scripts'&&segs[1]){
      groups.scripts.push({script:segs[1],path:ptr,kind,field:segs.slice(2).join('.'),before,after})
    }else if(segs[0]==='ui'){
      groups.ui.push({path:ptr,kind,field:segs.slice(1).join('.')||'ui',before,after})
    }else if(segs[0]==='game'&&segs[1]==='environment'){
      groups.environment.push({path:ptr,kind,field:segs.slice(2).join('.')||'environment',before,after})
    }else if(segs[0]==='game'){
      groups.game.push({path:ptr,kind,field:segs.slice(1).join('.')||'game',before,after})
    }else if(segs[0]==='assets'&&segs[1]){
      groups.assets.push({asset:segs[1],path:ptr,kind,field:segs.slice(2).join('.')||'asset',before,after})
    }else{
      groups.other.push({path:ptr,kind,field:segs.join('.')||ptr,before,after})
    }
  }
  return groups
}

export function summarizeRevisionDiff(rows=[],message=''){
  const list=Array.isArray(rows)?rows:[]
  const groups=groupDiffRows(list)
  const counts={
    total:list.length,
    entities:groups.entities.length,
    scripts:groups.scripts.length,
    ui:groups.ui.length,
    environment:groups.environment.length,
    game:groups.game.length,
    assets:groups.assets.length,
    other:groups.other.length,
  }
  const parts=[]
  if(groups.entities.length){
    const names=groups.entities.slice(0,3).map(e=>e.entity)
    const extra=groups.entities.length>3?` +${groups.entities.length-3}`:''
    const labels=[...new Set(groups.entities.flatMap(e=>e.changes.map(c=>c.label)))]
    const fieldNote=labels.length===1?` · ${labels[0]}`:''
    parts.push(`${names.join(', ')}${extra}${fieldNote}`)
  }
  if(groups.scripts.length){
    const names=[...new Set(groups.scripts.map(s=>s.script))]
    parts.push(`script: ${names.slice(0,2).join(', ')}${names.length>2?` +${names.length-2}`:''}`)
  }
  if(groups.ui.length)parts.push(`UI (${groups.ui.length})`)
  if(groups.environment.length)parts.push(`environment (${groups.environment.length})`)
  if(groups.assets.length){
    const names=[...new Set(groups.assets.map(a=>a.asset))]
    parts.push(`assets: ${names.slice(0,2).join(', ')}`)
  }
  if(groups.game.length)parts.push(`game (${groups.game.length})`)
  if(!parts.length&&groups.other.length)parts.push(`${groups.other.length} change${groups.other.length===1?'':'s'}`)
  const generic=new Set(['','scene.patch','revision.revert','ui.set','game.set','asset.import'])
  const msg=String(message||'').trim()
  let text=parts.join(' · ')
  if(!text)text=msg||'No changes'
  else if(msg==='revision.revert')text=`Revert · ${text}`
  else if(msg&&!generic.has(msg))text=`${msg} (${text})`
  return {text,counts,groups}
}

function boundedSet(map,key,value,maxSize){
  if(map.has(key))map.delete(key)
  map.set(key,value)
  while(map.size>maxSize)map.delete(map.keys().next().value)
}

function snapshotSummary(snap){
  if(!snap)return null
  return {
    revision:snap.revision,
    build:snap.build??null,
    artifactId:snap.artifactId??null,
    width:snap.width??null,
    height:snap.height??null,
    tick:snap.tick??null,
    frame:snap.frame??null,
    capturedAt:snap.capturedAt??null,
    hasDataUrl:Boolean(snap.dataUrl),
  }
}

const hand=handMath()

// A runtime.apply plan crosses several host requests. Queue those writes
// with input and check ownership again inside the queue on every dependent
// step, including compensation. A different client can change parameters
// while keeping the same build identifier.
export function createLiveControlQueue(currentBuild){
  let tail=Promise.resolve(),lastApply=null
  function enqueue(run){
    const task=tail.then(run)
    tail=task.catch(()=>{})
    return task
  }
  return {
    input:enqueue,
    swap:(plan,run)=>enqueue(async()=>{
      const current=currentBuild()
      if(plan.expectedBuild!=null&&plan.expectedBuild!==current)
        throw Error('Live build changed. Current build is '+current)
      if(plan.continueApply&&(!plan.applyGroup||plan.applyGroup!==lastApply))
        throw Error('Live controls changed during this update. Inspect the running game before retrying.')
      const result=await run()
      lastApply=plan.applyGroup??null
      return result
    }),
  }
}

export function createStudioBroker({
  config={},
  runPe,
  describeParams=async()=>({}),
  paramPreview=async()=>({ok:true}),
  settledPoseOps=async()=>[],
  inspectFrame=null,
  getLastCapturedFrame=null,
  swapDirect=null,
  getLiveState=()=>({build:config.build||null,revision:config.revision||null}),
  setLiveState=()=>{},
  ensureAttachment=null,
  tell=()=>{},
}={}){
  const undoStack=[]
  const redoStack=[]
  const diffSummaryCache=new Map()
  const revisionSnapshots=new Map()
  const visualCompareCache=new Map()
  let studioSeq=0
  let applying=null

  // Undo and redo can reuse the bytes of an older build. While the host
  // waits for the apply receipt, the worker and inspector must already
  // identify those bytes by the new edit. Reverse steps use the prior edit.
  function controlForEdit(plan){
    if(!applying)return plan
    const out={...plan}
    for(const part of ['from','scene','material','model','program','input','source']){
      const build=plan[part+'Build']
      if(!build)continue
      const rev=build===applying.next.build?applying.next.revision:
        build===applying.previous.build?applying.previous.revision:null
      if(rev)out[part+'Revision']=rev
    }
    return out
  }
  const nextKey=tag=>`studio-${tag}-${Date.now()}-${++studioSeq}`

  async function readArtifactDataUrl(artifactId){
    if(!artifactId||typeof runPe!=='function')return null
    const chunks=[]
    let offset=0,total=0
    while(total<4*1024*1024){
      const res=await runPe('artifact.read',{id:artifactId,offset,bytes:262144})
      if(!res?.data)break
      const buf=Buffer.from(res.data,'base64')
      chunks.push(buf)
      total+=buf.length
      if(res.next==null)break
      offset=res.next
    }
    if(!chunks.length)return null
    return 'data:image/png;base64,'+Buffer.concat(chunks).toString('base64')
  }

  async function captureSnapshot(targetRev=null,opts={}){
    const live=getLiveState()
    const revision=targetRev||live.revision||config.revision||null
    if(!revision)throw Error('No active revision for snapshot')
    if(opts.artifactId||opts.dataUrl){
      let dataUrl=opts.dataUrl||null
      if(!dataUrl&&opts.artifactId){
        try{dataUrl=await readArtifactDataUrl(opts.artifactId)}catch{}
      }
      const snap={
        revision,
        build:opts.build??live.build??null,
        artifactId:opts.artifactId||null,
        dataUrl,
        width:opts.width??null,
        height:opts.height??null,
        tick:opts.tick??null,
        frame:opts.frame??null,
        capturedAt:Date.now(),
      }
      boundedSet(revisionSnapshots,revision,snap,32)
      return snap
    }
    let artifactId=null,dataUrl=null,width=null,height=null,tick=null,frame=null
    if(typeof ensureAttachment==='function'&&typeof runPe==='function'){
      const attachment=await ensureAttachment()
      const cap=await runPe('runtime.capture',{attachment,parts:['camera'],requestKey:nextKey('snap')})
      artifactId=cap?.artifact?.id||null
      width=cap?.width??cap?.artifact?.metadata?.width??null
      height=cap?.height??cap?.artifact?.metadata?.height??null
      tick=cap?.stamp?.tick??null
      frame=cap?.stamp?.frame??null
      const last=getLastCapturedFrame?.()
      if(last?.png&&(frame==null||last.stamp?.frame===frame)){
        dataUrl='data:image/png;base64,'+last.png
      }else if(artifactId){
        try{dataUrl=await readArtifactDataUrl(artifactId)}catch{}
      }
    }
    if(!dataUrl&&typeof inspectFrame==='function'){
      const shot=await inspectFrame({parts:['camera']},true)
      if(shot?.png)dataUrl='data:image/png;base64,'+shot.png
      width=width??shot?.width??null
      height=height??shot?.height??null
      tick=tick??shot?.stamp?.tick??null
      frame=frame??shot?.stamp?.frame??null
    }
    if(!artifactId&&!dataUrl)throw Error('Viewport snapshot capture is unavailable')
    const snap={
      revision,
      build:live.build??null,
      artifactId,
      dataUrl,
      width,
      height,
      tick,
      frame,
      capturedAt:Date.now(),
    }
    boundedSet(revisionSnapshots,revision,snap,32)
    return snap
  }

  async function computeDiff(base,revision,limit=128){
    const key=`${base}:${revision}:${limit}`
    if(diffSummaryCache.has(key))return diffSummaryCache.get(key)
    const raw=await runPe('revision.diff',{base,revision,limit})
    const all=Array.isArray(raw?.rows)?raw.rows:[]
    const rows=all.filter(row=>!OWN_FILES.test(splitPointer(String(row?.path||''))[0]))
    const total=(Number.isFinite(raw?.total)?raw.total:all.length)-(all.length-rows.length)
    const invalidated=Array.isArray(raw?.invalidated)?raw.invalidated:[]
    const summary=summarizeRevisionDiff(rows,'')
    const entry={
      base,
      revision,
      rows,
      total,
      truncated:total>rows.length,
      invalidated,
      groups:summary.groups,
      counts:summary.counts,
      summary:summary.text,
    }
    boundedSet(diffSummaryCache,key,entry,64)
    return entry
  }

  // A change of places or colours is shown as a draft at once, and its build is made behind it.
  // The build has to get the ID that the draft has. If it doesn't, or can't be made, the change is
  // taken back, and from then on every change waits for its build.
  let drafts=true,behind=false
  // What the game has shown since the last finished build, oldest first, and that build.
  const unsure=[]
  let sure=null
  async function draftOf(revision){
    if(!drafts||typeof ensureAttachment!=='function')return null
    try{
      const res=await runPe('runtime.draft',{fromBuild:getLiveState().build,revision})
      return res?.draft?res.build:null
    }catch{return null}
  }
  async function wholeBuild(revision){
    const job=await runPe('build.create',{revision,requestKey:nextKey('build')})
    const waited=await runPe('job.wait',{job:job.id,timeoutMs:120000})
    if(waited.state!=='succeeded'){
      const err=new Error(waited.error?.message||'Dev build failed')
      err.details=waited
      throw err
    }
    return waited.result.build
  }
  async function buildBehind(){
    if(behind)return
    behind=true
    while(unsure.length){
      const last=unsure.at(-1)
      let built
      try{
        const job=await runPe('build.create',{revision:last.revision,requestKey:nextKey('behind')})
        do built=await runPe('job.wait',{job:job.id,timeoutMs:120000})
        while(built.state==='queued'||built.state==='running')
      }catch(e){built={state:'failed',error:{message:String(e?.message||e)}}}
      // A finished build has taken its place meanwhile.
      if(!unsure.includes(last)||built.state==='cancelled')continue
      if(built.state==='succeeded'&&built.result.build===last.build){
        unsure.splice(0,unsure.indexOf(last)+1)
        sure={build:last.build,revision:last.revision}
        continue
      }
      const why=built.state==='succeeded'?null:built.error?.message||'Dev build failed'
      await exclusive(()=>takeBackUnbuilt(last,why)).catch(e=>tell({error:String(e?.message||e)}))
    }
    behind=false
  }
  /** The build of `last` can't be made, or is not what the game shows. Nothing else changes meanwhile. */
  async function takeBackUnbuilt(last,why){
    // The changes before this one may have brought a finished build.
    if(!unsure.includes(last))return
    drafts=false
    const shown=unsure.splice(0)
    // Somebody has put another build into the game.
    if(getLiveState().build!==shown.at(-1).build)return
    const later=shown.filter(e=>e!==last)
    const suspects=[last,...later.reverse()].flatMap(e=>[...e.takes].reverse())
    const gone=[]
    let applied=null,refused=null
    for(const change of suspects){
      const res=await revert(change.revision,`Studio rollback after failed build of ${change.what}`)
      if(res.refused){refused=res.refused;break}
      gone.push(change.what)
      forget(change.revision,res.revision)
      try{applied=await buildAndSwapRevision(res.revision);break}catch{}
    }
    if(!applied)applied=await swapTo(sure.build,sure.revision,'preserve')
    const names=gone.map(what=>`"${what}"`).join(', '),were=gone.length>1?'were':'was'
    const reason=why?`can't be built (${why})`:'looks different once it is built'
    tell({...applied,error:gone.length
      ?`${names} ${were} taken back, because the project ${reason}. From now on changes show once they are built.`
      :`The newest state of the project ${reason}, so the game shows the one before.${refused?` The change can't be taken back: ${refused}`:''}`})
  }
  /** A change that is no longer in the project is no step for undo either. */
  function forget(revision,by){
    for(const stack of [undoStack,redoStack])for(let i=stack.length;i--;)
      if((stack[i].toRev??stack[i].revertRev)===revision)stack.splice(i,1)
    passed.add(revision);if(by)passed.add(by)
  }

  /** `takes` names the changes that go if the build behind a draft fails. */
  async function buildAndSwapRevision(nextRev,poseMode='preserve',expectedTick=null,takes=[]){
    const live={...getLiveState()}
    const draft=await draftOf(nextRev)
    const res=await swapTo(draft??await wholeBuild(nextRev),nextRev,poseMode,expectedTick)
    if(!draft){unsure.length=0;return res}
    if(!unsure.length)sure=live
    unsure.push({build:draft,revision:nextRev,takes})
    buildBehind()
    return res
  }
  async function swapTo(nextBuild,nextRev,poseMode,expectedTick=null){
    const live=getLiveState()
    if(typeof ensureAttachment==='function'){
      const preflight=await runPe('runtime.preflight',{fromBuild:live.build,build:nextBuild,poseMode})
      if(!preflight?.compatible){
        const issueMsg=(preflight?.issues||[]).map(i=>i.message||i.code).filter(Boolean).join('; ')
        const err=new Error(issueMsg||'Incompatible live update; restart required')
        err.details={preflight}
        throw err
      }
      const attachment=await ensureAttachment()
      const applyArgs={
        attachment,
        fromBuild:live.build,
        build:nextBuild,
        poseMode,
        requestKey:nextKey('apply'),
      }
      if(Number.isInteger(expectedTick))applyArgs.expectedTick=expectedTick
      applying={previous:live,next:{build:nextBuild,revision:nextRev}}
      try{
        const applied=await runPe('runtime.apply',applyArgs)
        setLiveState({build:nextBuild,revision:nextRev})
        return {ok:true,revision:nextRev,build:nextBuild,preflight,applied}
      }finally{applying=null}
    }
    if(typeof swapDirect==='function'){
      const applied=await swapDirect({
        fromBuild:live.build,
        fromRevision:live.revision||'',
        nextBuild,
        nextRev,
        poseMode,
      })
      setLiveState({build:nextBuild,revision:nextRev})
      return {ok:true,revision:nextRev,build:nextBuild,applied}
    }
    throw Error('No live swap transport configured')
  }

  /** Show a new revision. If the game can't take it, the project gives it back. */
  async function showOrTakeBack(revision,poseMode,{what,expectedTick=null,takes=[{revision,what}]}){
    const prevState={...getLiveState()}
    try{
      return {applied:await buildAndSwapRevision(revision,poseMode,expectedTick,takes)}
    }catch(swapErr){
      setLiveState(prevState)
      let rollbackRevision=null,rolledBack=false,rollbackError=null
      try{
        // Somebody else may have written since. Only this revision goes.
        const rb=await alone(async()=>runPe('revision.revert',{
          base:(await runPe('session.attach',{})).revision,
          revision,
          message:`Studio rollback after failed swap of ${what}`,
          requestKey:nextKey('rollback'),
        }))
        rollbackRevision=rb?.revision||null
        rolledBack=true
      }catch(rbErr){
        rollbackError=String(rbErr?.message||rbErr)
      }
      return {failed:{
        message:String(swapErr?.message||swapErr),
        rolledBack,
        rollbackRevision,
        rollbackError,
        liveRevision:prevState.revision,
        liveBuild:prevState.build,
        details:swapErr?.details||null,
      }}
    }
  }
  const notShown=({message,...failed},name)=>({
    ...failed,
    error:failed.rolledBack
      ?`${name} live-swap failed and rolled back cleanly: ${message}`
      :`${name} live-swap failed (rollback error: ${failed.rollbackError}): ${message}`,
  })

  // Undo starts with the edits made here. Without one left it goes back through the
  // history of the branch, past what it has taken back already and what did that.
  const passed=new Set()
  const plainMessage=text=>(text||'a change').replace(/^((Undid|Did again): )+/,'')
  async function newestLeft(){
    const rows=(await runPe('revision.list',{limit:64}))?.rows||[]
    const row=rows.find(r=>r.parent&&!passed.has(r.revision))
    return row&&{toRev:row.revision,what:plainMessage(row.message)}
  }
  async function revert(revision,message){
    const newest=async()=>(await runPe('session.attach',{})).revision
    for(let tries=0;;tries++){
      const base=await newest()
      try{return await runPe('revision.revert',{base,revision,message:message.slice(0,300),requestKey:nextKey('revert')})}
      catch(e){
        // Somebody may have written in between. That is no conflict yet.
        if(tries<3&&await newest()!==base)continue
        return {refused:String(e?.message||e)}
      }
    }
  }
  async function takeBack(revision,message){
    const reverted=await revert(revision,message)
    if(reverted.refused)return reverted
    if(reverted?.unchanged)return {unchanged:true}
    const shown=await showOrTakeBack(reverted.revision,'preserve',{what:message.slice(0,120)})
    return {...shown,revision:reverted.revision}
  }

  // One change after the other. Each starts from the revision the last one left.
  const CHANGES=new Set(['patch','bakePose','undo','redo','revertRevision','showNewest'])
  let changing=Promise.resolve()
  const patches=new Set()
  function handleAction(req){
    if(!CHANGES.has(req?.op))return act(req)
    // The next patch waits only until this one is in the project, not until the game shows it.
    if(req.op==='patch'&&!req.captureSnapshots){
      let written
      const inProject=new Promise(resolve=>{written=resolve})
      const task=changing.then(()=>act(req,written)).finally(written)
      patches.add(task)
      const done=()=>patches.delete(task)
      task.then(done,done)
      changing=inProject
      return task
    }
    return exclusive(()=>act(req))
  }
  function exclusive(change){
    const task=changing.then(()=>Promise.allSettled([...patches])).then(change)
    changing=task.catch(()=>{})
    return task
  }
  // Building a large scene takes seconds. Patches that come meanwhile are shown together, with
  // the newest. If the game can't take that one, it alone goes, and the ones before are tried.
  const unshown=[]
  let showing=false
  // One reads the newest revision and writes the next at a time.
  let writing=Promise.resolve()
  function alone(write){
    const task=writing.then(write)
    writing=task.catch(()=>{})
    return task
  }
  // Each revision written by hand, and the one it stands on.
  const ours=new Map()
  const root=revision=>{while(ours.has(revision))revision=ours.get(revision);return revision}
  const pointer=part=>part.replaceAll('~1','/').replaceAll('~0','~')
  const alike=(a,b)=>a.length===b?.length&&a.every((v,i)=>Math.abs(v-b[i])<=1e-5*Math.max(1,Math.abs(v)))
  /** What others did, since the revision `seen`, to the objects that `ops` name. `was` says how the hand saw them. */
  async function meanwhile(seen,head,ops,was={}){
    const gone=new Set(),hung=new Set(),moved=new Map(),fields=new Set()
    if(!seen||root(seen)===root(head))return {gone,hung,moved,fields}
    const wanted=new Map()
    for(const op of ops)if(op.entity){
      const parts=wanted.get(op.entity)??new Set()
      if(op.op==='set'&&op.component==='Transform')parts.add(op.field)
      wanted.set(op.entity,parts)
    }
    let cursor
    do{
      const page=await runPe('revision.diff',{base:seen,revision:head,limit:250,...(cursor&&{cursor})})
      for(const row of page?.rows||[]){
        const [,scene,entities,name,...rest]=row.path.split('/')
        const id=scene==='scene'&&entities==='entities'&&name!==undefined?pointer(name):null
        if(!wanted.has(id))continue
        const parts=wanted.get(id),field=rest[2]
        if(!rest.length){if(row.kind==='remove')gone.add(id)}
        else if(rest[0]==='parent'){if(parts.size)hung.add(id)}
        else if(rest[1]==='Transform'&&parts.has(field)&&!alike(row.after,was[id]?.[field])){moved.set(id,true);fields.add(field)}
      }
      cursor=page?.cursor
    }while(cursor)
    return {gone,hung,moved,fields}
  }
  /** Write a change made by hand on top of the newest revision, unless what it changes is gone. */
  async function writeByHand(req,message){
    const ops=req.ops||[],newest=async()=>(await runPe('session.attach',{})).revision
    const rows=ids=>[...ids].map(id=>({id,name:req.was?.[id]?.name}))
    for(let tries=0;;tries++){
      const base=await newest()
      try{
        const {gone,hung,moved,fields}=await meanwhile(req.seen,base,ops,req.was)
        if(gone.size)return {refused:hand.missing(rows(gone))}
        if(hung.size)return {refused:hand.rehung(rows(hung))}
        const count=new Set(ops.map(op=>op.entity)).size
        const line=message&&moved.size?hand.overtaken(message,rows(moved.keys()),[...fields],count):message
        const {revision}=await runPe('scene.patch',{base,ops,byHand:true,...(line&&{message:line}),requestKey:nextKey('patch')})
        ours.set(revision,base)
        return {revision,line}
      }catch(e){
        // Somebody may have written in between.
        if(tries>=3||await newest()===base)throw e
      }
    }
  }
  function showTogether(revision,poseMode,what){
    return new Promise(resolve=>{
      unshown.push({revision,poseMode,what,resolve})
      if(!showing)showRest()
    })
  }
  async function showRest(){
    showing=true
    while(unshown.length){
      const other=unshown.findIndex(e=>e.poseMode!==unshown[0].poseMode)
      const batch=unshown.splice(0,other<0?unshown.length:other),newest=batch.at(-1)
      let shown
      try{shown=await showOrTakeBack(newest.revision,newest.poseMode,{what:newest.what,takes:batch.map(({revision,what})=>({revision,what}))})}
      catch(e){shown={failed:{message:String(e?.message||e),rolledBack:false,rollbackError:'none was tried'}}}
      if(shown.applied)for(const e of batch)e.resolve({applied:{...shown.applied,revision:e.revision}})
      else{newest.resolve(shown);unshown.unshift(...batch.slice(0,-1))}
    }
    showing=false
  }

  async function act(req,written=()=>{}){
    try{
      const op=req?.op
      if(op==='describeParams')return await describeParams()
      if(op==='paramPreview')return await paramPreview({values:req.values||{},preview:true})
      if(typeof runPe!=='function'||(!config.session&&!config.allowSessionlessPe)){
        return {error:'No engine session attached for live studio broker'}
      }
      if(op==='captureSnapshot'){
        const snap=await captureSnapshot(req.revision||null,req)
        return {ok:true,snapshot:snapshotSummary(snap),dataUrl:req.includeDataUrl?snap.dataUrl:undefined}
      }
      if(op==='revisionList'||op==='revisionFeed'){
        const att=await runPe('session.attach',{})
        const head=att.revision
        const limit=Math.min(64,Math.max(1,Number.isInteger(req.limit)?req.limit:24))
        const listArgs={limit}
        if(req.revision)listArgs.revision=req.revision
        const list=await runPe('revision.list',listArgs)
        const live=getLiveState()
        const rows=[]
        for(const row of Array.isArray(list?.rows)?list.rows:[]){
          let changes=0,summary=row.message||'Initial revision',invalidated=[],counts=null
          // Comparing two revisions of a large project takes its time. Without `includeDiffs`, a row that nobody has
          // compared yet is `pending`, and `revisionDiff` tells the rest.
          const pending=Boolean(row.parent)&&req.includeDiffs===false&&!diffSummaryCache.has(`${row.parent}:${row.revision}:64`)
          if(row.parent&&!pending){
            try{
              const d=await computeDiff(row.parent,row.revision,64)
              changes=d.total
              invalidated=d.invalidated
              counts=d.counts
              summary=summarizeRevisionDiff(d.rows,row.message).text
            }catch{
              summary=row.message||'Revision'
            }
          }else if(!row.parent){
            summary=row.message||'Initial revision'
          }
          const snap=revisionSnapshots.get(row.revision)
          rows.push({
            revision:row.revision,
            parent:row.parent??null,
            merged:row.merged??null,
            actor:row.actor||'local',
            message:row.message||'',
            time:row.time??null,
            summary,
            changes,
            counts,
            invalidated,
            isHead:row.revision===head,
            isLive:row.revision===live.revision,
            canRevert:Boolean(row.parent),
            ...(pending?{pending}:{}),
            hasSnapshot:Boolean(snap),
            snapshot:snapshotSummary(snap),
          })
        }
        return {
          ok:true,
          head,
          branch:att.branch||null,
          liveRevision:live.revision,
          liveBuild:live.build,
          total:list?.total??rows.length,
          rows,
        }
      }
      if(op==='revisionDiff'){
        const revision=req.revision
        if(typeof revision!=='string'||!revision)return {error:'revisionDiff requires a revision ID'}
        let base=req.base||null
        if(!base){
          const hist=await runPe('revision.list',{revision,limit:2})
          base=hist?.rows?.find(r=>r.revision===revision)?.parent||null
        }
        if(!base){
          return {
            ok:true,
            revision,
            base:null,
            root:true,
            total:0,
            truncated:false,
            rows:[],
            groups:emptyDiffGroups(),
            invalidated:[],
            summary:'Initial revision',
            counts:{total:0,entities:0,scripts:0,ui:0,environment:0,game:0,assets:0,other:0},
            visualDiff:{available:false,reason:'Root revision has no parent to compare against'},
          }
        }
        const limit=Math.min(256,Math.max(1,Number.isInteger(req.limit)?req.limit:128))
        const diff=await computeDiff(base,revision,limit)
        let visualDiff={available:false,hasBefore:false,hasAfter:false,reason:'Capture viewport snapshots on both revisions to enable visual diff'}
        if(req.includeVisual!==false){
          const beforeSnap=revisionSnapshots.get(base)||null
          const afterSnap=revisionSnapshots.get(revision)||null
          if(beforeSnap&&afterSnap){
            let compare=null,compareError=null
            if(beforeSnap.artifactId&&afterSnap.artifactId){
              const cKey=`${beforeSnap.artifactId}:${afterSnap.artifactId}`
              if(visualCompareCache.has(cKey)){
                compare=visualCompareCache.get(cKey)
              }else{
                try{
                  compare=await runPe('view.compare',{left:beforeSnap.artifactId,right:afterSnap.artifactId})
                  boundedSet(visualCompareCache,cKey,compare,64)
                }catch(ce){
                  compareError=String(ce?.message||ce)
                }
              }
            }
            visualDiff={
              available:true,
              hasBefore:true,
              hasAfter:true,
              before:{...snapshotSummary(beforeSnap),dataUrl:beforeSnap.dataUrl||null},
              after:{...snapshotSummary(afterSnap),dataUrl:afterSnap.dataUrl||null},
              compare,
              ...(compareError?{compareError}:{}),
            }
          }else{
            visualDiff={
              available:false,
              hasBefore:Boolean(beforeSnap),
              hasAfter:Boolean(afterSnap),
              before:beforeSnap?{...snapshotSummary(beforeSnap),dataUrl:beforeSnap.dataUrl||null}:null,
              after:afterSnap?{...snapshotSummary(afterSnap),dataUrl:afterSnap.dataUrl||null}:null,
              reason:beforeSnap||afterSnap
                ?'Snapshot available on only one revision; capture both to enable visual diff'
                :'Capture viewport snapshots on both revisions to enable visual diff',
            }
          }
        }
        return {
          ok:true,
          revision,
          base,
          root:false,
          total:diff.total,
          truncated:diff.truncated,
          rows:diff.rows,
          groups:diff.groups,
          counts:diff.counts,
          invalidated:diff.invalidated,
          summary:typeof req.message==='string'?summarizeRevisionDiff(diff.rows,req.message).text:diff.summary,
          visualDiff,
        }
      }
      if(op==='revertRevision'){
        const target=req.revision
        if(typeof target!=='string'||!target)return {error:'revertRevision requires a revision ID'}
        const prevState={...getLiveState()}
        const head=(await runPe('session.attach',{})).revision
        if(prevState.revision&&!revisionSnapshots.has(prevState.revision)){
          try{await captureSnapshot(prevState.revision)}catch{}
        }
        const revertArgs={
          base:head,
          revision:target,
          message:typeof req.message==='string'&&req.message.trim()?req.message.trim().slice(0,300):`Studio revert ${target.slice(0,12)}`,
          requestKey:nextKey('revert'),
        }
        const reverted=await runPe('revision.revert',revertArgs)
        if(reverted?.unchanged){
          return {
            ok:true,
            unchanged:true,
            revertedTarget:target,
            previousHead:head,
            revision:head,
            build:prevState.build,
            invalidated:reverted.invalidated||[],
          }
        }
        const {applied,failed}=await showOrTakeBack(reverted.revision,req.poseMode||'preserve',{what:target.slice(0,12),expectedTick:req.expectedTick??null})
        if(failed)return {...notShown(failed,'Revert'),previousHead:head}
        undoStack.push({toRev:reverted.revision,what:plainMessage(revertArgs.message)})
        redoStack.length=0
        let postSnap=null
        try{postSnap=await captureSnapshot(reverted.revision)}catch{}
        return {
          ok:true,
          revertedTarget:target,
          previousHead:head,
          revision:reverted.revision,
          build:applied.build,
          changes:reverted.changes??0,
          diff:reverted.diff||[],
          invalidated:reverted.invalidated||[],
          applied:applied.applied||null,
          snapshot:snapshotSummary(postSnap),
        }
      }
      if(op==='placeable'){
        // Models and prefabs of the project for the list, or the size of one of them.
        const sizes=new Map()
        const measure=async name=>{
          const report=(await runPe('asset.inspect',{id:name}))?.asset?.settings?.report
          if(Array.isArray(report?.min)&&Array.isArray(report?.max))sizes.set(name,{lo:report.min,hi:report.max})
        }
        if(req.kind==='model'){await measure(String(req.id));return {ok:true,box:sizes.get(String(req.id))??null}}
        const {prefabs={}}=await runPe('prefab.list',{})
        if(req.kind==='prefab'){
          const used=new Set()
          hand.prefabBox(prefabs,String(req.id),name=>{used.add(name)})
          for(const name of [...used].slice(0,16))await measure(name)
          return {ok:true,...hand.prefabBox(prefabs,String(req.id),name=>sizes.get(name))}
        }
        const items=[]
        let cursor
        do{
          const page=await runPe('asset.list',{search:'model',limit:250,...(cursor&&{cursor})})
          for(const row of page?.rows||[])if(row.format==='model')items.push({kind:'model',id:row.id})
          cursor=page?.cursor
        }while(cursor&&items.length<2000)
        return {ok:true,items:[...items,...Object.keys(prefabs).map(id=>({kind:'prefab',id}))]}
      }
      if(op==='standing'){
        // The ground under objects, for the page that knows it only around the origin.
        const ground={}
        for(const id of (Array.isArray(req.ids)?req.ids:[]).slice(0,64).map(String)){
          const row=(await runPe('scene.query',{id,world:true,limit:1}))?.rows?.[0]
          const y=row?.world?.[13]??row?.world?.[3]?.[1],own=row?.components?.Transform?.translation?.[1]
          if(Number.isFinite(y)&&Number.isFinite(own))ground[id]=y-own
        }
        return {ground}
      }
      if(op==='patch'){
        const prevState={...getLiveState()}
        if(prevState.revision&&!revisionSnapshots.has(prevState.revision)&&req.captureSnapshots){
          try{await captureSnapshot(prevState.revision)}catch{}
        }
        const message=typeof req.message==='string'?req.message.trim().slice(0,300):''
        const patched=await alone(()=>writeByHand(req,message))
        written()
        // The page shows the line at once and then asks for the newest state.
        if(patched.refused)return {error:patched.refused,outdated:true}
        const line=patched.line||message
        const {applied,failed}=await showTogether(patched.revision,req.poseMode||'preserve',line.slice(0,120)||patched.revision.slice(0,12))
        if(failed)return notShown(failed,'Edit')
        undoStack.push({toRev:patched.revision,what:line||'a change'})
        redoStack.length=0
        if(req.captureSnapshots){
          try{await captureSnapshot(patched.revision)}catch{}
        }
        return {...applied,did:line}
      }
      if(op==='bakePose'){
        const ops=await settledPoseOps()
        if(!ops.length)return {ok:true,count:0}
        const message=`Baked the poses of ${ops.length} object${ops.length===1?'':'s'}`
        const patched=await alone(async()=>runPe('scene.patch',{
          base:(await runPe('session.attach',{})).revision,ops,byHand:true,message,requestKey:nextKey('bake')}))
        const {applied,failed}=await showOrTakeBack(patched.revision,'bakeSettled',{what:message})
        if(failed)return notShown(failed,'Bake Pose')
        undoStack.push({toRev:patched.revision,what:message})
        redoStack.length=0
        return {...applied,count:ops.length}
      }
      if(op==='showNewest'){
        // What others have written. A game that can't take it stays as it is, and so does the project.
        const prevState={...getLiveState()},{revision}=await runPe('session.attach',{})
        if(revision===prevState.revision)return {ok:true,revision,build:prevState.build}
        try{return await buildAndSwapRevision(revision,'preserve')}
        catch(e){setLiveState(prevState);return {error:`The newest state of the project can't be shown: ${e?.message||e}`}}
      }
      // Somebody has closed it, so no later session tells it again.
      if(op==='noticeRead'){await runPe('workspace.status',{read:[Number(req.event)]});return {ok:true}}
      if(op==='undo'){
        for(let tries=0;tries<64;tries++){
          const entry=undoStack.at(-1)??await newestLeft()
          if(!entry)return {error:'Nothing to undo'}
          const res=await takeBack(entry.toRev,`Undid: ${entry.what}`)
          if(res.failed)return notShown(res.failed,'Undo')
          // What cannot or need not be taken back makes way for what came before it.
          if(undoStack.at(-1)===entry)undoStack.pop()
          passed.add(entry.toRev)
          if(res.refused)return {error:`${entry.what} can't be undone: ${res.refused}`}
          if(res.unchanged)continue
          passed.add(res.revision)
          redoStack.push({revertRev:res.revision,what:entry.what})
          return {...res.applied,did:`Undid: ${entry.what}`}
        }
        return {error:'Nothing to undo'}
      }
      if(op==='redo'){
        const entry=redoStack.at(-1)
        if(!entry)return {error:'Nothing to redo'}
        const res=await takeBack(entry.revertRev,`Did again: ${entry.what}`)
        if(res.failed)return notShown(res.failed,'Redo')
        redoStack.pop()
        if(res.refused)return {error:`${entry.what} can't be done again: ${res.refused}`}
        if(res.unchanged)return {error:'Nothing to redo'}
        undoStack.push({toRev:res.revision,what:entry.what})
        return {...res.applied,did:`Did again: ${entry.what}`}
      }
      return {error:'Unknown studio action'}
    }catch(e){
      return {error:String(e?.message||e)}
    }
  }

  return {
    handleAction,
    controlForEdit,
    captureSnapshot,
    listSnapshots:()=>[...revisionSnapshots.values()].map(snapshotSummary),
    getSnapshot:rev=>revisionSnapshots.get(rev)||null,
  }
}

function sameEntryPath(a,b){
  try{return fsSync.realpathSync(a)===fsSync.realpathSync(b)}
  catch{return path.resolve(a)===path.resolve(b)}
}
const isMain=Boolean(process.argv[1])&&sameEntryPath(process.argv[1],fileURLToPath(import.meta.url))
if(isMain){
  try{await runHost()}
  catch(error){
    // Windows starts Node directly without a shell to redirect stderr.
    if(process.platform==='win32'&&process.argv[3]){
      try{await fs.writeFile(process.argv[3],String(error.stack||error).slice(0,6000),{flag:'wx'})}catch{}
    }
    throw error
  }
}

async function runHost(){

const config=JSON.parse(process.argv[2]?await fs.readFile(process.argv[2],'utf8'):
  await (async()=>{let s='';for await(const chunk of process.stdin)s+=chunk;return s})())
const {root,instance,build,socket}=config
// A hidden browser must expire even if a caller initially asked for a window.
if(/^(1|true|yes|on)$/i.test(process.env.HEADLESS||''))config.visible=false
const manifest=JSON.parse(await fs.readFile(path.join(root,'manifest.json')))
if(manifest.build!==build)throw Error('Wrong development build')
const server=await serve(root,{gzip:false})
const browser=await openGPU({headless:config.visible!==true})
const page=await browser.newPage({viewport:{width:config.width,height:config.height},deviceScaleFactor:1})
const errors=[]
const gameAudio=audioHost(page,config)
page.on('pageerror',e=>errors.push(e.message.slice(0,640)))
page.on('console',m=>{if(['warning','error'].includes(m.type())&&errors.length<10)errors.push(m.text().slice(0,640))})
// Set only this isolated browser's documented presentation preferences.
// The sealed application creates its own renderer and chooses all budgets.
if(config.profile)await page.addInitScript(profile=>{
  localStorage.setItem('game.renderer.profile',profile)
  localStorage.setItem('arcade.preferences.1',JSON.stringify({quality:profile}))
  localStorage.setItem('banner-preferences',JSON.stringify({profile}))
},config.profile)
// The page and the worker calculate with the same functions.
const handSource='globalThis.__handMath='+handMath+'\n'
await page.addInitScript(instrument)
if(config.editable){
  await page.addInitScript(installLiveEdit,{build,revision:config.revision||null})
  await page.addInitScript({content:handSource})
  await page.addInitScript(installHandles)
  await page.addInitScript(installPlacing)
  await page.addInitScript(installStudio)
}
await page.addInitScript(installUI)
const hooks=await fs.readFile(new URL('worker.mjs',import.meta.url),'utf8')+'\n;('+installModelHooks.toString()+')()\n;'+handSource
for(const name of ['main.mjs','runtime.mjs']){
  const original=await fs.readFile(path.join(root,manifest.files[name].path))
  if(createHash('sha256').update(original).digest('hex')!==manifest.files[name].sha256)throw Error('Sealed player changed')
  const body=original.toString()+'\n'+(name==='runtime.mjs'?hooks:
    'globalThis.__observePage=()=>typeof inspect==="function"?inspect():typeof world==="object"?{phase:world.mode,tick:world.latest,hud:world.hud,audio:{enabled:world.settings.sound}}:{phase:mode,tick:hud?.tick,hud};\n')
  const shadowControl=config.editable?'\nif(typeof setShadowCacheBudget==="function")globalThis.__studioShadowCache=setShadowCacheBudget;\n':''
  const displayControlHook='\nif(typeof displayControl==="function")globalThis.__studioDisplay=displayControl();\n'
  const instrumented=name==='main.mjs'?body+audioHook(manifest)+shadowControl+displayControlHook:body
  await page.route(server.url+manifest.files[name].path,r=>r.fulfill({body:instrumented,contentType:'text/javascript',headers:{
    'cache-control':'no-store','cross-origin-resource-policy':'same-origin','cross-origin-embedder-policy':'require-corp'}}))
}
await page.goto(server.url)
try{
  // Chrome on Windows can take a minute to compile the shaders in a new profile.
  // A game that says it can't go on won't draw any more.
  const state=await page.waitForFunction(()=>globalThis.__surfaceSession?.opened(),null,{timeout:150000})
  if(await state.jsonValue()==='failed')throw Error('The game could not start.')
}catch(e){
  const screen=await page.locator('body').innerText().catch(()=>'')
  throw Error([e.message,screen.slice(0,400),...errors].join(' '))
}
const worker=page.workers().find(w=>w.url().endsWith('/runtime.mjs'))
if(!worker)throw Error('Rendering worker not found')
worker.on('console',m=>{if(['warning','error'].includes(m.type())&&errors.length<20)errors.push('worker: '+m.text().slice(0,640))})
const status=()=>page.evaluate(()=>({...globalThis.__surfaceSession.status(),failure:globalThis.__observePage?.()?.failure||null}))
const bounds=(v,lo,hi,base)=>Number.isFinite(v)?Math.min(hi,Math.max(lo,v)):base
const watching=new Map()
let closed=false,heartbeat=Date.now(),requestsInFlight=0
async function stop(){
  if(closed)return
  closed=true
  closeIPC()
  await browser.close().catch(()=>{})
  await server.close().catch(()=>{})
  await gameAudio.close()
  await fs.rmdir(path.dirname(socket)).catch(()=>{})
  process.exit(0)
}
const subscriptions=()=>{
  const list=[...watching.values()]
  const collect=flag=>[...new Set(list.filter(x=>!flag||x[flag]).flatMap(x=>x.entities||[]))]
  return {ids:collect(),motion:collect("motion"),coverage:collect("coverage"),profile:list.some(s=>s.profile)}
}
const refresh=()=>worker.evaluate(opts=>globalThis.__watchEntities(opts),subscriptions())
async function inspect(args,capture){
  await page.evaluate(()=>globalThis.__surfaceSession.engage())
  const item=await worker.evaluate(a=>globalThis.__observeFrame(a),{...args,capture})
  const main=await page.evaluate(f=>globalThis.__surfaceSession.snapshot(f),item.stamp.frame)
  const want=new Set(args.parts||['ui','audio','input'])
  if(want.has('ui'))item.ui??=main.screen?.ui??{unavailable:'screen sample missed'}
  if(want.has('audio'))item.audio={...(main.screen?.audio||{unavailable:'No active audio context'}),
    measurement:'Scheduled Web Audio graph. Physical output level and speaker latency are unavailable.'}
  if(want.has('input'))item.input={...item.input,...main.screen?.input,arrivals:main.arrival}
  if(want.has('display')||want.has('renderer')){
    const liveDisplay=main.screen?.display??await page.evaluate(()=>globalThis.__studioDisplay?.read?.()??globalThis.__observePage?.()?.display??null)
    if(liveDisplay)item.display=liveDisplay
  }
  item.presentation={...main,screen:undefined,arrival:undefined}
  item.phase=main.screen?.phase
  item.viewTick=main.screen?.tick
  return item
}
async function captureClip(a){
  const frames=a.frames,fps=a.fps
  if(!Number.isInteger(frames)||frames<2||frames>18000||!Number.isInteger(fps)||fps<1||fps>240||frames>fps*600)
    throw Error('Invalid live clip parameters')
  if(typeof a.work!=='string'||!a.work)throw Error('Missing live clip scratch folder')
  const stat=await fs.stat(a.work)
  if(!stat.isDirectory())throw Error('Invalid live clip scratch folder')
  const pngDir=path.join(a.work,'png')
  await fs.mkdir(pngDir,{recursive:true})
  let audioTask=null,audioPrep=null
  if(a.audio){
    audioPrep=await gameAudio('audioPrepare',{attachment:a.attachment,listener:'camera'})
    if(audioPrep?.available&&Number.isFinite(audioPrep.sampleRate)){
      const audioFrames=Math.max(1,Math.round((frames/fps)*audioPrep.sampleRate))
      audioTask=gameAudio('audioTap',{
        attachment:a.attachment,listener:'camera',buses:a.buses||['master'],
        frames:audioFrames,leadSamples:0,events:[]
      },path.join(a.work,'audio.f32')).catch(error=>({available:false,unavailable:String(error)}))
    }
  }
  const intervalMs=1000/fps
  const started=performance.now()
  let firstItem=null,lastItem=null
  const timeline=[]
  for(let i=0;i<frames;i++){
    const wait=started+i*intervalMs-performance.now()
    if(i>0&&wait>1)await delay(wait)
    const parts=i===0||i===frames-1?a.parts:[]
    const item=await inspect({...a,parts,hdrPoints:i===0?a.hdrPoints:undefined},true)
    const png=Buffer.from(item.png,'base64')
    delete item.png
    await fs.writeFile(path.join(pngDir,String(i).padStart(6,'0')+'.png'),png)
    timeline.push({
      index:i,tick:item.stamp?.tick??null,frame:item.stamp?.frame??null,
      gpuFrame:item.stamp?.gpuFrame??null,wallMs:Math.round((performance.now()-started)*100)/100
    })
    if(i===0)firstItem=item
    lastItem=item
  }
  const wallDurationMs=Math.max(1,performance.now()-started)
  let audioCapture=null
  if(a.audio){
    if(audioTask){
      const res=await audioTask
      if(res?.available){
        audioCapture=res
      }else{
        audioCapture={available:false,unavailable:res?.unavailable||'No committed live audio samples'}
      }
    }else{
      audioCapture={available:false,unavailable:audioPrep?.unavailable||'Live audio unavailable'}
    }
  }
  return {
    ...firstItem,
    lastStamp:lastItem.stamp,
    frames,fps,
    actualFps:Math.round((frames*1000/wallDurationMs)*100)/100,
    wallDurationMs:Math.round(wallDurationMs*100)/100,
    frameTimeline:timeline,
    ...(audioCapture?{audioCapture}:{})
  }
}
async function control(c){
  const start=await status()
  const key=String(c.key||'').slice(0,50)
  const native=async()=>worker.evaluate(q=>globalThis.__interfacePreview(q),c)
  let observation
  switch(c.type){
    case 'press':await page.keyboard.press(key);break
    case 'down':await page.keyboard.down(key);break
    case 'up':await page.keyboard.up(key);break
    case 'tab':await page.keyboard.press(c.reverse?'Shift+Tab':'Tab');break
    case 'pointerdown':await page.mouse.down({button:c.button||'left'});break
    case 'pointerup':await page.mouse.up({button:c.button||'left'});break
    case 'wheel':await page.mouse.wheel(c.x||0,c.y||c.delta||0);break
    case 'reveal':{
      const query={list:c.node,key:c.key}
      const read=()=>worker.evaluate(q=>globalThis.__interfaceItem(q),query)
      const before=await read()
      if(!before.found||!before.available)throw Error('Virtual item or its scroll owner is unavailable')
      let after=before
      if(Math.abs(before.delta)>.01){
        await page.mouse.move(...before.point)
        await page.mouse.wheel(0,before.delta)
        const until=Date.now()+2000
        do{
          await delay(25)
          after=await read()
        }while(!after.visible&&Date.now()<until)
      }
      if(!after.visible)throw Error('Ordinary wheel input could not reveal item. Check its clip, scroll owner and blockers.')
      observation={device:'wheel',before,after}
      break
    }
    case 'text':await page.keyboard.insertText(c.text);break
    case 'pointer':await page.mouse.move(c.x,c.y,{steps:Math.floor(bounds(c.steps,1,30,1))});break
    case 'click':{
      const interfaceTree=c.node&&await worker.evaluate(node=>{
        let start=0
        do{
          const tree=globalThis.__interfaceTree({start,limit:128})
          if(!tree)return null
          const row=tree.rows.find(r=>r.id===node)
          if(row)return {row,viewport:tree.viewport}
          start=tree.next
        }while(start!=null)
        return {row:null}
      },c.node)
      let point
      if(interfaceTree){
        const row=interfaceTree.row
        if(!row?.visible||row.disabled)throw Error('UI node unavailable for click')
        const b=row.clip,k=interfaceTree.viewport.scale
        if(row.hitPoint===null)throw Error('UI node has no reachable hit point')
        point=row.hitPoint?{x:k*row.hitPoint[0],y:k*row.hitPoint[1]}:{x:k*(b.x+b.width/2),y:k*(b.y+b.height/2)}
      }else point=c.node?await page.evaluate(q=>globalThis.__controlNode(q),c):c
      await page.mouse.click(point.x,point.y,{button:c.button||'left'});break
    }
    case 'activate':case 'focus':if(!await native())await page.evaluate(q=>globalThis.__controlNode(q),c);break
    case 'gamepad':if(!await native())throw Error('Controller simulation needs a portable UI');break
    case 'viewport':await page.setViewportSize({width:Math.floor(bounds(c.width,280,2560,1280)),height:Math.floor(bounds(c.height,240,1600,720))});break
    case 'wait':await delay(bounds(c.ms,0,2000,50));break
    case 'preview':case 'push':case 'pop':if(!await native())await page.evaluate(settings,c);break
    default:throw Error('Unsupported development input')
  }
  return {type:c.type,source:['activate','focus','push','pop','preview','viewport','gamepad'].includes(c.type)?'direct experiment':'browser input',observation,start,end:await status()}
}
// Temporary adapter for games using the older HTML player.
function settings({type,scale,theme,locale,labels,title,description}){
  if(type==='pop'){document.querySelector('dialog[data-inspection]:last-of-type')?.remove();return}
  if(type==='push'){
    const dialog=document.createElement('dialog')
    dialog.dataset.inspection='true'
    const heading=document.createElement('h2'),body=document.createElement('p'),close=document.createElement('button')
    heading.textContent=String(title).slice(0,150);body.textContent=String(description).slice(0,600);close.textContent='Dismiss'
    close.onclick=()=>dialog.remove()
    dialog.append(heading,body,close);document.body.append(dialog);dialog.showModal()
    return
  }
  const root=document.documentElement
  if(scale)root.style.zoom=String(Math.min(2.5,Math.max(.65,scale)))
  if(theme&&/^#[0-9a-f]{6}$/i.test(theme))root.style.setProperty('--accent',theme)
  if(locale){root.lang=locale;root.dir=/^(ar|he|fa)/.test(locale)?'rtl':'ltr'}
  for(const [key,v]of Object.entries(labels||{}).slice(0,64)){
    const el=document.getElementById(key)
    if(!el||!['BUTTON','LABEL','SPAN','P','H1','H2'].includes(el.tagName))continue
    const dest=el.querySelector('span')||el
    if(!dest.children.length)dest.textContent=String(v).slice(0,512)
  }
}
// The broker supplies an authenticated file path, never browser-selected
// contents. Read once and deliver only this package's immutable product.
async function swapPlugin(a){
  const {id,fromBuild,inputBuild,fromRevision,inputRevision,expectedTick,review}=a
  const bytes=await fs.readFile(a.world)
  if(createHash('sha256').update(bytes).digest('hex')!==a.sha256)throw Error('Plugin input seal changed')
  const {game}=JSON.parse(bytes)
  const input=game.play?.pluginInputs?.[id]
  if(!input||review.change.id!==id||input.digest!==review.target||input.module!==review.module)
    throw Error('Wrong compiled input')
  return worker.evaluate(plan=>globalThis.__replacePluginInput(plan),
    {id,fromBuild,inputBuild,fromRevision,inputRevision,expectedTick,review,input})
}
const receipts=new Map()
const controls=createLiveControlQueue(()=>liveBuild)
let liveBuild=build,liveRevision=config.revision||null,studioAttachment=null,lastCapturedFrame=null
const engine=config.engineBin&&config.session?createEngine({bin:config.engineBin,actor:config.actor,session:config.session,service:config.service}):null
async function runPe(op,args){
  if(!engine)throw Error('Live studio broker unavailable')
  return engine.call(op,args)
}
async function ensureStudioAttachment(){
  if(studioAttachment)return studioAttachment
  const res=await runPe('runtime.attach',{
    instance,
    access:'control',
    requestKey:'studio-att-'+instance+'-'+Date.now(),
  })
  studioAttachment=res.attachment
  return studioAttachment
}
async function readBuildManifest(buildDir){
  const bytes=await fs.readFile(path.join(buildDir,'manifest.json'))
  return {sha256:createHash('sha256').update(bytes).digest('hex'),json:JSON.parse(bytes)}
}
async function swapDirect({fromBuild,fromRevision,nextBuild,nextRev,poseMode}){
  const prevRoot=path.join(config.projectRoot,'.engine','builds',fromBuild)
  const buildRoot=path.join(config.projectRoot,'.engine','builds',nextBuild)
  const [prevM,nextM]=await Promise.all([readBuildManifest(prevRoot),readBuildManifest(buildRoot)])
  const pf=prevM.json.files||{},nf=nextM.json.files||{}
  // Keep direct (non-resident) sessions on the same guest binary as
  // web/runtime.mjs. Its source bundle is only a fallback for JSON games.
  const program=({json:{files={},gameWasm}})=>{
    const guest=typeof gameWasm==='string'&&Object.hasOwn(files,gameWasm)?gameWasm:
      files['scripts/game.wasm']?'scripts/game.wasm':null
    const key=guest??'orders.venom'
    return {guest:Boolean(guest),key,pin:files[key]}
  }
  const prev=program(prevM),next=program(nextM)
  if(prev.guest!==next.guest)throw Error('Script runtime changed. Restart the game to switch between guest and source code.')
  const codeChanged=prev.pin?.sha256!==next.pin?.sha256
  if(codeChanged&&(!next.pin||!nf['world.json']))throw Error('Program replacement requires sealed game code and world.json')
  const sceneChanged=nf['world.json']?.sha256!==pf['world.json']?.sha256
    ||nf['scenery.json']?.sha256!==pf['scenery.json']?.sha256
    ||nf['scenery/foundation.mesh']?.sha256!==pf['scenery/foundation.mesh']?.sha256
  if(sceneChanged){
    await swapScene(page,worker,server.url,{
      root:buildRoot,
      fromBuild,
      sceneBuild:nextBuild,
      fromRevision:fromRevision||'',
      sceneRevision:nextRev,
      manifestSha256:nextM.sha256,
      poseMode,
    })
  }
  if(codeChanged){
    try{
      await swapProgram(worker,{
        fromBuild,
        programBuild:nextBuild,
        fromRevision:fromRevision||'',
        programRevision:nextRev,
        world:path.join(buildRoot,nf['world.json'].path??'world.json'),
        worldSha256:nf['world.json'].sha256,
        code:path.join(buildRoot,next.pin.path??next.key),
        codeSha256:next.pin.sha256,
      })
    }catch(error){
      if(sceneChanged)await swapScene(page,worker,server.url,{
        root:prevRoot,fromBuild:nextBuild,sceneBuild:fromBuild,fromRevision:nextRev,
        sceneRevision:fromRevision||'',manifestSha256:prevM.sha256,poseMode:'preserve',
      })
      throw error
    }
  }
  return {direct:true}
}
const studioBroker=createStudioBroker({
  config,
  runPe,
  describeParams:()=>worker.evaluate(()=>globalThis.__describeParams()),
  paramPreview:plan=>controls.swap({},()=>worker.evaluate(p=>globalThis.__applyParams(p),plan)),
  settledPoseOps:()=>worker.evaluate(()=>globalThis.__settledPoseOps()),
  inspectFrame:(args,cap)=>inspect(args,cap),
  getLastCapturedFrame:()=>lastCapturedFrame,
  swapDirect:plan=>controls.swap({expectedBuild:plan.fromBuild},async()=>{
    const result=await swapDirect(plan)
    liveBuild=plan.nextBuild
    liveRevision=plan.nextRev
    return result
  }),
  getLiveState:()=>({build:liveBuild,revision:liveRevision}),
  setLiveState:({build:b,revision:r})=>{if(b)liveBuild=b;if(r)liveRevision=r},
  ensureAttachment:config.editable&&config.controls&&config.engineBin&&config.session?ensureStudioAttachment:null,
  tell:news=>page.evaluate(n=>globalThis.__studioTold?.(n),news).catch(()=>{}),
})
if(config.editable&&config.controls){
  await page.exposeFunction('__peStudioAction',req=>studioBroker.handleAction(req))
}
if(engine&&config.controls&&config.projectRoot)watchRecipe({
  root:config.projectRoot,runPe,show:()=>studioBroker.handleAction({op:'showNewest'}),
  tell:async news=>{
    if(news.error||news.notice)console.error(news.error||news.notice)
    // Studio may still be on its way when the project is opened
    if(config.editable)await page.waitForFunction(()=>typeof globalThis.__studioTold==='function',null,{timeout:60000}).catch(()=>{})
    return page.evaluate(n=>globalThis.__studioTold?.(n),news).catch(()=>{})
  },
})
async function dispatch({op,args:a={},token}){
  if(token!==config.token)throw Error('Connection refused')
  heartbeat=Date.now()
  switch(op){
    case 'pluginSwap':case 'modelSwap':case 'sceneSwap':case 'materialSwap':case 'programSwap':
    case 'uiSwap':case 'paramSwap':{
      if(!config.controls||!a.requestKey)throw Error('A control attachment is required')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      const runSwap=async()=>{
        a=studioBroker.controlForEdit(a)
        if(op==='paramSwap')return worker.evaluate(plan=>globalThis.__applyParams(plan),a)
        if(op==='uiSwap'){
          const res=await swapInterface(worker,a)
          if(a.sourceBuild){liveBuild=a.sourceBuild;liveRevision=a.sourceRevision||liveRevision}
          return {...res,sourceBuild:a.sourceBuild}
        }
        let res
        if(op==='pluginSwap')res=await swapPlugin(a)
        else if(op==='modelSwap')res=await swapModels(page,worker,server.url,a)
        else if(op==='sceneSwap')res=await swapScene(page,worker,server.url,a)
        else if(op==='materialSwap')res=await swapMaterials(page,worker,server.url,a)
        else res=await swapProgram(worker,a)
        if(res?.sceneBuild){liveBuild=res.sceneBuild;liveRevision=res.sceneRevision||liveRevision}
        else if(res?.modelBuild){liveBuild=res.modelBuild;liveRevision=res.modelRevision||liveRevision}
        else if(res?.materialBuild){liveBuild=res.materialBuild;liveRevision=res.materialRevision||liveRevision}
        else if(res?.programBuild){liveBuild=res.programBuild;liveRevision=res.programRevision||liveRevision}
        else if(op==='pluginSwap'&&(res?.inputBuild||a.inputBuild)){liveBuild=res?.inputBuild||a.inputBuild;liveRevision=res?.inputRevision||a.inputRevision||liveRevision}
        return res
      }
      const task=controls.swap(a,runSwap)
      receipts.set(a.requestKey,task)
      if(receipts.size>512)receipts.delete(receipts.keys().next().value)
      return task
    }
    case 'selection':{
      const edit=await page.evaluate(()=>globalThis.__liveEdit?.state()??null)
      const hand=await page.evaluate(()=>globalThis.__studioHandState?.()??null)
      const st=await status()
      const base={
        editable:!!config.editable,
        liveBuild,
        liveRevision,
        paused:!!edit?.paused,
        tick:edit?.tick??st.tick??0,
        frame:edit?.frame??st.frame??0,
        gpuFrame:edit?.gpuFrame??0,
        viewMode:edit?.viewMode??'presented',
        viewCompiling:!!edit?.viewCompiling,
        overlays:edit?.overlays??[],
        xray:!!edit?.xray,
        isolate:!!edit?.isolate,
        historyOpen:!!edit?.historyOpen,
        freezeShadows:!!edit?.freezeShadows,
        shadowHighlight:edit?.shadowHighlight??null,
        snapshots:studioBroker.listSnapshots(),
        camera:edit?.camera??null,
        selection:edit?.selection??[],
        hover:edit?.hover??null,
        hand,
      }
      if(!base.camera){
        const q=await inspect({parts:['camera']},false)
        base.camera={eye:q.camera?.eye,target:q.camera?.target,fov:q.camera?.fov??50}
        base.tick=q.stamp?.tick??base.tick
        base.frame=q.stamp?.frame??base.frame
        base.gpuFrame=q.stamp?.gpuFrame??base.gpuFrame
      }
      if(a.capture){
        const shot=await inspect({parts:['camera']},true)
        let png=shot.png
        if(a.annotate&&base.selection.length){
          png=await page.evaluate(async({b64,selection,matrix,width,height})=>{
            const bytes=Uint8Array.from(atob(b64),c=>c.charCodeAt(0))
            const bmp=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
            const c=new OffscreenCanvas(bmp.width,bmp.height)
            const ctx=c.getContext('2d')
            ctx.drawImage(bmp,0,0)
            ctx.font='600 13px ui-monospace, SFMono-Regular, Menlo, monospace'
            for(const [idx,item] of selection.entries()){
              let px=null,py=null
              if(Array.isArray(item.worldPos)&&Array.isArray(matrix)&&matrix.length===16){
                const [x,y,z]=item.worldPos
                const m=matrix
                const cx=m[0]*x+m[4]*y+m[8]*z+m[12]
                const cy=m[1]*x+m[5]*y+m[9]*z+m[13]
                const cw=m[3]*x+m[7]*y+m[11]*z+m[15]
                if(cw>1e-5){px=(cx/cw*0.5+0.5)*c.width;py=(0.5-cy/cw*0.5)*c.height}
              }
              if(px==null&&Array.isArray(item.pixel)){
                px=item.pixel[0]*(c.width/(width||c.width))
                py=item.pixel[1]*(c.height/(height||c.height))
              }
              if(px==null)continue
              ctx.strokeStyle='#38e8ff'
              ctx.lineWidth=2
              ctx.beginPath()
              ctx.arc(px,py,11,0,Math.PI*2)
              ctx.stroke()
              const label=(idx+1)+': '+(item.entity||('#'+item.tag))+(item.material?' ['+item.material+']':'')
              const tw=ctx.measureText(label).width+10
              const lx=Math.min(c.width-tw-4,Math.max(4,px+14))
              const ly=Math.min(c.height-22,Math.max(4,py-12))
              ctx.fillStyle='rgba(10,16,26,0.86)'
              ctx.fillRect(lx,ly,tw,20)
              ctx.strokeRect(lx,ly,tw,20)
              ctx.fillStyle='#e6fbff'
              ctx.fillText(label,lx+5,ly+14)
            }
            const out=await c.convertToBlob({type:'image/png'})
            const ab=new Uint8Array(await out.arrayBuffer())
            let s=''
            for(let i=0;i<ab.length;i+=8192)s+=String.fromCharCode(...ab.subarray(i,i+8192))
            return btoa(s)
          },{b64:shot.png,selection:base.selection,matrix:shot.camera?.viewProjection||edit?.matrix,width:shot.width,height:shot.height})
        }
        base.png=png
        base.width=shot.width
        base.height=shot.height
        base.viewCompiling=!!shot.stamp?.viewCompiling
        base.annotated=Boolean(a.annotate&&base.selection.length)
      }
      return base
    }
    case 'edit':{
      if(!config.controls||!config.editable)throw Error('Live editing requires editable and controls at launch')
      let resolvedSelect=null
      if(Array.isArray(a.select)){
        resolvedSelect=await worker.evaluate(ids=>globalThis.__resolveEntities(ids),a.select)
        if(resolvedSelect?.missing?.length){
          throw Error('Unknown entity ID(s) in select: '+resolvedSelect.missing.join(', '))
        }
      }
      const state=await page.evaluate(async({cmd,items})=>{
        const e=globalThis.__liveEdit
        if(!e)throw Error('Live edit controller unavailable')
        if(cmd.paused!==undefined)e.toggle(cmd.paused)
        if(cmd.viewMode!==undefined)e.setMode(cmd.viewMode)
        if(Array.isArray(cmd.overlays))e.setOverlays(cmd.overlays)
        if(cmd.xray!==undefined)e.setXray(cmd.xray)
        if(cmd.clearSelection)e.clearSelection()
        if(Array.isArray(items))e.setSelection(items,{append:!!cmd.append})
        if(cmd.pick)await e.pick(cmd.pick.u,cmd.pick.v,{select:!!cmd.pick.select,shift:!!cmd.pick.shift})
        if(cmd.isolate!==undefined)e.setIsolate(cmd.isolate)
        if(cmd.historyOpen!==undefined)e.setHistoryOpen(cmd.historyOpen)
        if(cmd.freezeShadows!==undefined)e.setFreezeShadows?.(cmd.freezeShadows)
        if(cmd.shadowHighlight!==undefined)e.setShadowHighlight?.(cmd.shadowHighlight)
        if(cmd.resampleShadows)e.resampleShadows?.()
        if(cmd.camera)e.setCamera(cmd.camera)
        if(cmd.frameSelection)e.frameSelection()
        return e.state()
      },{cmd:a,items:resolvedSelect?resolvedSelect.items:null})
      return {...state,liveBuild,liveRevision}
    }
    case 'graphics':{
      const hasPatch=a.patch&&typeof a.patch==='object'&&Object.keys(a.patch).length>0
      if(!hasPatch){
        const display=await page.evaluate(()=>globalThis.__studioDisplay?.read?.()??globalThis.__observePage?.()?.display??null)
        const snap=await worker.evaluate(()=>globalThis.__observeFrame({parts:['renderer'],capture:false})).catch(()=>null)
        const shading=snap?.renderer?.shading??await page.evaluate(()=>globalThis.__observePage?.()?.metrics?.graphics?.shading??null)
        return {
          instance,
          build:liveBuild,
          display:display??{},
          graphics:display?.graphics??{},
          graphicsOptions:display?.graphicsOptions??{},
          ...(shading&&{shading,upscaling:shading.upscaling}),
        }
      }
      if(!config.controls)throw Error('Changing live graphics settings requires controls at launch')
      const beforeFrame=await page.evaluate(()=>globalThis.__surfaceSession?.status?.()?.frame??0)
      const applied=await page.evaluate(({patch,persist})=>{
        const ctrl=globalThis.__studioDisplay
        if(!ctrl)throw Error('Live display control is unavailable on this player')
        return ctrl.apply(patch,{persist})
      },{patch:a.patch,persist:!!a.persist})
      if(applied.reconnected){
        await page.waitForFunction(()=>{
          const d=globalThis.__studioDisplay?.read?.()
          return d&&d.ready&&!d.busy
        },null,{timeout:120000})
      }
      // Wait for at least one rendered frame under the updated settings so
      // renderer telemetry reflects the applied shading and upscaling state.
      await page.waitForFunction(target=>(globalThis.__surfaceSession?.status?.()?.frame??0)>target,beforeFrame,{timeout:15000}).catch(()=>{})
      const snap=await worker.evaluate(()=>globalThis.__observeFrame({parts:['renderer'],capture:false})).catch(()=>null)
      const display=await page.evaluate(()=>globalThis.__studioDisplay?.read?.()??globalThis.__observePage?.()?.display??null)
      const shading=snap?.renderer?.shading??await page.evaluate(()=>globalThis.__observePage?.()?.metrics?.graphics?.shading??null)
      return {
        instance,
        build:liveBuild,
        applied:applied.applied,
        reconnected:!!applied.reconnected,
        display:display??{},
        graphics:display?.graphics??{},
        graphicsOptions:display?.graphicsOptions??{},
        ...(shading&&{shading,upscaling:shading.upscaling}),
      }
    }
    case 'studioAction':{
      if(!config.controls||!config.editable)throw Error('Live studio broker requires editable and controls at launch')
      return studioBroker.handleAction(a)
    }
    case 'status':return {...await status(),editable:!!config.editable,errors}
    case 'query':case 'capture':{
      const item=await inspect(a,op==='capture')
      if(op==='capture'&&item?.png){
        lastCapturedFrame={png:item.png,width:item.width,height:item.height,stamp:item.stamp,at:Date.now()}
      }
      return item
    }
    case 'captureClip':return captureClip(a)
    case 'audio':case 'audioCapture':case 'audition':return gameAudio(op,a)
    case 'ui':{
      const tree=await worker.evaluate(q=>globalThis.__interfaceTree(q),a)
      if(tree&&a.details)tree.mirror=await page.evaluate(()=>{
        const focused=document.activeElement
        const entry=document.querySelector('#platform textarea')
        const world=document.getElementById('world')
        const backward=entry?.selectionDirection==='backward'
        const utf16=entry===focused&&entry?{
          anchor:backward?entry.selectionEnd:entry.selectionStart,
          caret:backward?entry.selectionStart:entry.selectionEnd
        }:null
        return {focus:focused?.id||focused?.tagName,active:world?.getAttribute('aria-activedescendant'),
          editing:focused===entry,entry:{label:entry?.getAttribute('aria-label'),hidden:entry?.hidden,utf16},
          rows:[...document.querySelectorAll('#semantics > [data-node]')].map(el=>({
            id:el.dataset.node,role:el.getAttribute('role'),name:el.getAttribute('aria-label')||el.textContent,
            disabled:el.disabled||false,tabIndex:el.tabIndex,aria:Object.fromEntries([...el.attributes].filter(a=>a.name.startsWith('aria-')).map(a=>[a.name.slice(5),a.value]))
          }))}
      })
      return {status:await status(),ui:tree||await page.evaluate(opts=>globalThis.__inspectUI(opts),a)}
    }
    case 'subscribe':{
      const unique=new Set([...watching].filter(([k])=>k!==a.attachment).flatMap(([,v])=>v.entities||[]).concat(a.entities||[]))
      if(unique.size>16)throw Error('At most 16 watched entities per game')
      watching.set(a.attachment,{entities:a.entities||[],motion:!!a.motion,coverage:!!a.coverage,profile:!!a.profile})
      await refresh()
      return {watching:a.entities||[],motion:!!a.motion||!!a.coverage,coverage:!!a.coverage,profile:!!a.profile,status:await status()}
    }
    case 'detach':{
      const restored=await gameAudio(op,a)
      watching.delete(a.attachment)
      await refresh()
      return {detached:true,status:await status(),...(restored?{restored}:{})}
    }
    case 'poll':{
      const until=Date.now()+bounds(a.timeoutMs,0,10000,0)
      let result
      do{
        result=await page.evaluate(q=>globalThis.__surfaceSession.observations(q),a)
        if(result.rows.length||result.gap||Date.now()>=until||!watching.has(a.attachment))break
        await delay(25)
      }while(!closed)
      return {...result,state:!watching.has(a.attachment)?'cancelled':result.gap?'stream_gap':result.rows.length?'matched':'timed_out'}
    }
    case 'window':
    case 'trace':{
      const history=await page.evaluate(q=>globalThis.__surfaceSession.samples(q),{profile:true})
      return profileWindow(history,a,op==='trace',{instance,build})
    }
    case 'feel':{
      if(!watching.get(a.attachment)?.entities?.includes(a.entity))throw Error('Subscribe to this entity first')
      const history=await page.evaluate(q=>globalThis.__surfaceSession.samples(q),a)
      return feel(history,a)
    }
    case 'input':{
      if(!config.controls||!a.requestKey||!Array.isArray(a.actions)||!a.actions.length||a.actions.length>512)throw Error('Invalid input batch')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      // Reject the whole batch before applying its first action. Slicing
      // UTF-16 at a fixed offset can split an emoji or combining sequence.
      for(const action of a.actions){
        if(action.type==='text'&&(typeof action.text!=='string'||Buffer.byteLength(action.text,'utf8')>4096))
          throw Error('Text input requires a string of at most 4 KiB in UTF-8')
      }
      const controlsTask=controls.input(async()=>{
        const receipts=[]
        for(const action of a.actions)receipts.push(await control(action))
        return {receipts}
      })
      receipts.set(a.requestKey,controlsTask)
      if(receipts.size>512)receipts.delete(receipts.keys().next().value)
      return controlsTask
    }
    case 'close':setTimeout(stop,80);return {closed:true}
    default:throw Error('Unknown development operation')
  }
}
const ipc=net.createServer(client=>{
  client.setEncoding('utf8')
  client.setTimeout(20000,()=>client.destroy())
  client.on('error',()=>{})
  let request='',busy=false
  client.on('data',async data=>{
    if(busy)return
    request+=data
    if(Buffer.byteLength(request)>16*1024*1024){client.destroy();return}
    if(!request.includes('\n'))return
    busy=true
    try{
      const packet=JSON.parse(request)
      // A capture of a new debug view waits for its shaders.
      if(packet.token!==config.token)throw Error('Connection refused')
      if(packet.op==='captureClip')client.setTimeout(900000)
      else if(packet.op==='audioCapture')client.setTimeout(685000)
      else if(packet.op==='input')client.setTimeout(320000)
      else if(['capture','selection','graphics'].includes(packet.op))client.setTimeout(100000)
      requestsInFlight++
      try{
        const result=await dispatch(packet)
        client.end(JSON.stringify({ok:true,instance,build,result})+'\n')
      }finally{
        --requestsInFlight
        heartbeat=Date.now()
      }
    }catch(e){client.end(JSON.stringify({ok:false,error:String(e).slice(0,1350)})+'\n')}
  })
})
if(process.platform!=='win32')process.umask(0o077)
const closeIPC=await listenLocal(ipc,socket)
page.on('close',stop)
browser.on('disconnected',stop)
process.on('SIGTERM',stop)
process.on('SIGINT',stop)
setInterval(()=>{if(!config.visible&&!requestsInFlight&&Date.now()-heartbeat>config.idleMs)stop()},10000).unref()
}
